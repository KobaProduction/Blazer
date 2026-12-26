use super::*;

#[test]
fn add_subscription_exposes_the_http_code_and_server_detail() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let backend = TestBackend::start(directory.options());
    for (status_line, status, body, detail) in HTTP_ERRORS {
        let request = backend.send(ClientCommand::AddSubscription {
            title: "HTTP error fixture".into(),
            url: format!("http://{}{SUBSCRIPTION_PATH}", source.local_addr().unwrap()),
        });
        serve_provider_response(
            &source,
            SUBSCRIPTION_PATH,
            status_line,
            &[("Content-Type", "application/json")],
            body,
        );
        check_http_error(&backend, request, status, detail);
    }
}

pub(super) fn assert_subscription_http(error: Option<ClientError>, status: u16, detail: &str) {
    let Some(ClientError::SubscriptionHttp(response)) = error else {
        panic!("expected a subscription HTTP error, got {error:?}");
    };
    assert_eq!(response.status(), status);
    assert_eq!(response.detail(), Some(detail));
}

#[test]
fn subscription_hwid_survives_refused_import_and_is_reused_for_refresh() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let first = refused_import(&directory, &source);

    let reopened = TestBackend::start(directory.options());
    let profiles = "socks5://127.0.0.1:12345#Fixture";
    let (second, added) = add_subscription_with_hwid(&reopened, &source, "200 OK", profiles);
    assert_eq!(added.last_error, None);
    assert!(
        first == second,
        "the same installation must retain its HWID"
    );
    assert!(added.subscription_hwid.as_ref().map(|hwid| hwid.expose()) == Some(second.as_str()));

    refresh_with_hwid(&reopened, &source, &added, profiles, second);
}

fn add_subscription_with_hwid(
    backend: &TestBackend,
    source: &TcpListener,
    status: &str,
    body: &str,
) -> (String, ClientSnapshot) {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "HWID fixture".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", source.local_addr().unwrap()),
    });
    let id = serve_versioned_response((source, SUBSCRIPTION_PATH), status, &[], body, None)
        .expect("import sends HWID");
    assert_eq!(id.len(), 36);
    (id, backend.wait(Some(request), "import with HWID"))
}

#[test]
fn automatic_subscription_title_refreshes_until_manually_renamed() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let path = "/subscription?key=synthetic-token&name=Fallback+%F0%9F%8C%8D";
    let profiles = "socks5://127.0.0.1:12345#Fixture";
    let uuid = automatic_title(&backend, &source, path, profiles);
    let refreshed = provider_refresh(&backend, (&source, path), &uuid, &[], profiles);
    assert_eq!(refreshed.subscriptions[0].title, "Fallback \u{1f30d}");

    backend.run(ClientCommand::RenameSubscription {
        subscription_uuid: uuid.clone(),
        title: "Manual title".into(),
    });
    backend.handle.shutdown().unwrap();

    check_manual_title(&directory, &source, uuid, path, profiles);
}

#[test]
fn disabled_subscription_hwid_persists_and_omits_the_header() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let settings = backend.run(ClientCommand::SetSubscriptionHwid { enabled: false });
    assert_eq!(settings.last_error, None);
    assert!(!settings.send_subscription_hwid);
    backend.handle.shutdown().unwrap();

    let reopened = TestBackend::start(directory.options());
    import_without_hwid(&reopened, &source);
}

#[test]
fn subscription_usage_projects_provider_counters_without_raw_metadata() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let mut backend = TestBackend::start(directory.options());
    let added = add_metered(&backend, &server);
    let uuid = added.subscriptions[0].subscription_uuid.clone();
    check_counters(&added, &uuid);
    backend.handle.shutdown().unwrap();
    let restarted = TestBackend::start(directory.options());
    let recovered = restarted.wait(None, "reload subscription usage");
    assert_eq!(recovered.subscription_usage, added.subscription_usage);
    let removed = restarted.run(ClientCommand::RemoveSubscription {
        subscription_uuid: uuid,
    });
    assert!(removed.subscription_usage.is_empty());
}

#[test]
fn subscription_notices_are_visible_without_provider_id() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let added = add_announced(&backend, &source);
    let provider = &added.provider_subscriptions[0];
    let display = &provider.display;
    assert_eq!(display.announcement.as_deref(), Some("Welcome"));
    let notice = display.info.as_ref().unwrap();
    assert_eq!(notice.text, "Maintenance tonight");
    assert_eq!(
        notice.button.as_ref().unwrap().url,
        "https://example.invalid/status"
    );
    rename_announced(&backend, &added);
}

