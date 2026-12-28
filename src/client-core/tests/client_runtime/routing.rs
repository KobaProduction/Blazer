use super::*;

#[test]
fn routing_saved_revision_waits_for_reconnect_and_blocks_removal_while_referenced() {
    let directory = TestDirectory::new();
    let backend = routing_backend(&directory, RoutingEngineFixture::default());
    let (uuid, connected) = connect_fixture_routing(&backend);
    let active = connected.routing.active.unwrap();
    let saved = change_fixture_dns(&backend, &uuid, DnsPolicy::System);
    assert_eq!(saved.routing.active, Some(active));
    assert_eq!(saved.routing.saved.unwrap().revision, 2);
    let apply = saved
        .routing
        .pending_reconnect
        .expect("saved revision pending reconnect");

    assert_routing_removal_blocked(&backend, &uuid);
    let reconnected = backend.run(ClientCommand::ReconnectRouting { pending: apply });
    assert_eq!(reconnected.routing.active, reconnected.routing.saved);
    backend.run(assign_global_routing(None));
    assert_routing_removal_blocked(&backend, &uuid);
    disconnect_and_remove(&backend, uuid);
}

#[test]
fn invalid_anti_dpi_update_preserves_catalog_and_pending_confirmation() {
    let directory = TestDirectory::new();
    let mut backend = routing_backend(&directory, RoutingEngineFixture::default());
    let (uuid, _) = connect_fixture_routing(&backend);
    let save = |fallback: &str| anti_dpi_update(&uuid, fallback);
    let original = backend.handle.snapshot().routing.catalog;
    let saved = backend.run(save("web"));
    assert!(saved.routing.dirty);
    assert!(saved.routing.pending_reconnect.is_some());
    let request = backend.send(save("missing"));
    let rejected = backend.wait(Some(request), "invalid anti-DPI fallback");
    assert!(rejected.last_error.is_some());
    assert_eq!(rejected.connection, ConnectionStatus::Connected);
    assert_eq!(rejected.routing.catalog, saved.routing.catalog);
    assert_eq!(
        rejected.routing.pending_reconnect,
        saved.routing.pending_reconnect
    );
    backend.handle.shutdown().unwrap();
    let reopened = routing_backend(&directory, RoutingEngineFixture::default());
    assert_eq!(reopened.handle.snapshot().routing.catalog, original);
}

#[test]
fn routing_runtime_rollback_uses_previous_draft_and_revert_uses_disk() {
    let directory = TestDirectory::new();
    let backend = routing_backend(&directory, RoutingEngineFixture::default());
    let (uuid, connected) = connect_fixture_routing(&backend);
    let first = change_fixture_dns(&backend, &uuid, DnsPolicy::System);
    stage_tcp_policy(&backend, &uuid);
    let control = backend.handle.runtime_control();
    assert!(control.execute("rollback").contains("dirty=true"));
    assert_eq!(
        backend.handle.snapshot().routing.catalog,
        first.routing.catalog
    );
    assert!(control.execute("revert").contains("dirty=false"));
    let restored = backend.handle.snapshot();
    assert_eq!(restored.routing.catalog, connected.routing.catalog);
    assert!(!restored.routing.can_rollback);
    assert!(control.execute("rollback").starts_with("error="));
    assert_eq!(restored.connection, ConnectionStatus::Connected);
}

#[test]
fn routing_runtime_revert_restores_saved_state_without_reconnect() {
    let directory = TestDirectory::new();
    let backend = routing_backend(&directory, RoutingEngineFixture::default());
    let (uuid, connected) = connect_fixture_routing(&backend);
    let changed = change_fixture_dns(&backend, &uuid, DnsPolicy::System);
    assert!(changed.routing.dirty);
    let restored = backend.run(ClientCommand::RevertRuntime);
    assert!(!restored.routing.dirty);
    assert_eq!(restored.routing.catalog, connected.routing.catalog);
    assert!(restored.routing.pending_reconnect.is_none());
    assert_eq!(restored.connection, ConnectionStatus::Connected);
}

#[test]
fn failed_live_dns_update_reports_a_stopped_engine_before_the_next_poll() {
    let failed = failed_dns_update(None);
    assert_eq!(failed.connection, ConnectionStatus::Failed);
    assert_eq!(failed.last_error, Some(ClientError::EngineStopped));
    assert!(failed.active_profile_uuid.is_none());
}

