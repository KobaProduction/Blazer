use super::*;
use vpn_domain::{
    client::{ProbeMethod, ProbeSettings},
    routing::FlowPolicy,
};

fn peer(label: &str) -> (ProxyProfile, TcpListener) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut profile = SubscriptionNormalizer
        .normalize(format!("socks5://{}#{label}", listener.local_addr().unwrap()).as_bytes())
        .unwrap()
        .remove(0);
    profile.profile_uuid = label.into();
    (profile, listener)
}

fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut stream = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        assert!(Instant::now() < deadline, "no SOCKS connection");
        std::thread::sleep(Duration::from_millis(10));
    };
    stream.set_nonblocking(false).unwrap();
    tune_stream(&stream);
    let mut greeting = [0; 2];
    stream.read_exact(&mut greeting).unwrap();
    assert_eq!(greeting[0], 5);
    stream
        .read_exact(&mut vec![0; greeting[1] as usize])
        .unwrap();
    stream.write_all(&[5, 0]).unwrap();
    let mut address = [0; 10];
    stream.read_exact(&mut address).unwrap();
    assert_eq!(&address[..4], &[5, 1, 0, 1]);
    stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 1]).unwrap();
    stream
}

fn observed(peer: ProxyProfile, fallback: &ProxyProfile, url: &str) -> ProxyProfile {
    use vpn_domain::client::{
        GraphGroup, GraphObservatory, GraphOutbound, GraphOutboundKind, GraphStrategy, GraphTarget,
    };
    let mut profile = vpn_domain::routing::standalone_profile().profile;
    profile.profile_uuid = peer.profile_uuid.clone();
    let ProxyProtocol::Graph(graph) = &mut profile.protocol else {
        unreachable!()
    };
    graph.outbounds[0].kind = GraphOutboundKind::Proxy(Box::new(peer));
    graph.outbounds.push(GraphOutbound {
        tag: "backup".into(),
        kind: GraphOutboundKind::Proxy(Box::new(fallback.clone())),
    });
    graph.groups.push(GraphGroup {
        tag: "fast".into(),
        members: vec!["local".into()],
        strategy: GraphStrategy::LeastPing {
            fallback: Some("backup".into()),
        },
    });
    graph.default_target = GraphTarget::Group("fast".into());
    graph.observatory = Some(GraphObservatory {
        members: vec!["local".into()],
        interval: Duration::from_secs(60),
        enable_concurrency: true,
        probe_url: Secret::new(url),
    });
    profile
}

