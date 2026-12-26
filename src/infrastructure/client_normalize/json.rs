use serde_json::{Map, Value};
use std::net::IpAddr;
use vpn_application::client::{ProfileUnavailableReason, UnavailableProfile};
use vpn_domain::client::TcpProbeEndpoint;

use super::subscription::{SubscriptionProfiles, is_tcp_transport, protocol_label};
use super::{
    AlpnProtocols, ClientError, MAX_PROFILES, NormalizationBudget, ProxyProfile, blazecore,
    endpoint_host, links, sing_box, xray, xray_graph,
};

pub(super) fn parse_document(
    text: &str,
    budget: &mut NormalizationBudget,
) -> Result<Vec<ProxyProfile>, ClientError> {
    parse_document_value(parse_value(text)?, budget)
}

fn parse_document_value(
    value: Value,
    budget: &mut NormalizationBudget,
) -> Result<Vec<ProxyProfile>, ClientError> {
    if !value.is_array() && !value.is_object() {
        return Err(ClientError::UnsupportedFormat);
    }
    let items = value
        .as_array()
        .map_or(std::slice::from_ref(&value), Vec::as_slice);
    let mut profiles = Vec::new();
    for item in items {
        append_profiles(item, &mut profiles, budget)?;
    }
    if profiles.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(profiles)
}

fn append_profiles(
    value: &Value,
    profiles: &mut Vec<ProxyProfile>,
    budget: &mut NormalizationBudget,
) -> Result<(), ClientError> {
    if blazecore::recognizes(value) {
        for (name, outbound) in &blazecore::outbounds(value)? {
            if profiles.len() == MAX_PROFILES {
                return Err(ClientError::PayloadTooLarge);
            }
            budget.retain(blazecore::parse(value, name, outbound)?, profiles)?;
        }
        return Ok(());
    }
    if let Some(outbounds) = value.get("outbounds") {
        return append_wrapped_outbounds(value, outbounds, profiles, budget);
    }
    if profiles.len() == MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    let profile = match value.as_str() {
        Some(link) => links::parse_share_link(link.trim(), budget)?,
        None => parse_outbound(value)?,
    };
    budget.retain(profile, profiles)
}

fn append_wrapped_outbounds(
    document: &Value,
    outbounds: &Value,
    profiles: &mut Vec<ProxyProfile>,
    budget: &mut NormalizationBudget,
) -> Result<(), ClientError> {
    let outbounds = outbounds
        .as_array()
        .ok_or(ClientError::InvalidSubscription)?;
    if let Some(outbound) = standalone_xray_xhttp(document, outbounds) {
        if profiles.len() == MAX_PROFILES {
            return Err(ClientError::PayloadTooLarge);
        }
        return budget.retain(parse_wrapped_xhttp(document, outbound)?, profiles);
    }
    if xray_graph::recognizes(document) {
        if profiles.len() == MAX_PROFILES {
            return Err(ClientError::PayloadTooLarge);
        }
        return budget.retain(xray_graph::parse(document)?, profiles);
    }
    append_proxies(document, outbounds, profiles, budget)
}

fn wrapper_options(document: &Value, xray: bool) -> Result<(), ClientError> {
    check_empty(document, "inbounds", |value| {
        value
            .as_array()
            .is_some_and(|items| xray || items.is_empty())
    })?;
    check_empty(document, "log", |value| {
        value
            .as_object()
            .is_some_and(|items| xray || items.is_empty())
    })
}

fn static_xray_outbound(outbound: &Value, xray: bool) -> Result<bool, ClientError> {
    let protocol = outbound.get("protocol").and_then(Value::as_str);
    let static_outbound = xray && matches!(protocol, Some("freedom" | "blackhole"));
    if static_outbound {
        fields(outbound, &["protocol", "tag", "settings"])?;
    }
    Ok(static_outbound)
}

fn parse_outbound(value: &Value) -> Result<ProxyProfile, ClientError> {
    if value.get("containers").is_some() {
        return super::amnezia::parse_bundle(value);
    }
    let mut profile = match (value.get("protocol"), value.get("type")) {
        (Some(protocol), None) if protocol.is_string() => xray::parse_outbound(value),
        (None, Some(_)) => sing_box::parse_outbound(value),
        (Some(_), Some(_)) => Err(ClientError::UnsupportedFeature),
        (_, None) => Err(ClientError::UnsupportedFormat),
    }?;
    let source =
        serde_json::to_string_pretty(value).map_err(|_| ClientError::InvalidSubscription)?;
    profile.source = Some(vpn_domain::client::Secret::new(source));
    Ok(profile)
}

