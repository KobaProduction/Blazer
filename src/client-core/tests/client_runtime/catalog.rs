use super::*;

#[test]
fn incompatible_profiles_are_listed_after_refresh_and_manual_import_stays_atomic() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let added = provider_add(&backend, &server, &[], &subscription_profiles("Spare"));
    let subscription_uuid = &added.subscriptions[0].subscription_uuid;
    let profile_uuid = &added.profiles[1].profile_uuid;
    backend.run(ClientCommand::SelectProfile {
        profile_uuid: profile_uuid.clone(),
    });

    let body = reject_manual(&backend, profile_uuid);

    let refreshed = refresh(&backend, &server, subscription_uuid, "200 OK", &body);
    assert_eq!(refreshed.last_error, None);
    assert_eq!(refreshed.subscriptions[0].last_error, None);
    assert_eq!(refreshed.subscriptions[0].profile_count, 3);
    assert_catalog(&refreshed, profile_uuid, "Refreshed");
    let unavailable = &refreshed.unavailable_profiles[subscription_uuid];
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].name, "Engine-incompatible");
    assert_eq!(unavailable[0].reason, ProfileUnavailableReason::Unsupported);
}

fn unavailable_xray_subscription() -> String {
    let records = (1..=6)
        .map(|number| XRAY_TEMPLATE.replace("Xray fixture", &format!("Xray fixture {number}")))
        .collect::<Vec<_>>()
        .join(",");
    format!("[{records}]")
}

fn assert_unavailable_xray_profiles(snapshot: &ClientSnapshot, uuid: &str) {
    assert_eq!(snapshot.subscriptions[0].profile_count, 6);
    assert!(snapshot.profiles.is_empty());
    assert!(snapshot.selected_profile_uuid.is_none());
    let unavailable = &snapshot.unavailable_profiles[uuid];
    assert_eq!(unavailable.len(), 6);
    for (offset, profile) in unavailable.iter().enumerate() {
        assert_eq!(profile.name, format!("Xray fixture {}", offset + 1));
        assert_eq!(profile.reason, ProfileUnavailableReason::Unsupported);
    }
}

#[test]
fn subscription_with_only_unavailable_profiles_is_saved_and_recovers_after_refresh() {
    let directory = TestDirectory::new();
    let provider = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let added = provider_add(&backend, &provider, &[], &unavailable_xray_subscription());
    assert_eq!(added.last_error, None);
    let uuid = added.subscriptions[0].subscription_uuid.clone();
    assert_unavailable_xray_profiles(&added, &uuid);
    backend.handle.shutdown().unwrap();
    let reopened = TestBackend::start(directory.options());
    let restored = reopened.wait(None, "restore unavailable subscription profiles");
    assert_eq!(
        restored.unavailable_profiles.get(&uuid),
        added.unavailable_profiles.get(&uuid)
    );
    reject_empty_connection(&reopened);
    recover_compatible(&reopened, &provider, &uuid);
}

#[test]
fn subscription_url_replacement_preserves_the_saved_address_on_failure() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let server = loopback_listener();
    let authority = server.local_addr().unwrap();
    let original = format!("http://{authority}{SUBSCRIPTION_PATH}");
    let replacement_path = "/subscription?key=replacement-token";
    let replacement = format!("http://{authority}{replacement_path}");
    let profiles = FIXTURE_PROFILES;
    let mut backend = TestBackend::start(options.clone());
    let uuid = add_original(&backend, &server, &original, profiles);

    let update = || replace_url(&uuid, &replacement);
    reject_replacement(&backend, &server, replacement_path, &original, update());

    save_replacement(&backend, &server, replacement_path, &replacement, update());
    backend.handle.shutdown().expect("shutdown before reload");

    check_replacement(options, replacement);
}

#[test]
fn subscription_refresh_and_selection_survive_dpapi_reload() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let server = loopback_listener();
    let mut backend = TestBackend::start(options.clone());

    let added = add_loopback(&backend, &server);
    let (subscription_uuid, profile_uuid) = primary_ids(&added);

    check_failed_refresh(&backend, &server, &subscription_uuid, &profile_uuid);

    check_updated(&backend, &server, &subscription_uuid, &profile_uuid);
    backend.handle.shutdown().expect("shutdown before reload");

    check_sealed(&directory);

    check_after_reload(options, &server, subscription_uuid, profile_uuid);
}

