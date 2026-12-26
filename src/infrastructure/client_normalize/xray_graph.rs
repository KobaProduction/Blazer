//! Strict conversion of one complete Xray routing graph into client contracts.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use serde_json::Value;
use vpn_domain::client::{
    GraphGroup, GraphMatch, GraphNetwork, GraphObservatory, GraphOutbound, GraphOutboundKind,
    GraphRule, GraphStrategy, GraphTarget, ProxyGraph,
};
use vpn_domain::routing::DnsPolicy;

use super::json::{check_empty, fields, optional_str, port, string, zero};
use super::{
    ClientError, MAX_PROFILES, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport, Secret,
    endpoint_host, make_profile, xray,
};

pub(super) fn recognizes(document: &Value) -> bool {
    document.get("routing").is_some()
        && document
            .get("outbounds")
            .and_then(Value::as_array)
            .is_some_and(|outbounds| {
                !outbounds.is_empty()
                    && outbounds
                        .iter()
                        .all(|outbound| outbound.get("protocol").is_some_and(Value::is_string))
            })
}

const GRAPH_FIELDS: &[&str] = &[
    "remarks",
    "outbounds",
    "inbounds",
    "log",
    "routing",
    "dns",
    "observatory",
];
const INBOUND_FIELDS: &[&str] = &[
    "tag",
    "listen",
    "port",
    "protocol",
    "settings",
    "sniffing",
    "streamSettings",
];
const OBSERVER_FIELDS: &[&str] = &[
    "subjectSelector",
    "probeUrl",
    "probeURL",
    "probeInterval",
    "enableConcurrency",
];
pub(super) fn parse(document: &Value) -> Result<ProxyProfile, ClientError> {
    let inbound = validate_document(document)?;
    let outbounds = parse_outbounds(document)?;
    let routing = parse_routing(document)?;
    let groups = parse_groups(routing, &outbounds)?;
    let rules = parse_rules(routing, inbound.as_deref())?;
    let first = outbounds.first().ok_or(ClientError::InvalidSubscription)?;
    let default_target = GraphTarget::Outbound(first.tag.clone());
    let observatory = parse_observatory(document, &outbounds)?;
    let graph = ProxyGraph {
        outbounds,
        groups,
        rules,
        default_target,
        dns: DnsPolicy::Automatic,
        observatory,
    };
    graph.validate().map_err(graph_error)?;
    graph_profile(document, graph)
}
fn validate_document(document: &Value) -> Result<Option<String>, ClientError> {
    fields(document, GRAPH_FIELDS)?;
    validate_log(document)?;
    validate_dns(document)?;
    validate_inbound(document)
}
fn parse_outbounds(document: &Value) -> Result<Vec<GraphOutbound>, ClientError> {
    array(document, "outbounds")?
        .iter()
        .map(parse_outbound)
        .collect::<Result<Vec<_>, _>>()
}
fn parse_routing(document: &Value) -> Result<&Value, ClientError> {
    let routing = document
        .get("routing")
        .ok_or(ClientError::InvalidSubscription)?;
    fields(routing, &["domainStrategy", "rules", "balancers"])?;
    check_empty(routing, "domainStrategy", |value| {
        value.as_str() == Some("AsIs")
    })?;
    Ok(routing)
}
fn parse_rules(routing: &Value, inbound: Option<&str>) -> Result<Vec<GraphRule>, ClientError> {
    array(routing, "rules")?
        .iter()
        .map(|rule| parse_rule(rule, inbound))
        .collect::<Result<Vec<_>, _>>()
}
fn graph_error(error: ClientError) -> ClientError {
    match error {
        ClientError::InvalidInput | ClientError::InvalidUrl => ClientError::InvalidSubscription,
        error => error,
    }
}

fn array<'a>(document: &'a Value, key: &str) -> Result<&'a [Value], ClientError> {
    let Some(value) = document.get(key) else {
        return Ok(&[]);
    };
    let values = value.as_array().ok_or(ClientError::InvalidSubscription)?;
    if values.len() > MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    Ok(values)
}