#[test]
fn idle_worker_publishes_expiry_warning_using_injected_services() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let hwid = Secret::new("fixture-subscription-device-id");
    let backend = expiry_backend(&directory, &hwid);
    let added = add_expiring(&backend, &source);
    assert_injected_services(&added, hwid);

    let warned = backend.wait_for_snapshot(
        Duration::from_secs(15),
        "idle worker expiry warning",
        |snapshot| snapshot.provider_subscriptions[0].display.expiry.is_some(),
    );
    assert_eq!(warned.revision, added.revision + 1);
    assert_eq!(warned.completed_request, added.completed_request);
    assert_eq!(warned.diagnostic_events, added.diagnostic_events);
    assert_listener_unused(&source);
}

fn check_http_error(backend: &TestBackend, request: RequestId, status: u16, detail: &str) {
    let snapshot = backend.wait(Some(request), "provider rejects the subscription");
    assert_subscription_http(snapshot.last_error, status, detail);
    assert!(matches!(
        snapshot.diagnostic_events.last().map(|event| event.kind),
        Some(ClientEventKind::SubscriptionFailed(
            ClientError::SubscriptionHttp(_)
        ))
    ));
    assert!(!format!("{:?}", snapshot.last_error).contains(detail));
    assert!(snapshot.subscriptions.is_empty());
}

fn refused_import(directory: &TestDirectory, source: &TcpListener) -> String {
    let mut backend = TestBackend::start(directory.options());
    let (first, rejected) = add_subscription_with_hwid(&backend, source, "403 Forbidden", "");
    assert_subscription_http(rejected.last_error, 403, "Forbidden");
    assert!(
        rejected
            .subscription_hwid
            .as_ref()
            .map(|hwid| hwid.expose())
            == Some(first.as_str())
    );
    assert!(!format!("{rejected:?}").contains(&first));
    backend.handle.shutdown().unwrap();
    first
}

fn refresh_with_hwid(
    reopened: &TestBackend,
    source: &TcpListener,
    added: &ClientSnapshot,
    profiles: &str,
    second: String,
) {
    let request = reopened.send(ClientCommand::RefreshSubscription {
        subscription_uuid: added.subscriptions[0].subscription_uuid.clone(),
    });
    let third =
        serve_versioned_response((source, SUBSCRIPTION_PATH), "200 OK", &[], profiles, None)
            .expect("refresh sends HWID");
    assert!(second == third, "refresh must retain the installation HWID");
    assert_eq!(
        reopened.wait(Some(request), "refresh with HWID").last_error,
        None
    );
}

fn automatic_title(
    backend: &TestBackend,
    source: &TcpListener,
    path: &str,
    profiles: &str,
) -> String {
    let request = backend.send(ClientCommand::AddSubscription {
        title: String::new(),
        url: format!("http://{}{path}", source.local_addr().unwrap()),
    });
    serve_provider_response(
        source,
        path,
        "200 OK",
        &[
            ("profile-title", "base64:8J+agCBQcm92aWRlcg=="),
            ("name", "Alias"),
        ],
        &format!("#profile-title: Body title\n{profiles}"),
    );
    let added = backend.wait(Some(request), "add automatic title");
    assert_eq!(added.last_error, None);
    assert_eq!(added.subscriptions[0].title, "\u{1f680} Provider");
    assert!(added.subscriptions[0].auto_title);

    added.subscriptions[0].subscription_uuid.clone()
}

fn check_manual_title(
    directory: &TestDirectory,
    source: &TcpListener,
    uuid: String,
    path: &str,
    profiles: &str,
) {
    let reopened = TestBackend::start(directory.options());
    let refreshed = provider_refresh(
        &reopened,
        (source, path),
        &uuid,
        &[("name", "Provider renamed")],
        profiles,
    );
    assert_eq!(refreshed.subscriptions[0].title, "Manual title");
    assert!(!refreshed.subscriptions[0].auto_title);
    let cleared = reopened.run(ClientCommand::RenameSubscription {
        subscription_uuid: uuid,
        title: String::new(),
    });
    assert_eq!(cleared.subscriptions[0].title, "Provider renamed");
    assert!(cleared.subscriptions[0].auto_title);
}

