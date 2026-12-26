use super::*;

#[test]
fn refresh_is_busy_and_subscription_probe_updates_only_the_group() {
    let session = sample_session();
    let uuid = session.snapshot().subscriptions[0]
        .subscription_uuid
        .clone();
    let updated = refresh_group(&session, uuid.clone());
    let probe = session
        .send(ClientCommand::ProbeProfiles {
            subscription_uuid: Some(uuid),
        })
        .unwrap();
    assert!(!session.snapshot().busy);
    let probed = wait_for_request(&session, probe);
    assert_group_latency(&probed, &updated);
}

fn assert_group_latency(probed: &ClientSnapshot, updated: &ClientSnapshot) {
    assert_eq!(
        probed.profile_latencies.get("preview-1"),
        Some(&demo_latency("preview-1"))
    );
    for uuid in ["preview-4", "preview-5"] {
        assert_eq!(
            probed.profile_latencies.get(uuid),
            updated.profile_latencies.get(uuid)
        );
    }
}

fn sample_session() -> DemoSession {
    let mut snapshot = sample_catalog();
    snapshot.profile_latencies.insert(
        "preview-4".to_owned(),
        ProfileLatency::Reachable { milliseconds: 1 },
    );
    DemoSession {
        snapshot: Arc::new(Mutex::new(snapshot)),
        dirty: Arc::default(),
        context: egui::Context::default(),
    }
}

fn refresh_group(session: &DemoSession, uuid: String) -> ClientSnapshot {
    let previous_update = session.snapshot().provider_subscriptions[0].last_success_unix;
    let refresh = session
        .send(ClientCommand::RefreshSubscription {
            subscription_uuid: uuid,
        })
        .unwrap();
    assert!(session.snapshot().busy);
    assert_eq!(
        session.send(ClientCommand::ProbeProfiles {
            subscription_uuid: None
        }),
        Err(SubmitError::Busy)
    );
    let updated = wait_for_request(session, refresh);
    assert!(updated.provider_subscriptions[0].last_success_unix > previous_update);
    assert_eq!(
        updated.diagnostic_events.last().unwrap().kind,
        ClientEventKind::SubscriptionUpdated
    );
    updated
}

fn wait_for_request(session: &DemoSession, request: RequestId) -> ClientSnapshot {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = session.snapshot();
        if snapshot.completed_request == Some(request) {
            assert!(!snapshot.busy);
            assert_eq!(snapshot.last_error, None);
            return snapshot;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn demo_can_add_select_connect_and_disconnect_without_a_backend() {
    let mut snapshot = sample_catalog();
    let uuid = import_and_select(&mut snapshot);
    apply(
        &mut snapshot,
        RequestId(3),
        ClientCommand::Connect {
            mode: ConnectionMode::LocalProxy,
        },
    )
    .unwrap();
    assert_eq!(snapshot.active_profile_uuid, Some(uuid));
    assert_eq!(snapshot.connection, ConnectionStatus::Connected);
    apply(&mut snapshot, RequestId(4), ClientCommand::Disconnect).unwrap();
    assert_eq!(snapshot.connection, ConnectionStatus::Disconnected);
    assert!(snapshot.active_profile_uuid.is_none());
}

fn import_and_select(snapshot: &mut ClientSnapshot) -> String {
    let import = ClientCommand::ImportText {
        title: "🇫🇮 Helsinki".to_owned(),
        text: "socks5://example.invalid:1080".to_owned(),
    };
    apply(snapshot, RequestId(1), import).unwrap();
    let last = snapshot.profiles.last().unwrap();
    assert_eq!(last.name, "🇫🇮 Helsinki");
    let uuid = last.profile_uuid.clone();
    apply(
        snapshot,
        RequestId(2),
        ClientCommand::SelectProfile {
            profile_uuid: uuid.clone(),
        },
    )
    .unwrap();
    uuid
}
