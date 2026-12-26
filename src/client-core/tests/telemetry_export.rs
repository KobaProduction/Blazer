#![cfg(windows)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use client_core::{
    ClientCommand, ClientCoreOptions, ClientError, ClientHandle, ClientSnapshot,
    TelemetryBearerChange, TelemetryMode, TelemetrySettingsSummary,
};

const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const TEST_TIMEOUT: Duration = Duration::from_secs(30);
const SUBSCRIPTION_TOKEN: &str = "synthetic-subscription-private-value";
const SUBSCRIPTION_TITLE: &str = "synthetic-private-subscription-title";
const PROFILE_TOKEN: &str = "synthetic-private-profile-password";
const PROFILE_TITLE: &str = "synthetic-private-profile-title";
const OTLP_BEARER: &str = "synthetic-private-otlp-bearer";
const OPERATOR_BEARER: &str = "synthetic-operator-otlp-bearer";
const SDK_BEARER: &str = "synthetic-sdk-otlp-bearer";
const CHILD_DATA: &str = "BLAZER_TELEMETRY_TEST_DATA";
const CHILD_PROVIDER: &str = "BLAZER_TELEMETRY_TEST_PROVIDER";
const OTLP_CONTENT_TYPE: &str = "application/x-protobuf";

#[test]
fn exports_three_otlp_signals_without_subscription_secrets() {
    let data = TestDirectory::new();
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind OTLP loopback collector");
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let mut child = start_client(address, &data, DefaultCollector::Operator);
    let capture = collect(&listener, &mut child.0);

    assert!(capture.served_subscription);
    for path in ["/manual/v1/logs", "/other/v1/logs", "/reject/v1/logs"] {
        assert!(capture.verifications.contains(path));
    }
    for prefix in ["/operator", "/manual"] {
        check_exports(&capture, prefix);
    }
}

#[test]
fn exports_three_otlp_signals_with_inherited_sdk_headers() {
    let data = TestDirectory::new();
    let listener =
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind OTLP loopback collector");
    listener.set_nonblocking(true).unwrap();
    let mut child = start_client(listener.local_addr().unwrap(), &data, DefaultCollector::Sdk);
    let capture = collect(&listener, &mut child.0);

    assert!(capture.served_subscription);
    assert!(capture.verifications.is_empty());
    assert_eq!(capture.exports.len(), 3);
    check_exports(&capture, "/sdk");
}

fn check_exports(capture: &Capture, prefix: &str) {
    for (signal, expected) in [
        ("traces", ["client.subscription", "result"]),
        (
            "metrics",
            ["blazer.client.events", "blazer.client.operation.duration"],
        ),
        ("logs", ["client.subscription", "updated"]),
    ] {
        let route = format!("{prefix}/v1/{signal}");
        let payload = capture.exports.get(&route).expect(&route);
        expect_bytes(payload, "service.name");
        expect_bytes(payload, "blazer");
        for value in expected {
            expect_bytes(payload, value);
        }
        check_private_data(capture, payload, signal);
    }
}

fn check_private_data(capture: &Capture, payload: &[u8], signal: &str) {
    for secret in [
        SUBSCRIPTION_TOKEN,
        SUBSCRIPTION_TITLE,
        PROFILE_TOKEN,
        PROFILE_TITLE,
        OTLP_BEARER,
        OPERATOR_BEARER,
        SDK_BEARER,
    ] {
        assert!(
            !contains_bytes(payload, secret),
            "{signal} contains private fixture data"
        );
    }
    if let Some(device_id) = &capture.device_id {
        assert!(
            !contains_bytes(payload, device_id),
            "{signal} contains the installation ID"
        );
    }
}

enum DefaultCollector {
    Operator,
    Sdk,
}

fn start_client(
    address: SocketAddr,
    data: &TestDirectory,
    collector: DefaultCollector,
) -> ClientProcess {
    let mut command = isolated_command();
    let test = configure_collector(&mut command, address, collector);
    let child = command
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env(CHILD_DATA, &data.0)
        .env(CHILD_PROVIDER, address.to_string())
        .env("NO_PROXY", "127.0.0.1")
        .env(
            "OTEL_EXPORTER_OTLP_ENDPOINT",
            format!("http://{address}/sdk"),
        )
        .env(
            "OTEL_EXPORTER_OTLP_HEADERS",
            format!("authorization=Bearer%20{SDK_BEARER},x-sdk-fixture=inherited"),
        )
        .env("OTEL_EXPORTER_OTLP_PROTOCOL", "http/protobuf")
        .spawn()
        .expect("spawn backend in isolated test process");
    ClientProcess(child)
}

fn isolated_command() -> Command {
    let mut command = Command::new(std::env::current_exe().expect("resolve test executable"));
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("OTEL_")
            || ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"].contains(&name.as_str())
        {
            command.env_remove(key);
        }
    }
    command
}