fn validate_log(document: &Value) -> Result<(), ClientError> {
    let Some(log) = document.get("log") else {
        return Ok(());
    };
    fields(log, &["loglevel"])?;
    check_empty(log, "loglevel", |level| {
        matches!(
            level.as_str(),
            Some("debug" | "info" | "warning" | "error" | "none")
        )
    })
}

fn validate_dns(document: &Value) -> Result<(), ClientError> {
    let Some(dns) = document.get("dns") else {
        return Ok(());
    };
    fields(dns, &["servers"])?;
    check_empty(dns, "servers", |servers| {
        servers.as_array().is_some_and(Vec::is_empty)
    })
}

fn validate_inbound(document: &Value) -> Result<Option<String>, ClientError> {
    let inbounds = array(document, "inbounds")?;
    let inbound = match inbounds {
        [] => return Ok(None),
        [inbound] => inbound,
        _ => return Err(ClientError::UnsupportedFeature),
    };
    fields(inbound, INBOUND_FIELDS)?;
    if !matches!(string(inbound, "protocol")?, "socks" | "http") {
        return Err(ClientError::UnsupportedFeature);
    }
    check_empty(inbound, "listen", |value| {
        matches!(value.as_str(), Some("127.0.0.1" | "::1" | "localhost"))
    })?;
    if inbound.get("port").is_some() {
        port(inbound, "port")?;
    }
    validate_inbound_settings(inbound)?;
    validate_inbound_stream(inbound)?;
    Ok(optional_str(inbound, "tag")?.map(str::to_owned))
}
fn validate_inbound_stream(inbound: &Value) -> Result<(), ClientError> {
    if let Some(sniffing) = inbound.get("sniffing") {
        fields(sniffing, &["enabled"])?;
        check_empty(sniffing, "enabled", |value| value.as_bool() == Some(false))?;
    }
    if let Some(stream) = inbound.get("streamSettings") {
        fields(stream, &["network", "security"])?;
        check_empty(stream, "network", |value| value.as_str() == Some("tcp"))?;
        check_empty(stream, "security", |value| value.as_str() == Some("none"))?;
    }
    Ok(())
}
fn validate_inbound_settings(inbound: &Value) -> Result<(), ClientError> {
    let Some(settings) = inbound.get("settings") else {
        return Ok(());
    };
    let allowed: &[&str] = if string(inbound, "protocol")? == "socks" {
        &["auth", "accounts", "udp", "userLevel"]
    } else {
        &["accounts", "allowTransparent", "userLevel"]
    };
    fields(settings, allowed)?;
    check_empty(settings, "auth", |auth| auth.as_str() == Some("noauth"))?;
    check_empty(settings, "accounts", |accounts| {
        accounts.as_array().is_some_and(Vec::is_empty)
    })?;
    check_empty(settings, "udp", Value::is_boolean)?;
    check_empty(settings, "allowTransparent", |value| {
        value.as_bool() == Some(false)
    })?;
    check_empty(settings, "userLevel", zero)
}

fn parse_outbound(outbound: &Value) -> Result<GraphOutbound, ClientError> {
    let tag = string(outbound, "tag")?.to_owned();
    let kind = match string(outbound, "protocol")? {
        "freedom" => {
            validate_static(outbound)?;
            GraphOutboundKind::Direct
        }
        "blackhole" => {
            validate_static(outbound)?;
            GraphOutboundKind::Block
        }
        _ => {
            let mut profile = xray::parse_outbound(outbound)?;
            profile.source = Some(Secret::new(
                serde_json::to_string_pretty(outbound)
                    .map_err(|_| ClientError::InvalidSubscription)?,
            ));
            GraphOutboundKind::Proxy(Box::new(profile))
        }
    };
    Ok(GraphOutbound { tag, kind })
}

fn validate_static(outbound: &Value) -> Result<(), ClientError> {
    fields(outbound, &["tag", "protocol", "settings"])?;
    check_empty(outbound, "settings", |settings| {
        settings.as_object().is_some_and(serde_json::Map::is_empty)
    })
}

