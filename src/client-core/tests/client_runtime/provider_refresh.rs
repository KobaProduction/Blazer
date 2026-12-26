use super::*;

#[test]
fn provider_uses_fallback_advertised_in_the_subscription_body() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let alternate = format!(
        "http://{}/backup?key=body-fixture",
        server.local_addr().unwrap()
    );
    let added = provider_add(
        &backend,
        &server,
        &[],
        &format!("#fallback-url {alternate}\n#hide-settings: 1\nsocks5://127.0.0.1:19001#Primary"),
    );
    check_hidden_profile(&backend, &added);

    use_body_fallback(&backend, &server, &added);
}

#[test]
fn provider_same_origin_migration_to_backup_preserves_reload_and_refresh() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let server = loopback_listener();
    let fallback = format!("http://{}/promoted", server.local_addr().unwrap());
    let mut backend = TestBackend::start(options.clone());
    let added = provider_add(
        &backend,
        &server,
        &[("fallback-url", &fallback)],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert!(added.provider_subscriptions[0].has_committed_fallback);
    let uuid = &added.subscriptions[0].subscription_uuid;
    withdraw_fallback(&backend, &server, uuid);
    promote_fallback(&backend, &server, uuid, &fallback);
    backend.handle.shutdown().unwrap();

    check_promoted(options, &server, uuid);
}

#[test]
fn provider_replaces_metadata_and_rejects_oversized_responses() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let server = loopback_listener();
    let mut backend = TestBackend::start(options.clone());

    let uuid = add_metadata(&backend, &server);
    let updated = replace_metadata(&backend, &server, &uuid);

    reject_oversize(&backend, &server, &uuid);
    backend.handle.shutdown().unwrap();

    let mut reopened = TestBackend::start(options);
    let reloaded = reopened.handle.snapshot();
    assert_eq!(reloaded.profiles[0].name, "After");
    assert_eq!(
        reloaded.provider_subscriptions[0].recognized_keys,
        updated.provider_subscriptions[0].recognized_keys
    );
    reopened.handle.shutdown().unwrap();
}

#[test]
fn provider_refresh_keeps_one_uuid_per_reordered_credential_variant() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let first = "socks5://user:one@127.0.0.1:19001#Same";
    let second = "socks5://user:two@127.0.0.1:19001#Same";
    let added = provider_add(&backend, &server, &[], &format!("{first}\n{second}"));
    assert_eq!(added.last_error, None);
    let first_uuid = &added.profiles[0].profile_uuid;
    let second_uuid = &added.profiles[1].profile_uuid;
    assert_ne!(first_uuid, second_uuid);
    backend.run(ClientCommand::SelectProfile {
        profile_uuid: second_uuid.clone(),
    });
    check_reordered(&backend, &server, &added, first, second);
    backend.handle.shutdown().unwrap();
}

#[test]
fn provider_explicit_user_backup_is_not_used_for_invalid_success() {
    let directory = TestDirectory::new();
    let primary = loopback_listener();
    let backup = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let uuid = add_hidden_and_manual(&backend, &primary);

    let backup_path = "/manual-backup?key=independent";
    configure_backup(&backend, &backup, &uuid, backup_path);

    ignore_advertised_fallback(&backend, &primary, &uuid);

    reject_malformed(&backend, &primary, &backup, &uuid);

    recover_from_backup(&backend, &primary, &backup, uuid, backup_path);
    backend.handle.shutdown().unwrap();
}

#[test]
fn provider_keeps_same_origin_redirects_and_blocks_cross_origin_redirects() {
    let directory = TestDirectory::new();
    let origin = loopback_listener();
    let alternate = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let url = format!("http://{}{SUBSCRIPTION_PATH}", origin.local_addr().unwrap());
    check_blocked_redirect(&backend, &origin, &alternate, &url);

    let request = backend.send(ClientCommand::AddSubscription {
        title: "Redirect fixture".into(),
        url,
    });
    serve_local_redirect(&origin);
    let followed = backend.wait(Some(request), "same-origin redirect");
    assert_eq!(followed.last_error, None);
    assert_eq!(followed.profiles[0].name, "Redirected");
    backend.handle.shutdown().unwrap();
}

fn check_hidden_profile(backend: &TestBackend, added: &ClientSnapshot) {
    assert_eq!(added.last_error, None);
    let provider = &added.provider_subscriptions[0];
    assert!(provider.has_committed_fallback);
    assert!(provider.raw_config_hidden);
    assert!(provider.pending.is_empty());
    assert!(added.profiles[0].source.is_none());
    let request = backend.send(ClientCommand::UpdateProfile {
        profile_uuid: added.profiles[0].profile_uuid.clone(),
        text: Secret::new("socks5://127.0.0.1:19005#Unapproved"),
        title: None,
    });
    let blocked = backend.wait(Some(request), "reject hidden profile edit");
    assert_eq!(blocked.last_error, Some(ClientError::UnsupportedFeature));
    assert_eq!(blocked.profiles[0].name, "Primary");
}

