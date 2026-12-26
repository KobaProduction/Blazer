use super::*;

#[test]
fn notification_preserves_protocol_specific_and_ipv6_servers() {
    for server in [
        "http=proxy.example:3128;https=secure.example:8443",
        "[::1]:1080",
        "proxy.example:8080",
    ] {
        let (host, port) = notification_server(server, true).unwrap();
        assert_eq!(format!("{host}:{port}"), server);
    }
}

#[test]
fn malformed_original_proxy_is_rejected_without_mutation() {
    for server in ["invalid", "proxy:abc", "proxy:99999", ""] {
        assert_eq!(
            notification_server(server, true),
            Err(ClientError::SystemProxyUnavailable)
        );
    }
}

#[test]
fn replacing_the_proxy_releases_ownership_without_disabling_it() {
    let address = "127.0.0.1:1080".parse().unwrap();
    let original = Snapshot(std::array::from_fn(|_| None));
    let mut applied = original.clone();
    applied.0[0] = Some(Value::from(1u32));
    applied.0[1] = Some(Value::from("127.0.0.1:1080"));
    let mut changed = applied.clone();
    changed.0[1] = Some(Value::from("new.example:8080"));
    assert!(applied.points_to(address).unwrap());
    assert!(!changed.points_to(address).unwrap());
}

#[test]
fn disabling_the_proxy_in_windows_keeps_ownership_until_its_address_is_removed() {
    let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
    let mut original = Snapshot(std::array::from_fn(|_| None));
    original.0[0] = Some(Value::from(0u32));
    let mut applied = original.clone();
    applied.0[0] = Some(Value::from(1u32));
    applied.0[1] = Some(Value::from(address.to_string().as_str()));
    applied.0[2] = Some(Value::from("<local>"));
    let mut changed = applied.clone();
    changed.0[0] = Some(Value::from(0u32));
    assert!(changed.points_to(address).unwrap());
    let (desired, notify) = original
        .restore_plan(Some(&applied), &changed, address)
        .unwrap();
    assert_eq!(desired.0, original.0);
    assert!(!notify);
}

#[test]
fn takeover_keeps_foreign_settings_and_replaces_only_the_stale_connection_address() {
    let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
    let original = Snapshot(std::array::from_fn(|_| None));
    let mut applied = original.pending_snapshot("127.0.0.1:1080");
    applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
    let mut current = applied.clone();
    current.0[1] = Some(Value::from("new.example:8080"));
    current.0[2] = Some(Value::from("new-bypass"));
    current.0[6] = Some(connection_value(b"new.example:8080", b"new-bypass", b"pac"));

    for expected in [Some(&applied), None] {
        let (desired, notify) = original.restore_plan(expected, &current, address).unwrap();
        assert_eq!(desired.0[..5], current.0[..5]);
        assert_eq!(desired.0[6], current.0[6]);
        let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
        assert_eq!(connection.values[0], b"new.example:8080");
        assert_eq!(connection.flags() & MANUAL_PROXY, MANUAL_PROXY);
        assert!(!notify);
    }
}

#[test]
fn explicitly_disabling_proxy_does_not_reenable_the_previous_proxy() {
    let address = "127.0.0.1:1080".parse().unwrap();
    let mut original = Snapshot(std::array::from_fn(|_| None));
    original.0[0] = Some(Value::from(1u32));
    original.0[1] = Some(Value::from("old.example:8080"));
    original.0[5] = Some(connection_value(b"old.example:8080", b"", b""));
    let mut applied = original.pending_snapshot("127.0.0.1:1080");
    applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
    let mut current = applied.clone();
    current.0[0] = Some(Value::from(0u32));

    let (desired, notify) = original
        .restore_plan(Some(&applied), &current, address)
        .unwrap();
    assert_eq!(desired.0[0], current.0[0]);
    assert_eq!(desired.0[1], original.0[1]);
    let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
    assert_eq!(connection.flags() & MANUAL_PROXY, 0);
    assert!(!notify);
}

