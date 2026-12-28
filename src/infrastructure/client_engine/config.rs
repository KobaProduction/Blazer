use serde_json::{Value, json};
use uuid::Uuid;
use vpn_domain::client::{ClientError, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport};
use vpn_domain::client::{WebSocketEarlyData, XhttpMetadata, XhttpPacketOptions, XhttpPlacement};
use vpn_domain::routing::RoutingProfile;

use super::{graph, routing, vless_encryption};

pub(super) fn render(
    profile: &ProxyProfile,
    port: u16,
    profile_routing: Option<&RoutingProfile>,
) -> Result<Vec<u8>, ClientError> {
    let listener = json!({
        "listen":format!("127.0.0.1:{port}"),
        "protocol":{"type":"mixed"},
    });
    let document = configure_profile_ingress(listener, profile, profile_routing)?;
    serde_json::to_vec_pretty(&document).map_err(|_| ClientError::EngineInvalid)
}

pub(super) fn configure_profile_ingress(
    listener: Value,
    profile: &ProxyProfile,
    profile_routing: Option<&RoutingProfile>,
) -> Result<Value, ClientError> {
    let mut document = configure_routes(listener, profile, profile_routing)?;
    dns::configure(&mut document, profile, profile_routing)?;
    routing::apply_anti_dpi(&mut document, profile_routing)?;
    Ok(document)
}

fn configure_routes(
    mut listener: Value,
    profile: &ProxyProfile,
    profile_routing: Option<&RoutingProfile>,
) -> Result<Value, ClientError> {
    if profile.profile_uuid == vpn_domain::routing::LOCAL_ANTI_DPI {
        if profile_routing.is_none_or(|policy| policy.input.anti_dpi.is_empty()) {
            return Err(ClientError::RoutingProfileMissing);
        }
        return configure_ingress(
            listener,
            json!({"protocol":{"type":"direct"}}),
            profile_routing,
        );
    }
    if let ProxyProtocol::Graph(provider) = &profile.protocol {
        validate(profile)?;
        return graph::configure(listener, provider, profile_routing);
    }
    let chain = client_chain(profile)?;
    if let Some(dns) = profile_dns(profile, &json!(routing::PROXY_OUTBOUND)) {
        listener["dns"] = dns;
    }
    configure_ingress(listener, chain, profile_routing)
}

mod candidates;
mod dns;
pub(crate) use candidates::network_candidates;

pub(super) fn entry_chain(profile: &ProxyProfile) -> Result<Value, ClientError> {
    if profile.profile_uuid == vpn_domain::routing::LOCAL_ANTI_DPI {
        return Ok(json!(routing::PROXY_OUTBOUND));
    }
    match &profile.protocol {
        ProxyProtocol::Graph(provider) => graph::entry_chain(provider),
        _ => Ok(json!(routing::PROXY_OUTBOUND)),
    }
}

pub(super) const MAIN_INGRESS: &str = "blazer-ingress";

pub(super) fn json_outbound(mut client: Value) -> Value {
    if let Some(address) = client
        .as_object_mut()
        .and_then(|object| object.remove("address"))
    {
        client["server"] = address;
    }
    client
}

pub(super) fn add_ingress(
    document: &mut Value,
    name: &str,
    mut listener: Value,
    rules: Vec<Value>,
    default: Value,
) {
    listener["routing"] = json!(name);
    document["inbounds"][name] = listener;
    document["routing"][name] = json!({"rules": rules, "default": default});
}

#[cfg(any(target_os = "android", test))]
fn add_readiness(document: &mut Value, port: u16) {
    add_ingress(
        document,
        "blazer-readiness",
        json!({"listen": format!("127.0.0.1:{port}"), "protocol": {"type": "mixed"}}),
        Vec::new(),
        routing::reject(),
    );
}

fn configure_ingress(
    mut listener: Value,
    chain: Value,
    profile_routing: Option<&RoutingProfile>,
) -> Result<Value, ClientError> {
    let rules = ingress_rules(&mut listener, profile_routing)?;
    let mut document =
        json!({"version": 1, "outbounds": { (routing::PROXY_OUTBOUND): json_outbound(chain) }});
    add_ingress(
        &mut document,
        MAIN_INGRESS,
        listener,
        rules,
        routing::route(routing::PROXY_OUTBOUND),
    );
    Ok(document)
}