pub(super) fn append_subscription_entries(
    text: &str,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    let mut value = parse_value(text)?;
    if blazecore::recognizes(&value) {
        profiles.result.routing = super::policy::take_provider(&mut value)?;
    }
    let items = value
        .as_array()
        .map_or(std::slice::from_ref(&value), Vec::as_slice);
    for item in items {
        reject_error_envelope(item)?;
        if blazecore::recognizes(item) {
            append_core(item, profiles)?;
            continue;
        }
        match (item.as_str(), item.get("outbounds")) {
            (Some(link), _) => profiles.append_link(link.trim())?,
            (_, Some(outbounds)) => append_subscription_wrapper(item, outbounds, profiles)?,
            _ => append_subscription_outbound(item, None, profiles)?,
        }
    }
    Ok(())
}

fn reject_error_envelope(item: &Value) -> Result<(), ClientError> {
    if ["error", "errors", "message"]
        .iter()
        .any(|key| item.get(key).is_some())
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}
fn append_core(item: &Value, profiles: &mut SubscriptionProfiles) -> Result<(), ClientError> {
    for (name, outbound) in &blazecore::outbounds(item)? {
        let profile = blazecore::parse(item, name, outbound);
        append_normalized_outbound(outbound, Some(name), profile, profiles)?;
    }
    Ok(())
}

fn append_unavailable_wrapper(
    outbounds: &[Value],
    name: &str,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    profiles.append(Err(ClientError::UnsupportedFeature), true, |reason| {
        unavailable_wrapper(outbounds, name, reason)
    })
}

fn unavailable_wrapper(
    outbounds: &[Value],
    name: &str,
    reason: ProfileUnavailableReason,
) -> UnavailableProfile {
    let protocol = wrapper_protocol(outbounds);
    let mut proxies = outbounds
        .iter()
        .filter(|outbound| is_proxy_outbound(outbound));
    let only_proxy = proxies.next().filter(|_| proxies.next().is_none());
    UnavailableProfile::new(name, protocol, reason)
        .with_probe_endpoint(only_proxy.and_then(tcp_probe_endpoint))
}

mod wrapper;
use wrapper::*;
fn append_subscription_outbound(
    outbound: &Value,
    wrapper_name: Option<&str>,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    if !is_proxy_outbound(outbound) {
        return profiles.append(Err(ClientError::InvalidSubscription), false, |reason| {
            UnavailableProfile::new("", None, reason)
        });
    }
    let mut result = parse_outbound(outbound);
    if let Ok(profile) = &mut result {
        apply_wrapper_name(profile, wrapper_name);
    }
    append_normalized_outbound(outbound, wrapper_name, result, profiles)
}

fn apply_wrapper_name(profile: &mut ProxyProfile, name: Option<&str>) {
    if let Some(name) = name {
        let label = UnavailableProfile::new(name, None, ProfileUnavailableReason::Unsupported).name;
        if !label.is_empty() {
            profile.name = label;
        }
    }
}

fn append_normalized_outbound(
    outbound: &Value,
    wrapper_name: Option<&str>,
    result: Result<ProxyProfile, ClientError>,
    profiles: &mut SubscriptionProfiles,
) -> Result<(), ClientError> {
    profiles.append(result, true, |reason| {
        let name = wrapper_name
            .filter(|name| !name.is_empty())
            .or_else(|| outbound.get("tag").and_then(Value::as_str));
        let row = UnavailableProfile::new(
            name.unwrap_or_default(),
            outbound_protocol(outbound),
            reason,
        );
        if reason.supports_tcp_probe() {
            return row.with_probe_endpoint(tcp_probe_endpoint(outbound));
        }
        row
    })
}

fn tcp_probe_endpoint(outbound: &Value) -> Option<TcpProbeEndpoint> {
    if ["detour", "proxySettings", "sendThrough"]
        .iter()
        .any(|key| outbound.get(key).is_some())
    {
        return None;
    }
    let (host, port) = if let Some(kind) = outbound.get("protocol").and_then(Value::as_str) {
        xray_tcp_address(kind, outbound)?
    } else {
        sing_box_tcp_address(outbound)?
    };
    TcpProbeEndpoint::new(&endpoint_host(host).ok()?, port)
}
fn xray_tcp_address<'a>(kind: &str, outbound: &'a Value) -> Option<(&'a str, u16)> {
    let stream = outbound.get("streamSettings");
    if let Some(stream) = stream {
        if !stream.is_object() || stream.get("sockopt").is_some() {
            return None;
        }
        if stream
            .get("network")
            .is_some_and(|network| !network.as_str().is_some_and(is_tcp_transport))
        {
            return None;
        }
    }
    let server = xray::endpoint(kind, outbound.get("settings")?).ok()?;
    Some((string(server, "address").ok()?, port(server, "port").ok()?))
}
fn sing_box_tcp_address(outbound: &Value) -> Option<(&str, u16)> {
    let kind = outbound.get("type")?.as_str()?;
    if !matches!(
        kind,
        "socks" | "http" | "vless" | "vmess" | "trojan" | "shadowsocks"
    ) || outbound
        .get("network")
        .is_some_and(|network| !matches!(network.as_str(), Some("" | "tcp")))
        || outbound.get("transport").is_some_and(|transport| {
            !transport
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(is_tcp_transport)
        })
    {
        return None;
    }
    Some((
        string(outbound, "server").ok()?,
        port(outbound, "server_port").ok()?,
    ))
}

