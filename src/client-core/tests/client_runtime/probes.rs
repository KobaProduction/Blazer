use super::*;
use client_core::{ProbeHttpMethod, ProbeMethod, ProbeSettings, ProbeStrategy};

#[test]
fn probe_settings_persist_across_restart_and_reject_invalid_updates_atomically() {
    let directory = TestDirectory::new();
    let mut backend = TestBackend::start(directory.options());
    let target = loopback_listener();
    record_probe_failure(&backend, &target);
    let settings = fixture_settings();
    let saved = backend.run(ClientCommand::SetProbeSettings {
        settings: settings.clone(),
    });
    assert_eq!(saved.probe_settings, settings);
    assert!(saved.profile_latencies.is_empty());
    assert_invalid_settings_rejected(&backend, &settings);
    backend.handle.shutdown().unwrap();
    let restarted = TestBackend::start(directory.options());
    assert_eq!(restarted.handle.snapshot().probe_settings, settings);
}

#[test]
fn unsupported_icmp_uses_tcp_without_contacting_server_directly() {
    let directory = TestDirectory::new();
    let target = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let imported = configure_icmp(&backend, &target);
    let request = backend.send(ClientCommand::ProbeProfile {
        profile_uuid: imported.selected_profile_uuid.clone().unwrap(),
    });
    let snapshot = backend.wait(Some(request), "ICMP fallback");
    assert_eq!(
        snapshot.profile_probes[&imported.selected_profile_uuid.unwrap()].method,
        client_core::ProbeMethod::Tcp
    );
    assert_eq!(
        snapshot.probe_settings.tun_method,
        client_core::ProbeMethod::Icmp
    );
    assert_listener_unused(&target);
}

#[test]
fn an_unavailable_proxy_engine_does_not_fall_back_to_tcp() {
    let directory = TestDirectory::new();
    let target = loopback_listener();
    let backend = TestBackend::start(directory.options());
    let imported = backend.run(ClientCommand::ImportText {
        title: "TCP fixture".into(),
        text: format!("socks5://{}#Probe", target.local_addr().unwrap()),
    });
    let profile_uuid = imported.selected_profile_uuid.unwrap();
    let request = backend.send(ClientCommand::ProbeProfile { profile_uuid });
    let result = backend.wait(Some(request), "proxy measurement requires the engine");
    assert!(matches!(
        probe_error(&result, request),
        Some(ClientError::EngineNotFound | ClientError::EngineUntrusted)
    ));
    assert_listener_unused(&target);
}

#[test]
fn an_unrepresentable_profile_cannot_be_probed_by_its_tcp_endpoint() {
    let directory = TestDirectory::new();
    let source = loopback_listener();
    let target = loopback_listener();
    let address = target.local_addr().unwrap();
    let body = format!(
        "vless://a5c41b77-fc31-4ab0-a275-1c67aa9aab31@{address}?type=xhttp&extra=present#Unavailable"
    );
    let backend = TestBackend::start(directory.options());
    let added = provider_add(&backend, &source, &[], &body);
    assert_unsupported_probe(&backend, &added);
    assert_listener_unused(&target);
}

#[test]
fn tunnel_reports_its_mode_and_clears_it_on_disconnect() {
    let directory = TestDirectory::new();
    let backend = tunnel_backend(&directory, RunningConnection::Tun);
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::Tun,
    });
    assert_eq!(connected.connection, ConnectionStatus::Connected);
    assert_eq!(connected.active_mode, Some(ConnectionMode::Tun));
    assert_eq!(
        connected.active_profile_uuid,
        connected.selected_profile_uuid
    );
    assert!(connected.local_proxy.is_none() && connected.http_proxy.is_none());
    assert!(!connected.profile_probe_available);
    reject_active_probe(&backend, connected);
    reject_active_batch(&backend);
    let disconnected = backend.run(ClientCommand::Disconnect);
    assert!(!disconnected.profile_probe_available);
    assert_disconnected(&disconnected);
}

