//! Translate the preserved provider graph into native BlazeCore records.

use std::collections::HashMap;

use serde_json::{Map, Value, json};
use vpn_domain::client::{
    ClientError, GraphGroup, GraphMatch, GraphNetwork, GraphOutboundKind, GraphStrategy,
    GraphTarget, ProxyGraph, ProxyProtocol, select_least_ping,
};
use vpn_domain::routing::{DnsPolicy, RouteAction, RoutingProfile};

use super::{config, routing};

const MAX_RENDERED_RULES: usize = 4096;

struct Names<'a> {
    outbounds: HashMap<&'a str, (String, &'a GraphOutboundKind)>,
    groups: HashMap<&'a str, String>,
}

impl<'a> Names<'a> {
    fn new(graph: &'a ProxyGraph) -> Self {
        Self {
            outbounds: graph
                .outbounds
                .iter()
                .enumerate()
                .map(|(index, outbound)| {
                    (
                        outbound.tag.as_str(),
                        (format!("blazer-graph-outbound-{index}"), &outbound.kind),
                    )
                })
                .collect(),
            groups: graph
                .groups
                .iter()
                .enumerate()
                .map(|(index, group)| (group.tag.as_str(), format!("blazer-graph-group-{index}")))
                .collect(),
        }
    }

    fn target(&self, target: &GraphTarget) -> Result<Option<String>, ClientError> {
        match target {
            GraphTarget::Outbound(tag) => {
                let (name, kind) = self
                    .outbounds
                    .get(tag.as_str())
                    .ok_or(ClientError::InvalidInput)?;
                Ok((!matches!(kind, GraphOutboundKind::Block)).then(|| name.clone()))
            }
            GraphTarget::Group(tag) => self
                .groups
                .get(tag.as_str())
                .cloned()
                .map(Some)
                .ok_or(ClientError::InvalidInput),
        }
    }

    fn member(&self, member: &str) -> Result<String, ClientError> {
        if self.outbounds.contains_key(member) {
            self.target(&GraphTarget::Outbound(member.to_owned()))?
                .ok_or(ClientError::UnsupportedFeature)
        } else {
            self.target(&GraphTarget::Group(member.to_owned()))?
                .ok_or(ClientError::UnsupportedFeature)
        }
    }
}

pub(super) fn validate(graph: &ProxyGraph) -> Result<(), ClientError> {
    graph.validate()?;
    validate_outbounds(graph)?;
    let names = Names::new(graph);
    for group in &graph.groups {
        for member in &group.members {
            names.member(member)?;
        }
        if matches!(group.strategy, GraphStrategy::LeastPing { .. }) {
            names
                .target(&select_least_ping(graph, group, &[])?)?
                .ok_or(ClientError::UnsupportedFeature)?;
        }
    }
    Ok(())
}
fn validate_outbounds(graph: &ProxyGraph) -> Result<(), ClientError> {
    for outbound in &graph.outbounds {
        if let GraphOutboundKind::Proxy(profile) = &outbound.kind {
            if matches!(profile.protocol, ProxyProtocol::Graph(_)) {
                return Err(ClientError::UnsupportedFeature);
            }
            config::validate(profile)?;
        }
    }
    Ok(())
}
pub(super) fn entry_chain(graph: &ProxyGraph) -> Result<Value, ClientError> {
    Names::new(graph)
        .target(&graph.default_target)?
        .map(Value::String)
        .ok_or(ClientError::UnsupportedFeature)
}

fn target_tag(target: &GraphTarget) -> &str {
    match target {
        GraphTarget::Outbound(tag) | GraphTarget::Group(tag) => tag.as_str(),
    }
}
pub(super) fn can_probe_default(graph: &ProxyGraph) -> bool {
    let mut has_proxy = false;
    let valid = visit_default(graph, |kind| {
        has_proxy |= matches!(kind, GraphOutboundKind::Proxy(_));
        !matches!(kind, GraphOutboundKind::Direct)
    });
    valid && has_proxy
}

