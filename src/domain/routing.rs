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

    pub fn resolved(&self, source: Option<&str>) -> Option<RoutingProfile> {
        let overlay = self.overlay(source);
        let fallback = RoutingProfile {
            uuid: "effective".into(),
            revision: 1,
            input: RoutingInput {
                title: "Anti-DPI".into(),
                ..Default::default()
            },
            overlay: None,
        };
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
        for (id, policy) in &self.providers {
            if !subscriptions.iter().any(|s| s.subscription_uuid == *id)
                || policy.uuid != format!("provider:{id}")
                || policy.revision == 0
            {
                return Err(ClientError::InvalidInput);
            }
            policy.input.validate()?;
        }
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
        if self
            .default_profile_uuid
            .as_deref()
            .is_some_and(|uuid| !uuids.contains(uuid))
            || self.assignments.iter().any(|(source, assignment)| {
                !subscriptions
                    .iter()
                    .any(|subscription| &subscription.subscription_uuid == source)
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
    if endpoint.port() == 0 || endpoint.ip().is_unspecified() || endpoint.ip().is_multicast() {
        return false;
    }
    match endpoint {
        SocketAddr::V4(endpoint) => !endpoint.ip().is_broadcast(),
        SocketAddr::V6(endpoint) => endpoint.scope_id() == 0 && endpoint.flowinfo() == 0,
    }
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
mod tests {
    use super::*;

    #[test]
    fn cidrs_require_canonical_network_addresses_and_family_prefixes() {
        for valid in [
            "0.0.0.0/0",
            "192.0.2.0/24",
            "192.0.2.1/32",
            "::/0",
            "2001:db8::/32",
            "::1/128",
        ] {
            assert!(valid_cidr(valid), "{valid}");
        }
        for invalid in [
            "192.0.2.1/24",
            "::1/0",
            "127.0.0.1/33",
            "2001:db8::/129",
            "192.0.2.0/+24",
        ] {
            assert!(!valid_cidr(invalid), "{invalid}");
        }
    }

    #[test]
    fn anti_dpi_overrides_survive_provider_refresh() {
        let input = |name: &str| RoutingInput {
            title: name.into(),
            anti_dpi: name.into(),
            ..Default::default()
        };
        let mut catalog = RoutingCatalog::default();
        catalog.profiles.push(RoutingProfile {
            overlay: None,
            uuid: "mine".into(),
            revision: 1,
            input: input("local"),
        });
        catalog.set_provider("a", Some(input("remote")));
        assert_eq!(catalog.resolved(Some("a")).unwrap().input, input("remote"));
        assert!(catalog.resolved(Some("b")).is_none());
        let assignment = RoutingAssignment {
            anti_dpi_source: Some("mine".into()),
            ..Default::default()
        };
        catalog.assignments.insert("a".into(), assignment);
        catalog.set_provider("a", Some(input("changed")));
        let selected = catalog.resolved(Some("a")).unwrap();
        assert_eq!(selected.input.title, "changed");
        assert_eq!(selected.input.anti_dpi, "local");
        assert_eq!(selected.revision, 2);
        catalog.assignments.get_mut("a").unwrap().anti_dpi_source = Some("off".into());
        assert!(
            catalog
                .resolved(Some("a"))
                .unwrap()
                .input
                .anti_dpi
                .is_empty()
        );
    }

    #[test]
    fn routing_sources_are_independent_and_debug_hides_provider_data() {
        let mut catalog = RoutingCatalog::default();
        let input = |value: &str| RoutingInput {
            title: value.into(),
            anti_dpi: value.into(),
            ..Default::default()
        };
        catalog.profiles.push(RoutingProfile {
            overlay: None,
            uuid: "home".into(),
            revision: 1,
            input: input("local"),
        });
        catalog.default_profile_uuid = Some("home".into());
        catalog.set_provider("a", Some(input("sensitive-url")));
        assert!(!format!("{catalog:?}").contains("sensitive-url"));
        let mut choice = RoutingAssignment {
            ignore_provider: true,
            ..Default::default()
        };
        catalog.assignments.insert("a".into(), choice.clone());
        let resolved = catalog.resolved(Some("a")).unwrap();
        assert_eq!(resolved.input.title, "local");
        assert_eq!(resolved.input.anti_dpi, "sensitive-url");
        choice.enabled = true;
        catalog.assignments.insert("a".into(), choice);
        assert!(catalog.resolved(Some("a")).is_none());
        catalog.assignments.insert(
            "a".into(),
            RoutingAssignment {
                anti_dpi_source: Some("global".into()),
                ..Default::default()
            },
        );
        let resolved = catalog.resolved(Some("a")).unwrap();
        assert_eq!(resolved.input.title, "sensitive-url");
        assert_eq!(resolved.input.anti_dpi, "local");
        catalog.set_provider("a", None);
        assert_eq!(catalog.resolved(Some("a")).unwrap().input, input("local"));
    }

    #[test]
    fn effective_policy_prefers_enabled_subscription_assignment() {
        let profile = |uuid: &str| RoutingProfile {
            overlay: None,
            uuid: uuid.into(),
            revision: 1,
            input: RoutingInput {
                title: uuid.into(),
                ..RoutingInput::default()
            },
        };
        let mut routing = RoutingCatalog {
            options: Default::default(),
            providers: BTreeMap::new(),
            profiles: vec![profile("global"), profile("assigned")],
            default_profile_uuid: Some("global".into()),
            assignments: BTreeMap::from([(
                "subscription".into(),
                RoutingAssignment {
                    enabled: true,
                    profile_uuid: Some("assigned".into()),
                    ignore_provider: false,
                    anti_dpi_source: None,
                },
            )]),
        };
        assert_eq!(
            routing.effective(Some("subscription")).unwrap().uuid,
            "assigned"
        );
        assert_eq!(routing.effective(None).unwrap().uuid, "global");
        routing.assignments.get_mut("subscription").unwrap().enabled = false;
        assert_eq!(
            routing.effective(Some("subscription")).unwrap().uuid,
            "global"
        );
        routing.default_profile_uuid = None;
        assert!(routing.effective(Some("subscription")).is_none());
        assert!(
            routing.is_assigned("assigned"),
            "disabled assignments still refer to this profile"
        );
    }
}