fn ingress_rules(
    listener: &mut Value,
    profile_routing: Option<&RoutingProfile>,
) -> Result<Vec<Value>, ClientError> {
    let Some(profile_routing) = profile_routing else {
        return Ok(Vec::new());
    };
    profile_routing.input.validate()?;
    let policy = &profile_routing.input;
    if let Some(server) = routing::dns_server(&policy.dns) {
        listener["dns"] = json!({"servers": [server]});
    }
    policy.rules.iter().map(routing::render_rule).collect()
}

#[cfg(target_os = "android")]
pub fn render_android_tunnel(
    profile: &ProxyProfile,
    device_fd: i32,
    readiness_port: u16,
) -> Result<String, ClientError> {
    let document = render_android_tunnel_document(profile, device_fd, readiness_port)?;
    serde_json::to_string(&document).map_err(|_| ClientError::EngineInvalid)
}

#[cfg(any(target_os = "android", test))]
pub fn render_android_tunnel_document(
    profile: &ProxyProfile,
    device_fd: i32,
    readiness_port: u16,
) -> Result<Value, ClientError> {
    render_android_routed(profile, device_fd, readiness_port, None, || None)
}

#[cfg(any(target_os = "android", test))]
pub(super) mod android_dns;
#[cfg(target_os = "android")]
pub(crate) use android_dns::android_system_dns_edit;

#[cfg(any(target_os = "android", test))]
pub fn render_android_routed(
    profile: &ProxyProfile,
    device_fd: i32,
    readiness_port: u16,
    routing: Option<&RoutingProfile>,
    system: impl FnOnce() -> Option<Value>,
) -> Result<Value, ClientError> {
    let listener = json!({
        "tun": {"device_fd": device_fd, "mtu": 1500, "dns_hijack": true}
    });
    let mut document = configure_profile_ingress(listener, profile, routing)?;
    android_dns::configure(&mut document, system)?;
    add_readiness(&mut document, readiness_port);
    Ok(document)
}

pub(super) fn client_chain(profile: &ProxyProfile) -> Result<Value, ClientError> {
    if matches!(profile.protocol, ProxyProtocol::Graph(_)) {
        return Err(ClientError::UnsupportedFeature);
    }
    if let ProxyProtocol::Native(proxy) = &profile.protocol {
        validate_endpoint(profile)?;
        return native_chain(profile, proxy);
    }
    validate(profile)?;
    translated_chain(profile)
}

fn translated_chain(profile: &ProxyProfile) -> Result<Value, ClientError> {
    let mut protocol = wrap_transport(profile);
    let address = format_host(&profile.host, profile.port);
    if let ProxyTransport::Quic { certificate_sha256 } = &profile.transport {
        return quic_chain(profile, address, protocol, certificate_sha256.as_deref());
    }
    if let ProxyTransport::Xhttp { .. } = &profile.transport
        && let ProxySecurity::Tls { alpn, .. } = &profile.security
        && alpn.as_slice() == ["h3"]
    {
        protocol["http_version"] = json!("h3");
        return quic_chain(profile, address, protocol, None);
    }
    let protocol = secure_protocol(profile, protocol);
    Ok(json!({"address":address, "protocol":protocol}))
}

fn secure_protocol(profile: &ProxyProfile, protocol: Value) -> Value {
    let vision = outer_vision(&profile.protocol);
    let mut protocol = match &profile.security {
        ProxySecurity::None => protocol,
        ProxySecurity::Tls { .. } => tls_wrapper(profile, protocol, vision),
        ProxySecurity::Reality {
            server_name,
            public_key,
            short_id,
            ..
        } => json!({
            "type":"reality","sni_hostname":server_name,"public_key":public_key,
            "short_id":short_id,"vision":vision,"protocol":protocol
        }),
    };
    if let Some(fingerprint) = profile.security.fingerprint() {
        protocol["fingerprint"] = json!(fingerprint.name());
    }
    protocol
}