pub(super) fn visit_default(
    graph: &ProxyGraph,
    mut visit: impl FnMut(&GraphOutboundKind) -> bool,
) -> bool {
    let mut pending = vec![target_tag(&graph.default_target)];
    let mut visited = std::collections::HashSet::new();
    while let Some(tag) = pending.pop() {
        if !visited.insert(tag) {
            continue;
        }
        if let Some(outbound) = graph.outbounds.iter().find(|outbound| outbound.tag == tag) {
            if !visit(&outbound.kind) {
                return false;
            }
        } else if let Some(group) = graph.groups.iter().find(|group| group.tag == tag) {
            queue_members(group, &mut pending);
        } else {
            return false;
        }
    }
    true
}
fn queue_members<'a>(group: &'a GraphGroup, pending: &mut Vec<&'a str>) {
    pending.extend(group.members.iter().map(String::as_str));
    if let GraphStrategy::LeastPing {
        fallback: Some(fallback),
        ..
    } = &group.strategy
    {
        pending.push(fallback);
    }
}
pub(super) fn configure(
    mut listener: Value,
    graph: &ProxyGraph,
    user_routing: Option<&RoutingProfile>,
) -> Result<Value, ClientError> {
    validate(graph)?;
    let names = Names::new(graph);
    let mut document = json!({
        "version": 1,
        "outbounds": render_outbounds(graph, &names)?,
        "groups": render_groups(graph, &names)?,
    });
    let rules = render_rules(graph, user_routing, &names)?;
    apply_dns(&mut listener, &graph.dns);
    if let Some(user_routing) = user_routing {
        apply_dns(&mut listener, &user_routing.input.dns);
    }
    config::add_ingress(
        &mut document,
        config::MAIN_INGRESS,
        listener,
        rules,
        routing::reject(),
    );
    Ok(document)
}

fn render_outbounds(
    graph: &ProxyGraph,
    names: &Names<'_>,
) -> Result<Map<String, Value>, ClientError> {
    let mut outbounds = Map::new();
    for outbound in &graph.outbounds {
        let chain = match &outbound.kind {
            GraphOutboundKind::Proxy(profile) => config::client_chain(profile)?,
            GraphOutboundKind::Direct => json!({"protocol": {"type": "direct"}}),
            GraphOutboundKind::Block => continue,
        };
        let name = &names
            .outbounds
            .get(outbound.tag.as_str())
            .ok_or(ClientError::InvalidInput)?
            .0;
        outbounds.insert(name.clone(), config::json_outbound(chain));
    }
    Ok(outbounds)
}

fn render_groups(graph: &ProxyGraph, names: &Names<'_>) -> Result<Map<String, Value>, ClientError> {
    graph
        .groups
        .iter()
        .map(|group| render_group(graph, names, group))
        .collect()
}
fn render_group(
    graph: &ProxyGraph,
    names: &Names<'_>,
    group: &GraphGroup,
) -> Result<(String, Value), ClientError> {
    let mut tags = group.members.clone();
    let initial = selector_default(graph, group, names, &mut tags)?;
    let strategy = match &group.strategy {
        GraphStrategy::RoundRobin => "round-robin",
        GraphStrategy::LeastPing { .. } => "selector",
    };
    let members = tags
        .iter()
        .map(|member| names.member(member).map(|name| json!({"chain": [name]})))
        .collect::<Result<Vec<_>, _>>()?;
    let name = names
        .groups
        .get(group.tag.as_str())
        .ok_or(ClientError::InvalidInput)?;
    let mut group = json!({"type": strategy, "client_chains": members});
    if let Some(initial) = initial {
        group["default"] = json!(initial);
    }
    Ok((name.clone(), group))
}
fn selector_default(
    graph: &ProxyGraph,
    group: &vpn_domain::client::GraphGroup,
    names: &Names<'_>,
    tags: &mut Vec<String>,
) -> Result<Option<String>, ClientError> {
    if matches!(group.strategy, GraphStrategy::RoundRobin) {
        return Ok(None);
    }
    let GraphTarget::Outbound(tag) = select_least_ping(graph, group, &[])? else {
        return Err(ClientError::UnsupportedFeature);
    };
    if !tags.contains(&tag) {
        tags.push(tag.clone());
    }
    names.member(&tag).map(Some)
}

