use super::*;

#[test]
#[ignore = "requires an explicitly supplied local management-capable debug core"]
fn live_managed_selector_closes_old_stream_and_keeps_generation() {
    let (_root, mut engine) = management_engine();
    let (address, mut doc) = start_live(&mut engine);
    let api = engine.live.as_ref().unwrap();
    let applied = apply_selector(api, &mut doc);
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    check_selector_switch(api, address, &target);
    let final_state = api.request_json("GET", "/v1/runtime", "").unwrap();
    assert_eq!(final_state["epoch"], applied["epoch"]);
    assert_eq!(final_state["generation"], applied["generation"]);
    proxy_echo(address);
    check_rule_switch(api, address, &target, final_state);
    engine.stop().unwrap();
}

fn start_live(engine: &mut BlazeCoreProcess) -> (SocketAddr, Value) {
    let peer = SubscriptionNormalizer
        .normalize(b"socks5://127.0.0.1:1080#Live")
        .unwrap()
        .remove(0);
    engine
        .start(ConnectionMode::LocalProxy, &peer, 0, &cancellation())
        .unwrap();
    let Some(RunningConnection::LocalProxy(address)) = engine.connection else {
        panic!()
    };
    let doc =
        serde_json::from_slice(&config::render(&peer, address.port(), None).unwrap()).unwrap();
    (address, doc)
}

fn apply_selector(api: &live::Session, doc: &mut Value) -> Value {
    let current = api.request_json("GET", "/v1/runtime", "").unwrap();

    doc["outbounds"] =
        json!({"east":{"protocol":{"type":"direct"}},"west":{"protocol":{"type":"direct"}}});
    doc["groups"] = json!({"exit":{"type":"selector","default":"east","client_chains":[{"chain":["east"]},{"chain":["west"]}]}});
    doc["routing"][config::MAIN_INGRESS]["default"] = routing::route("exit");
    let current = json!({"epoch":current["epoch"],"generation":current["generation"],"config":doc});
    api.request_json("PUT", "/v1/runtime/config", &current.to_string())
        .unwrap()
}

fn check_selector_switch(api: &live::Session, address: SocketAddr, target: &TcpListener) {
    let mut client = local_socks_stream(address, target.local_addr().unwrap().port().to_be_bytes());
    let mut server = accept_outbound(target);
    client.write_all(b"ping").unwrap();
    let mut data = [0; 4];
    server.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"ping");
    api.request_json("PUT", "/proxies/exit", r#"{"name":"west"}"#);
    assert_eq!(
        api.request_json("GET", "/proxies/exit", "").unwrap()["now"],
        "west"
    );
    assert_closed(&mut client);
}

fn accept_outbound(target: &TcpListener) -> TcpStream {
    target.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let server = loop {
        match target.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(error) => panic!("missing outbound connection: {error}"),
        }
    };
    server.set_nonblocking(false).unwrap();
    tune_stream(&server);
    server
}

fn assert_closed(client: &mut TcpStream) {
    let mut data = [0; 4];
    match client.read(&mut data) {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
            ) => {}
        other => panic!("old flow remained open: {other:?}"),
    }
}

fn check_rule_switch(
    api: &live::Session,
    address: SocketAddr,
    target: &TcpListener,
    final_state: Value,
) {
    let mut data = [0; 4];
    let mut stream = local_socks_stream(address, target.local_addr().unwrap().port().to_be_bytes());
    let patch = |state: &Value, key: &str, value: Value| patch_route(api, state, key, value);
    let unchanged = patch(
        &final_state,
        "rules",
        json!([{"match":{"domain":["test.example"]},"action":{"type":"reject"}}]),
    );
    stream.write_all(b"kept").unwrap();
    let (mut retained, _) = target.accept().unwrap();
    retained.set_nonblocking(false).unwrap();
    tune_stream(&retained);
    retained.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"kept");
    patch(&unchanged, "default", routing::route("east"));
    assert_closed(&mut stream);
}