#[test]
fn failed_live_dns_update_requires_cleanup_when_polling_fails() {
    let failed = failed_dns_update(Some(ClientError::EngineReadiness));
    assert_eq!(failed.connection, ConnectionStatus::Failed);
    assert_eq!(failed.last_error, Some(ClientError::EngineReadiness));
    assert!(failed.cleanup_required);
}

fn failed_dns_update(stopped_poll_error: Option<ClientError>) -> ClientSnapshot {
    let directory = TestDirectory::new();
    let engine = RoutingEngineFixture {
        live: true,
        fail_revision: Some(2),
        stopped_poll_error,
        ..Default::default()
    };
    let backend = routing_backend(&directory, engine);
    let (uuid, _) = connect_fixture_routing(&backend);
    let request = backend.send(ClientCommand::SetDnsPolicy {
        profile_uuid: uuid,
        policy: DnsPolicy::System,
    });
    backend.wait(Some(request), "failed live update")
}

#[test]
fn routing_title_and_unused_policy_do_not_require_reconnect() {
    let directory = TestDirectory::new();
    let backend = routing_backend(&directory, RoutingEngineFixture::default());
    let (uuid, connected) = connect_fixture_routing(&backend);
    assert!(connected.routing.pending_reconnect.is_none());
    save_unused_policy(&backend);

    let renamed = backend.run(ClientCommand::SaveRoutingProfile {
        uuid: Some(uuid.clone()),
        profile: RoutingInput {
            title: "New title".into(),
            ..RoutingInput::default()
        },
    });
    let policy = renamed.routing.catalog.lookup(&uuid).unwrap();
    assert_eq!(policy.input.title, "New title");
    assert_eq!(policy.revision, 1);
    assert_eq!(renamed.routing.saved, connected.routing.active);
    assert!(renamed.routing.pending_reconnect.is_none());
}

