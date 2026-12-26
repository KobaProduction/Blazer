use super::*;

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn xray_xhttp_modes_carry_exact_loopback_payload() {
    let binary = trusted_binary();
    let root = FixtureRoot::new();
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let upstream = reservation.local_addr().unwrap();
    let directory = private::PrivateDirectory::create(&root.0).unwrap();
    let _server = start_loopback_server(&binary, &directory.0, reservation, split_protocol());
    let mut proxy = pinned_engine(&root, &binary);
    for mode in ["auto", "packet-up", "stream-up", "stream-one"] {
        let profile = split_profile(upstream, mode);
        let local = start_local_proxy(&mut proxy, &profile);
        proxy_echo(local);
        proxy.stop().unwrap();
    }
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn imported_xray_xhttp_packet_up_uses_configured_sequence_metadata() {
    const EXCHANGES: &[EchoExchange] = &[
        (b"\x00first\xff", b"\xffresponse-one\x00"),
        (b"second\x00\xff", b"response-two\xff\x00"),
    ];
    let binary = trusted_binary();
    let root = FixtureRoot::new();
    let directory = private::PrivateDirectory::create(&root.0).unwrap();
    let mut proxy = pinned_engine(&root, &binary);
    for metadata in packet_metadata() {
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = reservation.local_addr().unwrap().port();
        let inbound = packet_inbound(&metadata);
        let _server = start_loopback_server(&binary, &directory.0, reservation, inbound);
        let profile = packet_profile(metadata, port);
        let local = start_local_proxy(&mut proxy, &profile);
        // Waiting for the first response before writing again exercises multiple upload sequences.
        proxy_echo_exchanges(local, EXCHANGES);
        proxy.stop().unwrap();
    }
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn xray_vless_encryption_carries_exact_loopback_payload() {
    let binary = trusted_binary();
    encrypted_vless_round_trip(&binary, false, "native", "0rtt");
    encrypted_vless_round_trip(&binary, true, "xorpub", "1rtt");
}

fn encrypted_vless_round_trip(binary: &Path, vision: bool, appearance: &str, rtt: &str) {
    let root = FixtureRoot::new();
    let directory = private::PrivateDirectory::create(&root.0).unwrap();
    let pair = generate_vless_pair(binary, &directory.0, appearance, rtt);

    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    let (protocol, stream) = vless_inbound(&pair, vision);
    let _upstream = start_loopback_server(binary, &directory.0, reservation, protocol);
    let profile = vless_profile(&pair, vision, stream, port);
    let mut proxy = pinned_engine(&root, binary);
    let local = start_local_proxy(&mut proxy, &profile);
    proxy_echo(local);
    proxy.stop().unwrap();
}

fn generate_vless_pair(
    binary: &Path,
    directory: &Path,
    appearance: &str,
    rtt: &str,
) -> Zeroizing<String> {
    let mut child = spawn_generator(binary, directory, appearance, rtt);
    wait_child(&mut child, &cancellation(), ClientError::EngineInvalid).unwrap();
    let mut output = Zeroizing::new(String::new());
    child
        .stdout
        .take()
        .unwrap()
        .take(4096)
        .read_to_string(&mut output)
        .unwrap();
    output
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn sing_box_vmess_websocket_carries_exact_loopback_payload() {
    let binary = trusted_binary();
    let root = FixtureRoot::new();
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("reserve fixture server");
    let upstream = reservation.local_addr().unwrap();
    let directory = private::PrivateDirectory::create(&root.0).expect("private fixture directory");
    let mut server = start_ws_server(&binary, &directory.0, reservation);

    let profile = vmess_profile(upstream);
    let mut proxy = pinned_engine(&root, &binary);
    let local = start_local_proxy(&mut proxy, &profile);
    proxy_echo(local);
    proxy.stop().expect("stop owned local proxy");
    let _released = TcpListener::bind(local).expect("local proxy port released");
    stop_child(&mut server.0).expect("stop owned upstream");
    let _released = TcpListener::bind(upstream).expect("upstream port released");
}

fn start_ws_server(binary: &Path, directory: &Path, reservation: TcpListener) -> OwnedChild {
    start_loopback_server(
        binary,
        directory,
        reservation,
        json!({"type":"ws","targets":[
            {"matching_path":WS_PATH,"matching_headers":{"Host":HOST_HEADER},
             "protocol":{"type":"vmess","user_id":ID,"cipher":"aes-128-gcm"}}
        ]}),
    )
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn imported_websocket_early_data_reaches_the_peer_before_websocket_frames() {
    let binary = trusted_binary();
    let root = FixtureRoot::new();
    let directory = private::PrivateDirectory::create(&root.0).unwrap();
    let mut proxy = pinned_engine(&root, &binary);
    for carrier in [Some("Sec-WebSocket-Protocol"), Some("X-Start"), None] {
        let (_server, upstream) = early_server(&binary, &directory.0, carrier);
        let relay = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = relay.local_addr().unwrap();
        let observer = std::thread::spawn(move || observe_ws_upgrade(relay, upstream, carrier));
        let input = early_ws_subscription(endpoint, carrier);
        let profile = SubscriptionNormalizer
            .normalize(input.as_bytes())
            .unwrap()
            .remove(0);
        let local = start_local_proxy(&mut proxy, &profile);
        proxy_echo(local);
        proxy.stop().unwrap();
        observer.join().unwrap();
    }
}

fn early_ws_subscription(endpoint: SocketAddr, carrier: Option<&str>) -> String {
    if carrier == Some("Sec-WebSocket-Protocol") {
        return format!(
            "vless://{ID}@{endpoint}?type=ws&host={HOST_HEADER}&path=%2Fformat-import%3Fed%3D2560"
        );
    }
    let config = json!({"type":"vless","server":"127.0.0.1","server_port":endpoint.port(),"uuid":ID,
        "transport":{"type":"ws","path":WS_PATH,"headers":{"Host":HOST_HEADER},
            "max_early_data":2560,"early_data_header_name":carrier.unwrap_or("")}});
    URL_SAFE_NO_PAD.encode(config.to_string())
}

fn observe_ws_upgrade(relay: TcpListener, upstream: SocketAddr, carrier: Option<&str>) {
    let (mut client, _) = relay.accept().unwrap();
    tune_stream(&client);
    let request = read_upgrade(&mut client);
    check_early_data(&request, carrier);

    let mut server = TcpStream::connect_timeout(&upstream, Duration::from_secs(3)).unwrap();
    tune_stream(&server);
    server.write_all(request.as_bytes()).unwrap();
    let mut client_read = client.try_clone().unwrap();
    let mut server_read = server.try_clone().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _ = io::copy(&mut client_read, &mut server);
            let _ = server.shutdown(std::net::Shutdown::Write);
        });
        let _ = io::copy(&mut server_read, &mut client);
        let _ = client.shutdown(std::net::Shutdown::Write);
    });
}

