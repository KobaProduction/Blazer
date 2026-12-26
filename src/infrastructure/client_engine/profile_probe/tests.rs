use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use vpn_application::client::{CancellationSignal, ClientNormalizerPort};

use super::*;
use crate::client_engine::RunningConnection;
use crate::client_engine::TrustedEngineSpec;
use crate::client_normalize::SubscriptionNormalizer;
use vpn_domain::client::ProbeStrategy;

fn wireguard(amnezia: bool) -> ProxyProfile {
    let obfuscation = if amnezia {
        "Jc = 2\nJmin = 12\nJmax = 34\nS1 = 12\nS2 = 13\nH1 = 101\nH2 = 201\nH3 = 301\nH4 = 401\n"
    } else {
        ""
    };
    let input = format!(
        "[Interface]\nPrivateKey = KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=\nAddress = 10.77.0.2/32\n{obfuscation}[Peer]\nPublicKey = F9firNML9eGdhhroCYjRf66PZi9dgLAFP2zHPNqx0mQ=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820\n"
    );
    SubscriptionNormalizer
        .normalize(input.as_bytes())
        .unwrap()
        .remove(0)
}

#[test]
fn graph_probe_detects_wireguard_identity_shared_with_active_profile() {
    use vpn_domain::client::{GraphOutbound, GraphOutboundKind, GraphTarget, ProxyGraph};
    let member = wireguard(true);
    let mut graph = member.clone();
    graph.protocol = ProxyProtocol::Graph(Box::new(ProxyGraph {
        outbounds: vec![GraphOutbound {
            tag: "shared".into(),
            kind: GraphOutboundKind::Proxy(Box::new(member.clone())),
        }],
        groups: vec![],
        rules: vec![],
        default_target: GraphTarget::Outbound("shared".into()),
        dns: vpn_domain::routing::DnsPolicy::Automatic,
        observatory: None,
    }));
    assert!(same_wireguard_identity(&graph, &member));
    assert!(same_wireguard_identity(&member, &graph));
    assert!(same_wireguard_identity(&graph, &graph));
}

fn active_tunnel() -> BlazeCoreProcess {
    let mut process = BlazeCoreProcess::new(
        TrustedEngineSpec {
            source_path: PathBuf::from("intentionally-unavailable-test-engine"),
            expected_sha256: String::new(),
            expected_version: String::new(),
        },
        PathBuf::from("intentionally-unused-probe-directory"),
        0,
    );
    process.connection = Some(RunningConnection::Tun);
    process
}

#[test]
fn an_active_tunnel_without_a_probe_listener_never_uses_direct_http() {
    let profile = wireguard(false);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    assert_eq!(
        active_tunnel().probe_tunnel_at(
            &profile,
            vpn_application::client::ProbeContext {
                active: Some(&profile),
                reuse_active_proxy: false
            },
            &cancellation(),
            &url
        ),
        Err(ClientError::UnsupportedFeature)
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

const PASSWORD: &str = "probe-fixture-password";

fn tunnel_through(url: &str) -> BlazeCoreProcess {
    let url = url::Url::parse(url).unwrap();
    let address = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), url.port().unwrap());
    let mut process = active_tunnel();
    process.probes.endpoint =
        Some(crate::client_engine::probe_listener::ProbeEndpoint::for_test(address, PASSWORD));
    process
}

fn cancellation() -> Cancellation {
    Cancellation::new(Arc::default(), 1)
}

fn accept_probe(listener: &TcpListener) -> std::net::TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(7);
    loop {
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            stream.set_nodelay(true).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            authorize_probe(&mut stream);
            return stream;
        }
        assert!(
            Instant::now() < deadline,
            "probe never reached the authenticated SOCKS listener"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn read(stream: &mut std::net::TcpStream, size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).unwrap();
    bytes
}
fn authorize_probe(stream: &mut std::net::TcpStream) {
    let greeting = read(stream, 2);
    assert_eq!(greeting[0], 5);
    assert!(read(stream, usize::from(greeting[1])).contains(&2));
    stream.write_all(&[5, 2]).unwrap();
    let login = read(stream, 2);
    assert_eq!(login[0], 1);
    assert_eq!(read(stream, usize::from(login[1])), b"blazer-probe");
    let password_length = usize::from(read(stream, 1)[0]);
    assert_eq!(read(stream, password_length), PASSWORD.as_bytes());
    stream.write_all(&[1, 0]).unwrap();

    accept_destination(stream);
}
fn accept_destination(stream: &mut std::net::TcpStream) {
    let request = read(stream, 4);
    assert_eq!(request[..3], [5, 1, 0]);
    match request[3] {
        1 => {
            read(stream, 4);
        }
        3 => {
            let count = usize::from(read(stream, 1)[0]);
            assert_eq!(read(stream, count), b"127.0.0.1");
        }
        other => panic!("unexpected SOCKS address type: {other}"),
    }
    let port = u16::from_be_bytes(read(stream, 2).try_into().unwrap());
    assert_eq!(port, stream.local_addr().unwrap().port());
    stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).unwrap();
}

