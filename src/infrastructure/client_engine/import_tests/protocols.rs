use super::*;

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn imported_wireguard_and_amneziawg_configs_carry_loopback_traffic() {
    let binary = trusted_binary();
    for amnezia in [false, true] {
        let root = FixtureRoot::new();
        let directory = private::PrivateDirectory::create(&root.0).unwrap();
        let upstream = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = upstream.local_addr().unwrap();
        let protocol = wireguard_server_protocol(amnezia);
        let _server = start_wireguard_server(&binary, &directory.0, upstream, protocol);
        let profile = wireguard_client(amnezia, endpoint);
        let mut proxy = pinned_engine(&root, &binary);
        let local = start_local_proxy(&mut proxy, &profile);
        let runtime = proxy.private_directory.as_ref().unwrap();
        assert!(!runtime.0.join(private::RUNTIME_PROFILE).exists());
        proxy_echo(local);
        profile_probe_reuses_active_or_starts_own_client(&mut proxy, &profile, local);
    }
}

fn profile_probe_reuses_active_or_starts_own_client(
    proxy: &mut BlazeCoreProcess,
    profile: &ProxyProfile,
    local: SocketAddr,
) {
    let remote = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/generate_204", remote.local_addr().unwrap());
    let duplicate = duplicate_key(profile);
    let cancel = cancellation();
    check_duplicate(proxy, &duplicate, profile, &cancel, &url);
    let worker = std::thread::spawn(move || answer_probe_requests(&remote));
    probe_active(proxy, profile, &cancel, &url);
    assert_eq!(
        proxy.poll().unwrap(),
        EngineRuntime::Running(RunningConnection::LocalProxy(local))
    );
    proxy.stop().unwrap();
    probe_inactive(proxy, profile, &cancel, &url);
    assert_eq!(proxy.poll().unwrap(), EngineRuntime::Stopped);
    worker.join().unwrap();
}

fn answer_probe_requests(remote: &TcpListener) {
    remote.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    for _ in 0..2 {
        let mut socket = wait_for_request(remote, deadline);
        socket.set_nonblocking(false).unwrap();
        tune_stream(&socket);
        read_probe(&mut socket);
        socket
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .unwrap();
    }
}
fn read_probe(socket: &mut TcpStream) {
    let mut request = BufReader::new(socket);
    let mut line = String::new();
    request.read_line(&mut line).unwrap();
    assert!(
        line.starts_with("GET /generate_204 "),
        "unexpected HTTP probe"
    );
    while line != "\r\n" {
        line.clear();
        assert_ne!(request.read_line(&mut line).unwrap(), 0);
    }
}
fn wireguard_server_protocol(amnezia: bool) -> Value {
    let mut protocol = json!({
        "type":"wireguard",
        "private_key":WG_SERVER_PRIVATE,
        "addresses":["10.77.0.1/32"],
        "peers":[{"public_key":WG_CLIENT_PUBLIC,"allowed_ips":["10.77.0.2/32"]}]
    });
    if amnezia {
        protocol["amnezia"] = json!({
            "version":"3.1","jc":2,"jmin":12,"jmax":34,"s1":12,"s2":13,
            "h1":101,"h2":201,"h3":301,"h4":401
        });
    }
    protocol
}

