use super::*;

fn keep_alive_endpoint(
    method: &str,
    delays: &[u64],
    body: &[u8],
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!(
        "http://{}/custom/ping?check=1",
        listener.local_addr().unwrap()
    );
    let request_line = format!("{method} /custom/ping?check=1 HTTP/1.1\r\n");
    let body = body.to_owned();
    let delays = delays.to_owned();
    let head = method == "HEAD";
    let worker = std::thread::spawn(move || serve_warm(listener, request_line, body, delays, head));
    (url, worker)
}
fn serve_warm(
    listener: TcpListener,
    request_line: String,
    body: Vec<u8>,
    delays: Vec<u64>,
    head: bool,
) {
    let stream = accept_probe(&listener);
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut stream = BufReader::new(stream);
    for delay in delays {
        read_warm_request(&mut stream, &request_line);
        std::thread::sleep(Duration::from_millis(delay));
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
            body.len()
        );
        stream.get_mut().write_all(reply.as_bytes()).unwrap();
        if !head {
            stream.get_mut().write_all(&body).unwrap();
        }
    }
}
fn read_warm_request(stream: &mut BufReader<std::net::TcpStream>, request_line: &str) {
    let mut first = String::new();
    stream.read_line(&mut first).unwrap();
    assert_eq!(
        first, request_line,
        "all attempts must reuse the warmed connection"
    );
    loop {
        let mut header = String::new();
        assert!(stream.read_line(&mut header).unwrap() > 0);
        if header == "\r\n" {
            break;
        }
    }
}
#[test]
fn configured_head_and_custom_url_reuse_the_warmed_http_connection() {
    let profile = wireguard(true);
    let (url, worker) = keep_alive_endpoint("HEAD", &[0, 0, 0], b"not-sent-for-head");
    let process = tunnel_through(&url);
    let settings = ProbeSettings {
        http_method: ProbeHttpMethod::Head,
        url,
        attempts: 2,
        warmup: true,
        ..ProbeSettings::default()
    };
    let result = probe_current(&process, &profile, &settings);
    worker.join().unwrap();
    assert!(result.is_ok(), "configured HEAD probe failed: {result:?}");
}

#[test]
fn get_consumes_success_body_and_discards_warmup_from_average() {
    let profile = wireguard(false);
    let (url, worker) = keep_alive_endpoint("GET", &[300, 10, 20], b"ready");
    let process = tunnel_through(&url);
    let settings = ProbeSettings {
        http_method: ProbeHttpMethod::Get,
        url,
        attempts: 2,
        warmup: true,
        strategy: ProbeStrategy::Average,
        ..ProbeSettings::default()
    };
    let result = probe_current(&process, &profile, &settings);
    worker.join().unwrap();
    let elapsed = result.unwrap();
    assert!(elapsed >= Duration::from_millis(10));
    assert!(
        elapsed < Duration::from_millis(100),
        "warmup must not enter the average: {elapsed:?}"
    );
}

#[test]
fn configured_timeout_applies_while_waiting_for_the_http_response() {
    let profile = wireguard(true);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/generate_204", listener.local_addr().unwrap());
    let process = tunnel_through(&url);
    let (done, release) = mpsc::channel();
    let worker = std::thread::spawn(move || stall_request(listener, release));
    let settings = ProbeSettings {
        url,
        timeout_ms: 250,
        warmup: false,
        ..ProbeSettings::default()
    };
    let started = Instant::now();
    let result = probe_current(&process, &profile, &settings);
    let _ = done.send(());
    worker.join().unwrap();
    assert_eq!(result, Err(ClientError::Timeout));
    assert!(started.elapsed() < Duration::from_secs(1));
}
fn stall_request(listener: TcpListener, release: mpsc::Receiver<()>) {
    let mut stream = accept_probe(&listener);
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut request = [0u8; 2048];
    assert!(stream.read(&mut request).unwrap() > 0);
    let _ = release.recv_timeout(Duration::from_secs(2));
}
#[test]
fn failed_warmup_aborts_without_publishing_a_latency() {
    let profile = wireguard(true);
    let (url, worker) = endpoint("503 Service Unavailable");
    let process = tunnel_through(&url);
    let settings = ProbeSettings {
        url,
        http_method: ProbeHttpMethod::Get,
        warmup: true,
        attempts: 5,
        ..ProbeSettings::default()
    };
    let result = probe_current(&process, &profile, &settings);
    worker.join().unwrap();
    assert_eq!(result, Err(ClientError::Network));
}