fn endpoint(status: &str) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/generate_204", listener.local_addr().unwrap());
    let reply = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let worker = std::thread::spawn(move || {
        let mut stream = accept_probe(&listener);
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut request = [0u8; 2048];
        let length = stream.read(&mut request).unwrap();
        assert!(request[..length].starts_with(b"GET /generate_204 HTTP/1.1\r\n"));
        stream.write_all(reply.as_bytes()).unwrap();
    });
    (url, worker)
}

#[test]
fn active_wireguard_and_amnezia_probe_uses_authenticated_socks_without_second_handshake() {
    for amnezia in [false, true] {
        let profile = wireguard(amnezia);
        let (url, worker) = endpoint("204 No Content");
        let process = tunnel_through(&url);
        let result = process.probe_tunnel_at(
            &profile,
            vpn_application::client::ProbeContext {
                active: Some(&profile),
                reuse_active_proxy: false,
            },
            &cancellation(),
            &url,
        );
        worker.join().unwrap();
        assert!(result.is_ok(), "active TUN probe failed: {result:?}");
        assert_eq!(process.connection, Some(RunningConnection::Tun));
        assert!(process.child.is_none(), "probe must not start an engine");
        assert!(process.private_directory.is_none());
    }
}

#[test]
fn active_tunnel_does_not_test_another_profile_through_a_nested_connection() {
    let process = active_tunnel();
    let active = wireguard(true);
    let mut other = active.clone();
    other.profile_uuid = "another-server".into();
    assert_nested_rejected(&process, &other, Some(&active));
    assert_nested_rejected(&process, &active, None);
}
fn assert_nested_rejected(
    process: &BlazeCoreProcess,
    profile: &ProxyProfile,
    active: Option<&ProxyProfile>,
) {
    assert_eq!(
        process.probe_tunnel_at(
            profile,
            vpn_application::client::ProbeContext {
                active,
                reuse_active_proxy: true
            },
            &cancellation(),
            "http://127.0.0.1:9"
        ),
        Err(ClientError::DisconnectFirst)
    );
}

#[test]
fn active_tunnel_probe_reports_http_failure_without_a_successful_ping() {
    let profile = wireguard(true);
    let (url, worker) = endpoint("503 Service Unavailable");
    let process = tunnel_through(&url);
    let result = process.probe_tunnel_at(
        &profile,
        vpn_application::client::ProbeContext {
            active: Some(&profile),
            reuse_active_proxy: true,
        },
        &cancellation(),
        &url,
    );
    worker.join().unwrap();
    assert_eq!(result, Err(ClientError::Network));
}

#[test]
fn active_tunnel_probe_can_be_cancelled_while_waiting_for_the_response() {
    let profile = wireguard(true);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("http://{}/generate_204", listener.local_addr().unwrap());
    let process = tunnel_through(&url);
    let signal = Arc::new(CancellationSignal::default());
    let cancel = Cancellation::new(Arc::clone(&signal), 1);
    let (done, release) = mpsc::channel();
    let worker = std::thread::spawn(move || cancel_after_request(listener, signal, release));
    let started = Instant::now();
    let result = probe_until_cancelled(&process, &profile, &cancel, &url);
    let _ = done.send(());
    worker.join().unwrap();
    assert_eq!(result, Err(ClientError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(2));
}
fn probe_until_cancelled(
    process: &BlazeCoreProcess,
    profile: &ProxyProfile,
    cancel: &Cancellation,
    url: &str,
) -> Result<Duration, ClientError> {
    process.probe_tunnel_at(
        profile,
        vpn_application::client::ProbeContext {
            active: Some(profile),
            reuse_active_proxy: false,
        },
        cancel,
        url,
    )
}
fn cancel_after_request(
    listener: TcpListener,
    signal: Arc<CancellationSignal>,
    release: mpsc::Receiver<()>,
) {
    let mut stream = accept_probe(&listener);
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = [0u8; 2048];
    assert!(stream.read(&mut request).unwrap() > 0);
    signal.cancel(1);
    let _ = release.recv_timeout(Duration::from_secs(2));
}
mod warmup;