fn split_protocol() -> Value {
    json!({
        "type":"xhttp", "path":"/split", "host":HOST_HEADER, "mode":"auto",
        "protocol":{"type":"vless", "user_id":ID}
    })
}
fn split_profile(upstream: SocketAddr, mode: &str) -> ProxyProfile {
    let outbound = json!({
        "protocol":"vless", "settings":{"id":ID,"address":"127.0.0.1","port":upstream.port()},
        "streamSettings":{"network":"xhttp","xhttpSettings":{"path":"/split?fixture=1","host":HOST_HEADER,"mode":mode}}
    });
    SubscriptionNormalizer
        .normalize(&serde_json::to_vec(&outbound).unwrap())
        .unwrap()
        .remove(0)
}
fn packet_metadata() -> [Value; 3] {
    [
        ("header", "query", "GET"),
        ("cookie", "header", "POST"),
        ("query", "cookie", "POST"),
    ]
    .map(|(session, sequence, method)| {
        json!({
            "sessionIDPlacement":session, "sessionIDKey":"blazer-test-session",
            "seqPlacement":sequence, "seqKey":"blazer-test-sequence",
            "uplinkHTTPMethod":method,
        })
    })
}
fn packet_inbound(metadata: &Value) -> Value {
    // The strict packet-up server accepts uploads only with both configured metadata fields.
    let mut inbound = metadata.clone();
    inbound["type"] = json!("xhttp");
    inbound["path"] = json!("/sequence");
    inbound["host"] = json!(HOST_HEADER);
    inbound["mode"] = json!("packet-up");
    inbound["protocol"] = json!({"type":"vless", "user_id":ID});
    inbound
}
fn packet_profile(metadata: Value, port: u16) -> ProxyProfile {
    let input = json!({
        "outbounds":[{
            "protocol":"vless",
            "settings":{"vnext":[{"address":"127.0.0.1","port":port,"users":[{"id":ID,"encryption":"none"}]}]},
            "streamSettings":{
                "network":"xhttp",
                "xhttpSettings":{"path":"/sequence?fixture=1","host":HOST_HEADER,"mode":"packet-up","extra":metadata}
            }
        }]
    });
    SubscriptionNormalizer
        .normalize(&serde_json::to_vec(&input).unwrap())
        .expect("import Xray XHTTP packet-up profile")
        .remove(0)
}
fn pair_setting<'a>(pair: &'a str, prefix: &str) -> &'a str {
    pair.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .expect("generator returned both VLESS settings")
}
fn vless_inbound(pair: &str, vision: bool) -> (Value, Value) {
    let protocol = json!({
        "type":"vless","user_id":ID,"decryption":pair_setting(pair,"decryption: "),"vision":vision
    });
    if vision {
        (
            json!({"type":"ws","targets":[{"matching_path":WS_PATH,"protocol":protocol}]}),
            json!({"network":"ws","wsSettings":{"path":WS_PATH}}),
        )
    } else {
        (protocol, json!({"network":"raw"}))
    }
}
fn vless_profile(pair: &str, vision: bool, stream: Value, port: u16) -> ProxyProfile {
    let outbound = json!({
        "protocol":"vless","settings":{
            "id":ID,"address":"127.0.0.1","port":port,"encryption":pair_setting(pair,"encryption: "),
            "flow":if vision {"xtls-rprx-vision"} else {""}
        },"streamSettings":stream
    });
    SubscriptionNormalizer
        .normalize(&serde_json::to_vec(&outbound).unwrap())
        .unwrap()
        .remove(0)
}
fn spawn_generator(binary: &Path, directory: &Path, appearance: &str, rtt: &str) -> Child {
    let lifetime = if rtt == "1rtt" { "0s" } else { "600s" };
    engine_command(binary, directory)
        .args([
            "generate-vless-encryption",
            "--auth",
            "x25519",
            "--mode",
            appearance,
            "--rtt",
            rtt,
            "--lifetime",
            lifetime,
        ])
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the approved VLESS generator")
}
fn vmess_profile(upstream: SocketAddr) -> ProxyProfile {
    let input = json!({
        "outbounds":[{
            "type":"vmess","server":"127.0.0.1","server_port":upstream.port(),
            "uuid":ID,"security":"aes-128-gcm","alter_id":0,
            "transport":{"type":"ws","path":WS_PATH,"headers":{"Host":HOST_HEADER}}
        }]
    });
    SubscriptionNormalizer
        .normalize(&serde_json::to_vec(&input).unwrap())
        .expect("normalize sing-box VMess WebSocket")
        .remove(0)
}
fn early_server(
    binary: &Path,
    directory: &Path,
    carrier: Option<&str>,
) -> (OwnedChild, SocketAddr) {
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let upstream = reservation.local_addr().unwrap();
    let mut server_target = json!({
        "matching_path":WS_PATH,"matching_headers":{"Host":HOST_HEADER},
        "max_early_data":2560,"protocol":{"type":"vless","user_id":ID}
    });
    if let Some(carrier) = carrier {
        server_target["early_data_header_name"] = json!(carrier);
    }
    let server = start_loopback_server(
        binary,
        directory,
        reservation,
        json!({"type":"ws","targets":[server_target]}),
    );
    (server, upstream)
}
fn read_upgrade(client: &mut TcpStream) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        assert!(request.len() < 8192, "bounded WebSocket fixture handshake");
        let mut byte = [0];
        client.read_exact(&mut byte).unwrap();
        request.push(byte[0]);
    }
    String::from_utf8(request).unwrap()
}
fn upgrade_payload<'a>(request: &'a str, carrier: Option<&str>) -> &'a str {
    if let Some(carrier) = carrier {
        assert!(request.starts_with(&format!("GET {WS_PATH} HTTP/1.1\r\n")));
        request
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(carrier).then_some(value.trim())
            })
            .expect("early data in the configured header")
    } else {
        request
            .lines()
            .next()
            .unwrap()
            .strip_prefix(&format!("GET {WS_PATH}"))
            .unwrap()
            .strip_suffix(" HTTP/1.1")
            .unwrap()
    }
}
fn check_early_data(request: &str, carrier: Option<&str>) {
    let encoded = upgrade_payload(request, carrier);
    let early = URL_SAFE_NO_PAD.decode(encoded).unwrap();
    assert_eq!(
        early.first(),
        Some(&0),
        "VLESS version is in the HTTP upgrade"
    );
    assert_eq!(&early[1..17], uuid::Uuid::parse_str(ID).unwrap().as_bytes());
}
