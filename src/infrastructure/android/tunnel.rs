use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::client_engine::probe_listener::{ProbeEndpoint, ProbeListener};
use crate::client_engine::{
    ObservatoryMonitor, PreparedObservatory, render_android_routed, validate_android_profile,
};
use jni::jni_str;
use vpn_application::client::{
    Cancellation, ClientEnginePort, ClientError, ConnectionMode, EngineRuntime, ProxyProfile,
    RunningConnection,
};
use vpn_application::session::ModeCapabilities;
use vpn_domain::client::ProbeSettings;

use super::AndroidPlatform;

const ROUTE_LOSS_GRACE_MS: i64 = 1_000;

#[derive(Clone, Copy)]
struct RouteHealth(i64);

impl RouteHealth {
    fn ready(self) -> bool {
        self.0 == -1
    }

    fn lost(self) -> bool {
        self.0 >= ROUTE_LOSS_GRACE_MS
    }
}

pub struct AndroidEngine {
    hooks: Arc<AndroidPlatform>,
    available: bool,
    started: bool,
    probe_endpoint: Option<ProbeEndpoint>,
    observer: Option<ObservatoryMonitor>,
    runtime: Option<super::runtime::Session>,
}

impl AndroidEngine {
    pub fn new(hooks: Arc<AndroidPlatform>, available: bool) -> Self {
        Self {
            hooks,
            available,
            started: false,
            probe_endpoint: None,
            observer: None,
            runtime: None,
        }
    }

    fn load_engine(&mut self, cancel: &Cancellation) -> Result<(), ClientError> {
        cancel.check()?;
        self.available = self
            .hooks
            .boolean_hook(jni_str!("loadEngine"))
            .unwrap_or(false);
        if !self.available {
            return Err(ClientError::EngineStart);
        }
        Ok(())
    }

    fn start_tunnel(
        &mut self,
        profile: &ProxyProfile,
        routing: Option<&vpn_domain::routing::RoutingProfile>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        let reservation =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ClientError::EngineStart)?;
        let readiness = reservation
            .local_addr()
            .map_err(|_| ClientError::EngineStart)?;
        let descriptor = self
            .hooks
            .open_tunnel()
            .map_err(|_| ClientError::EngineStart)?;
        if descriptor < 0 {
            return Err(ClientError::EngineStart);
        }
        let mut document = render_android_routed(profile, descriptor, readiness.port(), routing)?;
        let mut observer = self.prepare_observer(profile, &mut document)?;
        let mut probe_listener = ProbeListener::reserve(profile)?;
        if let Some(listener) = &mut probe_listener {
            if self
                .hooks
                .boolean_hook(jni_str!("icmpProbeAvailable"))
                .unwrap_or(false)
            {
                listener.enable_icmp(profile)?;
            }
            listener.decorate(&mut document);
        }
        let config = zeroize::Zeroizing::new(
            serde_json::to_string(&document).map_err(|_| ClientError::EngineInvalid)?,
        );
        cancel.check()?;
        drop(reservation);
        if let Some(prepared) = &mut observer {
            prepared.release_ports();
        }
        let probe = probe_listener.map(ProbeListener::release);
        if !self
            .hooks
            .start_tunnel(&config)
            .map_err(|_| ClientError::EngineStart)?
        {
            return Err(ClientError::EngineStart);
        }
        self.started = true;
        self.await_readiness(readiness, cancel)?;
        self.probe_endpoint = probe;
        self.runtime = super::runtime::Session::attach(
            &self.hooks,
            descriptor,
            readiness.port(),
            self.probe_endpoint.is_some(),
        );
        if let Some(prepared) = observer {
            let control = Arc::new(super::observatory::AndroidSelectorControl::new(
                Arc::clone(&self.hooks),
            )?);
            self.observer = Some(prepared.start_runtime(cancel, control)?);
        }
        Ok(())
    }

    fn await_readiness(
        &self,
        address: SocketAddr,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            cancel.check()?;
            if !self.is_running()? {
                return Err(ClientError::EngineStopped);
            }
            if self.route_health()?.ready() && probe(address).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Err(ClientError::EngineReadiness)
    }

    fn is_running(&self) -> Result<bool, ClientError> {
        self.hooks
            .boolean_hook(jni_str!("tunnelRunning"))
            .map_err(|_| ClientError::EngineStopped)
    }

    fn prepare_observer(
        &self,
        profile: &ProxyProfile,
        document: &mut serde_json::Value,
    ) -> Result<Option<PreparedObservatory>, ClientError> {
        if self
            .hooks
            .boolean_hook(jni_str!("runtimeConfigAvailable"))
            .unwrap_or(false)
        {
            return PreparedObservatory::for_runtime(profile);
        }
        let observer = PreparedObservatory::for_embedded_profile(profile)?;
        if let Some(prepared) = &observer {
            prepared.decorate_embedded(document)?;
        }
        Ok(observer)
    }

    fn route_health(&self) -> Result<RouteHealth, ClientError> {
        self.hooks
            .tunnel_route_loss_millis()
            .map(RouteHealth)
            .map_err(|_| ClientError::EngineReadiness)
    }
}