#[test]
#[ignore = "requires BLAZER_TEST_BLAZECORE_EXE pointing to the SHA-256-pinned BlazeCore binary"]
fn trusted_blazecore_proxies_loopback_and_releases_resources() {
    let directory = TestDirectory::new();
    let options = proxy_options(&directory);

    let upstream = loopback_listener();
    let echo = loopback_listener();
    let target = echo.local_addr().unwrap();
    let (backend, profile_uuid) =
        restart_with_refreshed_profile(options, upstream.local_addr().unwrap());

    let endpoint = connect_proxy(&backend, &profile_uuid);
    check_proxy_echo(&echo, &upstream, target, endpoint);

    let disconnected = backend.run(ClientCommand::Disconnect);
    assert_disconnected(&disconnected);
    assert_proxy_released(&directory.path, endpoint);

    shutdown_proxy(backend, &profile_uuid, &directory);
}

fn restart_with_refreshed_profile(
    options: ClientCoreOptions,
    upstream: SocketAddr,
) -> (TestBackend, String) {
    let server = loopback_listener();
    let mut backend = TestBackend::start(options.clone());
    let subscription_uuid = add_proxy(&backend, &server);

    let updated = refresh_proxy(&backend, &server, &subscription_uuid, upstream);
    let profile_uuid = upstream_id(&updated, &subscription_uuid);
    backend.run(ClientCommand::SelectProfile {
        profile_uuid: profile_uuid.clone(),
    });
    backend.handle.shutdown().expect("shutdown before reload");

    let reopened = TestBackend::start(options);
    assert_eq!(
        reopened.handle.snapshot().selected_profile_uuid.as_deref(),
        Some(profile_uuid.as_str())
    );
    (reopened, profile_uuid)
}

fn reject_manual(backend: &TestBackend, profile_uuid: &str) -> String {
    let body = format!(
        "{}{ENGINE_INCOMPATIBLE_XHTTP}",
        subscription_profiles("Refreshed")
    );
    let import = backend.send(ClientCommand::ImportText {
        title: "Rejected import".into(),
        text: body.clone(),
    });
    let rejected = backend.wait(Some(import), "reject incompatible import");
    assert_eq!(rejected.last_error, Some(ClientError::UnsupportedFeature));
    assert_catalog(&rejected, profile_uuid, "Spare");
    body
}

fn reject_empty_connection(reopened: &TestBackend) {
    let rejected = reopened.send(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    assert_eq!(
        reopened
            .wait(Some(rejected), "cannot connect without a usable profile")
            .last_error,
        Some(ClientError::NoProfileSelected)
    );
}

fn recover_compatible(reopened: &TestBackend, provider: &TcpListener, uuid: &str) {
    let refreshed = refresh(
        reopened,
        provider,
        uuid,
        "200 OK",
        "socks5://127.0.0.1:12345#Compatible",
    );
    assert_eq!(refreshed.last_error, None);
    assert_eq!(refreshed.subscriptions[0].profile_count, 1);
    assert!(refreshed.unavailable_profiles.is_empty());
    assert_eq!(refreshed.profiles[0].name, "Compatible");
    assert!(refreshed.selected_profile_uuid.is_some());
}

fn add_original(
    backend: &TestBackend,
    server: &TcpListener,
    original: &str,
    profiles: &str,
) -> String {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "Initial title".into(),
        url: original.into(),
    });
    serve_subscription(server, "200 OK", profiles);
    let added = backend.wait(Some(request), "add subscription");
    let uuid = added.subscriptions[0].subscription_uuid.clone();
    assert_eq!(added.subscriptions[0].url.expose(), original);
    assert!(!format!("{added:?}").contains(original));
    uuid
}

fn reject_replacement(
    backend: &TestBackend,
    server: &TcpListener,
    replacement_path: &str,
    original: &str,
    command: ClientCommand,
) {
    let request = backend.send(command);
    serve_provider_response(server, replacement_path, "503 Unavailable", &[], "");
    let failed = backend.wait(Some(request), "failed URL replacement");
    assert_subscription_http(failed.last_error, 503, "Service Unavailable");
    assert_eq!(failed.subscriptions[0].url.expose(), original);
    assert_eq!(failed.subscriptions[0].title, "Initial title");
}

