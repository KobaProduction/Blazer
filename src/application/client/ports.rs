//! Contracts supplied by infrastructure and platform composition roots.

use std::net::SocketAddr;
use std::time::Duration;

use super::{Cancellation, Catalog, ClientError, ConnectionMode, ProxyProfile, UnavailableProfile};
use crate::provider::{FetchError, FetchOutcome, FetchRequest};
use crate::session::{ModeCapabilities, RoutingProfile};
use vpn_domain::client::ProbeSettings;
use vpn_domain::provider::{ProviderEndpoint, ProviderMetadata};

pub trait StateStorePort: Send {
    fn load(&self) -> Result<Option<Catalog>, ClientError>;
    fn save(&self, catalog: &Catalog) -> Result<(), ClientError>;
}

pub trait SubscriptionSourcePort: Send {
    fn provider_title(&self, url: &str, metadata: &ProviderMetadata) -> Option<String>;
    fn endpoint(&self, url: &str) -> Result<ProviderEndpoint, ClientError>;
    fn replace_domain(
        &self,
        primary: &ProviderEndpoint,
        domain: &str,
    ) -> Result<ProviderEndpoint, ClientError>;
    fn fetch(
        &self,
        request: FetchRequest<'_>,
        cancel: &Cancellation,
    ) -> Result<FetchOutcome, FetchError>;
}

pub trait ClientNormalizerPort: Send {
    fn validate_anti_dpi(&self, input: &str) -> Result<(), ClientError> {
        if input.is_empty() {
            Ok(())
        } else {
            Err(ClientError::UnsupportedFeature)
        }
    }
    /// Translates supported input formats into profiles for the application.
    fn normalize(&self, input: &[u8]) -> Result<Vec<ProxyProfile>, ClientError>;

    fn normalize_subscription(&self, input: &[u8]) -> Result<NormalizedSubscription, ClientError>;
}

#[derive(Debug, Default)]
pub struct NormalizedSubscription {
    pub routing: Option<vpn_domain::routing::RoutingInput>,
    pub profiles: Vec<ProxyProfile>,
    pub unavailable_profiles: Vec<UnavailableProfile>,
}

pub trait UuidPort: Send {
    fn new_uuid(&self) -> String;
}

/// An owned, cancellable measurement. It must release its resources before returning.
pub type OwnedProbeTask = Box<dyn FnOnce(&Cancellation) -> Result<Duration, ClientError> + Send>;
pub const MAX_CONCURRENT_PROFILE_PROBES: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineRuntime {
    Stopped,
    Running(RunningConnection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunningConnection {
    LocalProxy(SocketAddr),
    SystemProxy(SocketAddr),
    Tun,
}

impl RunningConnection {
    pub const fn mode(self) -> ConnectionMode {
        match self {
            Self::LocalProxy(_) => ConnectionMode::LocalProxy,
            Self::SystemProxy(_) => ConnectionMode::SystemProxy,
            Self::Tun => ConnectionMode::Tun,
        }
    }

    pub const fn proxy_address(self) -> Option<SocketAddr> {
        match self {
            Self::LocalProxy(address) | Self::SystemProxy(address) => Some(address),
            Self::Tun => None,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct ProbeContext<'a> {
    pub active: Option<&'a ProxyProfile>,
    pub reuse_active_proxy: bool,
}

#[derive(Clone, Copy)]
pub struct RoutedProfile<'a> {
    pub profile: &'a ProxyProfile,
    pub routing: Option<&'a RoutingProfile>,
}

impl<'a> RoutedProfile<'a> {
    pub fn new(profile: &'a ProxyProfile, routing: Option<&'a RoutingProfile>) -> Self {
        Self { profile, routing }
    }
}

pub trait ClientEnginePort: Send {
    /// Adopt an already running system tunnel only after matching its complete
    /// configuration. This hook must never start a connection or request consent.
    fn resume_tunnel(&mut self, _target: RoutedProfile<'_>) -> Result<bool, ClientError> {
        Ok(false)
    }

    fn prepare_profile_probe(
        &self,
        _profile: &ProxyProfile,
        _context: ProbeContext<'_>,
        _settings: &ProbeSettings,
        _routing: Option<RoutingProfile>,
    ) -> Result<OwnedProbeTask, ClientError> {
        Err(ClientError::UnsupportedFeature)
    }
    fn capabilities(&self) -> ModeCapabilities;
    /// Checks that this engine can represent the profile without starting a connection.
    fn validate_profile(&self, profile: &ProxyProfile) -> Result<(), ClientError>;
    fn validate_network(
        &self,
        _profiles: &[ProxyProfile],
        _policy: Option<&vpn_domain::routing::RoutingInput>,
        _cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        Ok(())
    }
    fn anti_dpi_failures(&self) -> Option<u64> {
        None
    }

    /// Can generate and observe a remote ICMP echo through the selected profile.
    fn supports_icmp_probe(&self) -> bool {
        false
    }
    fn supports_active_icmp_probe(&self) -> bool {
        self.supports_icmp_probe()
    }
    fn supports_tunnel_probe(&self) -> bool {
        false
    }
    /// Can measure the current TUN connection without starting another tunnel.
    fn supports_active_tunnel_probe(&self) -> bool {
        false
    }
    fn probe_tunnel(
        &self,
        _profile: &ProxyProfile,
        _context: ProbeContext<'_>,
        _settings: &ProbeSettings,
        _cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        Err(ClientError::UnsupportedFeature)
    }
    fn start(
        &mut self,
        mode: ConnectionMode,
        profile: &ProxyProfile,
        local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError>;
    /// Only acknowledge an edit after the engine confirms a new generation.
    fn try_update(
        &mut self,
        _old: RoutedProfile<'_>,
        _new: RoutedProfile<'_>,
        _policy: vpn_domain::routing::FlowPolicy,
    ) -> Result<(), crate::session::RuntimeUpdateError> {
        Err(crate::session::RuntimeUpdateError::Unsupported)
    }
    fn supports_routing(&self, _mode: ConnectionMode) -> bool {
        false
    }
    fn start_with_routing(
        &mut self,
        mode: ConnectionMode,
        RoutedProfile { profile, routing }: RoutedProfile<'_>,
        local_port: u16,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        if routing.is_some() {
            return Err(ClientError::UnsupportedMode);
        }
        self.start(mode, profile, local_port, cancel)
    }
    fn stop(&mut self) -> Result<(), ClientError>;
    fn poll(&mut self) -> Result<EngineRuntime, ClientError>;
}

pub struct ClientServices {
    pub store: Box<dyn StateStorePort>,
    pub source: Box<dyn SubscriptionSourcePort>,
    pub normalizer: Box<dyn ClientNormalizerPort>,
    pub uuids: Box<dyn UuidPort>,
    pub engine: Box<dyn ClientEnginePort>,
}