fn probe(address: SocketAddr) -> std::io::Result<()> {
    let timeout = Duration::from_millis(80);
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&[5, 1, 0])?;
    let mut reply = [0; 2];
    stream.read_exact(&mut reply)?;
    if reply != [5, 0] {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

impl ClientEnginePort for AndroidEngine {
    fn supports_tunnel_probe(&self) -> bool {
        self.available
    }

    fn supports_icmp_probe(&self) -> bool {
        self.available
    }

    fn supports_active_icmp_probe(&self) -> bool {
        self.probe_endpoint
            .as_ref()
            .is_some_and(ProbeEndpoint::supports_icmp)
    }
    fn supports_active_tunnel_probe(&self) -> bool {
        self.available
    }

    fn prepare_profile_probe(
        &self,
        profile: &ProxyProfile,
        active: Option<&ProxyProfile>,
        _reuse_active_proxy: bool,
        settings: &ProbeSettings,
        routing: Option<vpn_domain::routing::RoutingProfile>,
    ) -> Result<vpn_application::client::OwnedProbeTask, ClientError> {
        use crate::client_engine::{probe_session, profile_probe::same_wireguard_identity};
        let hooks = Arc::clone(&self.hooks);
        let settings = settings.clone();
        let handle = self
            .hooks
            .tunnel_handle()
            .map_err(|_| ClientError::EngineStopped)?;
        let endpoint = if let Some(active) = active
            && same_wireguard_identity(profile, active)
        {
            if active != profile {
                return Err(ClientError::DisconnectFirst);
            }
            Some(
                self.probe_endpoint
                    .clone()
                    .ok_or(ClientError::UnsupportedFeature)?,
            )
        } else {
            None
        };
        let request = probe_session::request(profile, &settings, routing.as_ref())?;
        Ok(Box::new(move |cancel| {
            cancel.check()?;
            if hooks.tunnel_handle().ok() != Some(handle) {
                return Err(ClientError::EngineStopped);
            }
            if let Some(endpoint) = endpoint {
                return endpoint.measure(&settings, cancel);
            }
            let response = if handle > 0 {
                let body =
                    zeroize::Zeroizing::new(serde_json::json!({"probe":request}).to_string());
                hooks.runtime_config(handle, &body)
            } else {
                let body = zeroize::Zeroizing::new(request.to_string());
                hooks.offline_probe(&body)
            }
            .ok()
            .flatten()
            .ok_or(ClientError::EngineStopped)?;
            let response =
                serde_json::from_str(&response).map_err(|_| ClientError::EngineInvalid)?;
            probe_session::result(&response, &settings, cancel)
        }))
    }

    fn probe_tunnel(
        &self,
        profile: &ProxyProfile,
        active: Option<&ProxyProfile>,
        reuse_active_proxy: bool,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        self.prepare_profile_probe(profile, active, reuse_active_proxy, settings, None)?(cancel)
    }

    fn capabilities(&self) -> ModeCapabilities {
        ModeCapabilities {
            tun: self.available,
            ..ModeCapabilities::default()
        }
    }

    fn validate_network(
        &self,
        profiles: &[ProxyProfile],
        policy: Option<&vpn_domain::routing::RoutingInput>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        for json in crate::client_engine::network_candidates(profiles, policy)? {
            if !self
                .hooks
                .config_hook(jni_str!("validateConfig"), &json)
                .unwrap_or(false)
            {
                return Err(ClientError::EngineInvalid);
            }
        }
        Ok(())
    }

    fn validate_profile(&self, profile: &ProxyProfile) -> Result<(), ClientError> {
        let selector_available = self
            .hooks
            .boolean_hook(jni_str!("selectorControlAvailable"))
            .unwrap_or(false);
        validate_android_profile(profile, selector_available)
    }

    fn start(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        _local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.start_with_routing(mode, profile, _local_port, None, cancel)
    }

    fn try_update(
        &mut self,
        old: &ProxyProfile,
        new: &ProxyProfile,
        current: Option<&vpn_domain::routing::RoutingProfile>,
        next: Option<&vpn_domain::routing::RoutingProfile>,
        policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), vpn_application::session::RuntimeUpdateError> {
        let session = self
            .runtime
            .as_mut()
            .ok_or(vpn_application::session::RuntimeUpdateError::Unsupported)?;
        ObservatoryMonitor::update(
            &mut self.observer,
            old,
            new,
            || {
                Ok(Arc::new(super::observatory::AndroidSelectorControl::new(
                    self.hooks.clone(),
                )?))
            },
            || session.apply(&self.hooks, old, new, current, next, policy),
        )
    }

    fn anti_dpi_failures(&self) -> Option<u64> {
        self.runtime.as_ref()?.anti_dpi_failures(&self.hooks)
    }

    fn supports_routing(&self, mode: ConnectionMode) -> bool {
        self.available && mode == ConnectionMode::Tun
    }

    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        _local_port: u16,
        routing: Option<&vpn_domain::routing::RoutingProfile>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if !self.available || mode != ConnectionMode::Tun {
            return Err(ClientError::UnsupportedMode);
        }
        self.validate_profile(profile)?;
        let result = self
            .load_engine(cancel)
            .and_then(|()| self.start_tunnel(profile, routing, cancel));
        if result.is_err() {
            self.stop()?;
        }
        result
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        if let Some(observer) = &mut self.observer {
            observer.stop()?;
        }
        self.observer = None;
        self.runtime = None;
        if !self
            .hooks
            .boolean_hook(jni_str!("stopTunnel"))
            .unwrap_or(false)
        {
            return Err(ClientError::EngineStopped);
        }
        self.started = false;
        self.probe_endpoint = None;
        Ok(())
    }

    fn poll(&mut self) -> Result<EngineRuntime, ClientError> {
        if let Some(observer) = &self.observer
            && observer.is_finished()
        {
            let error = observer.failure();
            self.stop()?;
            return Err(error);
        }
        if self.started {
            if self.is_running()? && !self.route_health()?.lost() {
                return Ok(EngineRuntime::Running(RunningConnection::Tun));
            }
            self.stop()?;
        }
        Ok(EngineRuntime::Stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_restored_between_polls_restarts_the_loss_window() {
        assert!(RouteHealth(-1).ready());
        // The route disappears at 0 ms, returns at 800 ms and is lost again at 850 ms.
        // Rust never samples the restored route. Java reports only the current loss.
        assert!(!RouteHealth(250).lost()); // poll at 250 ms
        assert!(!RouteHealth(500).lost()); // poll at 1,350 ms
        assert!(RouteHealth(1_000).lost()); // poll at 1,850 ms
    }
}
