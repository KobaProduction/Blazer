mod probe_switch;
use std::net::UdpSocket;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use vpn_application::client::{CancellationSignal, ClientNormalizerPort};
use vpn_domain::client::{ProxyProtocol, Secret};
use vpn_domain::routing::{DnsPolicy, RouteAction, RouteRule, RouteTarget, RoutingInput};

use super::*;
use crate::client_normalize::SubscriptionNormalizer;

const ID: &str = "a5c41b77-fc31-4ab0-a275-1c67aa9aab31";
const HOST_HEADER: &str = "loopback.example.test";
const WS_PATH: &str = "/format-import";
const WG_CLIENT_PRIVATE: &str = "KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=";
const WG_CLIENT_PUBLIC: &str = "B6r/Pp/BZydVRPTDpqF82Dfy7G54zYpXsePfs8wDWnY=";
const WG_SERVER_PRIVATE: &str = "KSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSkpKSk=";
const WG_SERVER_PUBLIC: &str = "F9firNML9eGdhhroCYjRf66PZi9dgLAFP2zHPNqx0mQ=";

mod protocols;

pub(super) struct FixtureRoot(pub(super) PathBuf);

impl FixtureRoot {
    pub(super) fn new() -> Self {
        let path = std::env::temp_dir().join(format!("vpn-import-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).expect("create unique fixture directory");
        Self(path)
    }
}

impl Drop for FixtureRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir(self.0.join("runtime"));
        let _ = fs::remove_dir(&self.0);
    }
}

struct OwnedChild(Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = stop_child(&mut self.0);
    }
}

pub(super) fn trusted_binary() -> PathBuf {
    let path = std::env::var_os("BLAZER_TEST_BLAZECORE_EXE")
        .map(PathBuf::from)
        .expect("set BLAZER_TEST_BLAZECORE_EXE to the approved Windows BlazeCore executable");
    assert!(
        path.is_absolute(),
        "fixture must use an absolute engine path"
    );
    assert_eq!(file_sha256(&path), Ok(APPROVED_ENGINE_SHA256.to_owned()));
    path
}

mod routing_checks;

fn management_engine() -> (FixtureRoot, BlazeCoreProcess) {
    let path = PathBuf::from(std::env::var_os("BLAZER_DEV_CORE").expect("debug core path"));
    let root = FixtureRoot::new();
    let engine = BlazeCoreProcess::new(
        TrustedEngineSpec {
            expected_sha256: std::env::var("BLAZER_DEV_CORE_HASH").unwrap(),
            expected_version: std::env::var("BLAZER_DEV_CORE_VERSION").unwrap(),
            source_path: path,
        },
        root.0.clone(),
        0,
    );
    (root, engine)
}

mod live_updates;

pub(super) fn cancellation() -> Cancellation {
    Cancellation::new(Arc::new(CancellationSignal::default()), 1)
}

fn pinned_engine(root: &FixtureRoot, binary: &Path) -> BlazeCoreProcess {
    BlazeCoreProcess::new(
        TrustedEngineSpec {
            source_path: binary.to_owned(),
            expected_sha256: APPROVED_ENGINE_SHA256.into(),
            expected_version: APPROVED_ENGINE_VERSION.into(),
        },
        root.0.clone(),
        0,
    )
}
fn start_local_proxy(engine: &mut BlazeCoreProcess, profile: &ProxyProfile) -> SocketAddr {
    engine
        .start(ConnectionMode::LocalProxy, profile, 0, &cancellation())
        .unwrap();
    let EngineRuntime::Running(RunningConnection::LocalProxy(address)) = engine.poll().unwrap()
    else {
        panic!("expected running local proxy");
    };
    address
}
use win_custody::{
    ObjectSecurityDescriptor, OwnedSid, SecurityDescriptor, current_user_sid_string,
};

