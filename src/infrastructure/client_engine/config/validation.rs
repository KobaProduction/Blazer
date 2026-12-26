use super::*;

pub(crate) fn validate(profile: &ProxyProfile) -> Result<(), ClientError> {
    if profile
        .security
        .fingerprint()
        .is_some_and(|fingerprint| !crate::tls_fingerprint::is_supported(fingerprint.name()))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    if let ProxyProtocol::Graph(provider) = &profile.protocol {
        if profile.security != ProxySecurity::None || profile.transport != ProxyTransport::Tcp {
            return Err(ClientError::UnsupportedFeature);
        }
        return graph::validate(provider);
    }
    validate_endpoint(profile)?;
    if let ProxyProtocol::Native(proxy) = &profile.protocol {
        return native_chain(profile, proxy).map(|_| ());
    }
    validate_translated_profile(profile)
}

pub(super) fn validate_endpoint(profile: &ProxyProfile) -> Result<(), ClientError> {
    if profile.host.is_empty()
        || profile.host.len() > 253
        || profile.port == 0
        || profile.host.chars().any(char::is_control)
    {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}

pub(super) fn validate_translated_profile(profile: &ProxyProfile) -> Result<(), ClientError> {
    validate_protocol(&profile.protocol)?;
    if matches!(profile.protocol, ProxyProtocol::Hysteria2 { .. })
        || matches!(profile.transport, ProxyTransport::Quic { .. })
    {
        return validate_hysteria2_transport(profile);
    }
    if let ProxyTransport::WebSocket {
        path,
        host,
        early_data,
    } = &profile.transport
    {
        validate_websocket(path, host.as_deref(), early_data.as_ref())?;
    }
    validate_security_transport(profile)?;
    validate_xhttp_options(profile)
}

fn validate_security_transport(profile: &ProxyProfile) -> Result<(), ClientError> {
    if outer_vision(&profile.protocol)
        && (!matches!(profile.transport, ProxyTransport::Tcp)
            || matches!(profile.security, ProxySecurity::None))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    if matches!(profile.security, ProxySecurity::Reality { .. })
        && (!matches!(profile.protocol, ProxyProtocol::Vless { .. })
            || !matches!(
                profile.transport,
                ProxyTransport::Tcp | ProxyTransport::Xhttp { .. }
            ))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn validate_xhttp_options(profile: &ProxyProfile) -> Result<(), ClientError> {
    if let ProxyTransport::Xhttp {
        metadata,
        mode,
        packet,
        ..
    } = &profile.transport
    {
        metadata.validate()?;
        packet.validate_mode(*mode)?;
        validate_xhttp(profile)?;
    }
    Ok(())
}

const MAX_HTTP_LINE: usize = 4096;

pub(super) fn validate_websocket(
    path: &str,
    host: Option<&str>,
    early_data: Option<&WebSocketEarlyData>,
) -> Result<(), ClientError> {
    if !path.starts_with('/')
        || path.len() > MAX_HTTP_LINE
        || path.chars().any(char::is_control)
        || host.is_some_and(|host| host.chars().any(char::is_control))
    {
        return Err(ClientError::InvalidInput);
    }
    let Some(early_data) = early_data else {
        return Ok(());
    };
    let host = host.ok_or(ClientError::InvalidInput)?;
    validate_early_data_request(path, host)?;
    validate_early_data_size(path, early_data)
}

fn validate_early_data_request(path: &str, host: &str) -> Result<(), ClientError> {
    if !path.is_ascii()
        || path.contains([' ', '#'])
        || host.is_empty()
        || host.len() + "Host: ".len() >= MAX_HTTP_LINE
        || reqwest::header::HeaderValue::from_str(host).is_err()
    {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}

fn validate_early_data_size(
    path: &str,
    early_data: &WebSocketEarlyData,
) -> Result<(), ClientError> {
    let request_line = path.len() + "GET  HTTP/1.1".len();
    let carrier_line = if let Some(header) = &early_data.header_name {
        validate_early_data_header(header)?;
        header.len() + ": ".len()
    } else {
        if path.contains('?') {
            return Err(ClientError::UnsupportedFeature);
        }
        request_line
    };
    let encoded = (usize::from(early_data.max_bytes.get()) * 4).div_ceil(3);
    if request_line >= MAX_HTTP_LINE || carrier_line + encoded >= MAX_HTTP_LINE {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

pub(super) fn validate_early_data_header(header: &str) -> Result<(), ClientError> {
    let header = reqwest::header::HeaderName::from_bytes(header.as_bytes())
        .map_err(|_| ClientError::InvalidInput)?;
    match header.as_str() {
        "host"
        | "connection"
        | "upgrade"
        | "content-length"
        | "transfer-encoding"
        | "sec-websocket-key"
        | "sec-websocket-version"
        | "sec-websocket-accept"
        | "sec-websocket-extensions" => Err(ClientError::UnsupportedFeature),
        _ => Ok(()),
    }
}

pub(super) fn validate_hysteria2_transport(profile: &ProxyProfile) -> Result<(), ClientError> {
    let (
        ProxyProtocol::Hysteria2 { .. },
        ProxyTransport::Quic { certificate_sha256 },
        ProxySecurity::Tls { alpn, .. },
    ) = (&profile.protocol, &profile.transport, &profile.security)
    else {
        return Err(ClientError::UnsupportedFeature);
    };
    if !alpn.is_empty() && alpn.as_slice() != ["h3"] {
        return Err(ClientError::UnsupportedFeature);
    }
    if certificate_sha256
        .as_ref()
        .is_some_and(|pin| pin.len() != 64 || !pin.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}

pub(super) fn validate_xhttp(profile: &ProxyProfile) -> Result<(), ClientError> {
    if let ProxySecurity::Tls { alpn, .. } = &profile.security
        && !alpn.is_empty()
        && (alpn.as_slice().len() != 1
            || !matches!(alpn.as_slice()[0].as_str(), "http/1.1" | "h2" | "h3"))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn validate_protocol(protocol: &ProxyProtocol) -> Result<(), ClientError> {
    use ProxyProtocol::*;
    match protocol {
        Native(_) | Graph(_) => Err(ClientError::InvalidInput),
        Socks5 { username, password } | Http { username, password } => {
            validate_auth(username.as_ref(), password.as_ref())
        }
        Vless {
            user_uuid,
            encryption,
            ..
        } => validate_vless(user_uuid.expose(), encryption.as_ref()),
        Vmess { user_uuid, cipher } => validate_vmess(user_uuid.expose(), cipher),
        Shadowsocks { cipher, .. } => validate_cipher(cipher),
        Trojan { password } => nonempty_password(password.expose()),
        Hysteria2 {
            password,
            salamander_password,
            ..
        } => validate_hysteria2_credentials(password, salamander_password.as_ref()),
    }
}

use vpn_domain::client::Secret;

fn validate_auth(username: Option<&Secret>, password: Option<&Secret>) -> Result<(), ClientError> {
    let too_long = |value: &Secret| value.expose().len() > 255;
    if username.is_some() != password.is_some()
        || username.is_some_and(too_long)
        || password.is_some_and(too_long)
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn validate_vless(uuid: &str, encryption: Option<&Secret>) -> Result<(), ClientError> {
    validate_user_uuid(uuid)?;
    if let Some(setting) = encryption {
        vless_encryption::validate(setting.expose())?;
    }
    Ok(())
}

fn validate_vmess(uuid: &str, cipher: &str) -> Result<(), ClientError> {
    validate_user_uuid(uuid)?;
    if !["any", "aes-128-gcm", "chacha20-poly1305", "none"].contains(&cipher) {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn validate_cipher(cipher: &str) -> Result<(), ClientError> {
    if ![
        "aes-128-gcm",
        "aes-256-gcm",
        "chacha20-ietf-poly1305",
        "2022-blake3-aes-128-gcm",
        "2022-blake3-aes-256-gcm",
        "2022-blake3-chacha20-poly1305",
    ]
    .contains(&cipher)
    {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(())
}

fn nonempty_password(password: &str) -> Result<(), ClientError> {
    if password.is_empty() {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}

fn validate_hysteria2_credentials(
    password: &Secret,
    salamander: Option<&Secret>,
) -> Result<(), ClientError> {
    let password = password.expose();
    let salamander = salamander.map(Secret::expose);
    if password.is_empty()
        || reqwest::header::HeaderValue::from_str(password).is_err()
        || salamander.is_some_and(|value| value.len() < 4)
    {
        return Err(ClientError::InvalidInput);
    }
    Ok(())
}

pub(super) fn validate_user_uuid(value: &str) -> Result<(), ClientError> {
    Uuid::parse_str(value)
        .map(|_| ())
        .map_err(|_| ClientError::InvalidInput)
}
