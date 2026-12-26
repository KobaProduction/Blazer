use super::*;

pub(super) fn loopback_listener() -> TcpListener {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind loopback");
    listener.set_nonblocking(true).unwrap();
    listener
}

pub(super) fn accept(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + SOCKET_TIMEOUT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => return blocking_stream(stream),
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("fixture accept on {:?}: {error}", listener.local_addr()),
        }
    }
}

fn blocking_stream(stream: TcpStream) -> TcpStream {
    stream.set_nonblocking(false).unwrap();
    stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
    stream
}

pub(super) fn connect(address: SocketAddr) -> TcpStream {
    blocking_stream(TcpStream::connect_timeout(&address, SOCKET_TIMEOUT).expect("connect loopback"))
}

pub(super) fn http_start_line(stream: &mut TcpStream) -> String {
    read_http_request(stream).0
}

pub(super) fn read_http_request(stream: &mut TcpStream) -> (String, Vec<String>) {
    let mut input = BufReader::new(stream).take(4096);
    let mut first = String::new();
    input.read_line(&mut first).expect("HTTP request line");
    let mut header = String::new();
    let mut headers = Vec::new();
    loop {
        header.clear();
        assert_ne!(input.read_line(&mut header).expect("HTTP header"), 0);
        if header == "\r\n" {
            return (first, headers);
        }
        headers.push(header.clone());
    }
}

pub(super) fn serve_subscription(server: &TcpListener, status: &str, body: &str) {
    let mut stream = accept(server);
    assert_eq!(
        http_start_line(&mut stream),
        format!("GET {SUBSCRIPTION_PATH} HTTP/1.1\r\n")
    );
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("HTTP subscription response");
}

pub(super) fn connect_proxy(backend: &TestBackend, profile_uuid: &str) -> SocketAddr {
    let snapshot = backend.run(ClientCommand::Connect {
        mode: ConnectionMode::LocalProxy,
    });
    assert_eq!(snapshot.connection, ConnectionStatus::Connected);
    assert_eq!(snapshot.active_mode, Some(ConnectionMode::LocalProxy));
    assert_eq!(snapshot.active_profile_uuid.as_deref(), Some(profile_uuid));
    assert!(snapshot.mode_capabilities.local_http_proxy);
    let local_proxy = snapshot.local_proxy.expect("mixed proxy endpoint");
    assert_eq!(snapshot.http_proxy.as_deref(), Some(local_proxy.as_str()));
    let endpoint: SocketAddr = local_proxy.parse().unwrap();
    assert_eq!(endpoint.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(endpoint.port(), 0);
    endpoint
}

pub(super) fn serve_echo(echo: &TcpListener) {
    let mut stream = accept(echo);
    let payload = read_exact::<{ ECHO_PAYLOAD.len() }>(&mut stream);
    assert_eq!(&payload, ECHO_PAYLOAD);
    stream.write_all(&payload).expect("write echo response");
}

pub(super) fn serve_http_connect(upstream: &TcpListener, target: SocketAddr) {
    let mut tunnel = accept(upstream);
    assert_eq!(
        http_start_line(&mut tunnel),
        format!("CONNECT {target} HTTP/1.1\r\n")
    );
    let mut echo = connect(target);
    tunnel
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .expect("confirm upstream CONNECT");
    let payload = read_exact::<{ ECHO_PAYLOAD.len() }>(&mut tunnel);
    echo.write_all(&payload).expect("relay payload to echo");
    let reply = read_exact::<{ ECHO_PAYLOAD.len() }>(&mut echo);
    tunnel.write_all(&reply).expect("relay reply to BlazeCore");
}

pub(super) fn assert_socks_echo(endpoint: SocketAddr, target: SocketAddr) {
    let mut proxy = connect(endpoint);
    proxy.write_all(&[5, 1, 0]).expect("SOCKS5 greeting");
    assert_eq!(read_exact::<2>(&mut proxy), [5, 0]);

    let mut request = vec![5, 1, 0, 1];
    request.extend(Ipv4Addr::LOCALHOST.octets());
    request.extend(target.port().to_be_bytes());
    proxy.write_all(&request).expect("SOCKS5 CONNECT");
    let [version, status, reserved, address_type] = read_exact::<4>(&mut proxy);
    assert_eq!([version, status, reserved], [5, 0, 0]);
    match address_type {
        1 => _ = read_exact::<6>(&mut proxy),
        4 => _ = read_exact::<18>(&mut proxy),
        other => panic!("unexpected SOCKS5 bound address type {other}"),
    }
    assert_echo(&mut proxy);
}

pub(super) fn assert_http_connect_echo(endpoint: SocketAddr, target: SocketAddr) {
    let mut proxy = connect(endpoint);
    write!(proxy, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n")
        .expect("local HTTP CONNECT");
    let response = http_start_line(&mut proxy);
    assert!(response.starts_with("HTTP/1.1 200 "), "{response:?}");
    assert_echo(&mut proxy);
}

fn assert_echo(proxy: &mut TcpStream) {
    proxy
        .write_all(ECHO_PAYLOAD)
        .expect("send payload via BlazeCore");
    assert_eq!(&read_exact::<{ ECHO_PAYLOAD.len() }>(proxy), ECHO_PAYLOAD);
}

fn read_exact<const N: usize>(stream: &mut TcpStream) -> [u8; N] {
    let mut buffer = [0; N];
    stream
        .read_exact(&mut buffer)
        .expect("read loopback payload");
    buffer
}

pub(super) fn assert_disconnected(snapshot: &ClientSnapshot) {
    assert_eq!(snapshot.last_error, None);
    assert_eq!(snapshot.connection, ConnectionStatus::Disconnected);
    assert!(snapshot.active_profile_uuid.is_none());
    assert!(snapshot.active_mode.is_none());
    assert!(!snapshot.cleanup_required);
    assert!(snapshot.local_proxy.is_none());
    assert!(snapshot.http_proxy.is_none());
}

pub(super) fn assert_proxy_released(data_dir: &Path, endpoint: SocketAddr) {
    let _rebound = TcpListener::bind(endpoint).expect("stopped BlazeCore released its bound port");
    let mut runtime = fs::read_dir(data_dir.join("runtime")).expect("isolated runtime directory");
    assert!(
        runtime.next().is_none(),
        "private engine files were left behind"
    );
}
