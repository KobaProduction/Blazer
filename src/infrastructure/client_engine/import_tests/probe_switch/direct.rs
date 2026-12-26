use super::*;

fn associate(address: SocketAddr) -> (TcpStream, UdpSocket) {
    let mut control = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
    tune_stream(&control);
    control.write_all(&[5, 1, 0]).unwrap();
    let mut method = [0; 2];
    control.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    control.write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
    let mut reply = [0; 10];
    control.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..4], &[5, 0, 0, 1]);
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket
        .connect((
            Ipv4Addr::LOCALHOST,
            u16::from_be_bytes([reply[8], reply[9]]),
        ))
        .unwrap();
    (control, socket)
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn required_udp_map_repeats_stun_and_rejects_non_quic_on_loopback() {
    let (_root, mut engine) = management_engine();
    let local = vpn_domain::routing::standalone_profile().profile;
    let policy = udp_policy();
    let address = start_routed(&mut engine, &local, &policy);
    let target = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let [hi, lo] = target.local_addr().unwrap().port().to_be_bytes();
    let header = &[0, 0, 0, 1, 127, 0, 0, 1, hi, lo][..];
    check_udp(address, &target, header);
    assert!(engine.anti_dpi_failures().unwrap() > 0);
    engine.stop().unwrap();
}

fn direct_policy(strategy: Value) -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: "local".into(),
        revision: 1,
        input: RoutingInput {
            title: "test".into(),
            rules: vec![RouteRule {
                target: RouteTarget::Cidr("127.0.0.0/8".into()),
                action: RouteAction::Direct,
            }],
            anti_dpi: json!({"anti_dpi_profiles":{"web":strategy},"anti_dpi":"web"}).to_string(),
            ..Default::default()
        },
    }
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn standalone_policy_rejects_plaintext_and_preserves_service_on_switch() {
    let (_root, mut engine) = management_engine();
    let local = vpn_domain::routing::standalone_profile().profile;
    let policy = direct_policy(json!({"strategy":"tls_record_split"}));
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    target.set_nonblocking(true).unwrap();
    let port = target.local_addr().unwrap().port().to_be_bytes();
    let address = start_routed(&mut engine, &local, &policy);
    check_rejected_request(address, port, &target);
    assert!(engine.anti_dpi_failures().unwrap() > 0);
    let (a, _first) = peer("a");
    replace_standalone(&mut engine, &local, &policy, &a);
    assert_eq!(
        engine.connection,
        Some(RunningConnection::LocalProxy(address))
    );
    engine.stop().unwrap();
}

