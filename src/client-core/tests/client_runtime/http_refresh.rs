use super::*;

#[test]
#[ignore = "requires BLAZER_TEST_BLAZECORE_EXE pointing to the SHA-256-pinned BlazeCore binary"]
fn saved_local_proxy_port_applies_on_the_next_connection() {
    let directory = TestDirectory::new();
    let backend = port_backend(&directory);
    let first = loopback_listener();
    let next = loopback_listener();
    let first_address = first.local_addr().unwrap();
    let next_address = next.local_addr().unwrap();
    edit_while_connected(&backend, first, first_address, next_address);
    backend.run(ClientCommand::Disconnect);
    drop(next);
    let reconnected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    assert_eq!(
        reconnected.local_proxy.as_deref(),
        Some(next_address.to_string().as_str())
    );
    backend.run(ClientCommand::Disconnect);
}

#[test]
fn subscription_user_agent_uses_blazer_by_default_and_persists_overrides() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let body = subscription_profiles("Original");
    let mut backend = TestBackend::start(directory.options());
    let uuid = override_user_agent(&backend, &server, &body);
    backend.handle.shutdown().unwrap();

    let backend = TestBackend::start(directory.options());
    check_user_agent(&backend);
    let refresh = || ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.clone(),
    };
    let request = backend.send(refresh());
    serve_user_agent_response(&server, CUSTOM, None, ETAG, &body);
    assert_eq!(
        backend.wait(Some(request), "custom User-Agent").last_error,
        None
    );

    reject_invalid_agent(&backend);
    check_unchanged_agent(&backend, &server, &body, &uuid);

    reset_user_agent(&backend, &server, &body, uuid);
}

fn serve_user_agent_response(
    server: &TcpListener,
    user_agent: &str,
    expected_version: Option<&str>,
    version: &str,
    body: &str,
) {
    let mut stream = accept(server);
    let (line, headers) = read_http_request(&mut stream);
    assert_eq!(line, format!("GET {SUBSCRIPTION_PATH} HTTP/1.1\r\n"));
    assert!(fixture_headers(&headers, "user-agent").eq([user_agent]));
    assert!(fixture_headers(&headers, "if-none-match").eq(expected_version));
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\
         ETag: {version}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn fixture_headers<'a>(headers: &'a [String], key: &str) -> impl Iterator<Item = &'a str> {
    headers.iter().filter_map(move |header| {
        let (name, value) = header.split_once(':')?;
        name.eq_ignore_ascii_case(key).then_some(value.trim())
    })
}

#[test]
fn conditional_refresh_uses_the_sealed_version_and_keeps_profiles_on_304() {
    const ETAG: &str = r#"W/"fixture-version-1""#;
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let body = subscription_profiles("Original");
    let (added, selected) = select_hidden(&directory, &server, &body, ETAG);

    reset_timestamp(&directory);
    let backend = TestBackend::start(directory.options());
    let unchanged = conditional_request(&backend, &server, &added, ETAG);
    assert_unchanged(&unchanged, &selected);
    check_profile_ids(&unchanged, &added);

    reload_removed(&backend, &server, &added, &body);
}

#[test]
fn conditional_refresh_drops_the_primary_version_when_fallback_supplies_profiles() {
    const ETAG: &str = r#""primary-version""#;
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let uuid = configure_versioned_backup(&backend, &server, ETAG);
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.clone(),
    });
    serve_versioned_backup(&server, ETAG);
    let backup = backend.wait(Some(request), "fallback after conditional request");
    assert_eq!(backup.profiles[0].name, "Backup");
    assert!(backup.provider_subscriptions[0].last_update_used_fallback);

    check_recovery(&backend, &server, &uuid);
}

#[test]
fn conditional_refresh_does_not_forward_versions_to_redirects_or_accept_unsolicited_304() {
    const ETAG: &str = r#""original-version""#;
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let added = provider_add(
        &backend,
        &server,
        &[("ETag", ETAG)],
        "socks5://127.0.0.1:18001#Original",
    );
    let uuid = &added.subscriptions[0].subscription_uuid;
    let command = || ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.clone(),
    };
    let request = backend.send(command());
    redirect_versioned(&server, ETAG);
    let moved = backend.wait(Some(request), "same-origin redirect without validator");
    assert_eq!(moved.profiles[0].name, "Moved");

    reject_unsolicited(&backend, &server, uuid);
}