fn patch_route(api: &live::Session, state: &Value, key: &str, value: Value) -> Value {
    let request = json!({"epoch":state["epoch"],"generation":state["generation"],"changes":[{
        "op":"set","path":format!("/routing/{}/{key}",config::MAIN_INGRESS),"value":value
    }]});
    api.request_json("PATCH", "/v1/runtime/config", &request.to_string())
        .unwrap()
}

#[test]
#[ignore = "requires an explicitly supplied local management-capable debug core"]
fn live_transaction_preview_replace_rollback_and_revert() {
    let (_root, mut engine) = management_engine();
    let (address, mut document) = start_live(&mut engine);
    let api = engine.live.as_ref().unwrap();
    let initial = api.request_json("GET", "/v1/runtime", "").unwrap();
    document["outbounds"][routing::PROXY_OUTBOUND]["server"] = json!("127.0.0.1:1082");
    let applied = preview_and_apply(api, &initial, document);
    let rolled = rollback(api, &applied);
    patch_and_revert(api, &rolled);
    let current = api.request_json("GET", "/v1/runtime", "").unwrap();
    assert_eq!(current["epoch"], initial["epoch"]);
    assert_eq!(
        engine.connection,
        Some(RunningConnection::LocalProxy(address))
    );
    engine.stop().unwrap();
}

fn revision(current: &Value) -> Value {
    json!({"epoch":current["epoch"],"generation":current["generation"]})
}

fn preview_and_apply(api: &live::Session, initial: &Value, document: Value) -> Value {
    let call = |method: &str, endpoint: &str, body: &Value| {
        api.request_json(method, endpoint, &body.to_string())
    };
    let state = || api.request_json("GET", "/v1/runtime", "").unwrap();
    let mut request = revision(initial);
    request["config"] = document;
    let preview = call("POST", "/v1/runtime/config/preview", &request).unwrap();
    assert_eq!(preview["valid"], true);
    assert_eq!(&state(), initial);
    let applied = call("PUT", "/v1/runtime/config", &request).unwrap();
    assert_ne!(applied["generation"], initial["generation"]);
    assert!(call("PUT", "/v1/runtime/config", &request).is_none());
    let summary = api.request_json("GET", "/v1/runtime/config", "").unwrap();
    assert_eq!(summary["dirty"], true);
    assert!(!summary.to_string().contains("127.0.0.1"));
    applied
}

fn rollback(api: &live::Session, applied: &Value) -> Value {
    let call = |method: &str, endpoint: &str, body: &Value| {
        api.request_json(method, endpoint, &body.to_string())
    };
    let rolled = call("POST", "/v1/runtime/config/rollback", &revision(applied)).unwrap();
    assert_eq!(
        api.request_json("GET", "/v1/runtime/config", "").unwrap()["dirty"],
        false
    );
    rolled
}

fn patch_and_revert(api: &live::Session, rolled: &Value) {
    let call = |method: &str, endpoint: &str, body: &Value| {
        api.request_json(method, endpoint, &body.to_string())
    };
    let mut patch = revision(rolled);
    patch["changes"] = json!([{"op":"set","path":format!("/routing/{}/rules",config::MAIN_INGRESS),"value":[{"match":{"domain":["test.example"]},"action":{"type":"reject"}}]}]);
    let changed = call("PATCH", "/v1/runtime/config", &patch).unwrap();
    call("POST", "/v1/runtime/config/revert", &revision(&changed)).unwrap();
}

#[test]
#[ignore = "requires an explicitly supplied local management-capable debug core"]
fn live_anti_dpi_switch_uses_private_pipe() {
    let (_root, mut engine) = management_engine();
    let profile = routing_peer();
    let (old, next) = routing_variants();
    start_routing(&mut engine, &profile, &old);
    engine
        .validate_network(&[], Some(&next.input), &cancellation())
        .unwrap();
    let running = engine.poll().unwrap();
    assert_invalid_routing(&mut engine, &profile, &old, &next);
    assert_eq!(engine.poll().unwrap(), running);
    switch_routing(&mut engine, &profile, &old, &next);
    assert_eq!(engine.poll().unwrap(), running);
    switch_routing(&mut engine, &profile, &next, &old);
    engine.stop().unwrap();
}