#[test]
fn routing_switch_preserves_engine_and_can_rollback_without_saving() {
    let directory = TestDirectory::new();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let backend = routing_backend(
        &directory,
        RoutingEngineFixture {
            live: true,
            calls: calls.clone(),
            ..Default::default()
        },
    );
    let (_, connected) = connect_fixture_routing(&backend);
    let initial = connected.active_profile_uuid.clone().unwrap();
    switch_profile(&backend, &connected, &initial);
    let restored = backend.run(ClientCommand::RollbackRuntime);
    assert_eq!(restored.active_profile_uuid, Some(initial));
    assert!(!restored.routing.dirty);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn routing_restoring_active_rules_cancels_pending_reconnect() {
    let directory = TestDirectory::new();
    let (backend, calls) = tracked_backend(&directory);
    let (uuid, connected) = connect_fixture_routing(&backend);
    let active = connected.routing.active.unwrap();
    let change_rules = |rules| rule_update(&uuid, rules);
    let changed = backend.run(change_rules(vec![RouteRule {
        target: RouteTarget::Domain("blocked.invalid".into()),
        action: RouteAction::Block,
    }]));
    assert!(changed.routing.pending_reconnect.is_some());
    let restored = backend.run(change_rules(Vec::new()));
    assert!(restored.routing.pending_reconnect.is_none());
    assert_eq!(restored.routing.active, Some(active));
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[test]
fn routing_reconnect_rejects_stale_token_and_applies_latest_to_active_server() {
    let directory = TestDirectory::new();
    let (backend, calls) = tracked_backend(&directory);
    let (uuid, connected) = connect_fixture_routing(&backend);
    let (active_server, other_server, active) = assert_initial_routing(connected);

    revert_server_change(&backend, other_server, &active_server);

    let (stale, apply) = pending_revisions(&backend, &uuid, active);

    reject_stale_revision(&backend, stale, &calls, &active_server);

    let reconnected = backend.run(ClientCommand::ReconnectRouting { pending: apply });
    assert_latest_routing_active(reconnected, &calls.lock().unwrap(), active_server);
}

fn assert_latest_routing_active(
    reconnected: ClientSnapshot,
    calls: &[RoutingEngineCall],
    active_server: String,
) {
    assert_eq!(reconnected.connection, ConnectionStatus::Connected);
    assert_eq!(
        reconnected.active_profile_uuid.as_deref(),
        Some(active_server.as_str())
    );
    assert_eq!(reconnected.routing.active, reconnected.routing.saved);
    assert!(reconnected.routing.pending_reconnect.is_none());
    assert_reconnect_calls(calls, active_server);
}

fn assert_routing_removal_blocked(backend: &TestBackend, uuid: &str) {
    let remove = backend.send(ClientCommand::RemoveRoutingProfile {
        profile_uuid: uuid.into(),
    });
    let blocked = backend.wait(Some(remove), "remove referenced routing profile");
    assert_eq!(
        blocked.last_error,
        Some(ClientError::RoutingProfileAssigned)
    );
}

fn change_fixture_dns(backend: &TestBackend, uuid: &str, policy: DnsPolicy) -> ClientSnapshot {
    backend.run(ClientCommand::SetDnsPolicy {
        profile_uuid: uuid.into(),
        policy,
    })
}

fn connect_fixture_routing(backend: &TestBackend) -> (String, ClientSnapshot) {
    backend.run(ClientCommand::ImportText {
        title: "Routing fixture".into(),
        text: "socks5://127.0.0.1:1080#Test\nsocks5://127.0.0.1:1081#Alternate".into(),
    });
    let uuid = save_fixture_routing(backend, "Policy");
    backend.run(assign_global_routing(Some(uuid.clone())));
    let connected = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    (uuid, connected)
}

#[test]
fn routing_reconnect_reports_start_failure_and_preserves_the_saved_policy() {
    let directory = TestDirectory::new();
    let (backend, uuid) = connect_failing_backend(&directory);
    let saved = backend.run(ClientCommand::SetDnsPolicy {
        profile_uuid: uuid,
        policy: DnsPolicy::System,
    });
    let pending = saved
        .routing
        .pending_reconnect
        .expect("saved revision pending reconnect");
    let request = backend.send(ClientCommand::ReconnectRouting { pending });
    let failed = backend.wait(Some(request), "start newest routing policy");
    assert_eq!(failed.last_error, Some(ClientError::EngineStart));
    assert_eq!(failed.connection, ConnectionStatus::Failed);
    assert!(failed.active_profile_uuid.is_none());
    assert!(failed.routing.active.is_none());
    assert!(failed.routing.pending_reconnect.is_none());
    assert_eq!(failed.routing.saved.unwrap().revision, 2);
}

fn disconnect_and_remove(backend: &TestBackend, uuid: String) {
    backend.run(ClientCommand::Disconnect);
    let removed = backend.run(ClientCommand::RemoveRoutingProfile {
        profile_uuid: uuid.clone(),
    });
    assert!(removed.routing.catalog.lookup(&uuid).is_none());
}

fn stage_tcp_policy(backend: &TestBackend, uuid: &str) {
    let second = change_fixture_dns(
        backend,
        uuid,
        DnsPolicy::Tcp {
            endpoint: "127.0.0.1:5353".parse().unwrap(),
        },
    );
    assert!(second.routing.can_rollback);
}

fn save_unused_policy(backend: &TestBackend) {
    save_fixture_routing(backend, "Unused policy");
    assert!(
        backend
            .handle
            .snapshot()
            .routing
            .pending_reconnect
            .is_none()
    );
}

fn switch_profile(backend: &TestBackend, connected: &ClientSnapshot, initial: &str) {
    let other = connected
        .profiles
        .iter()
        .find(|row| row.profile_uuid != initial)
        .unwrap()
        .profile_uuid
        .clone();
    let switched = backend.run(ClientCommand::SelectProfile {
        profile_uuid: other.clone(),
    });
    assert_eq!(switched.active_profile_uuid, Some(other));
    assert!(switched.routing.pending_reconnect.is_none());
    assert!(switched.routing.dirty);
}

fn tracked_backend(directory: &TestDirectory) -> (TestBackend, RoutingCalls) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let backend = routing_backend(
        directory,
        RoutingEngineFixture {
            calls: calls.clone(),
            ..RoutingEngineFixture::default()
        },
    );
    (backend, calls)
}

fn assert_initial_routing(connected: ClientSnapshot) -> (String, String, RoutingSelection) {
    assert!(connected.routing.local_proxy_available);
    let active_server = connected.selected_profile_uuid.unwrap();
    let other_server = connected
        .profiles
        .iter()
        .find(|profile| profile.profile_uuid != active_server)
        .unwrap()
        .profile_uuid
        .clone();
    assert_eq!(
        connected.active_profile_uuid.as_deref(),
        Some(active_server.as_str())
    );
    let active = connected.routing.active.unwrap();
    assert_eq!(active.revision, 1);
    (active_server, other_server, active)
}

fn revert_server_change(backend: &TestBackend, other_server: String, active_server: &String) {
    let change_server = backend.send(ClientCommand::SelectProfile {
        profile_uuid: other_server,
    });
    let rejected = backend.wait(Some(change_server), "select another server while connected");
    assert_eq!(rejected.active_profile_uuid.as_ref(), Some(active_server));
    assert!(rejected.routing.pending_reconnect.is_some());
    assert!(rejected.routing.dirty);
    let restored = backend.run(ClientCommand::RevertRuntime);
    assert!(restored.routing.pending_reconnect.is_none());
    assert!(!restored.routing.dirty);
}

fn pending_revisions(
    backend: &TestBackend,
    uuid: &str,
    active: RoutingSelection,
) -> (RoutingReconnect, RoutingReconnect) {
    let pending = change_fixture_dns(backend, uuid, DnsPolicy::System);
    let stale = pending
        .routing
        .pending_reconnect
        .expect("first saved revision pending reconnect");
    let newest = change_fixture_dns(
        backend,
        uuid,
        DnsPolicy::Tcp {
            endpoint: SocketAddr::from((Ipv4Addr::LOCALHOST, 53)),
        },
    );
    assert_eq!(newest.routing.active, Some(active));
    assert_eq!(newest.routing.saved.unwrap().revision, 3);
    let apply = newest
        .routing
        .pending_reconnect
        .expect("newest saved revision pending reconnect");
    (stale, apply)
}

fn reject_stale_revision(
    backend: &TestBackend,
    stale: RoutingReconnect,
    calls: &RoutingCalls,
    active_server: &str,
) {
    let stale_request = backend.send(ClientCommand::ReconnectRouting { pending: stale });
    let rejected = backend.wait(Some(stale_request), "reject stale routing reconnect");
    assert_eq!(rejected.last_error, Some(ClientError::InvalidInput));
    assert_eq!(rejected.connection, ConnectionStatus::Connected);
    assert_eq!(rejected.routing.active.unwrap().revision, 1);
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        &[RoutingEngineCall::Start {
            profile_uuid: active_server.into(),
            revision: Some(1),
        }]
    );
}

