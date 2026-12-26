use super::*;

#[test]
fn expiry_deadline_rechecks_wall_clock_and_stops_when_no_warning_is_pending() {
    let deadline = Some(7_200);
    assert_eq!(
        expiry_deadline_wait(deadline, Some(Duration::from_secs(3_600))),
        Some(EXPIRY_CLOCK_RECHECK)
    );
    assert_eq!(
        expiry_deadline_wait(deadline, Some(Duration::from_millis(7_199_250))),
        Some(Duration::from_millis(750))
    );
    assert_eq!(
        expiry_deadline_wait(deadline, Some(Duration::from_secs(10_800))),
        Some(Duration::ZERO)
    );
    assert_eq!(
        expiry_deadline_wait(None, Some(Duration::from_secs(10_800))),
        None
    );
}

#[test]
fn expiry_deadline_recovers_after_the_wall_clock_returns_to_unix_time() {
    let deadline = Some(7_200);
    let invalid_time = (UNIX_EPOCH - Duration::from_secs(1))
        .duration_since(UNIX_EPOCH)
        .ok();
    assert_eq!(
        expiry_deadline_wait(deadline, invalid_time),
        Some(EXPIRY_CLOCK_RECHECK)
    );
    assert_eq!(expiry_deadline_wait(None, invalid_time), None);
    let restored_time = (UNIX_EPOCH + Duration::from_secs(7_201))
        .duration_since(UNIX_EPOCH)
        .ok();
    assert_eq!(
        expiry_deadline_wait(deadline, restored_time),
        Some(Duration::ZERO)
    );
}

#[cfg(windows)]
#[test]
fn windows_modes_can_be_selected_without_starting_a_connection() {
    let data_dir = std::env::temp_dir().join(format!(
        "blazer-mode-test-{}",
        vpn_infrastructure::new_profile_uuid()
    ));
    let mut client = mode_client(&data_dir);
    let (update, receiver) = mpsc::sync_channel(1);
    client.set_notifier(Arc::new(move || {
        let _ = update.try_send(());
    }));
    for mode in [ConnectionMode::SystemProxy, ConnectionMode::Tun] {
        let snapshot = select_mode(&client, &receiver, mode);
        assert_mode(&snapshot, mode);
    }
    client.shutdown().expect("shutdown isolated backend");
    remove_mode_catalog(&data_dir);
}

#[cfg(windows)]
fn mode_client(data_dir: &std::path::Path) -> ClientHandle {
    use vpn_infrastructure::client_store::UserSecretProtection;
    let proxy_engine = BlazeCoreProcess::new(
        TrustedEngineSpec {
            source_path: data_dir.join("unused-blazecore.exe"),
            expected_sha256: APPROVED_ENGINE_SHA256.into(),
            expected_version: APPROVED_ENGINE_VERSION.into(),
        },
        data_dir.to_owned(),
        0,
    );
    ClientHandle::spawn_with_platform(
        data_dir.to_owned(),
        Box::new(UserSecretProtection),
        Box::new(proxy_engine),
        SubscriptionRefreshMode::Manual,
    )
    .expect("start isolated backend")
}

#[cfg(windows)]
fn select_mode(
    client: &ClientHandle,
    receiver: &mpsc::Receiver<()>,
    mode: ConnectionMode,
) -> ClientSnapshot {
    let request = client
        .send(ClientCommand::SetConnectionMode { mode })
        .expect("enqueue supported mode");
    loop {
        let snapshot = client.snapshot();
        if snapshot.completed_request == Some(request) {
            break snapshot;
        }
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("complete the request");
    }
}

#[cfg(windows)]
fn assert_mode(snapshot: &ClientSnapshot, mode: ConnectionMode) {
    assert_eq!(snapshot.last_error, None);
    assert_eq!(snapshot.selected_mode, mode);
    assert_eq!(snapshot.active_mode, None);
    assert_eq!(snapshot.connection, ConnectionStatus::Disconnected);
    assert!(snapshot.local_proxy.is_none() && snapshot.http_proxy.is_none());
    assert!(snapshot.mode_capabilities.system_proxy);
    assert!(snapshot.mode_capabilities.tun);
    assert!(!snapshot.cleanup_required);
}

#[cfg(windows)]
fn remove_mode_catalog(data_dir: &std::path::Path) {
    std::fs::remove_file(data_dir.join("catalog.sealed")).expect("remove isolated catalog");
    std::fs::remove_file(data_dir.join("catalog.lock")).expect("remove isolated lock");
    std::fs::remove_file(data_dir.join("subscription-device-id"))
        .expect("remove isolated subscription HWID");
    std::fs::remove_dir(data_dir).expect("remove isolated catalog directory");
}
