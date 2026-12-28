#![cfg(windows)]

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use client_core::{
    ClientCommand, ClientCoreOptions, ClientError, ClientEventKind, ClientHandle,
    ClientServiceOptions, ClientServices, ClientSnapshot, ComponentVersions, ConnectionMode,
    ConnectionStatus, ModeCapabilities, ProfileLatency, ProfileUnavailableReason,
    ProviderChangeKind, ProviderKey, RefreshStatus, RequestId, Secret, SubmitError,
    SubscriptionExpiry, SubscriptionRefreshMode,
};
use client_core::{
    DnsPolicy, RouteAction, RouteRule, RouteTarget, RoutingAssignment, RoutingInput,
};
use vpn_application::client::{
    Cancellation, ClientEnginePort, EngineRuntime, ProxyProfile, RunningConnection, StateStorePort,
    UuidPort,
};
use vpn_infrastructure::client_http::HttpSubscriptionSource;
use vpn_infrastructure::client_normalize::SubscriptionNormalizer;
use vpn_infrastructure::client_store::{SealedCatalogStore, UserSecretProtection};

const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);
const BACKEND_TIMEOUT: Duration = Duration::from_secs(45);
const SUBSCRIPTION_PATH: &str = "/subscription?key=synthetic-url-token";
const PROFILE_PASSWORD: &str = "synthetic-profile-password";
const ECHO_PAYLOAD: &[u8] = b"blazer\x00echo\xff";
const ENGINE_INCOMPATIBLE_XHTTP: &str = "vless://a5c41b77-fc31-4ab0-a275-1c67aa9aab31@localhost:7443?type=xhttp&security=tls&flow=xtls-rprx-vision#Engine-incompatible";
#[path = "client_runtime/background_probe.rs"]
mod background_probe;

#[path = "client_runtime/profiles.rs"]
mod profiles;

#[path = "client_runtime/subscription_details.rs"]
mod subscription_details;
use subscription_details::assert_subscription_http;

#[path = "client_runtime/http_refresh.rs"]
mod http_refresh;

#[path = "client_runtime/schedule.rs"]
mod schedule;

#[path = "client_runtime/probes.rs"]
mod probes;

#[path = "client_runtime/routing.rs"]
mod routing;

fn routing_backend(directory: &TestDirectory, engine: RoutingEngineFixture) -> TestBackend {
    let handle = ClientHandle::spawn_with_platform(
        directory.path.clone(),
        Box::new(UserSecretProtection),
        Box::new(engine),
        SubscriptionRefreshMode::Manual,
    )
    .expect("spawn backend with routing engine fixture");
    TestBackend::from_handle(handle)
}

fn save_fixture_routing(backend: &TestBackend, title: &str) -> String {
    backend
        .run(ClientCommand::SaveRoutingProfile {
            uuid: None,
            profile: RoutingInput {
                title: title.into(),
                ..RoutingInput::default()
            },
        })
        .routing
        .last_saved_profile_uuid
        .unwrap()
}

