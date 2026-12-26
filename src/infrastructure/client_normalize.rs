use std::net::IpAddr;
use std::num::NonZeroU16;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use url::Host;
use vpn_application::MAX_SUBSCRIPTION_BYTES;
use vpn_application::client::{ClientError, ClientNormalizerPort, MAX_PROFILES};
use vpn_domain::client::{
    AlpnProtocols, NativeProxyKind, ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport,
    Secret, TlsFingerprint, WebSocketEarlyData,
};

mod amnezia;
mod blazecore;
mod hysteria2;
mod json;
mod links;
pub(crate) mod policy;
mod sing_box;
mod subscription;
mod wireguard;
mod xhttp;
mod xray;
mod xray_graph;

pub(crate) use json::parse_value as parse_json_value;

#[cfg(test)]
mod tests;

pub struct SubscriptionNormalizer;

impl ClientNormalizerPort for SubscriptionNormalizer {
    fn validate_anti_dpi(&self, input: &str) -> Result<(), ClientError> {
        if !input.is_empty() {
            policy::policy(input).map_err(|_| ClientError::InvalidInput)?;
        }
        Ok(())
    }

    fn normalize(&self, input: &[u8]) -> Result<Vec<ProxyProfile>, ClientError> {
        parse_input(input, parse_document)
    }

    fn normalize_subscription(
        &self,
        input: &[u8],
    ) -> Result<vpn_application::client::NormalizedSubscription, ClientError> {
        subscription::parse(input)
    }
}

// Charge cumulative Amnezia expansion and retained WireGuard data against
// the same ceiling, including the copy used by the profile editor.
struct NormalizationBudget(usize);

impl Default for NormalizationBudget {
    fn default() -> Self {
        Self(crate::client_store::MAX_CATALOG_BYTES)
    }
}

impl NormalizationBudget {
    fn charge(&mut self, bytes: usize) -> Result<(), ClientError> {
        self.0 = self
            .0
            .checked_sub(bytes)
            .ok_or(ClientError::PayloadTooLarge)?;
        Ok(())
    }

    fn retain(
        &mut self,
        mut profile: ProxyProfile,
        profiles: &mut Vec<ProxyProfile>,
    ) -> Result<(), ClientError> {
        if let ProxyProtocol::Native(native) = &profile.protocol
            && matches!(
                native.kind,
                NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg
            )
        {
            self.charge(
                native.settings.expose().len()
                    + native.dns_servers.capacity() * size_of::<IpAddr>(),
            )?;
            let editor_bytes = crate::native_profile::set_wireguard_editor_source_with_limit(
                &mut profile,
                Some(self.0),
            )?;
            self.charge(editor_bytes)?;
        }
        profiles.push(profile);
        Ok(())
    }
}

fn parse_input<T>(
    input: &[u8],
    parse_document: impl FnOnce(&str) -> Result<T, ClientError>,
) -> Result<T, ClientError> {
    let text = document_text(input)?;
    if text.starts_with(['{', '[']) || text.contains("://") || wireguard::recognizes(text) {
        return parse_document(text);
    }
    parse_document(document_text(&decode_base64(text)?)?)
}

fn document_text(input: &[u8]) -> Result<&str, ClientError> {
    if input.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(ClientError::PayloadTooLarge);
    }
    let text = std::str::from_utf8(input).map_err(|_| ClientError::InvalidSubscription)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).trim();
    if text.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(text)
}

fn parse_document(text: &str) -> Result<Vec<ProxyProfile>, ClientError> {
    let mut budget = NormalizationBudget::default();
    if wireguard::recognizes(text) {
        let mut profiles = Vec::new();
        budget.retain(wireguard::parse(text)?, &mut profiles)?;
        return Ok(profiles);
    }
    if text.starts_with(['{', '[']) {
        return json::parse_document(text, &mut budget);
    }
    collect_link_profiles(
        text.lines().map(str::trim).filter(|line| !line.is_empty()),
        &mut budget,
    )
}

fn collect_link_profiles<'a>(
    inputs: impl IntoIterator<Item = &'a str>,
    budget: &mut NormalizationBudget,
) -> Result<Vec<ProxyProfile>, ClientError> {
    let mut profiles = Vec::new();
    for value in inputs {
        if profiles.len() == MAX_PROFILES {
            return Err(ClientError::PayloadTooLarge);
        }
        let profile = links::parse_share_link(value, budget)?;
        budget.retain(profile, &mut profiles)?;
    }
    if profiles.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(profiles)
}

fn decode_base64(text: &str) -> Result<Vec<u8>, ClientError> {
    let compact: Vec<u8> = text
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let engines = [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD];
    engines
        .iter()
        .find_map(|engine| engine.decode(&compact).ok())
        .ok_or(ClientError::InvalidSubscription)
}

