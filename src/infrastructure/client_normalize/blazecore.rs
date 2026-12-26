use std::collections::BTreeSet;
use std::net::IpAddr;

use serde_json::{Map, Value, json};

use super::json::{fields, flag, optional_str, string};
use super::{
    ClientError, MAX_PROFILES, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport,
    make_profile, proxy_auth, shadowsocks, trojan, vless, vmess, wireguard,
};

pub(super) fn recognizes(document: &Value) -> bool {
    document.get("outbounds").is_some_and(Value::is_object)
        || document.get("version").is_some()
            && ["inbounds", "chains", "groups"]
                .iter()
                .any(|key| document.get(*key).is_some_and(Value::is_object))
}

const DOCUMENT_FIELDS: &[&str] = &[
    "version",
    "outbounds",
    "chains",
    "groups",
    "inbounds",
    "routing",
    "dns",
];
pub(super) fn outbounds(document: &Value) -> Result<Map<String, Value>, ClientError> {
    fields(document, DOCUMENT_FIELDS)?;
    if document.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(ClientError::UnsupportedFormat);
    }
    let mut outbounds = section(document, "outbounds")?.cloned().unwrap_or_default();
    let declared = outbound_names(&outbounds)?;
    let mut targets = declared.clone();
    append_chains(document, &mut targets, &declared, &mut outbounds)?;
    append_groups(document, &mut targets, &declared, &mut outbounds)?;
    if outbounds.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    if outbounds.len() > MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    validate_ingress(document, &targets)?;
    Ok(outbounds)
}
fn outbound_names(outbounds: &Map<String, Value>) -> Result<BTreeSet<String>, ClientError> {
    let declared: BTreeSet<String> = outbounds.keys().cloned().collect();
    for name in &declared {
        validate_name(name)?;
    }
    Ok(declared)
}
fn append_chains(
    document: &Value,
    targets: &mut BTreeSet<String>,
    declared: &BTreeSet<String>,
    outbounds: &mut Map<String, Value>,
) -> Result<(), ClientError> {
    if let Some(chains) = section(document, "chains")? {
        for (name, chain) in chains {
            insert_target(targets, name)?;
            if chain.get("chain").is_none() {
                return Err(ClientError::InvalidSubscription);
            }
            let endpoint = group_endpoint(chain)?;
            append_member(name, 0, endpoint, declared, outbounds)?;
        }
    }
    Ok(())
}
fn append_groups(
    document: &Value,
    targets: &mut BTreeSet<String>,
    declared: &BTreeSet<String>,
    outbounds: &mut Map<String, Value>,
) -> Result<(), ClientError> {
    if let Some(groups) = section(document, "groups")? {
        for (name, group) in groups {
            insert_target(targets, name)?;
            append_group(name, group, declared, outbounds)?;
        }
    }
    Ok(())
}
type Section<'a> = Option<&'a Map<String, Value>>;

fn section<'a>(document: &'a Value, key: &str) -> Result<Section<'a>, ClientError> {
    document
        .get(key)
        .map(|value| value.as_object().ok_or(ClientError::InvalidSubscription))
        .transpose()
}