fn use_body_fallback(backend: &TestBackend, server: &TcpListener, added: &ClientSnapshot) {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: added.subscriptions[0].subscription_uuid.clone(),
    });
    serve_provider_response(server, SUBSCRIPTION_PATH, "503 Unavailable", &[], "");
    serve_provider_response(
        server,
        "/backup?key=body-fixture",
        "200 OK",
        &[],
        "socks5://127.0.0.1:19002#Backup",
    );
    let updated = backend.wait(Some(request), "use fallback from subscription body");
    assert_eq!(updated.last_error, None);
    assert_eq!(updated.profiles[0].name, "Backup");
    assert!(updated.provider_subscriptions[0].last_update_used_fallback);
    assert!(updated.provider_subscriptions[0].raw_config_hidden);
    assert_eq!(updated.subscriptions[0].url, added.subscriptions[0].url);
}

fn withdraw_fallback(backend: &TestBackend, server: &TcpListener, uuid: &str) {
    let withdrawn = provider_refresh(
        backend,
        (server, SUBSCRIPTION_PATH),
        uuid,
        &[],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert_eq!(withdrawn.last_error, None);
    assert!(!withdrawn.provider_subscriptions[0].has_committed_fallback);
}

fn promote_fallback(backend: &TestBackend, server: &TcpListener, uuid: &str, fallback: &str) {
    let promoted = provider_refresh(
        backend,
        (server, SUBSCRIPTION_PATH),
        uuid,
        &[("new-url", fallback), ("fallback-url", fallback)],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert_eq!(promoted.last_error, None);
    assert!(!promoted.provider_subscriptions[0].has_committed_fallback);
}

fn check_promoted(options: ClientCoreOptions, server: &TcpListener, uuid: &str) {
    let mut reopened = TestBackend::start(options);
    let refreshed = provider_refresh(
        &reopened,
        (server, "/promoted"),
        uuid,
        &[],
        "socks5://127.0.0.1:19002#Promoted",
    );
    assert_eq!(refreshed.last_error, None);
    assert_eq!(refreshed.profiles[0].name, "Promoted");
    reopened.handle.shutdown().unwrap();
}

fn add_metadata(backend: &TestBackend, server: &TcpListener) -> String {
    let first = large_metadata_document(&OLD_KEYS, "Before");

    let added = provider_add(backend, server, &[], &first);
    assert_eq!(added.last_error, None);
    let previous_keys = &added.provider_subscriptions[0].recognized_keys;
    assert_eq!(previous_keys.len(), OLD_KEYS.len());
    assert!(previous_keys.contains(&ProviderKey::ProfileTitle));
    let uuid = &added.subscriptions[0].subscription_uuid;
    uuid.clone()
}

fn replace_metadata(backend: &TestBackend, server: &TcpListener, uuid: &str) -> ClientSnapshot {
    let second = large_metadata_document(&NEW_KEYS, "After");
    let updated = provider_refresh(backend, (server, SUBSCRIPTION_PATH), uuid, &[], &second);
    assert_eq!(updated.last_error, None);
    assert_eq!(updated.profiles[0].name, "After");
    let keys = &updated.provider_subscriptions[0].recognized_keys;
    assert_eq!(keys.len(), NEW_KEYS.len());
    assert!(keys.contains(&ProviderKey::CustomTunnelConfig));
    assert!(!keys.contains(&ProviderKey::ProfileTitle));
    updated
}

fn reject_oversize(backend: &TestBackend, server: &TcpListener, uuid: &str) {
    let oversized = large_metadata_document(&[OLD_KEYS, NEW_KEYS].concat(), "Too big");
    let retry = provider_refresh(backend, (server, SUBSCRIPTION_PATH), uuid, &[], &oversized);
    assert_eq!(retry.last_error, Some(ClientError::PayloadTooLarge));
    assert_eq!(retry.profiles[0].name, "After");
}

fn check_reordered(
    backend: &TestBackend,
    server: &TcpListener,
    added: &ClientSnapshot,
    first: &str,
    second: &str,
) {
    let first_uuid = &added.profiles[0].profile_uuid;
    let second_uuid = &added.profiles[1].profile_uuid;
    let refreshed = provider_refresh(
        backend,
        (server, SUBSCRIPTION_PATH),
        &added.subscriptions[0].subscription_uuid,
        &[],
        &format!("{second}\n{first}"),
    );
    assert_eq!(refreshed.last_error, None);
    assert_eq!(&refreshed.profiles[0].profile_uuid, second_uuid);
    assert_eq!(&refreshed.profiles[1].profile_uuid, first_uuid);
    assert_eq!(
        refreshed.selected_profile_uuid.as_deref(),
        Some(second_uuid.as_str())
    );
}

fn add_hidden_and_manual(backend: &TestBackend, primary: &TcpListener) -> String {
    let first = provider_add(
        backend,
        primary,
        &[("hide-settings", "1")],
        "socks5://127.0.0.1:19001#Primary",
    );
    let uuid = &first.subscriptions[0].subscription_uuid;
    let added = backend.run(ClientCommand::ImportText {
        title: "Manual".into(),
        text: "socks5://127.0.0.1:19007#Manual".into(),
    });
    assert!(added.profiles[0].server.is_empty());
    assert_eq!(added.profiles[1].server, "127.0.0.1:19007");
    uuid.clone()
}

fn configure_backup(backend: &TestBackend, backup: &TcpListener, uuid: &str, backup_path: &str) {
    let configured = backend.run(ClientCommand::SetSubscriptionFallback {
        subscription_uuid: uuid.into(),
        url: Some(format!(
            "http://{}{backup_path}",
            backup.local_addr().unwrap()
        )),
    });
    assert!(configured.provider_subscriptions[0].has_committed_fallback);
    assert!(configured.provider_subscriptions[0].pending.is_empty());
    assert_listener_unused(backup);
}

fn ignore_advertised_fallback(backend: &TestBackend, primary: &TcpListener, uuid: &str) {
    let ignored_provider_fallback =
        format!("http://{}/provider-backup", primary.local_addr().unwrap());
    let refreshed = provider_refresh(
        backend,
        (primary, SUBSCRIPTION_PATH),
        uuid,
        &[("fallback-url", &ignored_provider_fallback)],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert_eq!(refreshed.last_error, None);
    assert!(refreshed.provider_subscriptions[0].pending.is_empty());
    assert!(!refreshed.provider_subscriptions[0].raw_config_hidden);
}

fn reject_malformed(
    backend: &TestBackend,
    primary: &TcpListener,
    backup: &TcpListener,
    uuid: &str,
) {
    let malformed = provider_refresh(
        backend,
        (primary, SUBSCRIPTION_PATH),
        uuid,
        &[],
        "!invalid!",
    );
    assert_eq!(malformed.last_error, Some(ClientError::InvalidSubscription));
    assert_eq!(
        malformed
            .profiles
            .iter()
            .find(|profile| profile.subscription_uuid.as_deref() == Some(uuid))
            .map(|profile| profile.name.as_str()),
        Some("Primary")
    );
    assert_listener_unused(backup);
}

fn recover_from_backup(
    backend: &TestBackend,
    primary: &TcpListener,
    backup: &TcpListener,
    uuid: String,
    backup_path: &str,
) {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid,
    });
    serve_provider_response(primary, SUBSCRIPTION_PATH, "503 Unavailable", &[], "");
    serve_provider_response(
        backup,
        backup_path,
        "200 OK",
        &[],
        "socks5://127.0.0.1:19001#Recovered",
    );
    let refreshed = backend.wait(Some(request), "explicit user fallback");
    assert_eq!(refreshed.last_error, None);
    assert!(refreshed.provider_subscriptions[0].last_update_used_fallback);
}

fn check_blocked_redirect(
    backend: &TestBackend,
    origin: &TcpListener,
    alternate: &TcpListener,
    url: &str,
) {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "Redirect fixture".into(),
        url: url.into(),
    });
    let target = format!("http://{}/private", alternate.local_addr().unwrap());
    serve_provider_response(
        origin,
        SUBSCRIPTION_PATH,
        "302 Found",
        &[("Location", &target)],
        "",
    );
    let blocked = backend.wait(Some(request), "cross-origin redirect");
    assert_subscription_http(blocked.last_error, 302, "Found");
    assert!(blocked.subscriptions.is_empty());
    assert_listener_unused(alternate);
}

fn serve_local_redirect(origin: &TcpListener) {
    serve_provider_response(
        origin,
        SUBSCRIPTION_PATH,
        "302 Found",
        &[("Location", "/direct")],
        "",
    );
    serve_provider_response(
        origin,
        "/direct",
        "200 OK",
        &[],
        "socks5://127.0.0.1:19001#Redirected",
    );
}

const OLD_KEYS: [&str; 5] = [
    "profile-title",
    "routing-enable",
    "tun-type",
    "http-auth-mode",
    "socks-auth-user",
];
const NEW_KEYS: [&str; 5] = [
    "socks-auth-password",
    "http-auth-user",
    "http-auth-password",
    "custom-tunnel-config",
    "socks-auth-mode",
];