pub(crate) fn endpoint_host(host: &str) -> Result<String, ClientError> {
    if host.is_empty() || host.len() > 253 {
        return Err(ClientError::InvalidSubscription);
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return Ok(ip.to_string());
    }
    match Host::parse(host) {
        Ok(Host::Domain(domain)) if !domain.is_empty() => Ok(domain),
        _ => Err(ClientError::InvalidSubscription),
    }
}

fn make_profile(
    name: &str,
    (host, port): (&str, u16),
    protocol: ProxyProtocol,
    mut transport: ProxyTransport,
    security: ProxySecurity,
) -> Result<ProxyProfile, ClientError> {
    let host = endpoint_host(host)?;
    let name = profile_name(name, &protocol, &host)?;
    configure_transport(&mut transport, &security, &host)?;
    Ok(ProxyProfile {
        profile_uuid: String::new(),
        name,
        source: None,
        host,
        port,
        protocol,
        transport,
        security,
    })
}

fn profile_name(name: &str, protocol: &ProxyProtocol, host: &str) -> Result<String, ClientError> {
    if name.len() > 256 || name.chars().any(char::is_control) {
        return Err(ClientError::InvalidSubscription);
    }
    let name = if name.is_empty() {
        format!("{} {}", protocol.name(), host)
    } else {
        name.to_owned()
    };
    Ok(name)
}

fn configure_transport(
    transport: &mut ProxyTransport,
    security: &ProxySecurity,
    host: &str,
) -> Result<(), ClientError> {
    if matches!(transport, ProxyTransport::Quic { .. }) && security.fingerprint().is_some() {
        return Err(ClientError::UnsupportedFeature);
    }
    if let ProxyTransport::WebSocket {
        host: authority,
        early_data: Some(_),
        ..
    } = transport
        && authority.is_none()
    {
        let ws_host = match security {
            ProxySecurity::Tls { server_name, .. } | ProxySecurity::Reality { server_name, .. } => {
                server_name
            }
            ProxySecurity::None => host,
        };
        *authority = Some(bracket_host(ws_host));
    }
    Ok(())
}

fn proxy_auth(
    kind: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<ProxyProtocol, ClientError> {
    let http = matches!(kind, "http" | "https");
    let (username, password) = match (username, password) {
        (None | Some(""), None | Some("")) => (None, None),
        (Some(user), Some(password)) if !user.is_empty() && (http || !password.is_empty()) => {
            if http {
                validate_http_credentials(user, password)?;
            }
            (Some(Secret::new(user)), Some(Secret::new(password)))
        }
        _ => return Err(ClientError::InvalidSubscription),
    };
    Ok(if http {
        ProxyProtocol::Http { username, password }
    } else {
        ProxyProtocol::Socks5 { username, password }
    })
}

fn validate_http_credentials(user: &str, password: &str) -> Result<(), ClientError> {
    if user.contains(':')
        || [user, password]
            .iter()
            .any(|text| text.bytes().any(|byte| byte.is_ascii_control()))
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(())
}

fn vless(id: &str, flow: &str, encryption: &str) -> Result<ProxyProtocol, ClientError> {
    if !matches!(flow, "" | "xtls-rprx-vision") {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(ProxyProtocol::Vless {
        user_uuid: user_uuid(id)?,
        vision: !flow.is_empty(),
        encryption: (!matches!(encryption, "" | "none")).then(|| Secret::new(encryption)),
    })
}

fn vmess(id: &str, cipher: &str) -> Result<ProxyProtocol, ClientError> {
    let cipher = match cipher {
        "" | "auto" => "any",
        "chacha20-ietf-poly1305" => "chacha20-poly1305",
        "any" | "aes-128-gcm" | "chacha20-poly1305" | "none" => cipher,
        _ => return Err(ClientError::UnsupportedFeature),
    };
    Ok(ProxyProtocol::Vmess {
        user_uuid: user_uuid(id)?,
        cipher: cipher.to_owned(),
    })
}

fn user_uuid(id: &str) -> Result<Secret, ClientError> {
    uuid::Uuid::parse_str(id)
        .map(|value| Secret::new(value.to_string()))
        .map_err(|_| ClientError::InvalidSubscription)
}

fn trojan(password: &str) -> Result<ProxyProtocol, ClientError> {
    if password.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(ProxyProtocol::Trojan {
        password: Secret::new(password),
    })
}

fn shadowsocks(cipher: &str, password: &str) -> Result<ProxyProtocol, ClientError> {
    if password.is_empty() {
        return Err(ClientError::InvalidSubscription);
    }
    let cipher = match cipher {
        "chacha20-poly1305" => "chacha20-ietf-poly1305",
        "aes-128-gcm"
        | "aes-256-gcm"
        | "chacha20-ietf-poly1305"
        | "2022-blake3-aes-128-gcm"
        | "2022-blake3-aes-256-gcm"
        | "2022-blake3-chacha20-poly1305" => cipher,
        _ => return Err(ClientError::UnsupportedFeature),
    };
    validate_shadowsocks_key(cipher, password)?;
    Ok(ProxyProtocol::Shadowsocks {
        cipher: cipher.to_owned(),
        password: Secret::new(password),
    })
}

fn validate_shadowsocks_key(cipher: &str, password: &str) -> Result<(), ClientError> {
    if let Some(key_bytes) = match cipher {
        "2022-blake3-aes-128-gcm" => Some(16),
        "2022-blake3-chacha20-poly1305" if password.contains(':') => {
            return Err(ClientError::UnsupportedFeature);
        }
        "2022-blake3-aes-256-gcm" | "2022-blake3-chacha20-poly1305" => Some(32),
        _ => None,
    } {
        for encoded in password.split(':') {
            if STANDARD
                .decode(encoded)
                .map_or(true, |key| key.len() != key_bytes)
            {
                return Err(ClientError::InvalidSubscription);
            }
        }
    }
    Ok(())
}

fn verified_tls(
    server_name: &str,
    insecure: bool,
    alpn: AlpnProtocols,
) -> Result<ProxySecurity, ClientError> {
    Ok(ProxySecurity::Tls {
        server_name: endpoint_host(server_name)?,
        allow_insecure: insecure,
        alpn,
        fingerprint: None,
    })
}

fn reality(server_name: &str, key: &str, short_id: &str) -> Result<ProxySecurity, ClientError> {
    let key = decode_base64(key)?;
    if key.len() != 32
        || short_id.len() > 16
        || !short_id.len().is_multiple_of(2)
        || !short_id.bytes().all(|value| value.is_ascii_hexdigit())
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(ProxySecurity::Reality {
        server_name: endpoint_host(server_name)?,
        public_key: URL_SAFE_NO_PAD.encode(key),
        short_id: short_id.to_ascii_lowercase(),
        fingerprint: None,
    })
}

fn with_tls_fingerprint(
    mut security: ProxySecurity,
    value: Option<&str>,
) -> Result<ProxySecurity, ClientError> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(security);
    };
    let identifier = crate::tls_fingerprint::import_name(&value.to_ascii_lowercase())
        .ok_or(ClientError::UnsupportedFeature)?;
    let fingerprint = Some(TlsFingerprint::parse(identifier)?);
    match &mut security {
        ProxySecurity::Tls {
            fingerprint: selected,
            ..
        }
        | ProxySecurity::Reality {
            fingerprint: selected,
            ..
        } => *selected = fingerprint,
        ProxySecurity::None => return Err(ClientError::UnsupportedFeature),
    }
    Ok(security)
}