fn insert_target(targets: &mut BTreeSet<String>, name: &str) -> Result<(), ClientError> {
    validate_name(name)?;
    if !targets.insert(name.to_owned()) {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), ClientError> {
    if name.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}

fn append_group(
    name: &str,
    group: &Value,
    declared: &BTreeSet<String>,
    outbounds: &mut Map<String, Value>,
) -> Result<(), ClientError> {
    fields(group, &["type", "client_chains"])?;
    if optional_str(group, "type")?.is_some_and(|kind| kind != "round-robin") {
        return Err(ClientError::UnsupportedFeature);
    }
    let members = group
        .get("client_chains")
        .map(one_or_many)
        .filter(|members| !members.is_empty())
        .ok_or(ClientError::InvalidSubscription)?;
    if members.len() > MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    for (index, member) in members.iter().enumerate() {
        append_member(name, index, group_endpoint(member)?, declared, outbounds)?;
    }
    Ok(())
}

fn one_or_many(value: &Value) -> &[Value] {
    value
        .as_array()
        .map_or_else(|| std::slice::from_ref(value), Vec::as_slice)
}

fn append_member(
    name: &str,
    index: usize,
    endpoint: &Value,
    declared: &BTreeSet<String>,
    outbounds: &mut Map<String, Value>,
) -> Result<(), ClientError> {
    match endpoint.as_str() {
        Some(target) if declared.contains(target) => Ok(()),
        Some(_) => Err(ClientError::UnsupportedFeature),
        None => add_inline_outbound(name, index, endpoint, outbounds),
    }
}

fn group_endpoint(member: &Value) -> Result<&Value, ClientError> {
    let Some(chain) = member.get("chain") else {
        return Ok(member);
    };
    fields(member, &["chain"])?;
    match one_or_many(chain) {
        [endpoint] => Ok(endpoint),
        _ => Err(ClientError::UnsupportedFeature),
    }
}

fn add_inline_outbound(
    group: &str,
    index: usize,
    endpoint: &Value,
    outbounds: &mut Map<String, Value>,
) -> Result<(), ClientError> {
    let mut fields = endpoint
        .as_object()
        .ok_or(ClientError::InvalidSubscription)?
        .clone();
    let address = fields
        .remove("address")
        .ok_or(ClientError::InvalidSubscription)?;
    if fields.insert("server".into(), address).is_some() {
        return Err(ClientError::UnsupportedFeature);
    }
    let name = inline_name(fields.remove("name"), group, index)?;
    validate_name(&name)?;
    if outbounds.len() == MAX_PROFILES {
        return Err(ClientError::PayloadTooLarge);
    }
    if outbounds.insert(name, Value::Object(fields)).is_some() {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}
fn inline_name(name: Option<Value>, group: &str, index: usize) -> Result<String, ClientError> {
    name.map_or_else(
        || {
            Ok(format!(
                "{}-{}",
                group.chars().take(24).collect::<String>(),
                index + 1
            ))
        },
        |value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(ClientError::InvalidSubscription)
        },
    )
}
fn validate_listener(inbound: &Value) -> Result<(), ClientError> {
    fields(inbound, &["listen", "protocol", "routing"])?;
    let listen = inbound
        .get("listen")
        .map(one_or_many)
        .ok_or(ClientError::InvalidSubscription)?;
    if listen.is_empty() || !listen.iter().all(Value::is_string) {
        return Err(ClientError::InvalidSubscription);
    }
    let protocol = &inbound["protocol"];
    fields(protocol, &["type"])?;
    if !matches!(string(protocol, "type")?, "mixed" | "socks" | "http") {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}
fn validate_ingress(document: &Value, targets: &BTreeSet<String>) -> Result<(), ClientError> {
    let inbounds = section(document, "inbounds")?;
    let routing = section(document, "routing")?;
    let mut referenced = BTreeSet::new();
    for inbound in inbounds.into_iter().flat_map(Map::values) {
        validate_listener(inbound)?;
        let name = string(inbound, "routing")?;
        let policy = routing
            .and_then(|routing| routing.get(name))
            .ok_or(ClientError::UnsupportedFeature)?;
        validate_policy(policy, targets)?;
        referenced.insert(name);
    }
    if routing.map_or(0, Map::len) != referenced.len() {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn validate_policy(policy: &Value, targets: &BTreeSet<String>) -> Result<(), ClientError> {
    fields(policy, &["rules", "default"])?;
    let action = &policy["default"];
    fields(action, &["type", "target"])?;
    if policy
        .get("rules")
        .is_some_and(|rules| !rules.as_array().is_some_and(Vec::is_empty))
        || string(action, "type")? != "route"
        || !targets.contains(string(action, "target")?)
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

pub(super) fn parse(
    document: &Value,
    name: &str,
    outbound: &Value,
) -> Result<ProxyProfile, ClientError> {
    let dns = document
        .get("dns")
        .map(native_dns)
        .transpose()?
        .unwrap_or_default();
    let mut profile = if dns.is_empty() {
        match parse_simple(name, outbound) {
            Err(ClientError::UnsupportedFeature) => parse_native(name, outbound, dns),
            result => result,
        }
    } else {
        parse_native(name, outbound, dns)
    }?;
    profile.source = Some(editor_source(document, name, outbound)?);
    Ok(profile)
}
fn editor_source(
    document: &Value,
    name: &str,
    outbound: &Value,
) -> Result<vpn_domain::client::Secret, ClientError> {
    let mut source = json!({"version": 1, "outbounds": { (name): outbound }});
    if let Some(dns) = document.get("dns") {
        source["dns"] = dns.clone();
    }
    let source =
        serde_json::to_string_pretty(&source).map_err(|_| ClientError::InvalidSubscription)?;
    Ok(vpn_domain::client::Secret::new(source))
}
fn parse_simple(name: &str, outbound: &Value) -> Result<ProxyProfile, ClientError> {
    fields(outbound, &["server", "protocol"])?;
    let (host, port) = crate::native_profile::endpoint(string(outbound, "server")?)?;
    make_profile(
        name,
        (&host, port),
        parse_protocol(&outbound["protocol"])?,
        ProxyTransport::Tcp,
        ProxySecurity::None,
    )
}

fn parse_native(
    name: &str,
    outbound: &Value,
    dns: Vec<IpAddr>,
) -> Result<ProxyProfile, ClientError> {
    let (host, port) = crate::native_profile::endpoint(string(outbound, "server")?)?;
    let mut settings = outbound
        .as_object()
        .ok_or(ClientError::InvalidSubscription)?
        .clone();
    settings.remove("server");
    let (protocol, transport) = crate::native_profile::parse(Value::Object(settings), dns)?;
    make_profile(
        name,
        (&host, port),
        ProxyProtocol::Native(protocol),
        transport,
        ProxySecurity::None,
    )
}

fn native_dns(dns: &Value) -> Result<Vec<IpAddr>, ClientError> {
    fields(dns, &["default"])?;
    let default = dns.get("default").ok_or(ClientError::InvalidSubscription)?;
    fields(default, &["servers"])?;
    let entries = default.get("servers").map_or(&[][..], one_or_many);
    if entries.len() > wireguard::MAX_DNS_SERVERS {
        return Err(ClientError::PayloadTooLarge);
    }
    let mut servers = Vec::new();
    for entry in entries {
        let address = dns_address(entry)?;
        wireguard::push_dns(address, &mut servers).map_err(|error| match error {
            ClientError::UnsupportedFeature => ClientError::InvalidSubscription,
            error => error,
        })?;
    }
    Ok(servers)
}
fn dns_address(entry: &Value) -> Result<&str, ClientError> {
    let url = if let Some(url) = entry.as_str() {
        url
    } else {
        fields(entry, &["url"])?;
        string(entry, "url")?
    };
    let address = url
        .strip_prefix("tcp://")
        .ok_or(ClientError::UnsupportedFeature)?;
    let address = address
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(address);
    Ok(address)
}
fn parse_credentials(protocol: &Value, kind: &str) -> Result<ProxyProtocol, ClientError> {
    fields(protocol, &["type", "username", "password"])?;
    proxy_auth(
        kind,
        optional_str(protocol, "username")?,
        optional_str(protocol, "password")?,
    )
}
fn parse_vless(protocol: &Value) -> Result<ProxyProtocol, ClientError> {
    fields(protocol, &["type", "user_id", "vision", "encryption"])?;
    let flow = if flag(protocol, "vision")? {
        "xtls-rprx-vision"
    } else {
        ""
    };
    vless(
        string(protocol, "user_id")?,
        flow,
        optional_str(protocol, "encryption")?.unwrap_or("none"),
    )
}
fn parse_protocol(protocol: &Value) -> Result<ProxyProtocol, ClientError> {
    let kind = string(protocol, "type")?;
    match kind {
        "socks" | "http" => parse_credentials(protocol, kind),
        "vless" => parse_vless(protocol),
        "vmess" => {
            fields(protocol, &["type", "user_id", "cipher"])?;
            vmess(string(protocol, "user_id")?, string(protocol, "cipher")?)
        }
        "trojan" => {
            fields(protocol, &["type", "password"])?;
            trojan(string(protocol, "password")?)
        }
        "shadowsocks" => {
            fields(protocol, &["type", "cipher", "password"])?;
            shadowsocks(string(protocol, "cipher")?, string(protocol, "password")?)
        }
        _ => Err(ClientError::UnsupportedFeature),
    }
}
