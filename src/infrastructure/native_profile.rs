use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value};
use vpn_domain::client::{
    ClientError, NativeProxy, NativeProxyKind, ProxyProfile, ProxyProtocol, ProxyTransport, Secret,
};

use crate::client_normalize::{endpoint_host, parse_json_value};

const CLIENT_FIELDS: &[&str] = &["protocol", "transport", "tcp_settings", "quic_settings"];

pub(crate) fn parse(
    mut value: Value,
    dns_servers: Vec<IpAddr>,
) -> Result<(NativeProxy, ProxyTransport), ClientError> {
    canonicalize_protocol(&mut value)?;
    let (kind, transport) = classify(&value)?;
    if !dns_servers.is_empty()
        && !matches!(
            kind,
            NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg
        )
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok((
        NativeProxy {
            kind,
            settings: Secret::new(value.to_string()),
            dns_servers,
        },
        transport,
    ))
}

fn canonicalize_protocol(value: &mut Value) -> Result<(), ClientError> {
    let Some(protocol) = value.get_mut("protocol").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if let Some(amnezia) = protocol.get_mut("amnezia").and_then(Value::as_object_mut) {
        for field in ["i1", "i2", "i3", "i4", "i5"] {
            if amnezia
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|value| value.trim().is_empty())
            {
                amnezia.remove(field);
            }
        }
    }
    Ok(())
}

pub(crate) fn set_wireguard_editor_source(profile: &mut ProxyProfile) -> Result<(), ClientError> {
    set_wireguard_editor_source_with_limit(profile, None).map(|_| ())
}

pub(crate) fn set_wireguard_editor_source_with_limit(
    profile: &mut ProxyProfile,
    byte_limit: Option<usize>,
) -> Result<usize, ClientError> {
    let ProxyProtocol::Native(native) = &profile.protocol else {
        return Ok(0);
    };
    if !matches!(
        native.kind,
        NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg
    ) {
        return Ok(0);
    }
    if byte_limit == Some(0) {
        return Err(ClientError::PayloadTooLarge);
    }
    let document = editor_document(profile, native)?;
    let text = editor_json(&document, byte_limit)?;
    let length = text.len();
    profile.source = Some(Secret::new(text));
    Ok(length)
}

fn editor_document(profile: &ProxyProfile, native: &NativeProxy) -> Result<Value, ClientError> {
    let address = format!(
        "{}:{}",
        crate::client_normalize::bracket_host(&profile.host),
        profile.port
    );
    let mut settings = to_engine(native, &profile.transport, address)?;
    let server = settings
        .as_object_mut()
        .and_then(|object| object.remove("address"))
        .ok_or(ClientError::InvalidSubscription)?;
    settings["server"] = server;
    let mut document =
        serde_json::json!({"version": 1, "outbounds": { (&profile.name): settings }});
    add_editor_dns(&mut document, native);
    Ok(document)
}

fn add_editor_dns(document: &mut Value, native: &NativeProxy) {
    if !native.dns_servers.is_empty() {
        document["dns"]["default"]["servers"] = serde_json::json!(
            native
                .dns_servers
                .iter()
                .map(|ip| match ip {
                    IpAddr::V4(ip) => format!("tcp://{ip}"),
                    IpAddr::V6(ip) => format!("tcp://[{ip}]"),
                })
                .collect::<Vec<_>>()
        );
    }
}

fn editor_json(settings: &Value, byte_limit: Option<usize>) -> Result<String, ClientError> {
    let Some(limit) = byte_limit else {
        return serde_json::to_string_pretty(settings)
            .map_err(|_| ClientError::InvalidSubscription);
    };
    // Measure the exact pretty JSON byte count without allocating a text buffer.
    let mut remaining = JsonSizeLimit(limit);
    serde_json::to_writer_pretty(&mut remaining, settings).map_err(|error| {
        if error.is_io() {
            ClientError::PayloadTooLarge
        } else {
            ClientError::InvalidSubscription
        }
    })?;
    let mut output = Vec::with_capacity(limit - remaining.0);
    serde_json::to_writer_pretty(&mut output, settings)
        .map_err(|_| ClientError::InvalidSubscription)?;
    String::from_utf8(output).map_err(|_| ClientError::InvalidSubscription)
}

struct JsonSizeLimit(usize);

