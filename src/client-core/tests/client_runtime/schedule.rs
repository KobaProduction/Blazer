use super::*;

#[test]
fn scheduled_refresh_keeps_last_good_and_defers_platform_job_after_restart() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    let (now, selection) = seed_periodic(&directory, &server);

    check_failed_schedule(&directory, &server, &selection);

    let (uuid, failed_at) = failed_subscription(&directory, now);

    let mut restarted = deferred_backend(&directory, &server, selection, failed_at);

    let recovered = refresh(
        &restarted,
        &server,
        &uuid,
        "200 OK",
        "#profile-update-interval: 1\nsocks5://127.0.0.1:18001#Recovered",
    );
    assert_eq!(recovered.last_error, None);
    assert_eq!(recovered.profiles[0].name, "Recovered");
    restarted.handle.shutdown().unwrap();
    check_cleared_failure(&directory);
}

#[test]
fn scheduled_launch_refresh_is_scoped_and_restores_the_catalog() {
    let directory = TestDirectory::new();
    let eligible = loopback_listener();
    let other = loopback_listener();
    seed_launch(&directory, &eligible, &other);
    let mut backend = automatic_backend(&directory);
    serve_subscription(&eligible, "200 OK", "socks5://127.0.0.1:18001#Updated");
    check_launch_update(&backend);
    assert_listener_unused(&eligible);
    assert_listener_unused(&other);
    backend.handle.shutdown().unwrap();
    check_reopened(&directory);
}

#[test]
fn scheduled_refresh_yields_to_interactive_commands_and_resumes() {
    let directory = TestDirectory::new();
    let server = loopback_listener();
    seed_interrupted(&directory, &server);

    let backend = automatic_backend(&directory);
    let mut unanswered = accept(&server);
    let _ = http_start_line(&mut unanswered);
    let started = Instant::now();
    let updated = backend.run(ClientCommand::SetLanguage {
        language: client_core::Language::English,
    });
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(updated.language, client_core::Language::English);
    assert_eq!(updated.profiles[0].name, "Original");
    assert_eq!(updated.subscriptions[0].last_error, None);
    drop(unanswered);

    check_resumption(&backend, &server);
}

#[test]
fn platform_subscription_refresh_runs_due_work_without_launch_rules() {
    let directory = TestDirectory::new();
    let due = loopback_listener();
    let launch = loopback_listener();
    seed_due_and_launch(&directory, &due, &launch);
    reset_timestamp(&directory);

    let backend = wait_for_due(&directory, &due, &launch);

    run_due_job(&backend, &due);
    assert_listener_unused(&due);
    assert_listener_unused(&launch);
}

fn automatic_backend(directory: &TestDirectory) -> TestBackend {
    TestBackend::start(ClientCoreOptions {
        subscription_refresh: SubscriptionRefreshMode::Automatic,
        ..directory.options()
    })
}

fn seed_periodic(directory: &TestDirectory, server: &TcpListener) -> (u64, Option<String>) {
    let mut seed = TestBackend::start(directory.options());
    provider_add(
        &seed,
        server,
        &[],
        "#profile-update-interval: 1\nsocks5://127.0.0.1:18001#Original",
    );
    seed.handle.shutdown().unwrap();
    let store = SealedCatalogStore::new(directory.path.clone()).unwrap();
    let mut catalog = store.load().unwrap().unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    catalog.subscriptions[0].provider.last_success_unix = Some(now - 3597);
    let selection = catalog.selected_profile_uuid.clone();
    store.save(&catalog).unwrap();
    drop(store);
    (now, selection)
}

fn check_failed_schedule(
    directory: &TestDirectory,
    server: &TcpListener,
    selection: &Option<String>,
) {
    let mut backend = automatic_backend(directory);
    assert_listener_unused(server);
    serve_subscription(server, "503 Service Unavailable", "");
    let failed =
        backend.wait_for_schedule(|snapshot| snapshot.subscriptions[0].last_error.is_some());
    assert_subscription_http(
        failed.subscriptions[0].last_error,
        503,
        "Service Unavailable",
    );
    assert_eq!(failed.last_error, None);
    assert_eq!(failed.completed_request, None);
    assert_eq!(failed.profiles[0].name, "Original");
    assert_eq!(failed.selected_profile_uuid, *selection);
    thread::sleep(Duration::from_millis(150));
    assert_listener_unused(server);
    backend.handle.shutdown().unwrap();
}

fn failed_subscription(directory: &TestDirectory, now: u64) -> (String, u64) {
    let store = SealedCatalogStore::new(directory.path.clone()).unwrap();
    let saved = store.load().unwrap().unwrap();
    let subscription = &saved.subscriptions[0];
    let failed_at = subscription.provider.last_automatic_failure_unix.unwrap();
    assert!(failed_at >= now);
    let uuid = subscription.subscription_uuid.clone();
    drop(store);
    (uuid, failed_at)
}