fn websocket(
    path: &str,
    host: Option<&str>,
    early_data: Option<WebSocketEarlyData>,
) -> Result<ProxyTransport, ClientError> {
    if !path.starts_with('/')
        || path.len() > 4096
        || path.contains('#')
        || path.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(ClientError::InvalidSubscription);
    }
    Ok(ProxyTransport::WebSocket {
        path: path.to_owned(),
        host: http_authority(host)?,
        early_data,
    })
}

pub(crate) fn bracket_host(host: &str) -> String {
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    }
}

fn xray_websocket(path: &str, host: Option<&str>) -> Result<ProxyTransport, ClientError> {
    let Some((prefix, query)) = path.split_once('?') else {
        return websocket(path, host, None);
    };
    if path.len() > 4096 || path.contains('#') {
        return Err(ClientError::InvalidSubscription);
    }
    let (max, forwarded) = websocket_query(query)?;
    let Some(max) = max else {
        return websocket(path, host, None);
    };
    let path = if forwarded.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}?{}", forwarded.join("&"))
    };
    let early_data = NonZeroU16::new(max).map(|max_bytes| WebSocketEarlyData {
        max_bytes,
        header_name: Some("sec-websocket-protocol".into()),
    });
    websocket(&path, host, early_data)
}

type WebSocketQuery<'a> = (Option<u16>, Vec<&'a str>);
fn websocket_query(query: &str) -> Result<WebSocketQuery<'_>, ClientError> {
    let mut max = None;
    let mut forwarded = Vec::new();
    for part in query.split('&') {
        match url::form_urlencoded::parse(part.as_bytes()).next() {
            Some((key, value)) if key == "ed" => {
                let value = value
                    .parse::<u16>()
                    .map_err(|_| ClientError::InvalidSubscription)?;
                if max.replace(value).is_some() {
                    return Err(ClientError::InvalidSubscription);
                }
            }
            _ => forwarded.push(part),
        }
    }
    Ok((max, forwarded))
}

fn http_authority(host: Option<&str>) -> Result<Option<String>, ClientError> {
    let host = host.filter(|value| !value.is_empty());
    if let Some(host) = host {
        let authority = url::Url::parse(&format!("http://{host}"))
            .map_err(|_| ClientError::InvalidSubscription)?;
        if authority.host_str().is_none()
            || host.contains(['/', '\\', '?', '#', '@', '%'])
            || host
                .chars()
                .any(|value| value.is_whitespace() || value.is_control())
        {
            return Err(ClientError::InvalidSubscription);
        }
    }
    Ok(host.map(str::to_owned))
}
