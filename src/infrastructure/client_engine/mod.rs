use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
#[cfg(not(target_os = "android"))]
use vpn_application::client::ProbeContext;
use vpn_application::client::RoutedProfile;
use vpn_application::client::{Cancellation, ClientEnginePort, EngineRuntime, RunningConnection};
use vpn_domain::client::{ClientError, ConnectionMode, ProxyProfile};
#[cfg(not(target_os = "android"))]
use vpn_domain::routing::RoutingProfile;
#[cfg(windows)]
use wait_timeout::ChildExt;
use zeroize::Zeroizing;

#[cfg(any(target_os = "android", test))]
mod android_profile;
#[cfg(any(target_os = "ios", target_os = "macos", test))]
mod apple_tunnel;
mod config;
#[cfg(target_os = "android")]
pub(crate) use config::network_candidates;
mod graph;
mod least_ping;
#[cfg(target_os = "linux")]
mod linux_tunnel;
#[cfg(any(windows, target_os = "linux"))]
mod live;
#[cfg(any(target_os = "linux", windows))]
mod managed_tunnel;
mod private;
pub(crate) mod probe_listener;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub(crate) mod probe_session;
pub(crate) mod profile_probe;
mod routing;
#[cfg(any(windows, target_os = "linux", target_os = "android"))]
pub(crate) mod runtime_edit;
mod runtime_process;
#[cfg(windows)]
mod system_proxy;
mod vless_encryption;
#[cfg(windows)]
mod windows_tunnel;

#[cfg(target_os = "android")]
pub(crate) use least_ping::RuntimeControl;
pub use least_ping::{
    Monitor as ObservatoryMonitor, Prepared as PreparedObservatory, SelectorControl,
    SelectorControlFuture,
};
#[cfg(windows)]
pub use system_proxy::{recover_system_proxy, run_system_proxy_guard};

use self::runtime_process::RuntimeProcess;

#[cfg(target_os = "android")]
pub use android_profile::validate_android_profile;
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub use apple_tunnel::render_apple_tunnel;
#[cfg(target_os = "android")]
pub use config::{render_android_routed, render_android_tunnel, render_android_tunnel_document};

#[cfg(all(
    target_os = "android",
    feature = "android-acceptance",
    debug_assertions
))]
pub fn render_stored_tunnel(
    directory: PathBuf,
    protection: crate::android::AndroidProtection,
) -> Result<String, ClientError> {
    use crate::client_store::SealedCatalogStore;
    use vpn_application::client::StateStorePort;

    let store = SealedCatalogStore::with_protection(directory, Box::new(protection))?;
    let catalog = store.load()?.ok_or(ClientError::StorageCorrupt)?;
    let [entry] = catalog.profiles.as_slice() else {
        return Err(ClientError::InvalidInput);
    };
    validate_android_profile(&entry.profile, true)?;
    // Offline validation only. The core never starts or acquires this descriptor.
    render_android_tunnel(&entry.profile, 42, 1080)
}

pub fn validate_profile(profile: &ProxyProfile) -> Result<(), ClientError> {
    config::validate(profile)
}

#[cfg(all(test, windows))]
mod import_tests;
#[cfg(test)]
mod xhttp_tests;

pub const APPROVED_ENGINE_SHA256: &str =
    "9D540E24449893EEA44814AA28B330D24C82E29323CB913022CBB1E9869C61CB";
pub const APPROVED_ENGINE_VERSION: &str = "0.38";
pub const APPROVED_ENGINE_REVISION: &str = "ba4c00b28cede2f6716fedc6023b4158bd73060a";

#[derive(Clone)]
pub struct TrustedEngineSpec {
    pub source_path: PathBuf,
    pub expected_sha256: String,
    pub expected_version: String,
}

#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct ProbeState {
    pending_probe: Option<probe_listener::ProbeListener>,
    endpoint: Option<probe_listener::ProbeEndpoint>,
    pending_observer: Option<least_ping::Prepared>,
    observer: Option<least_ping::Monitor>,
}