fn configure_collector(
    command: &mut Command,
    address: SocketAddr,
    collector: DefaultCollector,
) -> &'static str {
    match collector {
        DefaultCollector::Operator => {
            command
                .env("OTEL_ENDPOINT", format!("http://{address}/operator"))
                .env("OTEL_BEARER_TOKEN", OPERATOR_BEARER);
            "run_telemetry_workload"
        }
        DefaultCollector::Sdk => "run_inherited_telemetry_workload",
    }
}

#[test]
#[ignore = "run only by the loopback OTLP integration test"]
fn run_inherited_telemetry_workload() {
    let (options, address) = workload_options();
    assert!(std::env::var_os("OTEL_ENDPOINT").is_none());
    assert!(std::env::var_os("OTEL_BEARER_TOKEN").is_none());
    import_with_default_collector(options, address);
}

fn workload_options() -> (ClientCoreOptions, SocketAddr) {
    let data = PathBuf::from(std::env::var_os(CHILD_DATA).expect("isolated test directory"));
    let address: SocketAddr = std::env::var(CHILD_PROVIDER).unwrap().parse().unwrap();
    assert!(address.ip().is_loopback());
    let options = ClientCoreOptions {
        engine_path: data.join("absent-blazecore.exe"),
        data_dir: data,
        ..ClientCoreOptions::default()
    };
    (options, address)
}

fn import_with_default_collector(options: ClientCoreOptions, address: SocketAddr) -> String {
    let (mut backend, changed, started) = open_client(options);
    assert!(started.telemetry_export_configured);
    assert_eq!(
        started.telemetry_settings,
        TelemetrySettingsSummary::default()
    );
    let imported = run_command(
        &backend,
        &changed,
        ClientCommand::AddSubscription {
            title: SUBSCRIPTION_TITLE.into(),
            url: format!("http://{address}/subscription?key={SUBSCRIPTION_TOKEN}"),
        },
    );
    assert_eq!(imported.subscriptions.len(), 1);
    assert_eq!(imported.profiles.len(), 1);
    let uuid = imported.subscriptions[0].subscription_uuid.clone();
    backend.shutdown().expect("flush the default collector");
    uuid
}

#[test]
#[ignore = "run only by the loopback OTLP integration test"]
fn run_telemetry_workload() {
    let (options, address) = workload_options();
    let uuid = import_with_default_collector(options.clone(), address);

    let manual = configure_manual(&options, address, uuid.clone());
    assert!(!contains_bytes(
        &fs::read(options.data_dir.join("catalog.sealed")).unwrap(),
        OTLP_BEARER
    ));
    check_reopened(options, manual, address, uuid);
}

fn configure_manual(
    options: &ClientCoreOptions,
    address: SocketAddr,
    uuid: String,
) -> ClientSnapshot {
    let (mut backend, changed, reopened_default) = open_client(options.clone());
    assert!(reopened_default.telemetry_export_configured);
    assert_eq!(
        reopened_default.telemetry_settings.mode,
        TelemetryMode::Default
    );
    let manual = enable_export(&backend, &changed, address);
    assert_rejected_configuration(&backend, &changed, address, &manual.telemetry_settings);
    assert_rejected_plain_http_bearer(&backend, &changed, &manual.telemetry_settings);
    refresh_subscription(&backend, &changed, uuid);
    backend
        .shutdown()
        .expect("flush telemetry and stop backend");
    manual
}

fn enable_export(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    address: SocketAddr,
) -> ClientSnapshot {
    let endpoint = format!("http://{address}/manual");
    let manual = run_command(
        backend,
        changed,
        ClientCommand::SetTelemetrySettings {
            mode: TelemetryMode::Manual,
            endpoint: endpoint.clone(),
            bearer: TelemetryBearerChange::Replace(OTLP_BEARER.into()),
        },
    );
    check_manual(&manual, endpoint);
    manual
}

fn check_manual(manual: &ClientSnapshot, endpoint: String) {
    assert!(manual.telemetry_export_configured);
    assert_eq!(
        manual.telemetry_settings,
        TelemetrySettingsSummary {
            mode: TelemetryMode::Manual,
            endpoint: Some(endpoint),
            has_bearer_token: true,
        }
    );
    assert!(!format!("{manual:?}").contains(OTLP_BEARER));
}

fn refresh_subscription(backend: &ClientHandle, changed: &mpsc::Receiver<()>, uuid: String) {
    run_command(
        backend,
        changed,
        ClientCommand::RefreshSubscription {
            subscription_uuid: uuid,
        },
    );
}