fn port_backend(directory: &TestDirectory) -> TestBackend {
    let source = std::env::var_os("BLAZER_TEST_BLAZECORE_EXE").unwrap();
    let backend = TestBackend::start(ClientCoreOptions {
        engine_path: source.into(),
        ..directory.options()
    });
    backend.run(ClientCommand::ImportText {
        title: "Port fixture".into(),
        text: "socks5://127.0.0.1:1080#Port".into(),
    });
    backend
}

fn edit_while_connected(
    backend: &TestBackend,
    first: TcpListener,
    first_address: SocketAddr,
    next_address: SocketAddr,
) {
    backend.run(ClientCommand::SetLocalProxyPort {
        port: first_address.port(),
    });
    let connect = || ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    };
    drop(first);
    let connected = backend.run(connect());
    assert_eq!(
        connected.local_proxy.as_deref(),
        Some(first_address.to_string().as_str())
    );
    assert_eq!(connected.http_proxy, connected.local_proxy);
    let edited = backend.run(ClientCommand::SetLocalProxyPort {
        port: next_address.port(),
    });
    assert_eq!(edited.local_proxy_port, next_address.port());
    assert_eq!(edited.local_proxy, connected.local_proxy);
}

fn override_user_agent(backend: &TestBackend, server: &TcpListener, body: &str) -> String {
    let add = backend.send(ClientCommand::AddSubscription {
        title: "User-Agent fixture".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", server.local_addr().unwrap()),
    });
    serve_user_agent_response(server, DEFAULT, None, ETAG, body);
    let added = backend.wait(Some(add), "default subscription User-Agent");
    assert_eq!(added.last_error, None);
    let uuid = added.subscriptions[0].subscription_uuid.clone();
    backend.run(ClientCommand::SetSubscriptionUserAgent {
        value: Some(Secret::new(CUSTOM)),
    });
    uuid
}

fn check_user_agent(backend: &TestBackend) {
    let snapshot = backend.handle.snapshot();
    assert!(
        snapshot
            .subscription_user_agent
            .as_ref()
            .map(Secret::expose)
            == Some(CUSTOM)
    );
    assert!(!format!("{snapshot:?}").contains(CUSTOM));
}

fn reject_invalid_agent(backend: &TestBackend) {
    let invalid = backend
        .handle
        .send(ClientCommand::SetSubscriptionUserAgent {
            value: Some(Secret::new("synthetic\r\nX-Forbidden: value")),
        });
    assert_eq!(
        invalid,
        Err(SubmitError::Rejected(ClientError::InvalidInput))
    );
}

fn check_unchanged_agent(backend: &TestBackend, server: &TcpListener, body: &str, uuid: &str) {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.into(),
    });
    serve_user_agent_response(server, CUSTOM, Some(ETAG), ETAG, body);
    assert_eq!(
        backend
            .wait(Some(request), "unchanged User-Agent")
            .last_error,
        None
    );
}

fn reset_user_agent(backend: &TestBackend, server: &TcpListener, body: &str, uuid: String) {
    backend.run(ClientCommand::SetSubscriptionUserAgent { value: None });
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid,
    });
    serve_user_agent_response(server, DEFAULT, None, ETAG, body);
    assert_eq!(
        backend
            .wait(Some(request), "restored default User-Agent")
            .last_error,
        None
    );
}

fn select_hidden(
    directory: &TestDirectory,
    server: &TcpListener,
    body: &str,
    etag: &str,
) -> (ClientSnapshot, ClientSnapshot) {
    let mut backend = TestBackend::start(directory.options());
    let added = provider_add(
        &backend,
        server,
        &[("ETag", etag), ("hide-settings", "1")],
        body,
    );

    let selected = backend.run(ClientCommand::SelectProfile {
        profile_uuid: added.profiles[1].profile_uuid.clone(),
    });
    backend.handle.shutdown().unwrap();
    (added, selected)
}

fn reset_timestamp(directory: &TestDirectory) {
    let store = SealedCatalogStore::new(directory.path.clone()).unwrap();
    let mut catalog = store.load().unwrap().unwrap();
    catalog.subscriptions[0].provider.last_success_unix = Some(1);
    store.save(&catalog).unwrap();
    drop(store);
}