pub struct BlazeCoreProcess {
    spec: TrustedEngineSpec,
    #[cfg(windows)]
    proxy_channels: bool,
    data_directory: PathBuf,
    child: Option<RuntimeProcess>,
    private_directory: Option<private::PrivateDirectory>,
    connection: Option<RunningConnection>,
    port_override: u16,
    #[cfg(any(windows, target_os = "linux"))]
    live: Option<live::Session>,
    #[cfg(any(windows, target_os = "linux"))]
    probe_pool: probe_session::Pool,
    #[cfg(any(windows, target_os = "linux"))]
    probe_host: Option<std::sync::Arc<std::sync::Mutex<Option<Self>>>>,
    #[cfg(not(target_os = "android"))]
    probes: ProbeState,
    #[cfg(windows)]
    system_proxy: Option<system_proxy::SystemProxyGuard>,
}

mod lifecycle;
mod startup;

impl BlazeCoreProcess {
    pub fn new(spec: TrustedEngineSpec, data_directory: PathBuf, port_override: u16) -> Self {
        Self {
            spec,
            #[cfg(windows)]
            proxy_channels: false,
            data_directory,
            child: None,
            private_directory: None,
            connection: None,
            port_override,
            #[cfg(any(windows, target_os = "linux"))]
            live: None,
            #[cfg(any(windows, target_os = "linux"))]
            probe_pool: Default::default(),
            #[cfg(any(windows, target_os = "linux"))]
            probe_host: None,
            #[cfg(not(target_os = "android"))]
            probes: ProbeState::default(),
            #[cfg(windows)]
            system_proxy: None,
        }
    }

    #[cfg(windows)]
    pub fn with_proxy_channels(mut self) -> Self {
        self.proxy_channels = true;
        self
    }

    fn proxy_spec(&self) -> TrustedEngineSpec {
        #[cfg(windows)]
        if self.proxy_channels
            && let Some(spec) = crate::core_channels::selected_proxy(&self.data_directory)
        {
            return spec;
        }
        self.spec.clone()
    }
}

impl ClientEnginePort for BlazeCoreProcess {
    #[cfg(not(target_os = "android"))]
    fn prepare_profile_probe(
        &self,
        profile: &ProxyProfile,
        vpn_application::client::ProbeContext {
            active,
            reuse_active_proxy,
        }: vpn_application::client::ProbeContext<'_>,
        settings: &vpn_domain::client::ProbeSettings,
        routing: Option<RoutingProfile>,
    ) -> Result<vpn_application::client::OwnedProbeTask, ClientError> {
        let mut context = Self::new(self.proxy_spec(), self.data_directory.clone(), 0);
        #[cfg(any(windows, target_os = "linux"))]
        self.share_probes(&mut context)?;
        context.connection = self.connection;
        context.probes.endpoint = self.probes.endpoint.clone();
        let profile = profile.clone();
        let active = active.cloned();
        let settings = settings.clone();
        Ok(Box::new(move |cancel| {
            context.probe_tunnel_with_settings(
                RoutedProfile::new(&profile, routing.as_ref()),
                ProbeContext {
                    active: active.as_ref(),
                    reuse_active_proxy,
                },
                &settings,
                cancel,
            )
        }))
    }
    fn capabilities(&self) -> vpn_application::session::ModeCapabilities {
        vpn_application::session::ModeCapabilities {
            local_proxy: true,
            local_http_proxy: true,
            system_proxy: cfg!(windows),
            tun: cfg!(any(target_os = "linux", windows)),
        }
    }

    fn validate_network(
        &self,
        profiles: &[ProxyProfile],
        policy: Option<&vpn_domain::routing::RoutingInput>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        for text in config::network_candidates(profiles, policy)? {
            self.prepare_using(&self.proxy_spec(), text.as_bytes(), cancel)?;
        }
        Ok(())
    }

    fn validate_profile(&self, profile: &ProxyProfile) -> Result<(), ClientError> {
        validate_profile(profile)
    }

