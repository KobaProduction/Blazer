use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use vpn_application::client::{Cancellation, ClientEnginePort, EngineRuntime, RunningConnection};
use vpn_domain::client::{ClientError, ConnectionMode, ProxyProfile};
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

pub fn validate_profile(profile: &ProxyProfile) -> Result<(), ClientError> {
    config::validate(profile)
}

#[cfg(all(test, windows))]
mod import_tests;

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
    pending_probe: Option<probe_listener::ProbeListener>,
    #[cfg(not(target_os = "android"))]
    probe_endpoint: Option<probe_listener::ProbeEndpoint>,
    #[cfg(not(target_os = "android"))]
    pending_observer: Option<least_ping::Prepared>,
    #[cfg(not(target_os = "android"))]
    observer: Option<least_ping::Monitor>,
    #[cfg(windows)]
    system_proxy: Option<system_proxy::SystemProxyGuard>,
}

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
            pending_probe: None,
            #[cfg(not(target_os = "android"))]
            probe_endpoint: None,
            #[cfg(not(target_os = "android"))]
            pending_observer: None,
            #[cfg(not(target_os = "android"))]
            observer: None,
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

    #[cfg(any(windows, target_os = "linux"))]
    fn prepare_profile(
        &mut self,
        profile: &ProxyProfile,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        let bundled = self.spec.clone();
        self.prepare_profile_using(&bundled, profile, document, cancel)
    }

    fn prepare_profile_using(
        &mut self,
        spec: &TrustedEngineSpec,
        profile: &ProxyProfile,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        #[cfg(not(target_os = "android"))]
        {
            let mut probe = probe_listener::ProbeListener::reserve(profile)?;
            let mut configuration: serde_json::Value =
                serde_json::from_slice(document).map_err(|_| ClientError::EngineInvalid)?;
            if let Some(listener) = &mut probe {
                if configuration["inbounds"][config::MAIN_INGRESS]["tun"].is_object() {
                    listener.enable_icmp(profile)?;
                }
                listener.decorate(&mut configuration);
            }
            #[cfg(any(windows, target_os = "linux"))]
            {
                self.live = live::Session::attach(&mut configuration, &spec.expected_version);
            }
            #[cfg(any(windows, target_os = "linux"))]
            let named = self.live.is_some();
            #[cfg(not(any(windows, target_os = "linux")))]
            let named = false;
            let observer = self.prepare_observer(profile, named, &mut configuration)?;
            let result = match self.check_probe_configuration(spec, &configuration, cancel) {
                Err(ClientError::EngineInvalid)
                    if probe
                        .as_mut()
                        .is_some_and(|listener| listener.remove_icmp(&mut configuration)) =>
                {
                    self.check_probe_configuration(spec, &configuration, cancel)
                }
                result => result,
            };
            #[cfg(any(windows, target_os = "linux"))]
            let result = if matches!(result, Err(ClientError::EngineInvalid))
                && self.live.take().is_some()
            {
                // Optional live management must not prevent ordinary startup.
                // This is config validation, not a second runtime mutation.
                live::remove_listener(&mut configuration);
                self.check_probe_configuration(spec, &configuration, cancel)
            } else {
                result
            };
            let directory = result?;
            self.pending_observer = observer;
            self.pending_probe = probe;
            Ok(directory)
        }
        #[cfg(target_os = "android")]
        {
            let _ = profile;
            self.prepare_using(spec, document, cancel)
        }
    }

    #[cfg(not(target_os = "android"))]
    fn check_probe_configuration(
        &self,
        spec: &TrustedEngineSpec,
        configuration: &serde_json::Value,
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        let document = Zeroizing::new(
            serde_json::to_vec(configuration).map_err(|_| ClientError::EngineInvalid)?,
        );
        self.prepare_using(spec, &document, cancel)
    }

    #[cfg(all(test, windows))]
    fn prepare(
        &self,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        self.prepare_using(&self.spec, document, cancel)
    }

    fn prepare_using(
        &self,
        spec: &TrustedEngineSpec,
        document: &[u8],
        cancel: &Cancellation,
    ) -> Result<private::PrivateDirectory, ClientError> {
        if !spec.source_path.is_absolute() {
            return Err(ClientError::EngineUntrusted);
        }
        let metadata = fs::metadata(&spec.source_path).map_err(|_| ClientError::EngineNotFound)?;
        if !metadata.is_file() || metadata.len() > 128 * 1024 * 1024 {
            return Err(ClientError::EngineUntrusted);
        }
        cancel.check()?;
        let mut directory = private::PrivateDirectory::create(&self.data_directory)?;
        let executable = directory.0.join(private::RUNTIME_EXECUTABLE);
        fs::copy(&spec.source_path, &executable).map_err(|_| ClientError::EngineNotFound)?;
        if file_sha256(&executable)? != spec.expected_sha256.to_ascii_uppercase() {
            return Err(ClientError::EngineUntrusted);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))
                .map_err(|_| ClientError::EngineUntrusted)?;
        }
        cancel.check()?;
        verify_version(&executable, &directory.0, &spec.expected_version, cancel)?;
        let path = directory.write_profile(document)?;
        let mut check = engine_command(&executable, &directory.0);
        check.arg("check").arg(&path);
        run_bounded(check, cancel, ClientError::EngineInvalid)?;
        Ok(directory)
    }

    #[cfg(not(target_os = "android"))]
    fn prepare_observer(
        &self,
        profile: &ProxyProfile,
        named: bool,
        configuration: &mut serde_json::Value,
    ) -> Result<Option<least_ping::Prepared>, ClientError> {
        #[cfg(any(windows, target_os = "linux"))]
        if named {
            return least_ping::Prepared::for_runtime(profile);
        }
        let _ = named;
        let observer = least_ping::Prepared::for_profile(profile)?;
        if let Some(prepared) = &observer {
            prepared.decorate(configuration)?;
        }
        Ok(observer)
    }

    #[cfg(not(target_os = "android"))]
    fn start_observer(
        &self,
        prepared: least_ping::Prepared,
        cancel: &Cancellation,
    ) -> Result<least_ping::Monitor, ClientError> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(session) = &self.live {
            return prepared.start_runtime(cancel, std::sync::Arc::new(session.clone()));
        }
        prepared.start(cancel)
    }

    fn start_config(
        &mut self,
        directory: private::PrivateDirectory,
        connection: impl Into<Option<RunningConnection>>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let connection = connection.into();
        #[cfg(target_os = "android")]
        cancel.check()?;
        #[cfg(not(target_os = "android"))]
        if let Err(error) = cancel.check() {
            self.pending_observer = None;
            self.pending_probe = None;
            return Err(error);
        }
        let profile_path = directory.0.join(private::RUNTIME_PROFILE);
        #[cfg(not(target_os = "android"))]
        let mut observer = self.pending_observer.take();
        #[cfg(not(target_os = "android"))]
        if let Some(prepared) = observer.as_mut() {
            prepared.release_ports();
        }
        #[cfg(not(target_os = "android"))]
        let probe = self
            .pending_probe
            .take()
            .map(probe_listener::ProbeListener::release);
        let (child, stdout) = RuntimeProcess::spawn(&directory.0, &profile_path)
            .map_err(|_| ClientError::EngineStart)?;
        self.child = Some(child);
        self.private_directory = Some(directory);
        let result = watch_readiness(stdout).and_then(|marker| {
            wait_until_ready(
                self.child.as_mut().ok_or(ClientError::EngineStart)?,
                connection,
                cancel,
                marker,
            )
        });
        // The pinned engine has finished loading the config and reload is disabled.
        let result = result.and_then(|()| {
            self.private_directory
                .as_mut()
                .ok_or(ClientError::EngineStart)?
                .release_profile()
        });
        if let Err(error) = result {
            self.stop()?;
            return Err(error);
        }
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(session) = self.live.as_mut() {
            session.initialize();
        }
        self.connection = connection;
        #[cfg(not(target_os = "android"))]
        {
            self.probe_endpoint = probe;
        }
        #[cfg(not(target_os = "android"))]
        if let Some(prepared) = observer {
            match self.start_observer(prepared, cancel) {
                Ok(monitor) => self.observer = Some(monitor),
                Err(error) => {
                    self.stop()?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

impl ClientEnginePort for BlazeCoreProcess {
    #[cfg(not(target_os = "android"))]
    fn prepare_profile_probe(
        &self,
        profile: &ProxyProfile,
        active: Option<&ProxyProfile>,
        reuse_active_proxy: bool,
        settings: &vpn_domain::client::ProbeSettings,
        routing: Option<RoutingProfile>,
    ) -> Result<vpn_application::client::OwnedProbeTask, ClientError> {
        let mut context = Self::new(self.proxy_spec(), self.data_directory.clone(), 0);
        #[cfg(any(windows, target_os = "linux"))]
        self.share_probes(&mut context)?;
        context.connection = self.connection;
        context.probe_endpoint = self.probe_endpoint.clone();
        let profile = profile.clone();
        let active = active.cloned();
        let settings = settings.clone();
        Ok(Box::new(move |cancel| {
            context.probe_tunnel_with_settings(
                &profile,
                active.as_ref(),
                reuse_active_proxy,
                &settings,
                routing.as_ref(),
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
                .probe_endpoint
                .as_ref()
                .is_some_and(probe_listener::ProbeEndpoint::supports_icmp)
    }

    #[cfg(not(target_os = "android"))]
    fn supports_active_icmp_probe(&self) -> bool {
        self.probe_endpoint
            .as_ref()
            .is_some_and(probe_listener::ProbeEndpoint::supports_icmp)
    }

    #[cfg(not(target_os = "android"))]
    fn supports_active_tunnel_probe(&self) -> bool {
        cfg!(any(windows, target_os = "linux")) || self.probe_endpoint.is_some()
    }

    #[cfg(not(target_os = "android"))]
    fn probe_tunnel(
        &self,
        profile: &ProxyProfile,
        active: Option<&ProxyProfile>,
        reuse_active_proxy: bool,
        settings: &vpn_domain::client::ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        self.probe_tunnel_with_settings(profile, active, reuse_active_proxy, settings, None, cancel)
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn try_update(
        &mut self,
        old: &ProxyProfile,
        new: &ProxyProfile,
        current: Option<&RoutingProfile>,
        next: Option<&RoutingProfile>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), vpn_application::session::RuntimeUpdateError> {
        use vpn_application::session::RuntimeUpdateError as Failure;
        let session = self.live.as_mut().ok_or(Failure::Unsupported)?;
        let tunnel = self.connection == Some(RunningConnection::Tun);
        if tunnel && !session.preserves_tun {
            return Err(Failure::Unsupported);
        }
        let changes = live::edits(
            old,
            new,
            current,
            next,
            tunnel,
            self.probe_endpoint.is_some(),
        )
        .ok_or(Failure::Unsupported)?;
        let control = session.clone();
        least_ping::Monitor::update(
            &mut self.observer,
            old,
            new,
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
        self.start_with_routing(mode, profile, local_port, None, cancel)
    }

    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        local_port: u16,
        routing: Option<&RoutingProfile>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if self.child.is_some() {
            return Err(ClientError::DisconnectFirst);
        }
        #[cfg(windows)]
        if mode == ConnectionMode::Tun {
            return windows_tunnel::start(self, profile, routing, cancel);
        }
        #[cfg(target_os = "linux")]
        if mode == ConnectionMode::Tun {
            return linux_tunnel::start(self, profile, routing, cancel);
        }
        if mode != ConnectionMode::LocalProxy
            && !(cfg!(windows) && mode == ConnectionMode::SystemProxy)
        {
            return Err(ClientError::UnsupportedMode);
        }
        let configured_port = if self.port_override != 0 {
            self.port_override
        } else {
            local_port
        };
        let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, configured_port))
            .map_err(|_| ClientError::EngineStart)?;
        let address = reservation
            .local_addr()
            .map_err(|_| ClientError::EngineStart)?;
        let document = Zeroizing::new(config::render(profile, address.port(), routing)?);
        let spec = self.proxy_spec();
        let directory = self.prepare_profile_using(&spec, profile, &document, cancel)?;
        drop(reservation);
        self.start_config(directory, RunningConnection::LocalProxy(address), cancel)?;
        #[cfg(windows)]
        if mode == ConnectionMode::SystemProxy {
            match system_proxy::SystemProxyGuard::start(address, cancel) {
                Ok(guard) => {
                    self.system_proxy = Some(guard);
                    self.connection = Some(RunningConnection::SystemProxy(address));
                }
                Err(error) => {
                    self.stop()?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        #[cfg(not(target_os = "android"))]
        {
            if let Some(observer) = self.observer.as_mut() {
                observer.stop()?;
            }
            self.observer = None;
            self.pending_observer = None;
            self.pending_probe = None;
            self.probe_endpoint = None;
        }
        #[cfg(windows)]
        if let Some(guard) = self.system_proxy.as_mut() {
            guard.stop()?;
            self.system_proxy = None;
        }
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
        #[cfg(not(target_os = "android"))]
        if let Some(observer) = self.observer.as_ref()
            && observer.is_finished()
        {
            let error = observer.failure();
            self.stop()?;
            return Err(error);
        }
        #[cfg(windows)]
        if let Some(guard) = self.system_proxy.as_mut()
            && !guard.is_running()?
        {
            self.stop()?;
            return Err(ClientError::SystemProxyRestoreFailed);
        }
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

fn engine_command(executable: &Path, directory: &Path) -> std::process::Command {
    let mut command = private::hidden_command(executable);
    command
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        let path = PathBuf::from(&system_root).join("System32");
        command
            .env_clear()
            .env("SystemRoot", system_root)
            .env("PATH", path);
    }
    #[cfg(unix)]
    command.env_clear();
    command
}

fn file_sha256(path: &Path) -> Result<String, ClientError> {
    let mut file = fs::File::open(path).map_err(|_| ClientError::EngineUntrusted)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 16384];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| ClientError::EngineUntrusted)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:X}", digest.finalize()))
}

fn verify_version(
    executable: &Path,
    directory: &Path,
    expected: &str,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    let mut command = engine_command(executable, directory);
    command.arg("-V").stdout(Stdio::piped());
    let mut child = command.spawn().map_err(|_| ClientError::EngineUntrusted)?;
    wait_child(&mut child, cancel, ClientError::EngineUntrusted)?;
    let mut output = String::new();
    child
        .stdout
        .take()
        .ok_or(ClientError::EngineUntrusted)?
        .take(4096)
        .read_to_string(&mut output)
        .map_err(|_| ClientError::EngineUntrusted)?;
    let version_line = output.trim();
    let actual = version_line
        .strip_prefix("BlazeCore ")
        .ok_or(ClientError::EngineUntrusted)?;
    if actual != expected && actual.split_once('+').map(|(version, _)| version) != Some(expected) {
        return Err(ClientError::EngineUntrusted);
    }
    Ok(())
}

fn run_bounded(
    mut command: std::process::Command,
    cancel: &Cancellation,
    error: ClientError,
) -> Result<(), ClientError> {
    let mut child = command.spawn().map_err(|_| error)?;
    wait_child(&mut child, cancel, error)
}

fn wait_child(
    child: &mut Child,
    cancel: &Cancellation,
    error: ClientError,
) -> Result<(), ClientError> {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Err(error) = cancel.check() {
            stop_child(child)?;
            return Err(error);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        match wait_for_exit(child, remaining.min(Duration::from_millis(20))) {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(error),
            Ok(None) if Instant::now() < deadline => {}
            _ => {
                stop_child(child)?;
                return Err(error);
            }
        }
    }
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    #[cfg(windows)]
    {
        child.wait_timeout(timeout)
    }
    #[cfg(not(windows))]
    {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        std::thread::sleep(timeout);
        child.try_wait()
    }
}

fn stop_child(child: &mut Child) -> Result<(), ClientError> {
    if child.try_wait().is_ok_and(|status| status.is_some()) {
        return Ok(());
    }
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(ClientError::EngineStopped);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn watch_readiness(stdout: impl Read + Send + 'static) -> Result<Receiver<()>, ClientError> {
    let (ready, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("vpn-blazecore-readiness".to_owned())
        .spawn(move || {
            let mut stream = BufReader::new(stdout);
            for line in Read::by_ref(&mut stream)
                .take(8192)
                .lines()
                .map_while(Result::ok)
            {
                // This exact marker is emitted by the pinned BlazeCore after it binds its servers.
                if line == "Servers ready" {
                    let _ = ready.send(());
                    break;
                }
            }
            drop(ready);
            let _ = io::copy(&mut stream, &mut io::sink());
        })
        .map_err(|_| ClientError::EngineStart)?;
    Ok(receiver)
}

fn wait_until_ready(
    child: &mut RuntimeProcess,
    connection: Option<RunningConnection>,
    cancel: &Cancellation,
    marker: Receiver<()>,
) -> Result<(), ClientError> {
    let timeout = match connection {
        Some(RunningConnection::Tun) => Duration::from_secs(20),
        _ => Duration::from_secs(8),
    };
    let deadline = Instant::now() + timeout;
    let mut servers_ready = false;
    loop {
        check_starting_process(child, cancel)?;
        let wait = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(25));
        if wait.is_zero() {
            return Err(ClientError::EngineReadiness);
        }
        if !servers_ready {
            match marker.recv_timeout(wait) {
                Ok(()) => servers_ready = true,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ClientError::EngineStart),
            }
        }
        let ready = match connection {
            Some(
                RunningConnection::LocalProxy(address) | RunningConnection::SystemProxy(address),
            ) => socks_ready(address),
            None | Some(RunningConnection::Tun) => true,
        };
        if ready {
            return check_starting_process(child, cancel);
        }
        std::thread::sleep(wait);
    }
}

fn check_starting_process(
    child: &mut RuntimeProcess,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    cancel.check()?;
    if !child.is_running().map_err(|_| ClientError::EngineStart)? {
        return Err(ClientError::EngineStart);
    }
    Ok(())
}

fn socks_ready(address: SocketAddr) -> bool {
    fn probe(address: SocketAddr) -> std::io::Result<bool> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(100))?;
        stream.set_read_timeout(Some(Duration::from_millis(150)))?;
        stream.set_write_timeout(Some(Duration::from_millis(150)))?;
        stream.write_all(&[5, 1, 0])?;
        let mut reply = [0u8; 2];
        stream.read_exact(&mut reply)?;
        Ok(reply == [5, 0])
    }
    probe(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        address.port(),
    ))
    .unwrap_or(false)
}