fn assign_global_routing(profile_uuid: Option<String>) -> ClientCommand {
    ClientCommand::SetRoutingAssignment {
        subscription_uuid: None,
        assignment: RoutingAssignment {
            enabled: true,
            profile_uuid,
            ignore_provider: false,
            anti_dpi_source: None,
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RoutingEngineCall {
    Start {
        profile_uuid: String,
        revision: Option<u64>,
    },
    Stop,
}

#[derive(Default)]
struct RoutingEngineFixture {
    live: bool,
    running: bool,
    calls: Arc<Mutex<Vec<RoutingEngineCall>>>,
    fail_revision: Option<u64>,
    stopped_poll_error: Option<ClientError>,
}

impl ClientEnginePort for RoutingEngineFixture {
    fn try_update(
        &mut self,
        _old: vpn_application::client::RoutedProfile<'_>,
        new: vpn_application::client::RoutedProfile<'_>,
        _: client_core::FlowPolicy,
    ) -> Result<(), vpn_application::session::RuntimeUpdateError> {
        if self.live
            && self.fail_revision.is_some()
            && self.fail_revision == new.routing.map(|p| p.revision)
        {
            self.running = false;
            return Err(vpn_application::session::RuntimeUpdateError::Unknown);
        }
        if self.running && self.live {
            Ok(())
        } else {
            Err(vpn_application::session::RuntimeUpdateError::Unsupported)
        }
    }

    fn capabilities(&self) -> ModeCapabilities {
        ModeCapabilities {
            local_proxy: true,
            ..ModeCapabilities::default()
        }
    }

    fn supports_routing(&self, mode: ConnectionMode) -> bool {
        mode == ConnectionMode::LocalProxy
    }

    fn validate_profile(&self, _: &ProxyProfile) -> Result<(), ClientError> {
        Ok(())
    }

    fn start(
        &mut self,
        mode: ConnectionMode,
        _: &ProxyProfile,
        _: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        assert_eq!(mode, ConnectionMode::LocalProxy);
        cancel.check()?;
        self.running = true;
        Ok(())
    }

    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        vpn_application::client::RoutedProfile {profile, routing}: vpn_application::client::RoutedProfile<'_>,
        port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let revision = routing.map(|routing| routing.revision);
        self.calls.lock().unwrap().push(RoutingEngineCall::Start {
            profile_uuid: profile.profile_uuid.clone(),
            revision,
        });
        if self.fail_revision.is_some() && self.fail_revision == revision {
            return Err(ClientError::EngineStart);
        }
        self.start(mode, profile, port, cancel)
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        self.calls.lock().unwrap().push(RoutingEngineCall::Stop);
        self.running = false;
        Ok(())
    }

    fn poll(&mut self) -> Result<EngineRuntime, ClientError> {
        if !self.running
            && let Some(error) = self.stopped_poll_error
        {
            return Err(error);
        }
        Ok(if self.running {
            EngineRuntime::Running(RunningConnection::LocalProxy(SocketAddr::from((
                Ipv4Addr::LOCALHOST,
                1080,
            ))))
        } else {
            EngineRuntime::Stopped
        })
    }
}

#[path = "client_runtime/tunnel.rs"]
mod tunnel;
use tunnel::{tunnel_backend, tunnel_backend_with_probe};

#[path = "client_runtime/catalog.rs"]
mod catalog;

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new() -> Self {
        let uuid = vpn_infrastructure::new_profile_uuid();
        let path = std::env::temp_dir().join(format!("blazer-e2e-{uuid}"));
        fs::create_dir(&path).expect("create isolated test directory");
        Self { path }
    }

    fn options(&self) -> ClientCoreOptions {
        ClientCoreOptions {
            data_dir: self.path.clone(),
            engine_path: self.path.join("absent-blazecore.exe"),
            ..ClientCoreOptions::default()
        }
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.join("catalog.sealed"));
        let _ = fs::remove_file(self.path.join("catalog.lock"));
        let _ = fs::remove_file(self.path.join("subscription-device-id"));
        let _ = fs::remove_dir(self.path.join("runtime"));
        let _ = fs::remove_dir(&self.path);
    }
}

struct TestBackend {
    handle: ClientHandle,
    changed: mpsc::Receiver<()>,
}

impl TestBackend {
    fn start(options: ClientCoreOptions) -> Self {
        let handle = ClientHandle::spawn(options).expect("spawn ClientHandle");
        Self::from_handle(handle)
    }

    fn from_handle(handle: ClientHandle) -> Self {
        let (notify, changed) = mpsc::sync_channel(1);
        handle.set_notifier(Arc::new(move || {
            let _ = notify.try_send(());
        }));
        let backend = Self { handle, changed };
        assert_eq!(backend.wait(None, "backend startup").last_error, None);
        backend
    }

    fn send(&self, command: ClientCommand) -> RequestId {
        self.handle.send(command).expect("backend accepted command")
    }