#[test]
fn active_tunnel_probe_uses_the_current_engine_even_for_a_tcp_profile() {
    let directory = TestDirectory::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let backend =
        tunnel_backend_with_probe(&directory, RunningConnection::Tun, true, calls.clone());
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::Tun,
    });
    assert!(connected.profile_probe_available);
    let active = connected.active_profile_uuid.clone().unwrap();
    let measured = backend.run(ClientCommand::ProbeProfile {
        profile_uuid: active.clone(),
    });
    assert_active_measurement(&measured, &active, &calls);
    assert_disconnected(&backend.run(ClientCommand::Disconnect));
}

#[test]
fn active_tunnel_probe_batch_routes_each_profile_without_direct_connections() {
    let directory = TestDirectory::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let backend =
        tunnel_backend_with_probe(&directory, RunningConnection::Tun, true, calls.clone());
    let target = loopback_listener();
    let imported = backend.run(ClientCommand::ImportText {
        title: "Alternate".into(),
        text: format!("socks5://{}#Alternate", target.local_addr().unwrap()),
    });
    let other = imported.profiles.last().unwrap().profile_uuid.clone();
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::Tun,
    });
    let active = connected.active_profile_uuid.clone().unwrap();
    assert_ne!(active, other);
    probe_alternate(&backend, &other, &active, &calls);
    measure_batch(&backend, &other, &active, &calls);
    assert_listener_unused(&target);
    assert_disconnected(&backend.run(ClientCommand::Disconnect));
}

#[test]
fn tunnel_refuses_readiness_from_the_wrong_mode() {
    let directory = TestDirectory::new();
    let backend = tunnel_backend(
        &directory,
        RunningConnection::LocalProxy(SocketAddr::from((Ipv4Addr::LOCALHOST, 1080))),
    );
    let request = backend.send(ClientCommand::Connect {
        mode: ConnectionMode::Tun,
    });
    let failed = backend.wait(Some(request), "connect mismatched mode");
    assert_eq!(failed.connection, ConnectionStatus::Failed);
    assert_eq!(failed.last_error, Some(ClientError::EngineReadiness));
    assert!(failed.cleanup_required);
    assert!(failed.local_proxy.is_none() && failed.http_proxy.is_none());
    assert_disconnected(&backend.run(ClientCommand::Disconnect));
}

fn record_probe_failure(backend: &TestBackend, target: &TcpListener) {
    let added = backend.run(ClientCommand::ImportText {
        title: "Configurable probe".into(),
        text: format!("socks5://{}#Probe", target.local_addr().unwrap()),
    });
    let profile_uuid = added.selected_profile_uuid.unwrap();
    let request = backend.send(ClientCommand::ProbeProfile { profile_uuid });
    let measured = backend.wait(Some(request), "probe failure before changing settings");
    assert_eq!(
        probe_error(&measured, request),
        Some(ClientError::EngineNotFound)
    );
    assert!(!measured.profile_latencies.is_empty());
}

fn fixture_settings() -> ProbeSettings {
    ProbeSettings {
        method: ProbeMethod::Proxy,
        http_method: ProbeHttpMethod::Head,
        url: "https://probe.example.test/status?fixture=1".into(),
        timeout_ms: 1750,
        attempts: 4,
        warmup: true,
        strategy: ProbeStrategy::Median,
        ..ProbeSettings::default()
    }
}

fn assert_invalid_settings_rejected(backend: &TestBackend, settings: &ProbeSettings) {
    let invalid = ProbeSettings {
        url: "https://host:notaport/status".into(),
        ..settings.clone()
    };
    assert_eq!(
        backend
            .handle
            .send(ClientCommand::SetProbeSettings { settings: invalid }),
        Err(SubmitError::Rejected(ClientError::InvalidUrl))
    );
    assert_eq!(backend.handle.snapshot().probe_settings, *settings);
}

