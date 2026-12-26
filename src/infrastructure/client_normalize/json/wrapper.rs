use super::*;

pub(super) fn standalone_xray_xhttp<'a>(
    document: &Value,
    outbounds: &'a [Value],
) -> Option<&'a Value> {
    let (proxy, static_outbounds) = outbounds.split_first()?;
    // AsIs and no rules leave the first outbound as the only route. A plain global DNS
    // list is unused by this route; its outbound has no local DNS resolution directive.
    (is_proxy_outbound(proxy)
        && proxy.get("protocol").is_some_and(Value::is_string)
        && xray::uses_xhttp(proxy)
        && fields(
            document,
            &["outbounds", "inbounds", "log", "remarks", "routing", "dns"],
        )
        .is_ok()
        && wrapper_options(document, true).is_ok()
        && check_empty(document, "inbounds", simple_inbounds).is_ok()
        && baseline_xray_routing(document)
        && static_outbounds.iter().all(empty_static_outbound))
    .then_some(proxy)
}
fn simple_inbounds(value: &Value) -> bool {
    value.as_array().is_some_and(|inbounds| {
        inbounds.iter().all(|inbound| {
            matches!(
                inbound.get("protocol").and_then(Value::as_str),
                Some("socks" | "http")
            )
        })
    })
}
fn empty_static_outbound(outbound: &Value) -> bool {
    matches!(static_xray_outbound(outbound, true), Ok(true))
        && check_empty(outbound, "settings", |settings| {
            settings.as_object().is_some_and(Map::is_empty)
        })
        .is_ok()
}
pub(super) fn baseline_xray_routing(document: &Value) -> bool {
    check_empty(document, "routing", |routing| {
        fields(routing, &["domainStrategy", "rules"]).is_ok()
            && check_empty(routing, "domainStrategy", |strategy| {
                strategy.as_str() == Some("AsIs")
            })
            .is_ok()
            && check_empty(routing, "rules", |rules| {
                rules.as_array().is_some_and(Vec::is_empty)
            })
            .is_ok()
    })
    .is_ok()
        && baseline_dns(document)
}
fn baseline_dns(document: &Value) -> bool {
    check_empty(document, "dns", |dns| {
        fields(dns, &["servers"]).is_ok()
            && check_empty(dns, "servers", |servers| {
                servers.as_array().is_some_and(|servers| {
                    servers.iter().all(|server| {
                        server
                            .as_str()
                            .is_some_and(|ip| ip.parse::<IpAddr>().is_ok())
                    })
                })
            })
            .is_ok()
    })
    .is_ok()
}

pub(super) fn parse_wrapped_xhttp(
    document: &Value,
    outbound: &Value,
) -> Result<ProxyProfile, ClientError> {
    let mut profile = parse_outbound(outbound)?;
    apply_wrapper_name(&mut profile, optional_str(document, "remarks")?);
    let source =
        serde_json::to_string_pretty(document).map_err(|_| ClientError::InvalidSubscription)?;
    profile.source = Some(vpn_domain::client::Secret::new(source));
    Ok(profile)
}

const CONFIG_SECTIONS: &[&str] = &[
    "outbounds",
    "inbounds",
    "log",
    "remarks",
    "routing",
    "route",
    "dns",
    "api",
    "stats",
    "policy",
    "observatory",
    "burstObservatory",
    "fakedns",
    "reverse",
    "services",
    "endpoints",
    "experimental",
    "ntp",
    "metrics",
    "transport",
];
pub(super) fn independent_outbounds(
    document: &Value,
    outbounds: &[Value],
    xray: bool,
) -> Result<bool, ClientError> {
    // Only recognize configuration sections here. An API error envelope may also have an outbounds field.
    fields(document, CONFIG_SECTIONS).map_err(|_| ClientError::InvalidSubscription)?;
    Ok(
        fields(document, &["outbounds", "inbounds", "log", "remarks"]).is_ok()
            && wrapper_options(document, xray).is_ok()
            && outbounds
                .iter()
                .all(|outbound| static_xray_outbound(outbound, true).is_ok()),
    )
}

pub(super) fn wrapper_protocol(outbounds: &[Value]) -> Option<&'static str> {
    let mut protocols = outbounds
        .iter()
        .filter(|value| is_proxy_outbound(value))
        .map(outbound_protocol);
    let first = protocols.next().flatten()?;
    protocols.all(|label| label == Some(first)).then_some(first)
}

pub(super) fn append_subscription_wrapper(
    document: &Value,
    outbounds: &Value,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    let Some(outbounds) = outbounds.as_array() else {
        return append_subscription_outbound(document, None, profiles);
    };
    if outbounds.len() > MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    if !outbounds.iter().any(is_proxy_outbound) {
        return append_subscription_outbound(document, None, profiles);
    }
    let name = optional_str(document, "remarks")?.unwrap_or_default();
    append_named(document, outbounds, name, profiles)
}
fn append_named(
    document: &Value,
    outbounds: &[Value],
    name: &str,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    if let Some(outbound) = standalone_xray_xhttp(document, outbounds) {
        return append_normalized_outbound(
            outbound,
            Some(name),
            parse_wrapped_xhttp(document, outbound),
            profiles,
        );
    }
    if xray_graph::recognizes(document) {
        return profiles.append(xray_graph::parse(document), true, |reason| {
            unavailable_wrapper(outbounds, name, reason)
        });
    }
    append_independent(document, outbounds, name, profiles)
}
fn append_independent(
    document: &Value,
    outbounds: &[Value],
    name: &str,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    let xray = outbounds
        .iter()
        .filter(|outbound| is_proxy_outbound(outbound))
        .all(|outbound| outbound.get("protocol").is_some_and(Value::is_string));
    if !independent_outbounds(document, outbounds, xray)? {
        return append_unavailable_wrapper(outbounds, name, profiles);
    }
    let single_proxy = outbounds
        .iter()
        .filter(|value| is_proxy_outbound(value))
        .count()
        == 1;
    for outbound in outbounds {
        if !static_xray_outbound(outbound, true)? {
            append_subscription_outbound(outbound, single_proxy.then_some(name), profiles)?;
        }
    }
    Ok(())
}
pub(super) fn append_proxies(
    document: &Value,
    outbounds: &[Value],
    profiles: &mut Vec<ProxyProfile>,
    budget: &mut NormalizationBudget,
) -> Result<(), ClientError> {
    fields(document, &["outbounds", "inbounds", "log"])?;
    if outbounds.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    let xray = outbounds
        .iter()
        .all(|outbound| outbound.get("protocol").is_some_and(Value::is_string));
    wrapper_options(document, xray)?;
    if outbounds.len() > MAX_PROFILES - profiles.len() {
        return Err(ClientError::PayloadTooLarge);
    }
    for outbound in outbounds {
        if static_xray_outbound(outbound, xray)? {
            continue;
        }
        budget.retain(parse_outbound(outbound)?, profiles)?;
    }
    Ok(())
}