fn check_reopened(
    options: ClientCoreOptions,
    manual: ClientSnapshot,
    address: SocketAddr,
    uuid: String,
) {
    let (mut backend, changed, reopened) = open_client(options);
    assert!(reopened.telemetry_export_configured);
    assert_eq!(reopened.telemetry_settings, manual.telemetry_settings);
    refresh_subscription(&backend, &changed, uuid);
    verify_credential_scope(&backend, &changed, address);
    backend.shutdown().expect("stop reopened backend");
}

fn assert_rejected_configuration(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    address: SocketAddr,
    previous: &TelemetrySettingsSummary,
) {
    let request = backend
        .send(ClientCommand::SetTelemetrySettings {
            mode: TelemetryMode::Manual,
            endpoint: format!("http://{address}/reject"),
            bearer: TelemetryBearerChange::Keep,
        })
        .expect("submit manual telemetry settings");
    let snapshot = wait_for_snapshot(backend, changed, |snapshot| {
        snapshot.completed_request == Some(request) && !snapshot.busy
    });
    assert_eq!(
        snapshot.last_error,
        Some(ClientError::TelemetryEndpointUnavailable)
    );
    assert_eq!(&snapshot.telemetry_settings, previous);
    assert!(snapshot.telemetry_export_configured);
}

fn assert_rejected_plain_http_bearer(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    previous: &TelemetrySettingsSummary,
) {
    let request = backend
        .send(ClientCommand::SetTelemetrySettings {
            mode: TelemetryMode::Manual,
            endpoint: "http://0.0.0.0:0/collector".into(),
            bearer: TelemetryBearerChange::Replace("fixture-bearer".into()),
        })
        .unwrap();
    let snapshot = wait_for_snapshot(backend, changed, |snapshot| {
        snapshot.completed_request == Some(request) && !snapshot.busy
    });
    assert_eq!(snapshot.last_error, Some(ClientError::InvalidUrl));
    assert_eq!(&snapshot.telemetry_settings, previous);
    assert!(snapshot.telemetry_export_configured);
}

fn verify_credential_scope(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    address: SocketAddr,
) {
    let keep = |endpoint| run_command(backend, changed, manual_endpoint(endpoint));
    let same_endpoint = keep(format!("HTTP://{address}/manual"));
    assert!(same_endpoint.telemetry_settings.has_bearer_token);
    let moved_endpoint = keep(format!("http://{address}/other"));
    assert!(!moved_endpoint.telemetry_settings.has_bearer_token);
    verify_disabled(backend, changed, moved_endpoint.telemetry_settings);
}

fn manual_endpoint(endpoint: String) -> ClientCommand {
    ClientCommand::SetTelemetrySettings {
        mode: TelemetryMode::Manual,
        endpoint,
        bearer: TelemetryBearerChange::Keep,
    }
}

fn verify_disabled(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    moved: TelemetrySettingsSummary,
) {
    let disabled = run_command(
        backend,
        changed,
        ClientCommand::SetTelemetrySettings {
            mode: TelemetryMode::Disabled,
            endpoint: String::new(),
            bearer: TelemetryBearerChange::Keep,
        },
    );
    assert!(!disabled.telemetry_export_configured);
    assert_eq!(disabled.telemetry_settings.endpoint, moved.endpoint);
}

fn open_client(options: ClientCoreOptions) -> (ClientHandle, mpsc::Receiver<()>, ClientSnapshot) {
    let backend = ClientHandle::spawn(options).expect("spawn backend");
    let (notify, changed) = mpsc::sync_channel(1);
    backend.set_notifier(Arc::new(move || {
        let _ = notify.try_send(());
    }));
    let started = wait_for_snapshot(&backend, &changed, |snapshot| !snapshot.busy);
    assert_eq!(started.last_error, None);
    (backend, changed, started)
}

fn run_command(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    command: ClientCommand,
) -> ClientSnapshot {
    let request = backend.send(command).expect("submit backend command");
    let snapshot = wait_for_snapshot(backend, changed, |snapshot| {
        snapshot.completed_request == Some(request) && !snapshot.busy
    });
    assert_eq!(snapshot.last_error, None);
    snapshot
}

fn wait_for_snapshot(
    backend: &ClientHandle,
    changed: &mpsc::Receiver<()>,
    condition: impl Fn(&ClientSnapshot) -> bool,
) -> ClientSnapshot {
    let deadline = Instant::now() + SOCKET_TIMEOUT;
    loop {
        let snapshot = backend.snapshot();
        if condition(&snapshot) {
            return snapshot;
        }
        changed
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("backend published the expected snapshot");
    }
}

#[path = "telemetry_export/collector.rs"]
mod collector;
use collector::{Capture, collect, contains_bytes, expect_bytes};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let parent = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..16 {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let dir = parent.join(format!("blazer-otlp-test-{pid}-{timestamp}-{sequence}"));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("create isolated backend test directory: {error}"),
            }
        }
        panic!("no available name for the isolated backend test directory");
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ClientProcess(Child);

impl Drop for ClientProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