fn assert_reconnect_calls(calls: &[RoutingEngineCall], active_server: String) {
    assert_eq!(
        calls,
        &[
            RoutingEngineCall::Start {
                profile_uuid: active_server.clone(),
                revision: Some(1)
            },
            RoutingEngineCall::Stop,
            RoutingEngineCall::Start {
                profile_uuid: active_server,
                revision: Some(3)
            },
        ]
    );
}

fn connect_failing_backend(directory: &TestDirectory) -> (TestBackend, String) {
    let backend = routing_backend(
        directory,
        RoutingEngineFixture {
            fail_revision: Some(2),
            ..RoutingEngineFixture::default()
        },
    );
    backend.run(ClientCommand::ImportText {
        title: "Routing fixture".into(),
        text: "socks5://127.0.0.1:1080#Test".into(),
    });
    let uuid = save_fixture_routing(&backend, "Policy");
    backend.run(assign_global_routing(Some(uuid.clone())));
    backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    (backend, uuid)
}

use vpn_application::session::{RoutingReconnect, RoutingSelection};
type RoutingCalls = Arc<Mutex<Vec<RoutingEngineCall>>>;
fn anti_dpi_update(uuid: &str, fallback: &str) -> ClientCommand {
    ClientCommand::SaveRoutingProfile {
        uuid: Some(uuid.into()),
        profile: RoutingInput {
            title: "Web".into(),
            rules: vec![RouteRule {
                target: RouteTarget::Domain("test.example".into()),
                action: RouteAction::Direct,
            }],
            anti_dpi: r#"{"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}},"anti_dpi_auto":{"profiles":["web"],"fallback_profile":"FALLBACK","target":"https://test.example/"}}"#.replace("FALLBACK", fallback),
            ..Default::default()
        },
    }
}
fn rule_update(uuid: &str, rules: Vec<RouteRule>) -> ClientCommand {
    ClientCommand::SaveRoutingProfile {
        uuid: Some(uuid.into()),
        profile: RoutingInput {
            anti_dpi: String::new(),
            title: "Policy".into(),
            rules,
            ..RoutingInput::default()
        },
    }
}
