use super::*;

#[derive(Default)]
pub(super) struct Capture {
    pub(super) exports: BTreeMap<String, Vec<u8>>,
    pub(super) verifications: BTreeSet<String>,
    pub(super) served_subscription: bool,
    pub(super) device_id: Option<String>,
}

pub(super) fn collect(listener: &TcpListener, child: &mut Child) -> Capture {
    let mut capture = Capture::default();
    let deadline = Instant::now() + TEST_TIMEOUT;
    loop {
        assert!(
            Instant::now() < deadline,
            "backend telemetry subprocess timed out"
        );
        match listener.accept() {
            Ok((stream, _)) => capture.serve(stream),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if let Some(status) = child.try_wait().expect("check backend subprocess") {
                    assert!(status.success(), "backend subprocess failed: {status}");
                    return capture;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept local HTTP request: {error}"),
        }
    }
}

impl Capture {
    fn serve(&mut self, mut stream: TcpStream) {
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(SOCKET_TIMEOUT)).unwrap();
        stream.set_write_timeout(Some(SOCKET_TIMEOUT)).unwrap();
        let request = read_request(&stream);
        if request.method == "GET" {
            self.subscription(&mut stream, request);
        } else {
            assert_eq!(request.method, "POST");
            check_export_request(&request);
            assert_eq!(request.headers["content-type"], OTLP_CONTENT_TYPE);
            if request.body.is_empty() {
                self.serve_verification(&mut stream, request.path);
                return;
            }
            self.exports
                .entry(request.path)
                .or_default()
                .extend(request.body);
            respond(&mut stream, OTLP_CONTENT_TYPE, &[]);
        }
    }

    fn subscription(&mut self, stream: &mut TcpStream, request: HttpRequest) {
        assert_eq!(
            request.path,
            format!("/subscription?key={SUBSCRIPTION_TOKEN}")
        );
        self.device_id = request.headers.get("x-hwid").cloned();
        self.served_subscription = true;
        let body =
            format!("socks5://synthetic-user:{PROFILE_TOKEN}@127.0.0.1:19002#{PROFILE_TITLE}\n");
        respond(stream, "text/plain", body.as_bytes());
    }

    fn serve_verification(&mut self, stream: &mut TcpStream, path: String) {
        assert!(path.ends_with("/v1/logs"));
        if path == "/reject/v1/logs" {
            respond(stream, "text/html", b"<html>not an OTLP collector</html>");
        } else {
            respond(stream, OTLP_CONTENT_TYPE, &[]);
        }
        self.verifications.insert(path);
    }
}

fn check_export_request(request: &HttpRequest) {
    let (prefix, signal) = request.path.rsplit_once("/v1/").expect("OTLP signal path");
    assert!(matches!(signal, "traces" | "metrics" | "logs"));
    let authorization = request.headers.get("authorization");
    if prefix == "/sdk" {
        assert_eq!(request.headers["x-sdk-fixture"], "inherited");
        assert_eq!(authorization.unwrap(), &format!("Bearer {SDK_BEARER}"));
        return;
    }
    assert!(!request.headers.contains_key("x-sdk-fixture"));
    let expected = match prefix {
        "/manual" => Some(OTLP_BEARER),
        "/operator" => Some(OPERATOR_BEARER),
        "/other" | "/reject" => None,
        _ => panic!("unexpected OTLP endpoint prefix"),
    };
    assert_eq!(
        authorization,
        expected.map(|token| format!("Bearer {token}")).as_ref()
    );
}

struct HttpRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_request(stream: &TcpStream) -> HttpRequest {
    let mut stream = BufReader::new(stream);
    let line = read_line(&mut stream);
    let mut fields = line.split_ascii_whitespace();
    let method = fields.next().expect("HTTP method").into();
    let path = fields.next().expect("HTTP path").into();
    let headers = read_headers(&mut stream);
    let length: usize = headers
        .get("content-length")
        .map_or(0, |value| value.parse().unwrap());
    assert!(length <= 256 * 1024, "fixture request body too large");
    let mut body = vec![0; length];
    stream.read_exact(&mut body).expect("read HTTP body");
    HttpRequest {
        method,
        path,
        headers,
        body,
    }
}

fn read_headers(stream: &mut impl BufRead) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    for _ in 0..64 {
        let line = read_line(stream);
        if line.is_empty() {
            return headers;
        }
        let (name, value) = line.split_once(':').expect("HTTP header pair");
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    panic!("fixture received too many HTTP headers");
}

fn read_line(stream: &mut impl BufRead) -> String {
    let mut line = String::new();
    stream
        .take(4096)
        .read_line(&mut line)
        .expect("read HTTP line");
    assert!(line.ends_with("\r\n"), "incomplete HTTP line");
    line.truncate(line.len() - 2);
    line
}

fn respond(stream: &mut TcpStream, media_type: &str, body: &[u8]) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {media_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
    stream.write_all(body).expect("write HTTP response");
}

pub(super) fn expect_bytes(payload: &[u8], value: &str) {
    assert!(contains_bytes(payload, value), "OTLP payload lacks {value}");
}

pub(super) fn contains_bytes(payload: &[u8], value: &str) -> bool {
    payload
        .windows(value.len())
        .any(|window| window == value.as_bytes())
}