impl Write for JsonSizeLimit {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(data.len())
            .ok_or_else(|| io::Error::other("WireGuard editor source size limit exceeded"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn restore(
    settings: &str,
    dns_servers: Vec<IpAddr>,
) -> Result<NativeProxy, ClientError> {
    let value = parse_json_value(settings).map_err(|_| ClientError::StorageCorrupt)?;
    let (proxy, _) = parse(value, dns_servers).map_err(|_| ClientError::StorageCorrupt)?;
    Ok(proxy)
}

pub(crate) fn to_engine(
    proxy: &NativeProxy,
    transport: &ProxyTransport,
    address: String,
) -> Result<Value, ClientError> {
    let mut value = parse_json_value(proxy.settings.expose())?;
    canonicalize_protocol(&mut value)?;
    let (kind, configured) = classify(&value)?;
    if proxy.kind != kind || transport != &configured {
        return Err(ClientError::InvalidInput);
    }
    value["address"] = Value::from(address);
    Ok(value)
}

fn classify(value: &Value) -> Result<(NativeProxyKind, ProxyTransport), ClientError> {
    let settings = check_fields(value, CLIENT_FIELDS)?;
    let protocol = settings
        .get("protocol")
        .ok_or(ClientError::InvalidSubscription)?;
    let kind = classify_protocol(protocol, 0)?;
    let outer_kind = required_string(protocol, "type")?;
    let transport = classify_transport(settings, outer_kind)?;
    Ok((kind, transport))
}

fn classify_transport(
    settings: &Map<String, Value>,
    outer_kind: &str,
) -> Result<ProxyTransport, ClientError> {
    let default_transport = match outer_kind {
        "wireguard" => "udp",
        "tuic" | "tuicv5" | "hysteria2" | "hy2" => "quic",
        _ => "tcp",
    };
    let configured = match settings.get("transport") {
        Some(value) => value.as_str().ok_or(ClientError::InvalidSubscription)?,
        None => default_transport,
    };
    let transport = match configured {
        "tcp" if default_transport == "tcp" => ProxyTransport::Tcp,
        "udp" if default_transport == "udp" => ProxyTransport::Udp,
        "quic" if default_transport != "udp" => ProxyTransport::Quic {
            certificate_sha256: None,
        },
        _ => return Err(ClientError::UnsupportedFeature),
    };
    check_socket_options(settings, configured)?;
    Ok(transport)
}

fn check_socket_options(settings: &Map<String, Value>, transport: &str) -> Result<(), ClientError> {
    if let Some(options) = settings.get("tcp_settings") {
        if transport != "tcp" {
            return Err(ClientError::UnsupportedFeature);
        }
        check_fields(options, &["no_delay"])?;
    }
    if let Some(options) = settings.get("quic_settings") {
        if transport != "quic" {
            return Err(ClientError::UnsupportedFeature);
        }
        check_quic_options(options)?;
    }
    Ok(())
}

fn check_quic_options(value: &Value) -> Result<(), ClientError> {
    check_fields(
        value,
        &[
            "verify",
            "server_fingerprints",
            "server_fingerprint",
            "sni_hostname",
            "alpn_protocols",
            "alpn_protocol",
            "key_exchange_groups",
        ],
    )?;
    Ok(())
}

fn classify_protocol(value: &Value, depth: u8) -> Result<NativeProxyKind, ClientError> {
    if depth >= 8 {
        return Err(ClientError::UnsupportedFeature);
    }
    let kind = required_string(value, "type")?;
    if let Some(allowed) = wrapper_fields(kind) {
        check_fields(value, allowed)?;
        return classify_protocol(
            value
                .get("protocol")
                .ok_or(ClientError::InvalidSubscription)?,
            depth + 1,
        );
    }
    if kind == "wireguard" {
        if depth != 0 {
            return Err(ClientError::UnsupportedFeature);
        }
        return wireguard(value);
    }
    terminal_protocol(value, kind)
}

mod schema;
use schema::{terminal_protocol, wrapper_fields};

mod wireguard;
use wireguard::*;
pub(crate) fn endpoint(value: &str) -> Result<(String, u16), ClientError> {
    let (host, port) = value
        .rsplit_once(':')
        .ok_or(ClientError::InvalidSubscription)?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or(ClientError::InvalidSubscription)?;
    Ok((endpoint_host(host)?, port))
}

pub(crate) fn dns(profile: &NativeProxy, chain: &Value) -> Option<Value> {
    (!profile.dns_servers.is_empty()).then(|| {
        let servers = profile
            .dns_servers
            .iter()
            .map(|ip| {
                let endpoint = SocketAddr::new(*ip, 53);
                serde_json::json!({"url": format!("tcp://{endpoint}"), "client_chain": chain})
            })
            .collect::<Vec<_>>();
        serde_json::json!({"servers": servers})
    })
}

fn required_string<'a>(value: &'a Value, key: &str) -> Result<&'a str, ClientError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(ClientError::InvalidSubscription)
}

fn check_fields<'a>(
    value: &'a Value,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, ClientError> {
    let object = value.as_object().ok_or(ClientError::InvalidSubscription)?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(object)
}