#[test]
fn external_pac_bypass_and_connection_changes_survive_restore() {
    let address: SocketAddr = "127.0.0.1:1080".parse().unwrap();
    let original = Snapshot(std::array::from_fn(|_| None));
    let mut applied = original.pending_snapshot("127.0.0.1:1080");
    applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
    applied.0[6] = applied.0[5].clone();
    let mut current = applied.clone();
    current.0[2] = Some(Value::from("new-bypass"));
    current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
    current.0[5] = Some(connection_value(b"127.0.0.1:1080", b"new-bypass", b"pac"));
    current.0[6] = Some(connection_value(b"new.example:8080", b"new-bypass", b"pac"));

    let (desired, notify) = original
        .restore_plan(Some(&applied), &current, address)
        .unwrap();
    assert_eq!(desired.0[1], None);
    assert_eq!(desired.0[2..4], current.0[2..4]);
    assert_eq!(desired.0[6], current.0[6]);
    let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
    assert_eq!(connection.values, [b"".as_slice(), b"new-bypass", b"pac"]);
    assert_eq!(connection.flags() & MANUAL_PROXY, 0);
    assert!(!notify);
}

#[test]
fn new_default_connection_takes_over_the_flat_blazecore_address() {
    let address = "127.0.0.1:1080".parse().unwrap();
    let original = Snapshot(std::array::from_fn(|_| None));
    let mut applied = original.pending_snapshot("127.0.0.1:1080");
    applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
    let mut current = applied.clone();
    current.0[5] = Some(connection_value(b"new.example:8080", b"new-bypass", b""));
    let (desired, notify) = original
        .restore_plan(Some(&applied), &current, address)
        .unwrap();
    assert_eq!(desired.0[1], Some(Value::from("new.example:8080")));
    assert_eq!(desired.0[2], Some(Value::from("new-bypass")));
    assert_eq!(desired.0[5], current.0[5]);
    assert!(!notify);
}

#[test]
fn pending_restore_keeps_a_new_pac_during_partial_activation() {
    let address = "127.0.0.1:1080".parse().unwrap();
    let mut original = Snapshot(std::array::from_fn(|_| None));
    original.0[0] = Some(Value::from(0u32));
    original.0[1] = Some(Value::from("older.example:1080"));
    let mut current = original.clone();
    current.0[0] = Some(Value::from(1u32));
    current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
    let (desired, notify) = original.restore_plan(None, &current, address).unwrap();
    assert_eq!(desired.0[..3], original.0[..3]);
    assert_eq!(desired.0[3], current.0[3]);
    assert!(!notify);
}

#[test]
fn new_flat_automatic_settings_are_kept_in_the_wininet_connection() {
    let address = "127.0.0.1:1080".parse().unwrap();
    let mut original = Snapshot(std::array::from_fn(|_| None));
    original.0[5] = Some(connection_value(b"old.example:8080", b"old-bypass", b""));
    let mut applied = original.pending_snapshot("127.0.0.1:1080");
    applied.0[5] = Some(connection_value(b"127.0.0.1:1080", b"", b""));
    let mut current = applied.clone();
    current.0[2] = Some(Value::from("new-bypass"));
    current.0[3] = Some(Value::from("https://new.example/proxy.pac"));
    current.0[4] = Some(Value::from(1u32));

    let (desired, notify) = original
        .restore_plan(Some(&applied), &current, address)
        .unwrap();
    let connection = ConnectionSettings::parse(desired.0[5].as_ref().unwrap()).unwrap();
    assert_eq!(connection.values[1], b"new-bypass");
    assert_eq!(connection.values[2], b"https://new.example/proxy.pac");
    assert_eq!(connection.flags() & 12, 12);
    assert!(!notify);
}

fn connection_value(server: &[u8], bypass: &[u8], pac: &[u8]) -> Value {
    let settings = ConnectionSettings {
        header: &[0; 12],
        values: [b""; 3],
        tail: &[],
    };
    let bytes = settings.encode(3, [server, bypass, pac]);
    Value::from(bytes.as_slice())
}

#[test]
fn recovery_preserves_raw_types_absence_and_connection_blobs() {
    let mut snapshot = Snapshot(std::array::from_fn(|_| None));
    snapshot.0[0] = Some(Value::from(0u32));
    snapshot.0[1] = Some(Value::from("http=host:3128;https=host:8443"));
    snapshot.0[5] = Some(Value::from([0u8, 255, 1, 2].as_slice()));
    let recovered = Snapshot::from_serialized(snapshot.serialized());
    assert_eq!(recovered.0, snapshot.0);
}
