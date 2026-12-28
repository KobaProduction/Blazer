//! User-owned routing policy and its catalog invariants.

use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, SocketAddr};

use crate::client::{ClientError, Subscription};

mod network;
pub use network::{FlowPolicy, LOCAL_ANTI_DPI, NetworkOptions, Overlay, standalone_profile};

const MAX_ROUTING_PROFILES: usize = 64;
const MAX_ROUTE_RULES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoutingCatalog {
    pub options: NetworkOptions,
    pub profiles: Vec<RoutingProfile>,
    pub providers: BTreeMap<String, RoutingProfile>,
    pub default_profile_uuid: Option<String>,
    pub assignments: BTreeMap<String, RoutingAssignment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingProfile {
    pub overlay: Option<Box<Overlay>>,
    pub uuid: String,
    pub revision: u64,
    pub input: RoutingInput,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct RoutingInput {
    pub title: String,
    pub anti_dpi: String,
    pub rules: Vec<RouteRule>,
    pub dns: DnsPolicy,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoutingAssignment {
    pub profile_uuid: Option<String>,
    pub enabled: bool,
    pub ignore_provider: bool,
    pub anti_dpi_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteRule {
    pub target: RouteTarget,
    pub action: RouteAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteTarget {
    Domain(String),
    DomainSuffix(String),
    Cidr(String),
    Predicate(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteAction {
    Proxy,
    Direct,
    Block,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DnsPolicy {
    #[default]
    Automatic,
    System,
    Bootstrap {
        endpoint: SocketAddr,
        path: String,
    },
    Tcp {
        endpoint: SocketAddr,
    },
    Tls {
        endpoint: SocketAddr,
        server_name: String,
    },
    Https {
        endpoint: SocketAddr,
        server_name: String,
        path: String,
    },
}

impl RoutingCatalog {
    pub fn lookup(&self, uuid: &str) -> Option<&RoutingProfile> {
        self.profiles.iter().find(|profile| profile.uuid == uuid)
    }

    fn global(&self) -> Option<&RoutingProfile> {
        self.default_profile_uuid
            .as_deref()
            .and_then(|id| self.lookup(id))
    }

    /// Choose the routes first. Anti-DPI can only modify existing direct rules.
    fn effective(&self, source: Option<&str>) -> Option<&RoutingProfile> {
        let assignment = source.and_then(|id| self.assignments.get(id));
        match assignment {
            Some(a) if a.enabled && a.profile_uuid.is_some() => {
                self.lookup(a.profile_uuid.as_deref()?)
            }
            Some(a) if a.ignore_provider && a.enabled => None,
            Some(a) if a.ignore_provider => self.global(),
            _ => source
                .and_then(|id| self.providers.get(id))
                .or_else(|| self.global()),
        }
    }

    fn anti_dpi_for<'a>(
        &'a self,
        source: Option<&str>,
        routes: &'a RoutingProfile,
    ) -> Option<&'a RoutingProfile> {
        let choice = source
            .and_then(|id| self.assignments.get(id))
            .and_then(|a| a.anti_dpi_source.as_deref());
        match choice {
            Some("off") => None,
            Some("global") => self.global(),
            Some(id) => self.lookup(id),
            None => source
                .and_then(|id| self.providers.get(id))
                .filter(|p| !p.input.anti_dpi.is_empty())
                .or_else(|| (!routes.input.anti_dpi.is_empty()).then_some(routes))
                .or_else(|| self.global()),
        }
    }

    fn fallback() -> RoutingProfile {
        RoutingProfile {
            uuid: "effective".into(),
            revision: 1,
            input: RoutingInput {
                title: "Anti-DPI".into(),
                ..Default::default()
            },
            overlay: None,
        }
    }
    pub fn resolved(&self, source: Option<&str>) -> Option<RoutingProfile> {
        let overlay = self.overlay(source);
        let fallback = Self::fallback();
        let routes = self
            .effective(source)
            .or_else(|| overlay.as_ref().map(|_| &fallback))?;
        let policy = self.anti_dpi_for(source, routes);
        let mut result = routes.clone();
        match policy {
            Some(profile) if profile.uuid != routes.uuid => {
                result.input.anti_dpi.clone_from(&profile.input.anti_dpi)
            }
            None => result.input.anti_dpi.clear(),
            _ => {}
        }
        result.overlay = overlay;
        Some(result)
    }

    pub fn set_provider(&mut self, source: &str, input: Option<RoutingInput>) {
        let Some(input) = input else {
            self.providers.remove(source);
            return;
        };
        let revision = self.providers.get(source).map_or(1, |old| {
            old.revision.saturating_add(u64::from(old.input != input))
        });
        self.providers.insert(
            source.into(),
            RoutingProfile {
                overlay: None,
                uuid: format!("provider:{source}"),
                revision,
                input,
            },
        );
    }

    pub fn is_assigned(&self, uuid: &str) -> bool {
        self.options.local_profile.as_deref() == Some(uuid)
            || self.default_profile_uuid.as_deref() == Some(uuid)
            || self.assignments.values().any(|assignment| {
                assignment.profile_uuid.as_deref() == Some(uuid)
                    || assignment.anti_dpi_source.as_deref() == Some(uuid)
            })
    }

    pub(crate) fn validate(&self, subscriptions: &[Subscription]) -> Result<(), ClientError> {
        self.check_options()?;
        if self.profiles.len() > MAX_ROUTING_PROFILES {
            return Err(ClientError::PayloadTooLarge);
        }
        self.validate_providers(subscriptions)?;
        let uuids = self.validate_profiles()?;
        self.validate_assignments(subscriptions, &uuids)
    }

    fn validate_providers(&self, subscriptions: &[Subscription]) -> Result<(), ClientError> {
        for (id, policy) in &self.providers {
            if !has_subscription(subscriptions, id)
                || policy.uuid != format!("provider:{id}")
                || policy.revision == 0
            {
                return Err(ClientError::InvalidInput);
            }
            policy.input.validate()?;
        }
        Ok(())
    }
    fn validate_profiles(&self) -> Result<HashSet<&str>, ClientError> {
        let mut uuids = HashSet::with_capacity(self.profiles.len());
        for profile in &self.profiles {
            if profile.uuid.is_empty()
                || profile.uuid.len() > 64
                || profile.revision == 0
                || !uuids.insert(profile.uuid.as_str())
            {
                return Err(ClientError::InvalidInput);
            }
            profile.input.validate()?;
        }
        Ok(uuids)
    }
    fn validate_assignments(
        &self,
        subscriptions: &[Subscription],
        uuids: &HashSet<&str>,
    ) -> Result<(), ClientError> {
        if self
            .default_profile_uuid
            .as_deref()
            .is_some_and(|uuid| !uuids.contains(uuid))
            || self.assignments.iter().any(|(source, assignment)| {
                !has_subscription(subscriptions, source)
                    || assignment
                        .anti_dpi_source
                        .as_deref()
                        .is_some_and(|s| !matches!(s, "global" | "off") && !uuids.contains(s))
                    || assignment
                        .profile_uuid
                        .as_deref()
                        .is_some_and(|uuid| !uuids.contains(uuid))
            })
        {
            return Err(ClientError::InvalidInput);
        }
        Ok(())
    }
}

fn has_subscription(subscriptions: &[Subscription], source: &str) -> bool {
    subscriptions
        .iter()
        .any(|entry| entry.subscription_uuid == source)
}

impl std::fmt::Debug for RoutingInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoutingInput")
            .field("rule_count", &self.rules.len())
            .field("has_anti_dpi", &!self.anti_dpi.is_empty())
            .finish_non_exhaustive()
    }
}

impl RoutingInput {
    pub fn validate(&self) -> Result<(), ClientError> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 127
            || self.title.chars().any(char::is_control)
        {
            return Err(ClientError::InvalidInput);
        }
        if self.rules.len() > MAX_ROUTE_RULES || self.anti_dpi.len() > 64 * 1024 {
            return Err(ClientError::PayloadTooLarge);
        }
        for rule in &self.rules {
            rule.target.validate()?;
        }
        self.dns.validate()
    }
}

impl RouteTarget {
    fn validate(&self) -> Result<(), ClientError> {
        let valid = match self {
            Self::Domain(name) | Self::DomainSuffix(name) => valid_domain(name),
            Self::Cidr(cidr) => valid_cidr(cidr),
            Self::Predicate(json) => !json.is_empty() && json.len() <= 65536,
        };
        valid.then_some(()).ok_or(ClientError::InvalidInput)
    }
}

impl DnsPolicy {
    pub fn validate(&self) -> Result<(), ClientError> {
        let valid = match self {
            Self::Automatic | Self::System => true,
            Self::Bootstrap { endpoint, path } => valid_endpoint(*endpoint) && valid_dns_path(path),
            Self::Tcp { endpoint } => valid_endpoint(*endpoint),
            Self::Tls {
                endpoint,
                server_name,
            } => valid_endpoint(*endpoint) && valid_domain(server_name),
            Self::Https {
                endpoint,
                server_name,
                path,
            } => valid_endpoint(*endpoint) && valid_domain(server_name) && valid_dns_path(path),
        };
        valid.then_some(()).ok_or(ClientError::InvalidInput)
    }
}

fn valid_endpoint(endpoint: SocketAddr) -> bool {
    let ip = endpoint.ip().to_canonical();
    if endpoint.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    if let SocketAddr::V6(addr) = endpoint
        && (addr.scope_id() != 0 || addr.flowinfo() != 0)
    {
        return false;
    }
    !matches!(ip, IpAddr::V4(addr) if addr.is_broadcast())
}

fn valid_dns_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 512
        && !path.split('/').any(|part| matches!(part, "." | ".."))
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte))
}

fn valid_domain(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    !name.is_empty()
        && name.len() <= 253
        && name.parse::<IpAddr>().is_err()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn valid_cidr(value: &str) -> bool {
    let Some((address, prefix)) = value.split_once('/') else {
        return false;
    };
    if !prefix.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let (Ok(address), Ok(prefix)) = (address.parse::<IpAddr>(), prefix.parse::<u32>()) else {
        return false;
    };
    match address {
        IpAddr::V4(address) => prefix <= 32 && u32::from(address).trailing_zeros() >= 32 - prefix,
        IpAddr::V6(address) => {
            prefix <= 128 && u128::from(address).trailing_zeros() >= 128 - prefix
        }
    }
}

#[cfg(test)]
mod tests;
