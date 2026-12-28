use std::time::Duration;

use vpn_application::client::{Cancellation, ClientEnginePort, EngineRuntime, ProxyProfile};
use vpn_infrastructure::client_engine::BlazeCoreProcess;
use vpn_presentation::session::{ClientError, ConnectionMode, ModeCapabilities};

use crate::tunnel_control::AppleTunnel;

pub struct MacEngine {
    proxy: BlazeCoreProcess,
    tunnel: AppleTunnel,
    active: Option<ConnectionMode>,
}

impl MacEngine {
    pub fn new(proxy: BlazeCoreProcess) -> Self {
        Self {
            proxy,
            tunnel: AppleTunnel::default(),
            active: None,
        }
    }

    fn adapter(&mut self, mode: ConnectionMode) -> &mut dyn ClientEnginePort {
        match mode {
            ConnectionMode::Tun => &mut self.tunnel,
            _ => &mut self.proxy,
        }
    }
}

impl ClientEnginePort for MacEngine {
    fn resume_tunnel(
        &mut self,
        target: vpn_application::client::RoutedProfile<'_>,
    ) -> Result<bool, ClientError> {
        if !self.tunnel.resume_tunnel(target)? {
            return Ok(false);
        }
        self.active = Some(ConnectionMode::Tun);
        Ok(true)
    }

    fn prepare_profile_probe(
        &self,
        profile: &ProxyProfile,
        vpn_application::client::ProbeContext {
            active,
            reuse_active_proxy: reuse,
        }: vpn_application::client::ProbeContext<'_>,
        settings: &vpn_presentation::session::ProbeSettings,
        routing: Option<vpn_presentation::session::RoutingProfile>,
    ) -> Result<vpn_application::client::OwnedProbeTask, ClientError> {
        self.proxy.prepare_profile_probe(
            profile,
            vpn_application::client::ProbeContext {
                active,
                reuse_active_proxy: reuse,
            },
            settings,
            routing,
        )
    }
    fn capabilities(&self) -> ModeCapabilities {
        let proxy = option_env!("BLAZER_MACOS_CORE_SHA256").is_some_and(|s| !s.is_empty())
            && option_env!("BLAZER_MACOS_CORE_VERSION").is_some_and(|s| !s.is_empty());
        ModeCapabilities {
            tun: true,
            local_proxy: proxy,
            local_http_proxy: proxy,
            ..ModeCapabilities::default()
        }
    }

    fn validate_profile(&self, profile: &ProxyProfile) -> Result<(), ClientError> {
        self.proxy.validate_profile(profile)
    }

    fn supports_tunnel_probe(&self) -> bool {
        self.capabilities().local_proxy && self.proxy.supports_tunnel_probe()
    }

    fn probe_tunnel(
        &self,
        profile: &ProxyProfile,
        vpn_application::client::ProbeContext {
            active,
            reuse_active_proxy,
        }: vpn_application::client::ProbeContext<'_>,
        settings: &vpn_presentation::session::ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        self.proxy.probe_tunnel(
            profile,
            vpn_application::client::ProbeContext {
                active,
                reuse_active_proxy,
            },
            settings,
            cancel,
        )
    }

    fn supports_routing(&self, mode: ConnectionMode) -> bool {
        self.capabilities().supports(mode)
    }

    fn start(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.start_with_routing(
            mode,
            vpn_application::client::RoutedProfile::new(profile, None),
            port,
            cancel,
        )
    }

    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        vpn_application::client::RoutedProfile {profile, routing}: vpn_application::client::RoutedProfile<'_>,
        port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if self.active.is_some() {
            return Err(ClientError::DisconnectFirst);
        }
        self.adapter(mode).start_with_routing(
            mode,
            vpn_application::client::RoutedProfile::new(profile, routing),
            port,
            cancel,
        )?;
        self.active = Some(mode);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), ClientError> {
        self.tunnel.stop()?;
        self.proxy.stop()?;
        self.active = None;
        Ok(())
    }

    fn poll(&mut self) -> Result<EngineRuntime, ClientError> {
        let Some(mode) = self.active else {
            return Ok(EngineRuntime::Stopped);
        };
        let state = self.adapter(mode).poll()?;
        if state == EngineRuntime::Stopped {
            self.active = None;
        }
        Ok(state)
    }
}
