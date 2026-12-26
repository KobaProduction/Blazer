use super::*;

pub(super) fn large_metadata_document(keys: &[&str], profile: &str) -> String {
    use std::fmt::Write as _;
    let mut body = String::new();
    // The nine non-title fields alone exceed the aggregate 64 KiB budget.
    let filler = "x".repeat(7400);
    for key in keys {
        let value = if *key == "profile-title" {
            profile
        } else {
            &filler
        };
        writeln!(body, "#{key}: {value}").unwrap();
    }
    writeln!(body, "socks5://127.0.0.1:19001#{profile}").unwrap();
    body
}

pub(super) fn proposal_nonce(
    snapshot: &ClientSnapshot,
    kind: client_core::ProviderChangeKind,
) -> String {
    snapshot.provider_subscriptions[0]
        .pending
        .iter()
        .find(|entry| entry.kind == kind)
        .expect("provider proposal")
        .nonce
        .clone()
}

pub(super) fn resolve_provider(
    backend: &TestBackend,
    uuid: &str,
    nonce: &str,
    approve: bool,
) -> ClientSnapshot {
    let command = if approve {
        ClientCommand::ApproveProviderChange {
            subscription_uuid: uuid.into(),
            nonce: nonce.into(),
        }
    } else {
        ClientCommand::RejectProviderChange {
            subscription_uuid: uuid.into(),
            nonce: nonce.into(),
        }
    };
    let request = backend.send(command);
    backend.wait(Some(request), "resolve provider proposal")
}

pub(super) fn provider_add(
    backend: &TestBackend,
    server: &TcpListener,
    headers: &[(&str, &str)],
    body: &str,
) -> ClientSnapshot {
    let request = backend.send(ClientCommand::AddSubscription {
        title: "Loopback provider".into(),
        url: format!("http://{}{SUBSCRIPTION_PATH}", server.local_addr().unwrap()),
    });
    serve_provider_response(server, SUBSCRIPTION_PATH, "200 OK", headers, body);
    backend.wait(Some(request), "add provider subscription")
}

pub(super) fn provider_refresh(
    backend: &TestBackend,
    (server, path): (&TcpListener, &str),
    uuid: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> ClientSnapshot {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: uuid.into(),
    });
    serve_provider_response(server, path, "200 OK", headers, body);
    backend.wait(Some(request), "refresh provider subscription")
}

pub(super) fn assert_listener_unused(listener: &TcpListener) {
    assert!(matches!(listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock));
}

pub(super) fn serve_provider_response(
    server: &TcpListener,
    path: &str,
    status: &str,
    headers: &[(&str, &str)],
    body: &str,
) {
    serve_versioned_response((server, path), status, headers, body, None);
}

pub(super) fn serve_versioned_response(
    (server, path): (&TcpListener, &str),
    status: &str,
    headers: &[(&str, &str)],
    body: &str,
    expected_version: Option<&str>,
) -> Option<String> {
    let mut stream = accept(server);
    let (line, request_headers) = read_http_request(&mut stream);
    assert_eq!(line, format!("GET {path} HTTP/1.1\r\n"));
    let versions = request_headers.iter().filter_map(|header| {
        let (name, value) = header.split_once(':')?;
        name.eq_ignore_ascii_case("if-none-match")
            .then_some(value.trim())
    });
    assert!(versions.eq(expected_version));
    write_response(stream, status, headers, body);
    request_headers.iter().find_map(|header| {
        let (name, value) = header.split_once(':')?;
        name.eq_ignore_ascii_case("x-hwid")
            .then(|| value.trim().to_owned())
    })
}
fn write_response(mut stream: TcpStream, status: &str, headers: &[(&str, &str)], body: &str) {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nConnection: close\r\n"
    )
    .unwrap();
    if status.starts_with("304 ") {
        assert!(body.is_empty());
    } else {
        write!(stream, "Content-Length: {}\r\n", body.len()).unwrap();
    }
    for (name, value) in headers {
        write!(stream, "{name}: {value}\r\n").unwrap();
    }
    write!(stream, "\r\n{body}").unwrap();
}