const SYSTEM_SID: &str = "S-1-5-18";
const FILE_ALL_ACCESS: u32 = 0x001f_01ff;
const OBJECT_AND_CONTAINER_INHERIT: u8 = 0x03;
const INHERITED: u8 = 0x10;
#[test]
fn runtime_acl_excludes_parent_grants_from_the_directory_and_profile() {
    let root = FixtureRoot::new();
    let user_sid = current_user_sid_string().unwrap();
    let parent = format!("D:P(A;OICI;FA;;;{user_sid})(A;OICI;FA;;;SY)(A;OICI;FR;;;WD)");
    SecurityDescriptor::from_sddl(&parent)
        .unwrap()
        .apply_to_tree(&root.0, true)
        .unwrap();

    let runtime = private::PrivateDirectory::create(&root.0).unwrap();
    let profile = runtime.0.join("profile.json");
    fs::write(&profile, "synthetic fixture").unwrap();
    let user = OwnedSid::from_string(&user_sid).unwrap();
    let system = OwnedSid::from_string(SYSTEM_SID).unwrap();
    let expected_count = if user_sid == SYSTEM_SID { 1 } else { 2 };
    for (path, flags) in [
        (&runtime.0, OBJECT_AND_CONTAINER_INHERIT),
        (&profile, INHERITED),
    ] {
        check_acl(path, flags, &user, &system, expected_count);
    }
}
fn check_acl(path: &Path, flags: u8, user: &OwnedSid, system: &OwnedSid, expected_count: usize) {
    let descriptor = ObjectSecurityDescriptor::query_file(path).unwrap();
    let acl = descriptor.dacl().unwrap();
    assert_eq!(acl.len(), expected_count);
    assert!(acl.allowed_aces().any(|ace| ace.trustee_matches(user)));
    assert!(acl.allowed_aces().any(|ace| ace.trustee_matches(system)));
    assert!(acl.allowed_aces().all(|ace| {
        ace.mask() == FILE_ALL_ACCESS
            && ace.flags() & (OBJECT_AND_CONTAINER_INHERIT | INHERITED) == flags
    }));
}
#[test]
fn timed_process_wait_remains_cancelable() {
    let directory = FixtureRoot::new();
    let mut child = start_ping(&directory);
    let signal = Arc::new(CancellationSignal::default());
    let cancel = Cancellation::new(signal.clone(), 1);
    let started = Instant::now();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(80));
            signal.cancel(1);
        });
        wait_child(&mut child.0, &cancel, ClientError::EngineInvalid)
    });
    assert_eq!(result, Err(ClientError::Cancelled));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(child.0.try_wait().unwrap().is_some());
}
fn start_ping(directory: &FixtureRoot) -> OwnedChild {
    let ping = PathBuf::from(std::env::var_os("SystemRoot").expect("Windows system directory"))
        .join("System32")
        .join("PING.EXE");
    OwnedChild(
        engine_command(&ping, &directory.0)
            .args(["-n", "15", "127.0.0.1"])
            .spawn()
            .expect("start hidden loopback fixture"),
    )
}
fn check(binary: &Path, directory: &Path, file: &Path) {
    let mut command = engine_command(binary, directory);
    command.arg("check").arg(file);
    run_bounded(command, &cancellation(), ClientError::EngineInvalid)
        .expect("pinned BlazeCore validates rendered fixture");
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn approved_blazecore_checks_imported_protocol_and_transport_mappings() {
    let binary = trusted_binary();
    let input = protocol_matrix();
    let profiles = SubscriptionNormalizer
        .normalize(&serde_json::to_vec(&input).unwrap())
        .expect("normalize mapped protocol/transport fixtures");
    assert_eq!(profiles.len(), 13);
    let root = FixtureRoot::new();
    let directory = private::PrivateDirectory::create(&root.0).expect("private check directory");
    let file = directory.0.join("profile.json");
    for (profile, port) in profiles.iter().zip(40_000..) {
        let bytes = config::render(profile, port, None).expect("render normalized profile");
        fs::write(&file, bytes).expect("write synthetic configuration");
        check(&binary, &directory.0, &file);
    }
}
fn protocol_matrix() -> Value {
    let key = URL_SAFE_NO_PAD.encode([42; 32]);

    let mut input = json!([
            "socks5://fixture-user:fixture-password@[::1]:1080",
            "https://fixture-user:fixture-password@127.0.0.1:18443?sni=localhost&alpn=http%2F1.1",
            format!("vless://{ID}@127.0.0.1:1443?type=raw"),
    xray_vless(),sing_box_vless(&key),super::xhttp_tests::xray_outbound(),
            {"protocol":"vmess","settings":{"address":"localhost","port":4443,"id":ID},
             "streamSettings":{"method":"websocket","wsSettings":{"path":WS_PATH,"host":HOST_HEADER},
             "security":"tls","tlsSettings":{"serverName":"localhost"}}},
            {"type":"trojan","server":"localhost","server_port":5443,"password":"fixture-password",
             "tls":{"enabled":true,"server_name":"localhost"}},
            format!("vless://{ID}@localhost:6443?type=xhttp&security=tls&alpn=h3&path=%2Fproxy&mode=stream-one"),
            format!("vless://{ID}@localhost:6444?type=xhttp&security=reality&pbk={key}&sni=localhost&mode=auto&fp=firefox-120"),
    ]);
    input.as_array_mut().unwrap().extend(shadowsocks_clients());
    input
}
fn xray_vless() -> Value {
    json!(        {"protocol":"vless","settings":{"address":"localhost","port":2443,"id":ID,
         "flow":"xtls-rprx-vision","encryption":"none"},"streamSettings":{
         "method":"raw","rawSettings":{"header":{"type":"none"}},"security":"tls",
         "tlsSettings":{"serverName":"localhost","fingerprint":"firefox"}}})
}
fn sing_box_vless(key: &str) -> Value {
    json!(        {"type":"vless","server":"localhost","server_port":3443,"uuid":ID,
         "flow":"xtls-rprx-vision","tls":{"enabled":true,"server_name":"localhost",
         "reality":{"enabled":true,"public_key":key,"short_id":"abcd"}}})
}
fn shadowsocks_clients() -> Vec<Value> {
    let ss_128 = STANDARD.encode([17; 16]);
    let ss_256 = STANDARD.encode([23; 32]);
    vec![
        Value::from("ss://aes-128-gcm:fixture-password@localhost:6443"),
        json!(        {"type":"shadowsocks","server":"localhost","server_port":7443,
         "method":"2022-blake3-aes-128-gcm","password":format!("{ss_128}:{ss_128}")}),
        json!(        {"type":"shadowsocks","server":"localhost","server_port":8443,
         "method":"2022-blake3-chacha20-poly1305","password":ss_256}),
    ]
}
mod transports;

fn start_loopback_server(
    binary: &Path,
    directory: &Path,
    reservation: TcpListener,
    protocol: Value,
) -> OwnedChild {
    let file = directory.join("profile.json");
    let server = loopback_document(&reservation, protocol);
    fs::write(&file, serde_json::to_vec(&server).unwrap())
        .expect("write protocol upstream fixture");
    check(binary, directory, &file);
    let mut command = engine_command(binary, directory);
    command
        .args(["--threads", "1", "--no-reload"])
        .arg(&file)
        .stdout(Stdio::piped());
    drop(reservation);
    let mut child = OwnedChild(command.spawn().expect("start approved upstream"));
    let marker = watch_readiness(child.0.stdout.take().expect("private readiness pipe")).unwrap();
    marker
        .recv_timeout(Duration::from_secs(8))
        .expect("owned upstream ready");
    child
}
fn loopback_document(reservation: &TcpListener, protocol: Value) -> Value {
    json!({
        "version": 1,
        "inbounds": {"loopback": {
            "listen": reservation.local_addr().unwrap().to_string(),
            "protocol": protocol,
            "routing": "main"
        }},
        "routing": {"main": {"rules": [], "default": {"type": "route", "target": "direct"}}}
    })
}
type EchoExchange = (&'static [u8], &'static [u8]);

fn proxy_echo(local: SocketAddr) {
    const REQUEST: &[u8; 8] = b"\x00\x98\xbb\x02\x03\x04\xa3\xff";
    const RESPONSE: &[u8; 8] = b"\xff\xa3\x04\x03\x02\xbb\x98\x00";
    proxy_echo_exchanges(local, &[(REQUEST, RESPONSE)]);
}

fn local_socks_stream(local: SocketAddr, port: [u8; 2]) -> TcpStream {
    local_socks_response(local, port, 0)
}

fn local_socks_response(local: SocketAddr, port: [u8; 2], expected: u8) -> TcpStream {
    let mut proxy = TcpStream::connect_timeout(&local, Duration::from_secs(3)).unwrap();
    tune_stream(&proxy);
    proxy.write_all(&[5, 1, 0]).unwrap();
    let mut method = [0; 2];
    proxy.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    proxy
        .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, port[0], port[1]])
        .unwrap();
    let mut reply = [0; 10];
    proxy.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..4], &[5, expected, 0, 1]);
    proxy
}