fn is_proxy_outbound(value: &Value) -> bool {
    if value.get("containers").is_some() {
        return true;
    }
    if static_xray_outbound(value, true).unwrap_or(true) {
        return false;
    }
    outbound_protocol(value).is_some()
        || value.get("protocol").is_some_and(|protocol| {
            protocol.is_string() && value.get("settings").is_some()
                || protocol.is_object() && value.get("address").is_some()
        })
        || value.get("type").is_some_and(Value::is_string)
            && (value.get("server").is_some() || value.get("server_port").is_some())
}

fn outbound_protocol(value: &Value) -> Option<&'static str> {
    if value.get("containers").is_some() {
        return Some("amnezia");
    }
    value
        .get("protocol")
        .and_then(|value| {
            value
                .as_str()
                .or_else(|| value.get("type").and_then(Value::as_str))
        })
        .or_else(|| value.get("type").and_then(Value::as_str))
        .and_then(protocol_label)
}

mod unique;
pub(crate) use unique::parse_value;

pub(super) fn fields(value: &Value, allowed: &[&str]) -> Result<(), ClientError> {
    let object = value.as_object().ok_or(ClientError::InvalidSubscription)?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

pub(super) fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, ClientError> {
    optional_str(value, key)?.ok_or(ClientError::InvalidSubscription)
}

pub(super) fn optional_str<'a>(
    value: &'a Value,
    key: &str,
) -> Result<Option<&'a str>, ClientError> {
    value
        .get(key)
        .map(|field| field.as_str().ok_or(ClientError::InvalidSubscription))
        .transpose()
}

pub(super) fn flag(value: &Value, key: &str) -> Result<bool, ClientError> {
    value
        .get(key)
        .map(|field| field.as_bool().ok_or(ClientError::InvalidSubscription))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(super) fn tls_alpn(value: &Value) -> Result<AlpnProtocols, ClientError> {
    let Some(field) = value.get("alpn") else {
        return Ok(AlpnProtocols::default());
    };
    let protocols = field.as_array().ok_or(ClientError::InvalidSubscription)?;
    let protocols = protocols
        .iter()
        .map(|protocol| {
            protocol
                .as_str()
                .map(str::to_owned)
                .ok_or(ClientError::InvalidSubscription)
        })
        .collect::<Result<Vec<_>, _>>()?;
    AlpnProtocols::new(protocols).map_err(|_| ClientError::InvalidSubscription)
}

pub(super) fn port(value: &Value, key: &str) -> Result<u16, ClientError> {
    let field = value.get(key).ok_or(ClientError::InvalidSubscription)?;
    field
        .as_u64()
        .and_then(|value| u16::try_from(value).ok())
        .or_else(|| field.as_str().and_then(|value| value.parse().ok()))
        .filter(|value| *value != 0)
        .ok_or(ClientError::InvalidSubscription)
}

pub(super) fn check_empty(
    value: &Value,
    key: &str,
    is_default: impl FnOnce(&Value) -> bool,
) -> Result<(), ClientError> {
    if value.get(key).is_some_and(|option| !is_default(option)) {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

pub(super) fn zero(value: &Value) -> bool {
    value.as_u64() == Some(0) || value.as_str() == Some("0")
}

pub(super) fn host_header(value: &Value) -> Result<Option<&str>, ClientError> {
    let Some(headers) = value.get("headers") else {
        return Ok(None);
    };
    let headers = headers
        .as_object()
        .ok_or(ClientError::InvalidSubscription)?;
    match headers.iter().next() {
        None => Ok(None),
        Some((key, value)) if key.eq_ignore_ascii_case("host") && headers.len() == 1 => value
            .as_str()
            .map(Some)
            .ok_or(ClientError::InvalidSubscription),
        _ => Err(ClientError::UnsupportedFeature),
    }
}