fn answer_head_requests(
    stream: std::net::TcpStream,
    delays: &[u64],
    close: bool,
) -> std::net::TcpStream {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut stream = BufReader::new(stream);
    for delay in delays {
        let mut first = String::new();
        assert!(stream.read_line(&mut first).unwrap() > 0);
        assert!(first.starts_with("HEAD /check HTTP/1.1\r\n"));
        loop {
            let mut header = String::new();
            assert!(stream.read_line(&mut header).unwrap() > 0);
            if header == "\r\n" {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(*delay));
        let connection = if close { "close" } else { "keep-alive" };
        stream.get_mut().write_all(format!("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: {connection}\r\n\r\n").as_bytes()).unwrap();
    }
    stream.into_inner()
}

#[test]
fn a_server_that_closes_every_connection_cannot_publish_cold_samples_as_warm() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/check", listener.local_addr().unwrap());
    let (done, release) = mpsc::channel();
    let worker = std::thread::spawn(move || force_cold_connections(listener, release));
    let settings = ProbeSettings {
        url,
        attempts: 2,
        warmup: true,
        ..ProbeSettings::default()
    };
    let process = tunnel_through(&settings.url);
    let profile = wireguard(true);
    let result = probe_current(&process, &profile, &settings);
    let _ = done.send(());
    worker.join().unwrap();
    assert_eq!(result, Err(ClientError::ProbeConnectionNotReusable));
}
fn force_cold_connections(listener: TcpListener, release: mpsc::Receiver<()>) {
    // One warm-up plus the configured count + 1 discarded cold requests.
    let mut responses = Vec::new();
    for _ in 0..4 {
        responses.push(answer_head_requests(accept_probe(&listener), &[0], true));
    }
    // Connection: close makes the client open a new connection. Keep the
    // fixture sockets alive until it has classified the final response;
    // tearing down the Windows listener here can race delivery with RST.
    let _ = release.recv_timeout(Duration::from_secs(7));
    drop(responses);
}
#[test]
fn reconnect_discards_the_new_handshake_and_rewarms_before_measuring() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/check", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        answer_head_requests(accept_probe(&listener), &[300], true);
        answer_head_requests(accept_probe(&listener), &[300, 10, 20], false);
    });
    let settings = average_settings(url);
    let process = tunnel_through(&settings.url);
    let profile = wireguard(true);
    let result = probe_current(&process, &profile, &settings);
    worker.join().unwrap();
    let elapsed = result.unwrap();
    assert!(elapsed >= Duration::from_millis(10));
    assert!(
        elapsed < Duration::from_millis(100),
        "cold reconnect entered the average: {elapsed:?}"
    );
}
fn average_settings(url: String) -> ProbeSettings {
    ProbeSettings {
        url,
        attempts: 2,
        warmup: true,
        strategy: ProbeStrategy::Average,
        ..ProbeSettings::default()
    }
}
fn probe_current(
    process: &BlazeCoreProcess,
    profile: &ProxyProfile,
    settings: &ProbeSettings,
) -> Result<Duration, ClientError> {
    process.probe_tunnel_with_settings(
        RoutedProfile::new(profile, None),
        ProbeContext {
            active: Some(profile),
            reuse_active_proxy: false,
        },
        settings,
        &cancellation(),
    )
}