fn start_wireguard_server(
    binary: &Path,
    directory: &Path,
    socket: UdpSocket,
    protocol: Value,
) -> OwnedChild {
    let endpoint = socket.local_addr().unwrap();
    let file = directory.join("wireguard-server.json");
    let configuration = wireguard_document(endpoint, protocol);
    fs::write(&file, serde_json::to_vec(&configuration).unwrap()).unwrap();
    check(binary, directory, &file);
    let mut command = engine_command(binary, directory);
    command
        .args(["--threads", "1", "--no-reload"])
        .arg(&file)
        .stdout(Stdio::piped());
    drop(socket);
    let mut child = OwnedChild(command.spawn().expect("start approved WireGuard server"));
    let marker = watch_readiness(child.0.stdout.take().unwrap()).unwrap();
    marker
        .recv_timeout(Duration::from_secs(8))
        .expect("WireGuard server ready");
    child
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn approved_blazecore_checks_native_outbound_protocol_matrix() {
    let binary = trusted_binary();
    let root = FixtureRoot::new();
    let directory = private::PrivateDirectory::create(&root.0).unwrap();
    let protocols = native_protocols();
    for protocol in protocols {
        check_native_client_protocol(&binary, &directory.0, protocol);
    }
}

fn check_native_client_protocol(binary: &Path, directory: &Path, protocol: Value) {
    let address = "127.0.0.1:443";
    let kind = protocol["type"].as_str().unwrap().to_owned();
    let input =
        json!({"version": 1, "outbounds": {"fixture": {"server": address, "protocol": protocol}}})
            .to_string();
    let profile = SubscriptionNormalizer
        .normalize(input.as_bytes())
        .unwrap_or_else(|error| panic!("import {kind}: {error:?}"))
        .remove(0);
    let rendered = config::render(&profile, 40_000, None).unwrap();
    let file = directory.join("native-loopback.json");
    fs::write(&file, rendered).unwrap();
    let mut command = engine_command(binary, directory);
    command.arg("check").arg(&file);
    run_bounded(command, &cancellation(), ClientError::EngineInvalid)
        .unwrap_or_else(|error| panic!("BlazeCore check for {kind}: {error:?}"));
}

#[test]
fn browser_fingerprint_survives_tcp_import_and_engine_rendering() {
    for (security, parameters, fingerprint, expected) in fingerprints() {
        let link = format!(
            "vless://{ID}@example.test:443?type=tcp&security={security}&sni=example.test&fp={fingerprint}{parameters}"
        );
        let profile = SubscriptionNormalizer
            .normalize(link.as_bytes())
            .unwrap()
            .remove(0);
        let config: Value =
            serde_json::from_slice(&config::render(&profile, 40000, None).unwrap()).unwrap();
        let wrapper = &config["outbounds"]["blazer-outbound"]["protocol"];
        assert_eq!(wrapper["type"], security);
        assert_eq!(wrapper["fingerprint"], expected);
    }
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore executable"]
fn imported_firefox_controls_the_outbound_client_hello() {
    let root = FixtureRoot::new();
    let peer = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = peer.local_addr().unwrap().port();
    let link =
        format!("vless://{ID}@127.0.0.1:{port}?type=tcp&security=tls&sni=cover.test&fp=firefox");
    let profile = SubscriptionNormalizer
        .normalize(link.as_bytes())
        .unwrap()
        .remove(0);
    let mut engine = pinned_engine(&root, &trusted_binary());
    let address = start_local_proxy(&mut engine, &profile);
    let _proxy = request_tls(address);
    check_firefox_peer(peer);
    engine.stop().unwrap();
}

fn assert_firefox_client_hello(mut stream: TcpStream) {
    stream.set_nonblocking(false).unwrap();
    tune_stream(&stream);
    let mut record = [0; 5];
    stream.read_exact(&mut record).unwrap();
    assert_eq!(record[0], 22, "expected TLS handshake record");
    let mut hello = vec![0; usize::from(u16::from_be_bytes([record[3], record[4]]))];
    stream.read_exact(&mut hello).unwrap();
    assert_eq!(hello[0], 1, "expected ClientHello");
    let suites = 41 + usize::from(hello[38]);
    assert_eq!(&hello[suites..suites + 6], &[0x13, 1, 0x13, 3, 0x13, 2]);
}

fn wireguard_client(amnezia: bool, endpoint: SocketAddr) -> ProxyProfile {
    let obfs = if amnezia {
        "Jc = 2\nJmin = 12\nJmax = 34\nS1 = 12\nS2 = 13\nH1 = 101\nH2 = 201\nH3 = 301\nH4 = 401\nI2 =\nI3 = \nI4 =\nI5 =\n"
    } else {
        ""
    };
    let input = format!(
        "[Interface]\nPrivateKey = {WG_CLIENT_PRIVATE}\nAddress = 10.77.0.2/32\nDNS = 10.77.0.1\n{obfs}[Peer]\nPublicKey = {WG_SERVER_PUBLIC}\nAllowedIPs = 0.0.0.0/0\nEndpoint = {endpoint}\n"
    );
    let profile = SubscriptionNormalizer
        .normalize(input.as_bytes())
        .unwrap()
        .remove(0);
    assert_eq!(
        profile.protocol.name(),
        if amnezia { "AmneziaWG" } else { "WireGuard" }
    );
    profile
}

fn duplicate_key(profile: &ProxyProfile) -> ProxyProfile {
    let mut duplicate = profile.clone();
    duplicate.profile_uuid = "same-wireguard-key".to_owned();
    let ProxyProtocol::Native(native) = &mut duplicate.protocol else {
        panic!("expected WireGuard");
    };
    let mut value: Value = serde_json::from_str(native.settings.expose()).unwrap();
    let mut equivalent = [42; 32];
    equivalent[0] ^= 1;
    value["protocol"]["private_key"] = json!(STANDARD.encode(equivalent));
    native.settings = Secret::new(value.to_string());
    duplicate
}

fn check_duplicate(
    proxy: &BlazeCoreProcess,
    duplicate: &ProxyProfile,
    profile: &ProxyProfile,
    cancel: &Cancellation,
    url: &str,
) {
    assert_eq!(
        proxy.probe_tunnel_at(
            duplicate,
            vpn_application::client::ProbeContext {
                active: Some(profile),
                reuse_active_proxy: true
            },
            cancel,
            url
        ),
        Err(ClientError::DisconnectFirst)
    );
}

fn probe_active(
    proxy: &BlazeCoreProcess,
    profile: &ProxyProfile,
    cancel: &Cancellation,
    url: &str,
) {
    proxy
        .probe_tunnel_at(
            profile,
            vpn_application::client::ProbeContext {
                active: Some(profile),
                reuse_active_proxy: true,
            },
            cancel,
            url,
        )
        .unwrap();
}

fn probe_inactive(
    proxy: &BlazeCoreProcess,
    profile: &ProxyProfile,
    cancel: &Cancellation,
    url: &str,
) {
    proxy
        .probe_tunnel_at(
            profile,
            vpn_application::client::ProbeContext {
                active: None,
                reuse_active_proxy: false,
            },
            cancel,
            url,
        )
        .unwrap();
}

fn wireguard_document(endpoint: SocketAddr, protocol: Value) -> Value {
    json!({
        "version": 1,
        "inbounds": {"wireguard": {"listen": endpoint.to_string(), "protocol": protocol, "routing": "main"}},
        "routing": {"main": {
            "rules": [{"match": "127.0.0.1/32", "action": {"type": "route", "target": "direct"}}],
            "default": {"type": "reject"}
        }}
    })
}

fn native_protocols() -> [Value; 16] {
    [
        json!({"type":"http","http_version":"h2"}),
        json!({"type":"socks"}),
        json!({"type":"vless","user_id":ID,"udp_enabled":false}),
        json!({"type":"vmess","user_id":ID,"cipher":"aes-128-gcm","udp_enabled":false}),
        json!({"type":"trojan","password":"fixture"}),
        json!({"type":"shadowsocks","cipher":"aes-128-gcm","password":"fixture","udp_enabled":true}),
        json!({"type":"snell","cipher":"aes-128-gcm","password":"fixture"}),
        json!({"type":"hysteria2","password":"fixture","hopping":{"ports":"443,9000-9002"}}),
        json!({"type":"tuic","uuid":ID,"password":"fixture"}),
        json!({"type":"tls","protocol":{"type":"anytls","password":"fixture"}}),
        json!({"type":"tls","alpn_protocols":["h2"],"protocol":{"type":"naiveproxy","username":"fixture","password":"fixture"}}),
        json!({"type":"portforward"}),
        json!({"type":"ws","matching_path":"/fixture","protocol":{"type":"socks"}}),
        json!({"type":"shadowtls","password":"fixture","sni_hostname":"fixture.example","protocol":{"type":"socks"}}),
        json!({"type":"sudoku_mask","password":"fixture","protocol":{"type":"socks"}}),
        json!({"type":"xhttp","mode":"packet-up","uplink_http_method":"GET","path":"/fixture","protocol":{"type":"vless","user_id":ID}}),
    ]
}

fn check_firefox_peer(peer: TcpListener) {
    peer.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match peer.accept() {
            Ok((stream, _)) => {
                assert_firefox_client_hello(stream);
                break;
            }
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("outbound TLS peer was not reached: {error}"),
        }
    }
}

fn wait_for_request(remote: &TcpListener, deadline: Instant) -> TcpStream {
    loop {
        match remote.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("probe never reached the HTTP target: {error}"),
        }
    }
}
type FingerprintCase = (&'static str, &'static str, &'static str, &'static str);
fn fingerprints() -> [FingerprintCase; 6] {
    [
        ("tls", "", "firefox", "firefox-148"),
        ("tls", "", "chrome", "hellochrome_155"),
        ("tls", "", "hellochrome_115_pq", "hellochrome_115_pq"),
        ("tls", "", "hellochrome_120_pq", "hellochrome_120_pq"),
        ("tls", "", "safari", "hellosafari_26_3"),
        (
            "reality",
            "&pbk=KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio&sid=abcd",
            "hellofirefox_120",
            "firefox-120",
        ),
    ]
}

fn request_tls(address: SocketAddr) -> TcpStream {
    let mut proxy = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
    tune_stream(&proxy);
    proxy.write_all(&[5, 1, 0]).unwrap();
    let mut method = [0; 2];
    proxy.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    proxy.write_all(&[5, 1, 0, 1, 192, 0, 2, 1, 0, 80]).unwrap();
    proxy
}
