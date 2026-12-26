use super::*;
const RULE_FIELDS: &[&str] = &[
    "type",
    "domain",
    "ip",
    "network",
    "inboundTag",
    "outboundTag",
    "balancerTag",
];
pub(super) fn parse_rule(rule: &Value, inbound: Option<&str>) -> Result<GraphRule, ClientError> {
    fields(rule, RULE_FIELDS)?;
    check_empty(rule, "type", |kind| kind.as_str() == Some("field"))?;
    let inbound_tags = strings(rule, "inboundTag")?;
    if inbound_tags.iter().any(|tag| Some(*tag) != inbound) {
        return Err(ClientError::UnsupportedFeature);
    }
    let condition = rule_condition(rule)?;
    let target = match (
        optional_str(rule, "outboundTag")?,
        optional_str(rule, "balancerTag")?,
    ) {
        (Some(tag), None) => GraphTarget::Outbound(tag.to_owned()),
        (None, Some(tag)) => GraphTarget::Group(tag.to_owned()),
        _ => return Err(ClientError::InvalidSubscription),
    };
    Ok(GraphRule { condition, target })
}
fn rule_condition(rule: &Value) -> Result<GraphMatch, ClientError> {
    let mut conditions = Vec::new();
    if rule.get("domain").is_some() {
        conditions.push(parse_domains(rule)?);
    }
    if rule.get("ip").is_some() {
        conditions.push(parse_ips(rule)?);
    }
    if let Some(network) = rule.get("network") {
        conditions.push(parse_network(network)?);
    }
    Ok(match conditions.len() {
        0 => GraphMatch::AnyDestination,
        1 => conditions.remove(0),
        _ => GraphMatch::All(conditions),
    })
}
fn parse_ips(rule: &Value) -> Result<GraphMatch, ClientError> {
    Ok(GraphMatch::Cidr(
        strings(rule, "ip")?
            .into_iter()
            .map(cidr)
            .collect::<Result<_, _>>()?,
    ))
}

fn parse_domains(rule: &Value) -> Result<GraphMatch, ClientError> {
    let mut exact = Vec::new();
    let mut suffix = Vec::new();
    for value in strings(rule, "domain")? {
        if let Some(name) = value.strip_prefix("full:") {
            exact.push(endpoint_host(name)?);
        } else if let Some(name) = value.strip_prefix("domain:") {
            suffix.push(endpoint_host(name)?);
        } else {
            return Err(ClientError::UnsupportedFeature);
        }
    }
    match (exact.is_empty(), suffix.is_empty()) {
        (false, true) => Ok(GraphMatch::Domain(exact)),
        (true, false) => Ok(GraphMatch::DomainSuffix(suffix)),
        (false, false) => Ok(GraphMatch::Any(vec![
            GraphMatch::Domain(exact),
            GraphMatch::DomainSuffix(suffix),
        ])),
        (true, true) => Err(ClientError::InvalidSubscription),
    }
}

fn parse_network(value: &Value) -> Result<GraphMatch, ClientError> {
    let value = value.as_str().ok_or(ClientError::InvalidSubscription)?;
    let mut networks = Vec::new();
    for network in value.split(',').map(str::trim) {
        let network = match network {
            "tcp" => GraphNetwork::Tcp,
            "udp" => GraphNetwork::Udp,
            _ => return Err(ClientError::UnsupportedFeature),
        };
        if !networks.contains(&network) {
            networks.push(network);
        }
    }
    Ok(GraphMatch::Network(networks))
}

fn cidr(value: &str) -> Result<String, ClientError> {
    let (address, prefix) = match value.split_once('/') {
        Some((address, prefix)) => (address.parse::<IpAddr>(), Some(prefix.parse::<u32>())),
        None => (value.parse::<IpAddr>(), None),
    };
    let address = address.map_err(|_| ClientError::UnsupportedFeature)?;
    let prefix = prefix
        .transpose()
        .map_err(|_| ClientError::InvalidSubscription)?;
    match address {
        IpAddr::V4(address) => ipv4_cidr(address, prefix),
        IpAddr::V6(address) => ipv6_cidr(address, prefix),
    }
}
fn ipv4_cidr(address: Ipv4Addr, prefix: Option<u32>) -> Result<String, ClientError> {
    let prefix = prefix.unwrap_or(32);
    if prefix > 32 {
        return Err(ClientError::InvalidSubscription);
    }
    let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
    Ok(format!(
        "{}/{}",
        Ipv4Addr::from(u32::from(address) & mask),
        prefix
    ))
}
fn ipv6_cidr(address: Ipv6Addr, prefix: Option<u32>) -> Result<String, ClientError> {
    let prefix = prefix.unwrap_or(128);
    if prefix > 128 {
        return Err(ClientError::InvalidSubscription);
    }
    let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
    Ok(format!(
        "{}/{}",
        Ipv6Addr::from(u128::from(address) & mask),
        prefix
    ))
}