    fn wait(&self, request: Option<RequestId>, operation: &str) -> ClientSnapshot {
        let deadline = Instant::now() + BACKEND_TIMEOUT;
        loop {
            let snapshot = self.handle.snapshot();
            if !snapshot.busy
                && (snapshot.completed_request == request
                    || request.is_some_and(|request| {
                        snapshot
                            .probe_completions
                            .iter()
                            .any(|completion| completion.request_id == request)
                    }))
            {
                return snapshot;
            }
            self.changed
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| panic!("{operation}: {error}; last snapshot {snapshot:?}"));
        }
    }

    fn run(&self, command: ClientCommand) -> ClientSnapshot {
        let request = self.send(command);
        let snapshot = self.wait(Some(request), "backend command");
        assert_eq!(snapshot.last_error, None, "{snapshot:?}");
        assert_eq!(probe_error(&snapshot, request), None, "{snapshot:?}");
        snapshot
    }

    fn wait_for_schedule(&self, predicate: impl Fn(&ClientSnapshot) -> bool) -> ClientSnapshot {
        self.wait_for_snapshot(SOCKET_TIMEOUT, "automatic refresh", predicate)
    }

    fn wait_for_snapshot(
        &self,
        timeout: Duration,
        operation: &str,
        predicate: impl Fn(&ClientSnapshot) -> bool,
    ) -> ClientSnapshot {
        let deadline = Instant::now() + timeout;
        loop {
            let snapshot = self.handle.snapshot();
            if predicate(&snapshot) {
                return snapshot;
            }
            self.changed
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| panic!("{operation}: {error}"));
        }
    }
}

fn probe_error(snapshot: &ClientSnapshot, request: RequestId) -> Option<ClientError> {
    snapshot
        .probe_completions
        .iter()
        .find(|completion| completion.request_id == request)
        .and_then(|completion| completion.error)
}

fn subscription_profiles(spare_name: &str) -> String {
    format!(
        "socks5://127.0.0.1:19001#{spare_name}\n\
         socks5://synthetic-user:{PROFILE_PASSWORD}@127.0.0.1:19002#Primary\n"
    )
}

fn refresh(
    backend: &TestBackend,
    server: &TcpListener,
    subscription_uuid: &str,
    status: &str,
    body: &str,
) -> ClientSnapshot {
    let request = backend.send(ClientCommand::RefreshSubscription {
        subscription_uuid: subscription_uuid.into(),
    });
    serve_subscription(server, status, body);
    backend.wait(Some(request), "refresh subscription")
}

fn assert_catalog(snapshot: &ClientSnapshot, profile_uuid: &str, spare_name: &str) {
    assert_eq!(snapshot.profiles.len(), 2);
    assert!(
        snapshot
            .profiles
            .iter()
            .any(|profile| profile.name == spare_name)
    );
    assert_eq!(
        snapshot.selected_profile_uuid.as_deref(),
        Some(profile_uuid)
    );
    let profile = snapshot
        .profiles
        .iter()
        .find(|profile| profile.profile_uuid == profile_uuid)
        .expect("selected profile in catalog");
    assert_eq!(profile.name, "Primary");
}

#[path = "client_runtime/loopback.rs"]
mod loopback;
use loopback::{
    accept, assert_disconnected, assert_http_connect_echo, assert_proxy_released,
    assert_socks_echo, connect_proxy, http_start_line, loopback_listener, read_http_request,
    serve_echo, serve_http_connect, serve_subscription,
};

#[path = "client_runtime/consent.rs"]
mod consent;
#[path = "client_runtime/provider_fixtures.rs"]
mod provider_fixtures;
#[path = "client_runtime/provider_refresh.rs"]
mod provider_refresh;
use provider_fixtures::{
    assert_listener_unused, large_metadata_document, proposal_nonce, provider_add,
    provider_refresh, resolve_provider, serve_provider_response, serve_versioned_response,
};