fn save_replacement(
    backend: &TestBackend,
    server: &TcpListener,
    replacement_path: &str,
    replacement: &str,
    command: ClientCommand,
) {
    let request = backend.send(command);
    serve_provider_response(server, replacement_path, "200 OK", &[], FIXTURE_PROFILES);
    let saved = backend.wait(Some(request), "save replacement URL");
    assert_eq!(saved.last_error, None);
    assert_eq!(saved.subscriptions[0].title, "Edited title");
    assert_eq!(saved.subscriptions[0].url.expose(), replacement);
    assert!(!format!("{saved:?}").contains(replacement));
}

fn check_replacement(options: ClientCoreOptions, replacement: String) {
    let mut reopened = TestBackend::start(options);
    assert_eq!(
        reopened.handle.snapshot().subscriptions[0].url.expose(),
        replacement
    );
    reopened.handle.shutdown().expect("shutdown after reload");
}

fn add_loopback(backend: &TestBackend, server: &TcpListener) -> ClientSnapshot {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "Loopback subscription".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", server.local_addr().unwrap()),
    });
    serve_subscription(server, "200 OK", &subscription_profiles("Spare"));
    let added = backend.wait(Some(request), "add subscription");
    assert_eq!(added.last_error, None);
    assert_eq!(added.subscriptions.len(), 1);
    assert_eq!(added.subscriptions[0].profile_count, 2);
    assert_eq!(added.profiles.len(), 2);
    added
}

fn primary_ids(added: &ClientSnapshot) -> (String, String) {
    let subscription_uuid = added.subscriptions[0].subscription_uuid.clone();
    let primary = added
        .profiles
        .iter()
        .find(|profile| profile.name == "Primary")
        .expect("primary profile in fetched catalog");
    let profile_uuid = primary.profile_uuid.clone();
    assert_eq!(
        primary.subscription_uuid.as_deref(),
        Some(subscription_uuid.as_str())
    );
    (subscription_uuid, profile_uuid)
}

fn check_failed_refresh(
    backend: &TestBackend,
    server: &TcpListener,
    subscription_uuid: &str,
    profile_uuid: &str,
) {
    backend.run(ClientCommand::SelectProfile {
        profile_uuid: profile_uuid.into(),
    });
    let failed = refresh(backend, server, subscription_uuid, "503 Unavailable", "");
    assert_subscription_http(failed.last_error, 503, "Service Unavailable");
    assert_subscription_http(
        failed.subscriptions[0].last_error,
        503,
        "Service Unavailable",
    );
    assert_catalog(&failed, profile_uuid, "Spare");
}

fn check_updated(
    backend: &TestBackend,
    server: &TcpListener,
    subscription_uuid: &str,
    profile_uuid: &str,
) {
    let updated = refresh(
        backend,
        server,
        subscription_uuid,
        "200 OK",
        &subscription_profiles("Spare-updated"),
    );
    assert_eq!(updated.last_error, None);
    assert_eq!(updated.subscriptions[0].last_error, None);
    assert_catalog(&updated, profile_uuid, "Spare-updated");
}

fn check_sealed(directory: &TestDirectory) {
    let sealed = fs::read(directory.path.join("catalog.sealed")).expect("catalog on disk");
    for plaintext in [
        SUBSCRIPTION_PATH.as_bytes(),
        PROFILE_PASSWORD.as_bytes(),
        b"Loopback subscription",
    ] {
        assert!(
            !sealed
                .windows(plaintext.len())
                .any(|bytes| bytes == plaintext)
        );
    }
}

fn check_after_reload(
    options: ClientCoreOptions,
    server: &TcpListener,
    subscription_uuid: String,
    profile_uuid: String,
) {
    let mut reopened = TestBackend::start(options);
    let reloaded = reopened.handle.snapshot();
    assert_eq!(reloaded.subscriptions.len(), 1);
    assert_eq!(
        reloaded.subscriptions[0].subscription_uuid,
        subscription_uuid
    );
    assert_catalog(&reloaded, &profile_uuid, "Spare-updated");

    let refreshed = refresh(
        &reopened,
        server,
        &subscription_uuid,
        "200 OK",
        &subscription_profiles("Spare-after-reload"),
    );
    assert_eq!(refreshed.last_error, None);
    assert_catalog(&refreshed, &profile_uuid, "Spare-after-reload");
    reopened.handle.shutdown().expect("shutdown after reload");
}