pub(super) fn member_name(graph: &ProxyGraph, tag: &str) -> Result<String, ClientError> {
    Names::new(graph).member(tag)
}

pub(super) fn group_name(index: usize) -> String {
    format!("blazer-graph-group-{index}")
}

pub(super) fn needs_observer(profile: &vpn_domain::client::ProxyProfile) -> bool {
    matches!(&profile.protocol, ProxyProtocol::Graph(graph) if graph.observatory.is_some() || graph.groups.iter().any(|group| matches!(group.strategy, GraphStrategy::LeastPing { .. })))
}

fn render_rules(
    graph: &ProxyGraph,
    user: Option<&RoutingProfile>,
    names: &Names<'_>,
) -> Result<Vec<Value>, ClientError> {
    let mut rules = Vec::new();
    if let Some(user) = user {
        user.input.validate()?;
        for rule in &user.input.rules {
            let rendered = routing::render_rule(rule)?;
            if rule.action == RouteAction::Proxy {
                append_provider_rules(&mut rules, graph, names, Some(&rendered["match"]))?;
            } else {
                push_rule(&mut rules, rendered)?;
            }
        }
    }
    append_provider_rules(&mut rules, graph, names, None)?;
    Ok(rules)
}

fn append_provider_rules(
    rules: &mut Vec<Value>,
    graph: &ProxyGraph,
    names: &Names<'_>,
    gate: Option<&Value>,
) -> Result<(), ClientError> {
    for rule in &graph.rules {
        let condition = condition(&rule.condition);
        let condition = gate.map_or_else(
            || condition.clone(),
            |gate| json!({"all": [gate, condition]}),
        );
        push_rule(rules, action(condition, &rule.target, names)?)?;
    }
    let fallback = gate
        .cloned()
        .unwrap_or_else(|| json!({"any_destination": true}));
    push_rule(rules, action(fallback, &graph.default_target, names)?)
}

fn push_rule(rules: &mut Vec<Value>, rule: Value) -> Result<(), ClientError> {
    if rules.len() >= MAX_RENDERED_RULES {
        return Err(ClientError::UnsupportedFeature);
    }
    rules.push(rule);
    Ok(())
}

fn action(condition: Value, target: &GraphTarget, names: &Names<'_>) -> Result<Value, ClientError> {
    let action = names
        .target(target)?
        .map_or_else(routing::reject, |target| routing::route(&target));
    Ok(json!({"match": condition, "action": action, "no_resolve": true}))
}

fn condition(value: &GraphMatch) -> Value {
    match value {
        GraphMatch::AnyDestination => json!({"any_destination": true}),
        GraphMatch::Domain(values) => json!({"domain": values}),
        GraphMatch::DomainSuffix(values) => json!({"domain_suffix": values}),
        GraphMatch::Cidr(values) => json!({"ip_cidr": values}),
        GraphMatch::Network(networks) => {
            json!({"network": networks.iter().map(|network| match network { GraphNetwork::Tcp => "tcp", GraphNetwork::Udp => "udp" }).collect::<Vec<_>>()})
        }
        GraphMatch::Any(conditions) => {
            json!({"any": conditions.iter().map(condition).collect::<Vec<_>>()})
        }
        GraphMatch::All(conditions) => {
            json!({"all": conditions.iter().map(condition).collect::<Vec<_>>()})
        }
    }
}

fn apply_dns(listener: &mut Value, policy: &DnsPolicy) {
    if let Some(server) = routing::dns_server(policy) {
        listener["dns"] = json!({"servers": [server]});
    }
}

#[cfg(test)]
mod tests;
