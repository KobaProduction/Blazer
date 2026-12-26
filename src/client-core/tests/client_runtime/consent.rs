use super::*;

// Provider tests use actual HTTP requests, the backend worker, and the Windows sealed catalog.
#[test]
fn provider_requires_current_consent_for_cross_origin_fallback_and_migration() {
    let directory = TestDirectory::new();
    let options = directory.options();
    let primary = loopback_listener();
    let alternate = loopback_listener();
    let urls = ProviderUrls::new(&alternate);
    let added = add_with_consent(options.clone(), &primary, &alternate, &urls);
    let uuid = &added.provider_subscriptions[0].subscription_uuid;
    let backup_consent = proposal_nonce(&added, ProviderChangeKind::Fallback);
    let old_consent = proposal_nonce(&added, ProviderChangeKind::Migration);

    let mut backend = TestBackend::start(options);
    assert_retained(&backend.handle.snapshot(), &backup_consent, &old_consent);
    reject_replaced_provider_migration(&backend, &primary, uuid, &old_consent, &urls);
    assert_listener_unused(&alternate);

    approve_backup(&backend, &primary, uuid, &backup_consent);
    assert_listener_unused(&alternate);
    exercise_provider_backup(&backend, &primary, &alternate, uuid);
    exercise_provider_migration(&backend, &primary, &alternate, uuid, &urls);
    backend.handle.shutdown().unwrap();
}

fn assert_provider_preview(added: &ClientSnapshot, from_origin: &str, target_origin: &str) {
    assert_eq!(added.last_error, None);
    let item = &added.provider_subscriptions[0];
    assert!(item.raw_config_hidden);
    assert!(added.profiles[0].server.is_empty());
    assert!(item.recognized_keys.contains(&ProviderKey::HideSettings));
    assert!(!item.has_committed_fallback);
    assert_eq!(item.pending.len(), 2);
    for proposal in &item.pending {
        assert_eq!(proposal.from_origin, from_origin);
        assert_eq!(proposal.target_origin, target_origin);
    }
    let debug = format!("{added:?}");
    for private in ["backup-secret", "obsolete-secret", "synthetic-url-token"] {
        assert!(!debug.contains(private));
    }
}

fn reject_replaced_provider_migration(
    backend: &TestBackend,
    primary: &TcpListener,
    uuid: &str,
    old_consent: &str,
    urls: &ProviderUrls,
) {
    let updated = provider_refresh(
        backend,
        (primary, SUBSCRIPTION_PATH),
        uuid,
        &[
            ("new-url", &urls.next_migration),
            ("fallback-url", &urls.fallback),
            ("hide-settings", "true"),
            ("providerid", "irrelevant-id-on-refresh"),
        ],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert!(!format!("{updated:?}").contains("irrelevant-id-on-refresh"));
    reject_stale_consent(backend, uuid, old_consent, &updated);
}

#[test]
fn provider_withdrawal_revokes_pending_consent_only_after_complete_primary_response() {
    let directory = TestDirectory::new();
    let primary = loopback_listener();
    let alternate = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let added = add_versioned(&backend, &primary, &alternate);
    let uuid = &added.subscriptions[0].subscription_uuid;

    let fallback_nonce = proposal_nonce(&added, ProviderChangeKind::Fallback);
    let migration_nonce = proposal_nonce(&added, ProviderChangeKind::Migration);

    check_unchanged(&backend, &primary, uuid, &fallback_nonce, &migration_nonce);

    withdraw_proposals(&backend, &primary, uuid, &fallback_nonce, &migration_nonce);
    assert_listener_unused(&alternate);
}

fn exercise_provider_migration(
    backend: &TestBackend,
    primary: &TcpListener,
    alternate: &TcpListener,
    uuid: &str,
    urls: &ProviderUrls,
) {
    let on_primary = refresh_migration(backend, primary, uuid, urls);
    let consent = proposal_nonce(&on_primary, ProviderChangeKind::Migration);
    let approved = resolve_provider(backend, uuid, &consent, true);
    assert_eq!(approved.last_error, None);
    assert!(!approved.provider_subscriptions[0].has_committed_fallback);
    assert!(approved.provider_subscriptions[0].raw_config_hidden);
    assert_listener_unused(alternate);

    check_migration(backend, alternate, uuid, primary);
}

fn exercise_provider_backup(
    backend: &TestBackend,
    primary: &TcpListener,
    alternate: &TcpListener,
    uuid: &str,
) {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.into(),
    });
    serve_backup(primary, alternate);
    let refreshed = backend.wait(Some(request), "fallback");
    assert_eq!(refreshed.last_error, None);
    assert_eq!(
        refreshed.diagnostic_events.last().map(|event| event.kind),
        Some(ClientEventKind::SubscriptionFallbackUsed)
    );
    let provider = &refreshed.provider_subscriptions[0];
    assert!(provider.last_update_used_fallback);
    assert!(provider.raw_config_hidden);
    assert!(provider.pending.is_empty());
    assert_eq!(refreshed.profiles[0].name, "Backup");
    assert!(refreshed.profiles[0].server.is_empty());
}