fn proxy_options(directory: &TestDirectory) -> ClientCoreOptions {
    let source = std::env::var_os("BLAZER_TEST_BLAZECORE_EXE")
        .expect("set BLAZER_TEST_BLAZECORE_EXE to the approved local BlazeCore binary");
    ClientCoreOptions {
        engine_path: fs::canonicalize(source).expect("local BlazeCore binary"),
        ..directory.options()
    }
}

fn check_proxy_echo(
    echo: &TcpListener,
    upstream: &TcpListener,
    target: SocketAddr,
    endpoint: SocketAddr,
) {
    for verify_client in [
        assert_socks_echo as fn(SocketAddr, SocketAddr),
        assert_http_connect_echo,
    ] {
        thread::scope(|scope| {
            scope.spawn(|| serve_echo(echo));
            scope.spawn(|| serve_http_connect(upstream, target));
            verify_client(endpoint, target);
        });
    }
}

fn shutdown_proxy(backend: TestBackend, profile_uuid: &str, directory: &TestDirectory) {
    let mut backend = backend;
    let endpoint = connect_proxy(&backend, profile_uuid);
    backend
        .handle
        .shutdown()
        .expect("shutdown with running BlazeCore");
    assert_disconnected(&backend.handle.snapshot());
    assert_proxy_released(&directory.path, endpoint);
    assert_eq!(
        backend.handle.send(ClientCommand::Disconnect),
        Err(SubmitError::Stopped)
    );
}

fn add_proxy(backend: &TestBackend, server: &TcpListener) -> String {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "Loopback proxy subscription".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", server.local_addr().unwrap()),
    });
    serve_subscription(server, "200 OK", "socks5://127.0.0.1:19001#Spare");
    let added = backend.wait(Some(request), "add loopback proxy subscription");
    assert_eq!(added.last_error, None);
    let subscription_uuid = &added.subscriptions[0].subscription_uuid;
    subscription_uuid.clone()
}

fn refresh_proxy(
    backend: &TestBackend,
    server: &TcpListener,
    subscription_uuid: &str,
    upstream: SocketAddr,
) -> ClientSnapshot {
    let updated = refresh(
        backend,
        server,
        subscription_uuid,
        "200 OK",
        &format!(
            "socks5://127.0.0.1:19001#Spare\nhttp://{upstream}#Loopback-Upstream\n{ENGINE_INCOMPATIBLE_XHTTP}"
        ),
    );
    assert_eq!(updated.last_error, None);
    assert_eq!(updated.unavailable_profiles[subscription_uuid].len(), 1);
    updated
}

fn upstream_id(updated: &ClientSnapshot, subscription_uuid: &str) -> String {
    updated
        .profiles
        .iter()
        .find(|profile| {
            profile.name == "Loopback-Upstream"
                && profile.subscription_uuid.as_deref() == Some(subscription_uuid)
        })
        .expect("upstream profile from successful subscription refresh")
        .profile_uuid
        .clone()
}

const XRAY_TEMPLATE: &str = r#"{
        "remarks": "Xray fixture",
        "dns": { "servers": ["localhost"] },
        "routing": { "domainStrategy": "AsIs", "rules": [] },
        "outbounds": [
            {
                "protocol": "vless",
                "tag": "proxy",
                "settings": { "vnext": [{
                    "address": "localhost", "port": 443,
                    "users": [{ "id": "a5c41b77-fc31-4ab0-a275-1c67aa9aab31", "encryption": "none" }]
                }] },
                "streamSettings": {
                    "network": "xhttp",
                    "security": "tls",
                    "xhttpSettings": { "mode": "packet-up", "path": "/fixture", "extra": { "seqPlacement": "query" } },
                    "tlsSettings": { "fingerprint": "chrome" }
                }
            },
            { "protocol": "freedom", "tag": "direct" },
            { "protocol": "blackhole", "tag": "block" }
        ]
    }"#;
const FIXTURE_PROFILES: &str = "socks5://127.0.0.1:12345#Fixture";
fn replace_url(uuid: &str, replacement: &str) -> ClientCommand {
    ClientCommand::UpdateSubscription {
        subscription_uuid: uuid.into(),
        title: "Edited title".into(),
        url: replacement.into(),
    }
}