fn deferred_backend(
    directory: &TestDirectory,
    server: &TcpListener,
    selection: Option<String>,
    failed_at: u64,
) -> TestBackend {
    let restarted = TestBackend::start(ClientCoreOptions {
        subscription_refresh: SubscriptionRefreshMode::Platform,
        ..directory.options()
    });
    let control = restarted.handle.refresh_control();
    let job = control.periodic().unwrap();
    let deferred = restarted.wait_for_schedule(|_| {
        matches!(
            control.status(),
            RefreshStatus::Scheduled { completed: Some(id), next_unix: Some(next) }
                if id == job.id && next == failed_at + 3_600
        )
    });
    assert_eq!(deferred.profiles[0].name, "Original");
    assert_eq!(deferred.selected_profile_uuid, selection);
    assert_listener_unused(server);
    restarted
}

fn check_cleared_failure(directory: &TestDirectory) {
    let store = SealedCatalogStore::new(directory.path.clone()).unwrap();
    let saved = store.load().unwrap().unwrap();
    assert_eq!(
        saved.subscriptions[0].provider.last_automatic_failure_unix,
        None
    );
}

fn seed_launch(directory: &TestDirectory, eligible: &TcpListener, other: &TcpListener) {
    let mut seed = TestBackend::start(directory.options());
    let headers = [("subscription-auto-update-open-enable", "1")];
    provider_add(
        &seed,
        eligible,
        &headers,
        "socks5://127.0.0.1:18001#Original",
    );
    provider_add(&seed, other, &[], "socks5://127.0.0.1:18002#Other");
    seed.handle.shutdown().unwrap();

    let mut manual = TestBackend::start(directory.options());
    assert_listener_unused(eligible);
    manual.handle.shutdown().unwrap();
}

fn check_launch_update(backend: &TestBackend) {
    let updated = backend.wait_for_schedule(|snapshot| {
        snapshot
            .profiles
            .iter()
            .any(|profile| profile.name == "Updated")
    });
    assert!(
        updated
            .profiles
            .iter()
            .any(|profile| profile.name == "Other")
    );
    assert!(
        updated
            .profiles
            .iter()
            .all(|profile| profile.name != "Original")
    );
}

fn check_reopened(directory: &TestDirectory) {
    let reopened = TestBackend::start(directory.options());
    assert!(
        reopened
            .handle
            .snapshot()
            .profiles
            .iter()
            .any(|profile| profile.name == "Updated")
    );
}

fn seed_interrupted(directory: &TestDirectory, server: &TcpListener) {
    let mut seed = TestBackend::start(directory.options());
    provider_add(
        &seed,
        server,
        &[("subscription-auto-update-open-enable", "1")],
        "socks5://127.0.0.1:18001#Original",
    );
    seed.handle.shutdown().unwrap();
}

fn check_resumption(backend: &TestBackend, server: &TcpListener) {
    serve_provider_response(
        server,
        SUBSCRIPTION_PATH,
        "200 OK",
        &[("subscription-auto-update-open-enable", "1")],
        "socks5://127.0.0.1:18001#Resumed",
    );
    let resumed = backend.wait_for_schedule(|snapshot| snapshot.profiles[0].name == "Resumed");
    assert_eq!(resumed.language, client_core::Language::English);
    assert_eq!(resumed.subscriptions[0].last_error, None);
    assert_listener_unused(server);
}

fn seed_due_and_launch(directory: &TestDirectory, due: &TcpListener, launch: &TcpListener) {
    let mut seed = TestBackend::start(directory.options());
    provider_add(
        &seed,
        due,
        &[("profile-update-interval", "1")],
        "socks5://127.0.0.1:18001#Periodic",
    );
    provider_add(
        &seed,
        launch,
        &[("subscription-auto-update-open-enable", "1")],
        "socks5://127.0.0.1:18002#Launch",
    );
    seed.handle.shutdown().unwrap();
}

fn wait_for_due(directory: &TestDirectory, due: &TcpListener, launch: &TcpListener) -> TestBackend {
    let backend = TestBackend::start(ClientCoreOptions {
        subscription_refresh: SubscriptionRefreshMode::Platform,
        ..directory.options()
    });
    let refresh = backend.handle.refresh_control();
    backend.wait_for_schedule(|_| {
        matches!(
            refresh.status(),
            RefreshStatus::Scheduled {
                next_unix: Some(3601),
                ..
            }
        )
    });
    assert_listener_unused(due);
    assert_listener_unused(launch);
    backend
}

fn reset_timestamp(directory: &TestDirectory) {
    let store = SealedCatalogStore::new(directory.path.clone()).unwrap();
    let mut catalog = store.load().unwrap().unwrap();
    catalog.subscriptions[0].provider.last_success_unix = Some(1);
    store.save(&catalog).unwrap();
}

fn run_due_job(backend: &TestBackend, due: &TcpListener) {
    let refresh = backend.handle.refresh_control();
    let request = refresh.periodic().unwrap();
    serve_subscription(
        due,
        "200 OK",
        "#profile-update-interval: 1\nsocks5://127.0.0.1:18001#Updated",
    );
    let updated = backend.wait_for_schedule(|_| matches!(refresh.status(), RefreshStatus::Scheduled { completed: Some(id), next_unix: Some(next) } if id == request.id && next > 3601));
    assert!(
        updated
            .profiles
            .iter()
            .any(|profile| profile.name == "Updated")
    );
    assert_eq!(updated.completed_request, None);
}
