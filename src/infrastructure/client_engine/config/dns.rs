use super::{ClientError, MAIN_INGRESS, ProxyProfile, ProxyProtocol, RoutingProfile, Value, json};
use vpn_domain::client::GraphOutboundKind;
use vpn_domain::routing::DnsPolicy;

pub(super) const BOOTSTRAP: &str = "blazer-bootstrap";

pub(super) fn bootstrap_group(servers: Value) -> Value {
    json!({"proxy_bootstrap": BOOTSTRAP, "groups": {(BOOTSTRAP): {"servers": servers}}})
}

pub(super) fn configure(
    document: &mut Value,
    profile: &ProxyProfile,
    routing: Option<&RoutingProfile>,
) -> Result<(), ClientError> {
    let custom = bootstrap(profile, routing);
    let listener = &document["inbounds"][MAIN_INGRESS];
    if custom.is_none() {
        if listener.get("tun").is_none() && !cfg!(target_os = "android") {
            return Ok(());
        }
        if let Some(dns) = listener.get("dns") {
            let servers = &dns["servers"];
            if needs_bootstrap(profile) && *servers != json!(["system"]) {
                document["dns"] = bootstrap_group(servers.clone());
            }
            return Ok(());
        }
    }
    automatic(document, profile, custom)
}

fn automatic(
    document: &mut Value,
    profile: &ProxyProfile,
    custom: Option<String>,
) -> Result<(), ClientError> {
    let chain = super::entry_chain(profile)?;
    let needed = needs_bootstrap(profile);
    if needed {
        document["dns"] = bootstrap_group(bootstrap_servers(custom));
    }
    let servers = [
        "tcp://1.1.1.1",
        "tcp://9.9.9.9",
        "https://1.1.1.1/dns-query",
    ]
    .map(|url| upstream(url, &chain, needed));
    document["inbounds"][MAIN_INGRESS]["dns"] = json!({"servers": servers});
    Ok(())
}

fn bootstrap_servers(custom: Option<String>) -> Value {
    let urls = custom.map_or_else(
        || {
            vec![
                "https://1.1.1.1/dns-query".into(),
                "https://9.9.9.9/dns-query".into(),
            ]
        },
        |url| vec![url],
    );
    Value::Array(urls.into_iter().map(|url| resolver(&url, 2)).collect())
}

fn resolver(url: &str, timeout: u8) -> Value {
    json!({"url":url,"timeout_secs":timeout,"connect_timeout_secs":timeout,"attempts":1})
}

fn bootstrap(profile: &ProxyProfile, routing: Option<&RoutingProfile>) -> Option<String> {
    let mut policy = routing.map(|r| &r.input.dns);
    if matches!(policy, None | Some(DnsPolicy::Automatic))
        && let ProxyProtocol::Graph(graph) = &profile.protocol
    {
        policy = Some(&graph.dns);
    }
    match policy? {
        DnsPolicy::Bootstrap { endpoint, path } => Some(format!("https://{endpoint}{path}")),
        _ => None,
    }
}

fn upstream(url: &str, chain: &Value, bootstrap: bool) -> Value {
    let mut server = resolver(url, if url.starts_with("https://") { 5 } else { 2 });
    server["client_chain"] = chain.clone();
    if bootstrap {
        // The resolver's own proxy dial has a separate bootstrap from application traffic.
        server["bootstrap_url"] = json!(BOOTSTRAP);
    }
    server
}

fn needs_bootstrap(profile: &ProxyProfile) -> bool {
    let ProxyProtocol::Graph(graph) = &profile.protocol else {
        return !profile.protocol.is_wireguard() && is_hostname(profile);
    };
    let mut needed = false;
    let allowed = super::graph::visit_default(graph, |kind| {
        let GraphOutboundKind::Proxy(member) = kind else {
            return true;
        };
        needed |= is_hostname(member);
        // BlazeCore forbids bootstrap_url on WireGuard chains.
        !member.protocol.is_wireguard()
    });
    allowed && needed
}

fn is_hostname(profile: &ProxyProfile) -> bool {
    profile
        .host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
        .is_err()
}
