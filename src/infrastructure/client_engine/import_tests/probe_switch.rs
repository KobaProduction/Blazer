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
    negotiate(&mut stream);
    stream
}

fn observed(peer: ProxyProfile, fallback: &ProxyProfile, url: &str) -> ProxyProfile {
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
    configure_observer(graph, url);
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
    wait_for_selection(engine);
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn least_ping_replaces_observer_and_members_in_one_live_session() {
    let (_root, mut engine) = management_engine();
    let (a, _first) = peer("a");
    let (b, second) = peer("b");
    let (c, third) = peer("c");
    start_local_proxy_for_switch(&mut engine, &a);
    let original = engine.connection;
    let epoch = status(&engine)["epoch"].clone();
    let changed = observe_changes(&mut engine, &a, b, &second);
    let other = observed(c, &a, "http://192.0.2.1/new");
    switch(&mut engine, &changed, &other, FlowPolicy::Drain);
    verify_observation(&engine, &third, "new");
    switch(&mut engine, &other, &a, FlowPolicy::Drain);
    assert!(engine.probes.observer.is_none());
    assert_eq!(status(&engine)["epoch"], epoch);
    assert_eq!(engine.connection, original);
    engine.stop().unwrap();
}

mod direct;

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
    let task = |method, timeout| timed_probe(&engine, &a, method, timeout);
    let tcp = task(ProbeMethod::Tcp, 5000);
    let stalled = task(ProbeMethod::Proxy, 500);
    let cancelled = task(ProbeMethod::Proxy, 5000);
    let retry = task(ProbeMethod::Tcp, 5000);
    let signal = Arc::new(CancellationSignal::default());
    let token = Cancellation::new(signal.clone(), 1);
    let server = std::thread::spawn(move || cancel_batch(first, signal));
    tcp(&cancellation()).unwrap();
    assert_eq!(stalled(&cancellation()), Err(ClientError::Timeout));
    assert_eq!(cancelled(&token), Err(ClientError::Cancelled));
    retry(&cancellation()).unwrap();
    server.join().unwrap();
}

#[test]
#[ignore = "uses the workspace BlazeCore binary"]
fn graph_switch_updates_group_and_probe_targets_without_rebinding() {
    let (_root, mut engine) = management_engine();
    let (a, _first) = peer("a");
    let (b, second) = peer("b");
    let grouped = grouped_profile(b);
    let address = start_local_proxy_for_switch(&mut engine, &a);
    switch(&mut engine, &a, &grouped, FlowPolicy::Drain);
    let server = std::thread::spawn(move || accept(&second));
    let mut stream = local_socks_stream(address, 9u16.to_be_bytes());
    stream.write_all(b"echo").unwrap();
    let mut buf = [0; 4];
    server.join().unwrap().read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"echo");
    switch(&mut engine, &grouped, &a, FlowPolicy::Close);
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
    let task = |p| batch_probe(&engine, p, &settings());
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
    let address = start_local_proxy_for_switch(&mut engine, &a);
    let second = probe_second(&engine, &a, &b, second);
    let open = |listener| open_peer(address, listener);
    let (mut original, mut old) = open(first);
    switch(&mut engine, &a, &b, FlowPolicy::Drain);
    let (mut current, mut new) = open(second);
    check_live(&mut original, &mut old);
    check_live(&mut current, &mut new);
    switch(&mut engine, &b, &a, FlowPolicy::Close);
    check_closed(original);
    check_closed(current);
    assert_eq!(
        engine.connection,
        Some(RunningConnection::LocalProxy(address))
    );
    engine.stop().unwrap();
}

use vpn_domain::client::{
    GraphGroup, GraphObservatory, GraphOutbound, GraphOutboundKind, GraphStrategy, GraphTarget,
};
fn negotiate(stream: &mut TcpStream) {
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
}
fn configure_observer(graph: &mut vpn_domain::client::ProxyGraph, url: &str) {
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
}
fn wait_for_selection(engine: &BlazeCoreProcess) {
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
fn start_local_proxy_for_switch(engine: &mut BlazeCoreProcess, a: &ProxyProfile) -> SocketAddr {
    engine
        .start(ConnectionMode::LocalProxy, a, 0, &cancellation())
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    address
}
fn switch(
    engine: &mut BlazeCoreProcess,
    old: &ProxyProfile,
    new: &ProxyProfile,
    policy: FlowPolicy,
) {
    engine
        .try_update(
            RoutedProfile::new(old, None),
            RoutedProfile::new(new, None),
            policy,
        )
        .unwrap();
}
fn status(engine: &BlazeCoreProcess) -> Value {
    engine
        .live
        .as_ref()
        .unwrap()
        .request_json("GET", "/v1/runtime", "")
        .unwrap()
}
fn observe_changes(
    engine: &mut BlazeCoreProcess,
    a: &ProxyProfile,
    b: ProxyProfile,
    second: &TcpListener,
) -> ProxyProfile {
    let group = observed(b.clone(), a, "http://192.0.2.1/check");
    let changed = observed(b, a, "http://192.0.2.1/changed");
    switch(engine, a, &group, FlowPolicy::Drain);
    verify_observation(engine, second, "check");
    let generation = status(engine)["generation"].clone();
    switch(engine, &group, &changed, FlowPolicy::Drain);
    verify_observation(engine, second, "changed");
    assert_eq!(generation, status(engine)["generation"]);
    changed
}
fn batch_probe(
    engine: &BlazeCoreProcess,
    profile: &ProxyProfile,
    options: &ProbeSettings,
) -> vpn_application::client::OwnedProbeTask {
    engine
        .prepare_profile_probe(profile, ProbeContext::default(), options, None)
        .unwrap()
}
fn timed_probe(
    engine: &BlazeCoreProcess,
    profile: &ProxyProfile,
    method: ProbeMethod,
    timeout_ms: u32,
) -> vpn_application::client::OwnedProbeTask {
    let options = ProbeSettings {
        method,
        timeout_ms,
        warmup: false,
        attempts: 1,
        ..settings()
    };
    batch_probe(engine, profile, &options)
}
fn cancel_batch(first: TcpListener, signal: Arc<CancellationSignal>) {
    drop(accept(&first));
    let _timeout = accept(&first);
    let _pending = accept(&first);
    signal.cancel(1);
    drop(accept(&first));
}
fn grouped_profile(b: ProxyProfile) -> ProxyProfile {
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
    grouped
}
fn probe_second(
    engine: &BlazeCoreProcess,
    a: &ProxyProfile,
    b: &ProxyProfile,
    second: TcpListener,
) -> TcpListener {
    let worker = std::thread::spawn(move || {
        respond(&second);
        second
    });
    engine
        .prepare_profile_probe(
            b,
            vpn_application::client::ProbeContext {
                active: Some(a),
                reuse_active_proxy: true,
            },
            &settings(),
            None,
        )
        .unwrap()(&cancellation())
    .unwrap();
    worker.join().unwrap()
}
fn open_peer(address: SocketAddr, listener: TcpListener) -> (TcpStream, TcpStream) {
    let server = std::thread::spawn(move || accept(&listener));
    let client = local_socks_stream(address, 9u16.to_be_bytes());
    (client, server.join().unwrap())
}
fn check_live(client: &mut TcpStream, server: &mut TcpStream) {
    client.write_all(b"live").unwrap();
    let mut bytes = [0; 4];
    server.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"live");
}
fn check_closed(mut stream: TcpStream) {
    assert!(match stream.read(&mut [0]) {
        Ok(0) => true,
        Err(err) => matches!(
            err.kind(),
            io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
        ),
        _ => false,
    });
}