fn approve_backup(backend: &TestBackend, primary: &TcpListener, uuid: &str, backup_consent: &str) {
    let accepted = resolve_provider(backend, uuid, backup_consent, true);
    assert_eq!(accepted.last_error, None);
    assert!(accepted.provider_subscriptions[0].has_committed_fallback);
    let refreshed = provider_refresh(
        backend,
        (primary, SUBSCRIPTION_PATH),
        uuid,
        &[("hide-settings", "true")],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert_eq!(refreshed.last_error, None);
    assert!(refreshed.provider_subscriptions[0].has_committed_fallback);
}

fn reject_stale_consent(
    backend: &TestBackend,
    uuid: &str,
    old_consent: &str,
    updated: &ClientSnapshot,
) {
    let next_consent = proposal_nonce(updated, ProviderChangeKind::Migration);
    assert_ne!(old_consent, next_consent);
    let refused = resolve_provider(backend, uuid, old_consent, true);
    assert_eq!(refused.last_error, Some(ClientError::InvalidInput));
    let rejected = resolve_provider(backend, uuid, &next_consent, false);
    assert_eq!(rejected.last_error, None);
    assert_eq!(rejected.provider_subscriptions[0].pending.len(), 1);
}

fn add_versioned(
    backend: &TestBackend,
    primary: &TcpListener,
    alternate: &TcpListener,
) -> ClientSnapshot {
    let origin = format!("http://{}", alternate.local_addr().unwrap());
    let fallback = format!("{origin}/backup");
    let migration = format!("{origin}/moved");

    provider_add(
        backend,
        primary,
        &[
            ("ETag", ETAG),
            ("fallback-url", &fallback),
            ("new-url", &migration),
        ],
        "socks5://127.0.0.1:19001#Primary",
    )
}

fn check_unchanged(
    backend: &TestBackend,
    primary: &TcpListener,
    uuid: &str,
    fallback_nonce: &str,
    migration_nonce: &str,
) {
    let request = backend.send(refresh_command(uuid));
    serve_versioned_response(
        (primary, SUBSCRIPTION_PATH),
        "304 Not Modified",
        &[],
        "",
        Some(ETAG),
    );
    let unchanged = backend.wait(Some(request), "retain pending for unchanged document");
    assert_eq!(
        proposal_nonce(&unchanged, ProviderChangeKind::Fallback),
        fallback_nonce
    );
    assert_eq!(
        proposal_nonce(&unchanged, ProviderChangeKind::Migration),
        migration_nonce
    );
}

fn withdraw_proposals(
    backend: &TestBackend,
    primary: &TcpListener,
    uuid: &str,
    fallback_nonce: &str,
    migration_nonce: &str,
) {
    let request = backend.send(refresh_command(uuid));
    serve_versioned_response(
        (primary, SUBSCRIPTION_PATH),
        "200 OK",
        &[],
        "socks5://127.0.0.1:19001#Fresh",
        Some(ETAG),
    );
    let withdrawn = backend.wait(Some(request), "drop withdrawn proposals");
    assert_eq!(withdrawn.last_error, None);
    assert!(withdrawn.provider_subscriptions[0].pending.is_empty());
    for nonce in [fallback_nonce, migration_nonce] {
        let stale = resolve_provider(backend, uuid, nonce, true);
        assert_eq!(stale.last_error, Some(ClientError::InvalidInput));
    }
}

fn refresh_migration(
    backend: &TestBackend,
    primary: &TcpListener,
    uuid: &str,
    urls: &ProviderUrls,
) -> ClientSnapshot {
    let on_primary = provider_refresh(
        backend,
        (primary, SUBSCRIPTION_PATH),
        uuid,
        &[
            ("new-url", &urls.next_migration),
            ("fallback-url", &urls.fallback),
            ("hide-settings", "true"),
        ],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert!(!on_primary.provider_subscriptions[0].last_update_used_fallback);
    assert_eq!(on_primary.provider_subscriptions[0].pending.len(), 1);
    on_primary
}

fn check_migration(
    backend: &TestBackend,
    alternate: &TcpListener,
    uuid: &str,
    primary: &TcpListener,
) {
    let migrated = provider_refresh(
        backend,
        (alternate, "/moved?key=approved-secret"),
        uuid,
        &[],
        "socks5://127.0.0.1:19003#Moved",
    );
    assert_eq!(migrated.last_error, None);
    assert!(!migrated.provider_subscriptions[0].raw_config_hidden);
    assert_eq!(migrated.profiles[0].name, "Moved");
    assert_listener_unused(primary);
}

fn serve_backup(primary: &TcpListener, alternate: &TcpListener) {
    serve_provider_response(
        primary,
        SUBSCRIPTION_PATH,
        "302 Found",
        &[("Location", "/this-redirect-must-not-be-followed")],
        "",
    );
    serve_provider_response(
        alternate,
        "/backup?key=backup-secret",
        "200 OK",
        &[
            ("providerid", "unrelated-provider"),
            ("hide-settings", "false"),
            ("new-url", "http://127.0.0.1:19007/hijack"),
        ],
        "socks5://127.0.0.1:19002#Backup",
    );
}

const ETAG: &str = r#""with-proposals""#;
fn refresh_command(uuid: &str) -> ClientCommand {
    ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.into(),
    }
}
struct ProviderUrls {
    target_origin: String,
    fallback: String,
    first_migration: String,
    next_migration: String,
}
impl ProviderUrls {
    fn new(alternate: &TcpListener) -> Self {
        let target_origin = format!("http://{}", alternate.local_addr().unwrap());
        let fallback = format!("{target_origin}/backup?key=backup-secret");
        let first_migration = format!("{target_origin}/first?key=obsolete-secret");
        let next_migration = format!("{target_origin}/moved?key=approved-secret");
        Self {
            target_origin,
            fallback,
            first_migration,
            next_migration,
        }
    }
}
fn add_with_consent(
    options: ClientCoreOptions,
    primary: &TcpListener,
    alternate: &TcpListener,
    urls: &ProviderUrls,
) -> ClientSnapshot {
    let from_origin = format!("http://{}", primary.local_addr().unwrap());
    let mut backend = TestBackend::start(options);
    let added = provider_add(
        &backend,
        primary,
        &[
            ("fallback-url", &urls.fallback),
            ("new-url", &urls.first_migration),
            ("hide-settings", "true"),
        ],
        "socks5://127.0.0.1:19001#Primary",
    );
    assert_provider_preview(&added, &from_origin, &urls.target_origin);
    assert_listener_unused(alternate);
    backend.handle.shutdown().unwrap();
    added
}
fn assert_retained(reloaded: &ClientSnapshot, backup_consent: &str, old_consent: &str) {
    assert_eq!(
        proposal_nonce(reloaded, ProviderChangeKind::Fallback),
        backup_consent
    );
    assert_eq!(
        proposal_nonce(reloaded, ProviderChangeKind::Migration),
        old_consent
    );
}