fn import_without_hwid(reopened: &TestBackend, source: &TcpListener) {
    let request = reopened.send(ClientCommand::AddSubscription {
        title: "Without HWID".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", source.local_addr().unwrap()),
    });
    let id = serve_versioned_response(
        (source, SUBSCRIPTION_PATH),
        "200 OK",
        &[],
        "socks5://127.0.0.1:12345#Fixture",
        None,
    );
    assert!(id.is_none());
    let added = reopened.wait(Some(request), "import without HWID");
    assert!(!added.send_subscription_hwid);
    assert_eq!(added.last_error, None);
}

fn add_metered(backend: &TestBackend, server: &TcpListener) -> ClientSnapshot {
    provider_add(
        backend,
        server,
        &[(
            "subscription-userinfo",
            "upload=12; download=30; total=100; expire=1800000000; arbitrary=fixture-secret",
        )],
        &subscription_profiles("Spare"),
    )
}

fn add_announced(backend: &TestBackend, source: &TcpListener) -> ClientSnapshot {
    let added = provider_add(
        backend,
        source,
        &[
            ("sub-info-text", "Maintenance tonight"),
            ("sub-info-color", "blue"),
            ("sub-info-button-text", "Details"),
            ("sub-info-button-link", "https://example.invalid/status"),
        ],
        "#announce: Welcome\nsocks5://127.0.0.1:12345#Fixture",
    );
    assert_eq!(added.last_error, None);
    added
}

fn rename_announced(backend: &TestBackend, added: &ClientSnapshot) {
    let renamed = backend.run(ClientCommand::RenameSubscription {
        subscription_uuid: added.provider_subscriptions[0].subscription_uuid.clone(),
        title: "Renamed".into(),
    });
    assert_eq!(
        renamed.diagnostic_events.last().map(|event| event.kind),
        Some(ClientEventKind::SubscriptionSettingsSaved)
    );
}

fn expiry_backend(directory: &TestDirectory, hwid: &Secret) -> TestBackend {
    let handle = ClientHandle::spawn_with_services(
        ClientServices {
            store: Box::new(SealedCatalogStore::new(directory.path.clone()).unwrap()),
            source: Box::new(HttpSubscriptionSource::new(directory.path.clone())),
            normalizer: Box::new(SubscriptionNormalizer),
            uuids: Box::new(FixtureUuids),
            engine: Box::new(RoutingEngineFixture::default()),
        },
        ClientServiceOptions {
            subscription_hwid: Some(hwid.clone()),
            component_versions: ComponentVersions {
                expected_blazecore: Some("fixture-core".into()),
            },
            ..ClientServiceOptions::default()
        },
    )
    .unwrap();
    TestBackend::from_handle(handle)
}

fn add_expiring(backend: &TestBackend, source: &TcpListener) -> ClientSnapshot {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let usage = format!("expire={}", now + 5 + 3 * 86_400);
    provider_add(
        backend,
        source,
        &[("subscription-userinfo", &usage), ("sub-expire", "true")],
        "socks5://127.0.0.1:12345#Fixture",
    )
}

fn assert_injected_services(added: &ClientSnapshot, hwid: Secret) {
    assert_eq!(added.last_error, None);
    assert_eq!(
        added.subscriptions[0].subscription_uuid,
        "1d2286ee-7ac0-49f7-9c16-34ef847aff95"
    );
    assert!(added.provider_subscriptions[0].display.expiry.is_none());
    assert_eq!(added.subscription_hwid, Some(hwid));
    assert_eq!(
        added.component_versions.expected_blazecore.as_deref(),
        Some("fixture-core")
    );
    assert!(!format!("{added:?}").contains("fixture-subscription-device-id"));
}

struct FixtureUuids;

impl UuidPort for FixtureUuids {
    fn new_uuid(&self) -> String {
        "1d2286ee-7ac0-49f7-9c16-34ef847aff95".into()
    }
}
type HttpErrorCase = (&'static str, u16, &'static str, &'static str);
const HTTP_ERRORS: [HttpErrorCase; 2] = [
    (
        "403 Forbidden",
        403,
        r#"{"detail":"HWID header required"}"#,
        "HWID header required",
    ),
    (
        "422 Unprocessable Entity",
        422,
        r#"{"message":"Subscription validation failed"}"#,
        "Subscription validation failed",
    ),
];

fn check_counters(added: &ClientSnapshot, uuid: &str) {
    assert_eq!(
        added.subscription_usage.get(uuid),
        Some(&client_core::SubscriptionUsage {
            used_bytes: Some(42),
            total_bytes: Some(100),
            expires_at: SubscriptionExpiry::from_unix_seconds(1_800_000_000),
        }),
    );
}