fn parse_groups(
    routing: &Value,
    outbounds: &[GraphOutbound],
) -> Result<Vec<GraphGroup>, ClientError> {
    array(routing, "balancers")?
        .iter()
        .map(|group| {
            fields(group, &["tag", "selector", "strategy", "fallbackTag"])?;
            let strategy = parse_strategy(group)?;
            let selectors = strings(group, "selector")?;
            if selectors.is_empty() {
                return Err(ClientError::InvalidSubscription);
            }
            let members = selected_tags(outbounds, &selectors);
            Ok(GraphGroup {
                tag: string(group, "tag")?.to_owned(),
                members,
                strategy,
            })
        })
        .collect()
}

fn parse_strategy(group: &Value) -> Result<GraphStrategy, ClientError> {
    let strategy = group
        .get("strategy")
        .ok_or(ClientError::UnsupportedFeature)?;
    fields(strategy, &["type", "settings"])?;
    check_empty(strategy, "settings", |settings| {
        settings.as_object().is_some_and(serde_json::Map::is_empty)
    })?;
    let fallback = optional_str(group, "fallbackTag")?
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned);
    match optional_str(strategy, "type")? {
        Some("roundRobin") if fallback.is_none() => Ok(GraphStrategy::RoundRobin),
        Some("leastPing") => Ok(GraphStrategy::LeastPing { fallback }),
        _ => Err(ClientError::UnsupportedFeature),
    }
}
fn selected_tags(outbounds: &[GraphOutbound], selectors: &[&str]) -> Vec<String> {
    outbounds
        .iter()
        .filter(|outbound| {
            selectors
                .iter()
                .any(|prefix| outbound.tag.starts_with(prefix))
        })
        .map(|outbound| outbound.tag.clone())
        .collect()
}
fn parse_observatory(
    document: &Value,
    outbounds: &[GraphOutbound],
) -> Result<Option<GraphObservatory>, ClientError> {
    let Some(observer) = document.get("observatory") else {
        return Ok(None);
    };
    fields(observer, OBSERVER_FIELDS)?;
    let selectors = strings(observer, "subjectSelector")?;
    let members = selected_tags(outbounds, &selectors);
    let probe_url = observer_probe_url(observer)?
        .filter(|url| !url.is_empty())
        .unwrap_or("https://www.google.com/generate_204");
    let enable_concurrency = observer
        .get("enableConcurrency")
        .map(|value| value.as_bool().ok_or(ClientError::InvalidSubscription))
        .transpose()?
        .unwrap_or(false);
    Ok(Some(GraphObservatory {
        members,
        probe_url: Secret::new(probe_url),
        interval: parse_interval(optional_str(observer, "probeInterval")?)?,
        enable_concurrency,
    }))
}

fn observer_probe_url(observer: &Value) -> Result<Option<&str>, ClientError> {
    match (
        optional_str(observer, "probeUrl")?,
        optional_str(observer, "probeURL")?,
    ) {
        (Some(_), Some(_)) => Err(ClientError::InvalidSubscription),
        (url, None) | (None, url) => Ok(url),
    }
}

mod duration;
use duration::*;
fn strings<'a>(document: &'a Value, key: &str) -> Result<Vec<&'a str>, ClientError> {
    array(document, key)?
        .iter()
        .map(|value| value.as_str().ok_or(ClientError::InvalidSubscription))
        .collect()
}

mod rules;
use rules::parse_rule;

fn graph_profile(document: &Value, graph: ProxyGraph) -> Result<ProxyProfile, ClientError> {
    let (host, port) = representative_endpoint(&graph)?;
    let name = optional_str(document, "remarks")?.unwrap_or("Xray configuration");
    let mut profile = make_profile(
        name,
        (&host, port),
        ProxyProtocol::Graph(Box::new(graph)),
        ProxyTransport::Tcp,
        ProxySecurity::None,
    )?;
    profile.source = Some(Secret::new(
        serde_json::to_string_pretty(document).map_err(|_| ClientError::InvalidSubscription)?,
    ));
    Ok(profile)
}
fn representative_endpoint(graph: &ProxyGraph) -> Result<(String, u16), ClientError> {
    let representative = graph
        .outbounds
        .iter()
        .find_map(|outbound| match &outbound.kind {
            GraphOutboundKind::Proxy(profile) => Some(profile),
            _ => None,
        })
        .ok_or(ClientError::UnsupportedFeature)?;
    Ok((representative.host.clone(), representative.port))
}