fn tls_wrapper(profile: &ProxyProfile, protocol: Value, vision: bool) -> Value {
    let ProxySecurity::Tls {
        server_name,
        allow_insecure,
        alpn,
        ..
    } = &profile.security
    else {
        unreachable!()
    };
    let mut wrapper = json!({
        "type":"tls","sni_hostname":server_name,"verify":!allow_insecure,
        "vision":vision,"protocol":protocol
    });
    apply_alpn(&mut wrapper, profile, alpn);
    wrapper
}

fn apply_alpn(
    wrapper: &mut Value,
    profile: &ProxyProfile,
    alpn: &vpn_domain::client::AlpnProtocols,
) {
    if !alpn.is_empty() {
        wrapper["alpn_protocols"] = json!(alpn.as_slice());
    } else if profile.security.fingerprint().is_some()
        && matches!(profile.transport, ProxyTransport::WebSocket { .. })
    {
        wrapper["alpn_protocols"] = json!(["http/1.1"]);
    }
}

pub(super) fn profile_dns(profile: &ProxyProfile, chain: &Value) -> Option<Value> {
    match &profile.protocol {
        ProxyProtocol::Native(proxy) => crate::native_profile::dns(proxy, chain),
        _ => None,
    }
}

fn native_chain(
    profile: &ProxyProfile,
    proxy: &vpn_domain::client::NativeProxy,
) -> Result<Value, ClientError> {
    if profile.security != ProxySecurity::None {
        return Err(ClientError::InvalidInput);
    }
    crate::native_profile::to_engine(
        proxy,
        &profile.transport,
        format_host(&profile.host, profile.port),
    )
}

mod transport;
use transport::*;
fn outer_vision(protocol: &ProxyProtocol) -> bool {
    matches!(
        protocol,
        ProxyProtocol::Vless {
            vision: true,
            encryption: None,
            ..
        }
    )
}

mod validation;
pub(crate) use validation::validate;
use validation::*;
use vpn_domain::client::Secret;

fn protocol(protocol: &ProxyProtocol) -> Value {
    use ProxyProtocol::*;
    match protocol {
        Native(_) | Graph(_) => unreachable!("structured profiles use their own renderer"),
        Socks5 { username, password } => auth("socks", username, password),
        Http { username, password } => auth("http", username, password),
        Vless {
            user_uuid,
            vision,
            encryption,
        } => vless(user_uuid, *vision, encryption.as_ref()),
        Vmess { user_uuid, cipher } => vmess(user_uuid, cipher),
        Trojan { password } => json!({"type":"trojan","password":password.expose()}),
        Hysteria2 {
            password,
            salamander_password,
            udp_enabled,
        } => hysteria2(password, salamander_password.as_ref(), *udp_enabled),
        Shadowsocks { cipher, password } => shadowsocks(cipher, password),
    }
}

fn vmess(user_uuid: &Secret, cipher: &str) -> Value {
    json!({"type":"vmess","user_id":user_uuid.expose(),"cipher":cipher})
}

fn shadowsocks(cipher: &str, password: &Secret) -> Value {
    json!({"type":"shadowsocks","cipher":cipher,"password":password.expose()})
}

fn vless(user_uuid: &Secret, vision: bool, encryption: Option<&Secret>) -> Value {
    let mut value = json!({"type":"vless","user_id":user_uuid.expose()});
    if let Some(setting) = encryption {
        value["encryption"] = json!(setting.expose());
        value["vision"] = json!(vision);
    }
    value
}

fn hysteria2(password: &Secret, salamander_password: Option<&Secret>, udp_enabled: bool) -> Value {
    let mut value =
        json!({"type":"hysteria2","password":password.expose(),"udp_enabled":udp_enabled});
    if let Some(password) = salamander_password {
        value["obfs"] = json!({"type":"salamander","password":password.expose()});
    }
    value
}

fn auth(
    kind: &str,
    username: &Option<vpn_domain::client::Secret>,
    password: &Option<vpn_domain::client::Secret>,
) -> Value {
    let mut value = json!({"type":kind});
    if let Some(username) = username {
        value["username"] = Value::String(username.expose().to_owned());
    }
    if let Some(password) = password {
        value["password"] = Value::String(password.expose().to_owned());
    }
    value
}

fn format_host(host: &str, port: u16) -> String {
    if host.starts_with('[') && host.ends_with(']') {
        format!("{host}:{port}")
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests;