fn proxy_echo_exchanges(local: SocketAddr, exchanges: &'static [EchoExchange]) {
    let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("own echo target");
    target.set_nonblocking(true).unwrap();
    let port = target.local_addr().unwrap().port().to_be_bytes();
    let echo = std::thread::spawn(move || serve_echo(target, exchanges));
    let mut proxy = local_socks_stream(local, port);
    for &(request, response) in exchanges {
        proxy.write_all(request).unwrap();
        let mut received = vec![0; response.len()];
        proxy.read_exact(&mut received).unwrap();
        assert_eq!(received, response);
    }
    echo.join().unwrap();
}
fn serve_echo(target: TcpListener, exchanges: &[EchoExchange]) {
    let limit = Instant::now() + Duration::from_secs(8);
    loop {
        match target.accept() {
            Ok((mut peer, _)) => {
                peer.set_nonblocking(false).unwrap();
                tune_stream(&peer);
                exchange_payloads(&mut peer, exchanges);
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < limit => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("local echo was not reached: {error}"),
        }
    }
}
fn exchange_payloads(peer: &mut TcpStream, exchanges: &[EchoExchange]) {
    for &(request, response) in exchanges {
        let mut received = vec![0; request.len()];
        peer.read_exact(&mut received).unwrap();
        assert_eq!(received, request);
        peer.write_all(response).unwrap();
    }
}
fn tune_stream(stream: &TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
}