fn conditional_request(
    backend: &TestBackend,
    server: &TcpListener,
    added: &ClientSnapshot,
    etag: &str,
) -> ClientSnapshot {
    let command = || ClientCommand::RefreshSubscription {
        subscription_uuid: added.subscriptions[0].subscription_uuid.clone(),
    };
    let request = backend.send(command());
    serve_versioned_response(
        (server, SUBSCRIPTION_PATH),
        "304 Not Modified",
        &[("hide-settings", "0")],
        "",
        Some(etag),
    );
    backend.wait(Some(request), "conditional refresh")
}

fn assert_unchanged(unchanged: &ClientSnapshot, selected: &ClientSnapshot) {
    assert_eq!(unchanged.last_error, None);
    assert_eq!(
        unchanged.selected_profile_uuid,
        selected.selected_profile_uuid
    );
    assert!(unchanged.provider_subscriptions[0].raw_config_hidden);
    assert!(
        unchanged.provider_subscriptions[0]
            .last_success_unix
            .unwrap()
            > 1
    );
}

fn check_profile_ids(unchanged: &ClientSnapshot, added: &ClientSnapshot) {
    let ids = |snapshot: &ClientSnapshot| {
        snapshot
            .profiles
            .iter()
            .map(|profile| profile.profile_uuid.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(unchanged), ids(added));
}

fn reload_removed(backend: &TestBackend, server: &TcpListener, added: &ClientSnapshot, body: &str) {
    backend.run(ClientCommand::RemoveProfile {
        profile_uuid: added.profiles[0].profile_uuid.clone(),
    });
    let reloaded = provider_refresh(
        backend,
        (server, SUBSCRIPTION_PATH),
        &added.subscriptions[0].subscription_uuid,
        &[],
        body,
    );
    assert_eq!(reloaded.last_error, None);
    assert_eq!(reloaded.profiles.len(), 2);
    assert!(!reloaded.provider_subscriptions[0].raw_config_hidden);
    assert!(!reloaded.profiles[0].server.is_empty());
}

fn configure_versioned_backup(backend: &TestBackend, server: &TcpListener, etag: &str) -> String {
    let added = provider_add(
        backend,
        server,
        &[("ETag", etag)],
        "socks5://127.0.0.1:18001#Primary",
    );
    let uuid = &added.subscriptions[0].subscription_uuid;
    backend.run(ClientCommand::SetSubscriptionFallback {
        subscription_uuid: uuid.clone(),
        url: Some(format!("http://{}/backup", server.local_addr().unwrap())),
    });
    uuid.clone()
}

fn serve_versioned_backup(server: &TcpListener, etag: &str) {
    serve_versioned_response(
        (server, SUBSCRIPTION_PATH),
        "503 Unavailable",
        &[],
        "",
        Some(etag),
    );
    serve_provider_response(
        server,
        "/backup",
        "200 OK",
        &[("ETag", r#""fallback-version""#)],
        "socks5://127.0.0.1:18002#Backup",
    );
}

fn check_recovery(backend: &TestBackend, server: &TcpListener, uuid: &str) {
    let recovered = provider_refresh(
        backend,
        (server, SUBSCRIPTION_PATH),
        uuid,
        &[],
        "socks5://127.0.0.1:18001#Recovered",
    );
    assert_eq!(recovered.last_error, None);
    assert_eq!(recovered.profiles[0].name, "Recovered");
    assert!(!recovered.provider_subscriptions[0].last_update_used_fallback);
}

fn redirect_versioned(server: &TcpListener, etag: &str) {
    serve_versioned_response(
        (server, SUBSCRIPTION_PATH),
        "302 Found",
        &[("Location", "/moved")],
        "",
        Some(etag),
    );
    serve_provider_response(
        server,
        "/moved",
        "200 OK",
        &[("ETag", r#""other-version""#)],
        "socks5://127.0.0.1:18002#Moved",
    );
}

fn reject_unsolicited(backend: &TestBackend, server: &TcpListener, uuid: &str) {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.into(),
    });
    serve_provider_response(server, SUBSCRIPTION_PATH, "304 Not Modified", &[], "");
    let declined = backend.wait(Some(request), "reject unsolicited 304");
    assert_subscription_http(declined.last_error, 304, "Not Modified");
    assert_eq!(declined.profiles[0].name, "Moved");
}

const CUSTOM: &str = "synthetic-private-agent/1.0 (Windows)";
const DEFAULT: &str = match option_env!("BLAZER_RELEASE_USER_AGENT") {
    Some(agent) => agent,
    None => concat!(
        "Blazer/",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ".",
        env!("CARGO_PKG_VERSION_MINOR")
    ),
};
const ETAG: &str = r#""fixture-version""#;