    #[cfg(not(target_os = "android"))]
    fn supports_tunnel_probe(&self) -> bool {
        true
    }

    #[cfg(not(target_os = "android"))]
    fn supports_icmp_probe(&self) -> bool {
        cfg!(any(windows, target_os = "linux"))
            || self
                .probes
                .endpoint
                .as_ref()
                .is_some_and(probe_listener::ProbeEndpoint::supports_icmp)
    }

    #[cfg(not(target_os = "android"))]
    fn supports_active_icmp_probe(&self) -> bool {
        self.probes
            .endpoint
            .as_ref()
            .is_some_and(probe_listener::ProbeEndpoint::supports_icmp)
    }

    #[cfg(not(target_os = "android"))]
    fn supports_active_tunnel_probe(&self) -> bool {
        cfg!(any(windows, target_os = "linux")) || self.probes.endpoint.is_some()
    }

    #[cfg(not(target_os = "android"))]
    fn probe_tunnel(
        &self,
        profile: &ProxyProfile,
        context: ProbeContext<'_>,
        settings: &vpn_domain::client::ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        self.probe_tunnel_with_settings(
            RoutedProfile::new(profile, None),
            context,
            settings,
            cancel,
        )
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn try_update(
        &mut self,
        old: vpn_application::client::RoutedProfile<'_>,
        new: vpn_application::client::RoutedProfile<'_>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), vpn_application::session::RuntimeUpdateError> {
        use vpn_application::session::RuntimeUpdateError as Failure;
        let session = self.live.as_mut().ok_or(Failure::Unsupported)?;
        let ingress = lifecycle::update_ingress(self.connection, session.preserves_tun)?;
        let changes = live::edits(old, new, ingress, self.probes.endpoint.is_some())
            .ok_or(Failure::Unsupported)?;
        let control = session.clone();
        least_ping::Monitor::update(
            &mut self.probes.observer,
            old.profile,
            new.profile,
            || Ok(std::sync::Arc::new(control)),
            || session.update(changes, policy),
        )
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn anti_dpi_failures(&self) -> Option<u64> {
        self.live.as_ref()?.request_json("GET", "/v1/runtime", "")?["anti_dpi_failures"].as_u64()
    }

    fn supports_routing(&self, mode: ConnectionMode) -> bool {
        self.capabilities().supports(mode)
    }

    fn start(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.start_with_routing(
            mode,
            vpn_application::client::RoutedProfile::new(profile, None),
            local_port,
            cancel,
        )
    }

    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        routed: RoutedProfile<'_>,
        local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if self.child.is_some() {
            return Err(ClientError::DisconnectFirst);
        }
        if mode == ConnectionMode::Tun {
            return self.start_tunnel(routed, cancel);
        }
        if mode != ConnectionMode::LocalProxy
            && !(cfg!(windows) && mode == ConnectionMode::SystemProxy)
        {
            return Err(ClientError::UnsupportedMode);
        }
        let address = self.start_proxy(routed, local_port, cancel)?;
        #[cfg(windows)]
        if mode == ConnectionMode::SystemProxy {
            self.enable_system_proxy(address, cancel)?;
        }
        #[cfg(not(windows))]
        let _ = address;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        self.stop_helpers()?;
        if let Some(child) = self.child.as_mut() {
            child.stop()?;
        }
        self.child = None;
        self.connection = None;
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.live = None;
        }
        self.private_directory = None;
        Ok(())
    }

    fn poll(&mut self) -> Result<EngineRuntime, ClientError> {
        self.check_helpers()?;
        let Some(child) = self.child.as_mut() else {
            return Ok(EngineRuntime::Stopped);
        };
        if !child.is_running().map_err(|_| ClientError::EngineStopped)? {
            self.stop()?;
            return Ok(EngineRuntime::Stopped);
        }
        self.connection
            .map(EngineRuntime::Running)
            .ok_or(ClientError::EngineReadiness)
    }
}

impl Drop for BlazeCoreProcess {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

mod process;
use process::*;