fn configure_icmp(backend: &TestBackend, target: &TcpListener) -> ClientSnapshot {
    let imported = backend.run(ClientCommand::ImportText {
        title: "ICMP fixture".into(),
        text: format!("socks5://{}#ICMP", target.local_addr().unwrap()),
    });
    backend.run(ClientCommand::SetProbeSettings {
        settings: client_core::ProbeSettings {
            tun_method: client_core::ProbeMethod::Icmp,
            ..client_core::ProbeSettings::default()
        },
    });
    backend.run(ClientCommand::SetConnectionMode {
        mode: ConnectionMode::Tun,
    });
    imported
}

fn assert_unsupported_probe(backend: &TestBackend, added: &ClientSnapshot) {
    assert!(added.profiles.is_empty());
    let uuid = &added.subscriptions[0].subscription_uuid;
    let profile_uuid = added.unavailable_profiles[uuid][0]
        .probe_id
        .clone()
        .unwrap();
    let request = backend.send(ClientCommand::ProbeProfile { profile_uuid });
    let result = backend.wait(Some(request), "unsupported profile probe");
    assert_eq!(
        probe_error(&result, request),
        Some(ClientError::UnsupportedFeature)
    );
}

fn reject_active_probe(backend: &TestBackend, connected: ClientSnapshot) {
    let probe = backend.send(ClientCommand::ProbeProfile {
        profile_uuid: connected.selected_profile_uuid.unwrap(),
    });
    let rejected = backend.wait(Some(probe), "reject TCP probe while TUN is active");
    assert_eq!(
        probe_error(&rejected, probe),
        Some(ClientError::UnsupportedMode)
    );
    assert_eq!(rejected.last_error, None);
    assert!(rejected.profile_latencies.is_empty());
}

fn reject_active_batch(backend: &TestBackend) {
    let batch = backend.send(ClientCommand::ProbeProfiles {
        subscription_uuid: None,
    });
    let rejected = backend.wait(Some(batch), "reject TCP probe batch while TUN is active");
    assert_eq!(
        probe_error(&rejected, batch),
        Some(ClientError::UnsupportedMode)
    );
    assert_eq!(rejected.last_error, None);
    assert!(rejected.profile_latencies.is_empty());
}

fn assert_active_measurement(
    measured: &ClientSnapshot,
    active: &String,
    calls: &Mutex<Vec<String>>,
) {
    assert_eq!(
        measured.profile_latencies.get(active),
        Some(&ProfileLatency::Reachable { milliseconds: 17 })
    );
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        std::slice::from_ref(active)
    );
    assert_eq!(measured.active_profile_uuid.as_ref(), Some(active));
    assert_eq!(measured.active_mode, Some(ConnectionMode::Tun));
    assert_eq!(measured.connection, ConnectionStatus::Connected);
    assert!(!measured.cleanup_required);
}

fn probe_alternate(
    backend: &TestBackend,
    other: &String,
    active: &String,
    calls: &Mutex<Vec<String>>,
) {
    let request = backend.send(ClientCommand::ProbeProfile {
        profile_uuid: other.clone(),
    });
    let result = backend.wait(Some(request), "probe second profile inside active engine");
    assert_eq!(probe_error(&result, request), None);
    assert_eq!(result.active_profile_uuid.as_ref(), Some(active));
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        std::slice::from_ref(other)
    );
}

fn measure_batch(
    backend: &TestBackend,
    other: &String,
    active: &String,
    calls: &Mutex<Vec<String>>,
) {
    let measured = backend.run(ClientCommand::ProbeProfiles {
        subscription_uuid: None,
    });
    assert_eq!(
        measured.profile_latencies.get(active),
        Some(&ProfileLatency::Reachable { milliseconds: 17 })
    );
    assert_eq!(
        measured.profile_latencies.get(other),
        Some(&ProfileLatency::Reachable { milliseconds: 17 })
    );
    assert_eq!(calls.lock().unwrap().len(), 3);
    assert_eq!(measured.active_profile_uuid.as_ref(), Some(active));
    assert_eq!(measured.connection, ConnectionStatus::Connected);
}