fn routing_peer() -> ProxyProfile {
    SubscriptionNormalizer
        .normalize(b"socks5://127.0.0.1:1080#Routing")
        .unwrap()
        .remove(0)
}

fn routing_variants() -> (RoutingProfile, RoutingProfile) {
    let input = test_routing();
    let old = RoutingProfile {
        overlay: None,
        uuid: "test".into(),
        revision: 1,
        input,
    };
    let mut next = old.clone();
    next.input.anti_dpi =
        json!({"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}},"anti_dpi":"web"})
            .to_string();
    (old, next)
}

fn test_routing() -> RoutingInput {
    RoutingInput {
        title: "test".into(),
        rules: vec![RouteRule {
            target: RouteTarget::Domain("test.example".into()),
            action: RouteAction::Direct,
        }],
        ..Default::default()
    }
}

fn start_routing(engine: &mut BlazeCoreProcess, profile: &ProxyProfile, old: &RoutingProfile) {
    engine
        .start_with_routing(
            ConnectionMode::LocalProxy,
            RoutedProfile::new(profile, Some(old)),
            0,
            &cancellation(),
        )
        .unwrap();
}

fn assert_invalid_routing(
    engine: &mut BlazeCoreProcess,
    profile: &ProxyProfile,
    old: &RoutingProfile,
    next: &RoutingProfile,
) {
    let mut invalid = next.clone();
    invalid.input.anti_dpi =
        json!({"anti_dpi_profiles":{"web":{"strategy":"not-a-strategy"}},"anti_dpi":"web"})
            .to_string();
    assert_eq!(
        engine.validate_network(&[], Some(&invalid.input), &cancellation()),
        Err(ClientError::EngineInvalid)
    );
    assert!(
        engine
            .try_update(
                RoutedProfile::new(profile, Some(old)),
                RoutedProfile::new(profile, Some(&invalid)),
                vpn_domain::routing::FlowPolicy::Recheck
            )
            .is_err()
    );
}

fn switch_routing(
    engine: &mut BlazeCoreProcess,
    profile: &ProxyProfile,
    old: &RoutingProfile,
    next: &RoutingProfile,
) {
    engine
        .try_update(
            RoutedProfile::new(profile, Some(old)),
            RoutedProfile::new(profile, Some(next)),
            vpn_domain::routing::FlowPolicy::Recheck,
        )
        .unwrap();
}

#[test]
#[ignore = "requires an explicitly supplied local management-capable debug core"]
fn live_amnezia_switch_uses_private_pipe() {
    let (_root, mut engine) = management_engine();
    let (plain, awg) = wireguard_variants();
    engine
        .start(ConnectionMode::LocalProxy, &plain, 0, &cancellation())
        .unwrap();
    engine
        .validate_network(&[plain.clone(), awg.clone()], None, &cancellation())
        .unwrap();
    let running = engine.poll().unwrap();
    switch_tunnel(&mut engine, &plain, &awg);
    assert_eq!(engine.poll().unwrap(), running);
    switch_tunnel(&mut engine, &awg, &plain);
    engine.stop().unwrap();
}

fn switch_tunnel(engine: &mut BlazeCoreProcess, old: &ProxyProfile, next: &ProxyProfile) {
    engine
        .try_update(
            RoutedProfile::new(old, None),
            RoutedProfile::new(next, None),
            vpn_domain::routing::FlowPolicy::Recheck,
        )
        .unwrap();
}

fn wireguard_variants() -> (ProxyProfile, ProxyProfile) {
    let input = format!(
        "[Interface]\nPrivateKey = {WG_CLIENT_PRIVATE}\nAddress = 10.77.0.2/32\n[Peer]\nPublicKey = {WG_SERVER_PUBLIC}\nAllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820\n"
    );
    let plain = SubscriptionNormalizer
        .normalize(input.as_bytes())
        .unwrap()
        .remove(0);
    let awg = SubscriptionNormalizer
        .normalize(
            input
                .replace("[Peer]", "Jc = 2\nJmin = 12\nJmax = 34\n[Peer]")
                .as_bytes(),
        )
        .unwrap()
        .remove(0);
    (plain, awg)
}