fn verify_observation(engine: &BlazeCoreProcess, listener: &TcpListener, path: &str) {
    let mut stream = accept(listener);
    let mut input = Vec::new();
    while !input.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        input.push(byte[0]);
        assert!(input.len() < 4096);
    }
    assert!(input.starts_with(format!("GET /{path} HTTP/1.1").as_bytes()));
    stream
        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 8\r\n\r\n")
        .unwrap();
    let limit = Instant::now() + Duration::from_secs(4);
    let api = engine.live.as_ref().unwrap();
    loop {
        if api
            .request_json("GET", "/proxies/blazer-graph-group-0", "")
            .is_some_and(|group| group["now"] == "blazer-graph-outbound-0")
        {
            break;
        }
        assert!(
            Instant::now() < limit,
            "observer did not select live member"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn least_ping_replaces_observer_and_members_in_one_live_session() {
    let (_root, mut engine) = management_engine();
    let (a, _first) = peer("a");
    let (b, second) = peer("b");
    let (c, third) = peer("c");
    let group = observed(b.clone(), &a, "http://192.0.2.1/check");
    let changed = observed(b, &a, "http://192.0.2.1/changed");
    let other = observed(c, &a, "http://192.0.2.1/new");
    engine
        .start(ConnectionMode::LocalProxy, &a, 0, &cancellation())
        .unwrap();
    let original = engine.connection;
    let status = |engine: &BlazeCoreProcess| {
        engine
            .live
            .as_ref()
            .unwrap()
            .request_json("GET", "/v1/runtime", "")
            .unwrap()
    };
    let epoch = status(&engine)["epoch"].clone();
    engine
        .try_update(&a, &group, None, None, FlowPolicy::Drain)
        .unwrap();
    verify_observation(&engine, &second, "check");
    let generation = status(&engine)["generation"].clone();
    engine
        .try_update(&group, &changed, None, None, FlowPolicy::Drain)
        .unwrap();
    verify_observation(&engine, &second, "changed");
    assert_eq!(generation, status(&engine)["generation"]);
    engine
        .try_update(&changed, &other, None, None, FlowPolicy::Drain)
        .unwrap();
    verify_observation(&engine, &third, "new");
    engine
        .try_update(&other, &a, None, None, FlowPolicy::Drain)
        .unwrap();
    assert!(engine.observer.is_none());
    assert_eq!(status(&engine)["epoch"], epoch);
    assert_eq!(engine.connection, original);
    engine.stop().unwrap();
}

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
    let mut policy = direct_policy(Value::Null);
    policy.input.anti_dpi = json!({
        "anti_dpi_profiles": {
            "web":{"strategy":"tls_record_split"}, "h3":{"strategy":"quic_initial_repeat"},
            "binding":{"strategy":"stun_binding_repeat"}
        }, "anti_dpi":{"tcp":"web","udp":{"quic":"h3","stun":"binding"}}
    })
    .to_string();
    engine
        .start_with_routing(
            ConnectionMode::LocalProxy,
            &local,
            0,
            Some(&policy),
            &cancellation(),
        )
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    let target = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let [hi, lo] = target.local_addr().unwrap().port().to_be_bytes();
    let header = &[0, 0, 0, 1, 127, 0, 0, 1, hi, lo][..];
    let stun = &[
        0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    ][..];
    let (_control, client) = associate(address);
    client.send(&[header, stun].concat()).unwrap();
    let mut buf = [0; 128];
    target
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    for _ in 0..2 {
        let len = target.recv(&mut buf).unwrap();
        assert_eq!(&buf[..len], stun);
    }
    let (_other, denied) = associate(address);
    denied.send(&[header, b"plain"].concat()).unwrap();
    target
        .set_read_timeout(Some(Duration::from_millis(600)))
        .unwrap();
    assert!(target.recv(&mut buf).is_err());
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
    engine
        .start_with_routing(
            ConnectionMode::LocalProxy,
            &local,
            0,
            Some(&policy),
            &cancellation(),
        )
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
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
    assert!(engine.anti_dpi_failures().unwrap() > 0);
    let (a, _first) = peer("a");
    engine
        .try_update(&local, &a, Some(&policy), None, FlowPolicy::Close)
        .unwrap();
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
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut peer = loop {
        if let Ok((peer, _)) = sink.accept() {
            break peer;
        }
        assert!(Instant::now() < deadline, "no local anti-dpi connection");
        std::thread::sleep(Duration::from_millis(10));
    };
    peer.set_nonblocking(false).unwrap();
    tune_stream(&peer);
    let mut bytes = vec![0; request.len()];
    peer.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, request.replace("Host:", spelling).as_bytes());
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn provider_rules_apply_local_substitution_and_block_priority_on_the_wire() {
    use vpn_domain::routing::Overlay;
    let (_root, mut engine) = management_engine();
    let (a, proxy) = peer("a");
    let policy = |priority, override_blocks, replace_provider, block| {
        let local = direct_policy(json!({"strategy":"http_host_case","host_spelling":"HOST"}));
        let mut provider =
            direct_policy(json!({"strategy":"http_host_case","host_spelling":"hOsT"}));
        if block {
            provider.input.rules[0].action = RouteAction::Block;
        }
        RoutingProfile {
            uuid: "effective".into(),
            revision: 1,
            input: RoutingInput {
                title: "test".into(),
                ..Default::default()
            },
            overlay: Some(Box::new(Overlay {
                local: Some(local.input),
                provider: Some(provider.input),
                priority,
                override_blocks,
                replace_provider,
            })),
        }
    };
    let mut current = policy(false, false, false, false);
    engine
        .start_with_routing(
            ConnectionMode::LocalProxy,
            &a,
            0,
            Some(&current),
            &cancellation(),
        )
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    check_processed_request(address, Some("hOsT:"));
    for (next, expected) in [
        (policy(false, false, true, false), Some("HOST:")),
        (policy(true, false, false, true), None),
        (policy(true, true, false, true), Some("HOST:")),
    ] {
        engine
            .try_update(&a, &a, Some(&current), Some(&next), FlowPolicy::Recheck)
            .unwrap();
        check_processed_request(address, expected);
        current = next;
    }
    proxy.set_nonblocking(true).unwrap();
    assert_eq!(
        proxy.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    engine.stop().unwrap();
}

fn settings() -> ProbeSettings {
    ProbeSettings {
        url: "http://127.0.0.1:9/test".into(),
        method: ProbeMethod::Proxy,
        attempts: 2,
        warmup: true,
        ..Default::default()
    }
}

fn respond(listener: &TcpListener) {
    let mut stream = accept(listener);
    for _ in 0..3 {
        let mut input = Vec::new();
        while !input.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).unwrap();
            input.push(byte[0]);
            assert!(input.len() < 4096);
        }
        assert!(input.starts_with(b"HEAD /test HTTP/1.1"));
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
            .unwrap();
    }
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn tcp_timeout_and_cancellation_share_the_batch() {
    let (_root, engine) = management_engine();
    let (a, first) = peer("a");
    let task = |method, timeout_ms| {
        let options = ProbeSettings {
            method,
            timeout_ms,
            warmup: false,
            attempts: 1,
            ..settings()
        };
        engine
            .prepare_profile_probe(&a, None, false, &options, None)
            .unwrap()
    };
    let tcp = task(ProbeMethod::Tcp, 5000);
    let stalled = task(ProbeMethod::Proxy, 500);
    let cancelled = task(ProbeMethod::Proxy, 5000);
    let retry = task(ProbeMethod::Tcp, 5000);
    let signal = Arc::new(CancellationSignal::default());
    let token = Cancellation::new(signal.clone(), 1);
    let server = std::thread::spawn(move || {
        drop(accept(&first));
        let _timeout = accept(&first);
        let _pending = accept(&first);
        signal.cancel(1);
        drop(accept(&first));
    });
    tcp(&cancellation()).unwrap();
    assert_eq!(stalled(&cancellation()), Err(ClientError::Timeout));
    assert_eq!(cancelled(&token), Err(ClientError::Cancelled));
    retry(&cancellation()).unwrap();
    server.join().unwrap();
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn graph_switch_updates_group_and_probe_targets_without_rebinding() {
    use vpn_domain::client::{GraphGroup, GraphOutboundKind, GraphStrategy, GraphTarget};
    let (_root, mut engine) = management_engine();
    let (a, _first) = peer("a");
    let (b, second) = peer("b");
    let mut grouped = vpn_domain::routing::standalone_profile().profile;
    grouped.profile_uuid = "grouped".into();
    let ProxyProtocol::Graph(graph) = &mut grouped.protocol else {
        unreachable!()
    };
    graph.outbounds[0].kind = GraphOutboundKind::Proxy(Box::new(b));
    graph.groups.push(GraphGroup {
        tag: "round".into(),
        members: vec!["local".into()],
        strategy: GraphStrategy::RoundRobin,
    });
    graph.default_target = GraphTarget::Group("round".into());
    engine
        .start(ConnectionMode::LocalProxy, &a, 0, &cancellation())
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    engine
        .try_update(&a, &grouped, None, None, FlowPolicy::Drain)
        .unwrap();
    let server = std::thread::spawn(move || accept(&second));
    let mut stream = local_socks_stream(address, 9u16.to_be_bytes());
    stream.write_all(b"echo").unwrap();
    let mut buf = [0; 4];
    server.join().unwrap().read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"echo");
    engine
        .try_update(&grouped, &a, None, None, FlowPolicy::Close)
        .unwrap();
    assert_eq!(
        engine.connection,
        Some(RunningConnection::LocalProxy(address))
    );
    engine.stop().unwrap();
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn isolated_batch_uses_one_management_session() {
    let (_root, engine) = management_engine();
    let (a, first) = peer("a");
    let (b, second) = peer("b");
    let task = |p| {
        engine
            .prepare_profile_probe(p, None, false, &settings(), None)
            .unwrap()
    };
    let one = task(&a);
    let two = task(&b);
    let servers = std::thread::spawn(move || {
        respond(&first);
        respond(&second);
    });
    one(&cancellation()).unwrap();
    two(&cancellation()).unwrap();
    servers.join().unwrap();
    assert!(engine.connection.is_none());
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn isolated_probe_and_switch_while_a_is_active() {
    let (_root, mut engine) = management_engine();
    let (a, first) = peer("a");
    let (b, second) = peer("b");
    engine
        .start(ConnectionMode::LocalProxy, &a, 0, &cancellation())
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    let worker = std::thread::spawn(move || {
        respond(&second);
        second
    });
    engine
        .prepare_profile_probe(&b, Some(&a), true, &settings(), None)
        .unwrap()(&cancellation())
    .unwrap();
    let second = worker.join().unwrap();
    let open = |listener: TcpListener| {
        let server = std::thread::spawn(move || accept(&listener));
        let client = local_socks_stream(address, 9u16.to_be_bytes());
        (client, server.join().unwrap())
    };
    let (mut original, mut old) = open(first);
    engine
        .try_update(&a, &b, None, None, FlowPolicy::Drain)
        .unwrap();
    let (mut current, mut new) = open(second);
    for (client, server) in [(&mut original, &mut old), (&mut current, &mut new)] {
        client.write_all(b"live").unwrap();
        let mut bytes = [0; 4];
        server.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"live");
    }
    engine
        .try_update(&b, &a, None, None, FlowPolicy::Close)
        .unwrap();
    for mut stream in [original, current] {
        assert!(match stream.read(&mut [0]) {
            Ok(0) => true,
            Err(err) => matches!(
                err.kind(),
                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
            ),
            _ => false,
        });
    }
    assert_eq!(
        engine.connection,
        Some(RunningConnection::LocalProxy(address))
    );
    engine.stop().unwrap();
}
