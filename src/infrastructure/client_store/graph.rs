//! Canonical graph storage. This DTO is covered by the catalog's encryption.

use serde::{Deserialize, Serialize};
use vpn_domain::client::{
    CatalogProfile, ClientError, GraphGroup, GraphMatch, GraphNetwork, GraphObservatory,
    GraphOutbound, GraphOutboundKind, GraphRule, GraphStrategy, GraphTarget, MAX_PROFILES,
    ProxyGraph,
};

use super::{DnsPolicyDto, ProtocolDto, StoredProfile};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GraphDto {
    outbounds: Vec<OutboundDto>,
    groups: Vec<GroupDto>,
    rules: Vec<RuleDto>,
    default_target: TargetDto,
    dns: DnsPolicyDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observatory: Option<ObservatoryDto>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ObservatoryDto {
    members: Vec<String>,
    probe_url: String,
    interval_nanos: u64,
    enable_concurrency: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OutboundDto {
    tag: String,
    kind: OutboundKindDto,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum OutboundKindDto {
    Proxy { profile: Box<StoredProfile> },
    Direct,
    Block,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupDto {
    tag: String,
    members: Vec<String>,
    strategy: StrategyDto,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum StrategyDto {
    RoundRobin,
    LeastPing {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum TargetDto {
    Outbound { tag: String },
    Group { tag: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDto {
    condition: MatchDto,
    target: TargetDto,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum MatchDto {
    AnyDestination,
    Domain { values: Vec<String> },
    DomainSuffix { values: Vec<String> },
    Cidr { values: Vec<String> },
    Network { values: Vec<NetworkDto> },
    Any { conditions: Vec<MatchDto> },
    All { conditions: Vec<MatchDto> },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NetworkDto {
    Tcp,
    Udp,
}

impl GraphDto {
    pub(super) fn from_graph(graph: &ProxyGraph) -> Self {
        Self {
            outbounds: graph.outbounds.iter().map(OutboundDto::from).collect(),
            groups: graph.groups.iter().map(GroupDto::from).collect(),
            rules: graph.rules.iter().map(RuleDto::from).collect(),
            default_target: TargetDto::from(&graph.default_target),
            dns: DnsPolicyDto::from(&graph.dns),
            observatory: graph.observatory.as_ref().map(ObservatoryDto::from),
        }
    }

    pub(super) fn into_graph(self) -> Result<ProxyGraph, ClientError> {
        self.check_size()?;
        let graph = ProxyGraph {
            outbounds: self
                .outbounds
                .into_iter()
                .map(OutboundDto::into_outbound)
                .collect::<Result<_, _>>()?,
            groups: self.groups.into_iter().map(GraphGroup::from).collect(),
            rules: restore_rules(self.rules)?,
            default_target: GraphTarget::from(self.default_target),
            dns: self.dns.into(),
            observatory: self.observatory.map(GraphObservatory::from),
        };
        graph.validate().map_err(|_| ClientError::StorageCorrupt)?;
        Ok(graph)
    }
    fn check_size(&self) -> Result<(), ClientError> {
        if self.outbounds.len() > MAX_PROFILES
            || self.groups.len() > MAX_PROFILES
            || self.rules.len() > MAX_PROFILES
        {
            return Err(ClientError::StorageCorrupt);
        }
        Ok(())
    }
}
fn restore_rules(rules: Vec<RuleDto>) -> Result<Vec<GraphRule>, ClientError> {
    let mut remaining = MAX_PROFILES;
    rules
        .into_iter()
        .map(|rule| {
            Ok(GraphRule {
                condition: rule.condition.into_match(1, &mut remaining)?,
                target: GraphTarget::from(rule.target),
            })
        })
        .collect()
}

impl From<&GraphOutbound> for OutboundDto {
    fn from(outbound: &GraphOutbound) -> Self {
        let kind = match &outbound.kind {
            GraphOutboundKind::Proxy(profile) => OutboundKindDto::Proxy {
                profile: Box::new(StoredProfile::from_profile(&CatalogProfile {
                    profile: (**profile).clone(),
                    subscription_uuid: None,
                })),
            },
            GraphOutboundKind::Direct => OutboundKindDto::Direct,
            GraphOutboundKind::Block => OutboundKindDto::Block,
        };
        Self {
            tag: outbound.tag.clone(),
            kind,
        }
    }
}

impl OutboundDto {
    fn into_outbound(self) -> Result<GraphOutbound, ClientError> {
        let kind = match self.kind {
            OutboundKindDto::Proxy { profile } => {
                // Reject nested graphs before recursively restoring a member profile.
                if matches!(profile.protocol, ProtocolDto::Graph { .. })
                    || profile.subscription_uuid.is_some()
                {
                    return Err(ClientError::StorageCorrupt);
                }
                GraphOutboundKind::Proxy(Box::new(profile.into_profile()?.profile))
            }
            OutboundKindDto::Direct => GraphOutboundKind::Direct,
            OutboundKindDto::Block => GraphOutboundKind::Block,
        };
        Ok(GraphOutbound {
            tag: self.tag,
            kind,
        })
    }
}

impl From<&GraphGroup> for GroupDto {
    fn from(group: &GraphGroup) -> Self {
        Self {
            tag: group.tag.clone(),
            members: group.members.clone(),
            strategy: match &group.strategy {
                GraphStrategy::RoundRobin => StrategyDto::RoundRobin,
                GraphStrategy::LeastPing { fallback } => StrategyDto::LeastPing {
                    fallback: fallback.clone(),
                },
            },
        }
    }
}

impl From<GroupDto> for GraphGroup {
    fn from(group: GroupDto) -> Self {
        Self {
            tag: group.tag,
            members: group.members,
            strategy: match group.strategy {
                StrategyDto::RoundRobin => GraphStrategy::RoundRobin,
                StrategyDto::LeastPing { fallback } => GraphStrategy::LeastPing { fallback },
            },
        }
    }
}

impl From<&GraphObservatory> for ObservatoryDto {
    fn from(observer: &GraphObservatory) -> Self {
        Self {
            members: observer.members.clone(),
            probe_url: observer.probe_url.expose().to_owned(),
            interval_nanos: u64::try_from(observer.interval.as_nanos()).unwrap_or(u64::MAX),
            enable_concurrency: observer.enable_concurrency,
        }
    }
}

impl From<ObservatoryDto> for GraphObservatory {
    fn from(observer: ObservatoryDto) -> Self {
        Self {
            members: observer.members,
            probe_url: vpn_domain::client::Secret::new(observer.probe_url),
            interval: std::time::Duration::from_nanos(observer.interval_nanos),
            enable_concurrency: observer.enable_concurrency,
        }
    }
}

impl From<&GraphTarget> for TargetDto {
    fn from(target: &GraphTarget) -> Self {
        match target {
            GraphTarget::Outbound(tag) => Self::Outbound { tag: tag.clone() },
            GraphTarget::Group(tag) => Self::Group { tag: tag.clone() },
        }
    }
}

impl From<TargetDto> for GraphTarget {
    fn from(target: TargetDto) -> Self {
        match target {
            TargetDto::Outbound { tag } => Self::Outbound(tag),
            TargetDto::Group { tag } => Self::Group(tag),
        }
    }
}

impl From<&GraphRule> for RuleDto {
    fn from(rule: &GraphRule) -> Self {
        Self {
            condition: MatchDto::from(&rule.condition),
            target: TargetDto::from(&rule.target),
        }
    }
}

impl From<&GraphMatch> for MatchDto {
    fn from(condition: &GraphMatch) -> Self {
        match condition {
            GraphMatch::AnyDestination => Self::AnyDestination,
            GraphMatch::Domain(values) => Self::Domain {
                values: values.clone(),
            },
            GraphMatch::DomainSuffix(values) => Self::DomainSuffix {
                values: values.clone(),
            },
            GraphMatch::Cidr(values) => Self::Cidr {
                values: values.clone(),
            },
            GraphMatch::Network(values) => Self::networks(values),
            GraphMatch::Any(conditions) => Self::Any {
                conditions: conditions.iter().map(Self::from).collect(),
            },
            GraphMatch::All(conditions) => Self::All {
                conditions: conditions.iter().map(Self::from).collect(),
            },
        }
    }
}
impl MatchDto {
    fn networks(values: &[GraphNetwork]) -> Self {
        Self::Network {
            values: values.iter().map(Into::into).collect(),
        }
    }
}
impl From<&GraphNetwork> for NetworkDto {
    fn from(network: &GraphNetwork) -> Self {
        match network {
            GraphNetwork::Tcp => NetworkDto::Tcp,
            GraphNetwork::Udp => NetworkDto::Udp,
        }
    }
}
impl From<NetworkDto> for GraphNetwork {
    fn from(network: NetworkDto) -> Self {
        match network {
            NetworkDto::Tcp => GraphNetwork::Tcp,
            NetworkDto::Udp => GraphNetwork::Udp,
        }
    }
}
impl MatchDto {
    fn into_match(self, depth: u8, remaining: &mut usize) -> Result<GraphMatch, ClientError> {
        if depth > 8 || *remaining == 0 {
            return Err(ClientError::StorageCorrupt);
        }
        *remaining -= 1;
        Ok(match self {
            Self::AnyDestination => GraphMatch::AnyDestination,
            Self::Domain { values } => GraphMatch::Domain(values),
            Self::DomainSuffix { values } => GraphMatch::DomainSuffix(values),
            Self::Cidr { values } => GraphMatch::Cidr(values),
            Self::Network { values } => {
                GraphMatch::Network(values.into_iter().map(Into::into).collect())
            }
            Self::Any { conditions } => {
                GraphMatch::Any(restore_conditions(conditions, depth, remaining)?)
            }
            Self::All { conditions } => {
                GraphMatch::All(restore_conditions(conditions, depth, remaining)?)
            }
        })
    }
}

fn restore_conditions(
    conditions: Vec<MatchDto>,
    depth: u8,
    remaining: &mut usize,
) -> Result<Vec<GraphMatch>, ClientError> {
    conditions
        .into_iter()
        .map(|condition| condition.into_match(depth + 1, remaining))
        .collect()
}

#[cfg(test)]
mod tests;