fn check_processed_request(endpoint: SocketAddr, expected: Option<&str>) {
    let sink = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    sink.set_nonblocking(true).unwrap();
    let port = sink.local_addr().unwrap().port().to_be_bytes();
    let Some(spelling) = expected else {
        // A provider block is rejected by SOCKS before the first payload.
        drop(local_socks_response(endpoint, port, 2));
        assert_eq!(sink.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        return;
    };
    let mut client = local_socks_stream(endpoint, port);
    let request = "GET / HTTP/1.1\r\nHost: local.test\r\n\r\n";
    client.write_all(request.as_bytes()).unwrap();
    let mut peer = accept_http(&sink);
    let mut bytes = vec![0; request.len()];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, request.replace("Host:", spelling).as_bytes());
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn provider_rules_apply_local_substitution_and_block_priority_on_the_wire() {
    use RuleCase::*;
    let (_root, mut engine) = management_engine();
    let (a, proxy) = peer("a");
    let mut current = policy(Provider);
    let address = start_routed(&mut engine, &a, &current);
    check_processed_request(address, Some("hOsT:"));
    for (next, expected) in [
        (policy(Replace), Some("HOST:")),
        (policy(Block), None),
        (policy(Override), Some("HOST:")),
    ] {
        recheck(&mut engine, &a, &current, &next);
        check_processed_request(address, expected);
        current = next;
    }
    check_unused(&proxy);
    engine.stop().unwrap();
}

fn udp_policy() -> RoutingProfile {
    let mut policy = direct_policy(Value::Null);
    policy.input.anti_dpi = json!({
        "anti_dpi_profiles": {
            "web":{"strategy":"tls_record_split"}, "h3":{"strategy":"quic_initial_repeat"},
            "binding":{"strategy":"stun_binding_repeat"}
        }, "anti_dpi":{"tcp":"web","udp":{"quic":"h3","stun":"binding"}}
    })
    .to_string();
    policy
}
fn start_routed(
    engine: &mut BlazeCoreProcess,
    local: &ProxyProfile,
    policy: &RoutingProfile,
) -> SocketAddr {
    engine
        .start_with_routing(
            ConnectionMode::LocalProxy,
            vpn_application::client::RoutedProfile::new(local, Some(policy)),
            0,
            &cancellation(),
        )
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    address
}
const STUN: &[u8] = &[
    0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
];
fn check_udp(address: SocketAddr, target: &UdpSocket, header: &[u8]) {
    let (_control, client) = associate(address);
    client.send(&[header, STUN].concat()).unwrap();
    let mut buf = [0; 128];
    target
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    for _ in 0..2 {
        let len = target.recv(&mut buf).unwrap();
        assert_eq!(&buf[..len], STUN);
    }
    let (_other, denied) = associate(address);
    denied.send(&[header, b"plain"].concat()).unwrap();
    target
        .set_read_timeout(Some(Duration::from_millis(600)))
        .unwrap();
    assert!(target.recv(&mut buf).is_err());
}
fn check_rejected_request(address: SocketAddr, port: [u8; 2], target: &TcpListener) {
    let mut client = local_socks_stream(address, port);
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: local.test\r\n\r\n")
        .unwrap();
    let mut data = [0; 128];
    assert!(matches!(client.read(&mut data), Ok(0) | Err(_)));
    match target.accept() {
        Ok((mut server, _)) => {
            server.set_nonblocking(false).unwrap();
            tune_stream(&server);
            assert!(matches!(server.read(&mut data), Ok(0) | Err(_)));
        }
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock),
    }
}
fn replace_standalone(
    engine: &mut BlazeCoreProcess,
    local: &ProxyProfile,
    policy: &RoutingProfile,
    a: &ProxyProfile,
) {
    engine
        .try_update(
            vpn_application::client::RoutedProfile::new(local, Some(policy)),
            vpn_application::client::RoutedProfile::new(a, None),
            FlowPolicy::Close,
        )
        .unwrap();
}
fn accept_http(sink: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    let peer = loop {
        if let Ok((peer, _)) = sink.accept() {
            break peer;
        }
        assert!(Instant::now() < deadline, "no local anti-dpi connection");
        std::thread::sleep(Duration::from_millis(10));
    };
    peer.set_nonblocking(false).unwrap();
    tune_stream(&peer);
    peer
}
enum RuleCase {
    Provider,
    Replace,
    Block,
    Override,
}
fn policy(case: RuleCase) -> RoutingProfile {
    use vpn_domain::routing::Overlay;
    let local = direct_policy(json!({"strategy":"http_host_case","host_spelling":"HOST"}));
    let mut provider = direct_policy(json!({"strategy":"http_host_case","host_spelling":"hOsT"}));
    if matches!(case, RuleCase::Block | RuleCase::Override) {
        provider.input.rules[0].action = RouteAction::Block;
    }
    let overlay = Overlay {
        local: Some(local.input),
        provider: Some(provider.input),
        priority: matches!(case, RuleCase::Block | RuleCase::Override),
        override_blocks: matches!(case, RuleCase::Override),
        replace_provider: matches!(case, RuleCase::Replace),
    };
    overlay_profile(overlay)
}
fn overlay_profile(overlay: vpn_domain::routing::Overlay) -> RoutingProfile {
    RoutingProfile {
        uuid: "effective".into(),
        revision: 1,
        input: RoutingInput {
            title: "test".into(),
            ..Default::default()
        },
        overlay: Some(Box::new(overlay)),
    }
}
fn recheck(
    engine: &mut BlazeCoreProcess,
    a: &ProxyProfile,
    current: &RoutingProfile,
    next: &RoutingProfile,
) {
    engine
        .try_update(
            vpn_application::client::RoutedProfile::new(a, Some(current)),
            vpn_application::client::RoutedProfile::new(a, Some(next)),
            FlowPolicy::Recheck,
        )
        .unwrap();
}
fn check_unused(proxy: &TcpListener) {
    proxy.set_nonblocking(true).unwrap();
    assert_eq!(
        proxy.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
