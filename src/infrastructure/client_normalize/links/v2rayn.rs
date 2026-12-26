use super::*;

pub(super) fn parse_v2rayn(encoded: &str) -> Result<ProxyProfile, ClientError> {
    let bytes = decode_base64(encoded)?;
    let value = parse_value(super::super::document_text(&bytes)?)?;
    validate_fields(&value)?;
    let host = string(&value, "add")?;
    make_profile(
        optional_str(&value, "ps")?.unwrap_or(""),
        (host, port(&value, "port")?),
        vmess(
            string(&value, "id")?,
            optional_str(&value, "scy")?.unwrap_or("auto"),
        )?,
        v2rayn_transport(&value)?,
        with_tls_fingerprint(v2rayn_security(&value, host)?, optional_str(&value, "fp")?)?,
    )
}

const FIELDS: &[&str] = &[
    "v",
    "ps",
    "add",
    "port",
    "id",
    "aid",
    "scy",
    "net",
    "type",
    "host",
    "path",
    "tls",
    "sni",
    "alpn",
    "fp",
    "allowInsecure",
    "mode",
    "extra",
];

fn validate_fields(value: &Value) -> Result<(), ClientError> {
    xhttp::fields_with_options(value, FIELDS)?;
    check_empty(value, "v", |field| {
        field.as_u64() == Some(2) || field.as_str() == Some("2")
    })?;
    check_empty(value, "aid", |field| {
        zero(field) || field.as_str() == Some("")
    })?;
    check_empty(value, "type", |value| {
        matches!(value.as_str(), Some("" | "none"))
    })?;
    Ok(())
}

pub(super) fn v2rayn_transport(value: &Value) -> Result<ProxyTransport, ClientError> {
    let host = optional_str(value, "host")?.filter(|field| !field.is_empty());
    let path = optional_str(value, "path")?.filter(|field| !field.is_empty());
    let kind = optional_str(value, "net")?.unwrap_or("tcp");
    let mode = optional_str(value, "mode")?.filter(|field| !field.is_empty());
    if matches!(kind, "xhttp" | "splithttp") {
        return xhttp::transport(path.unwrap_or("/"), host, mode, xhttp::json_options(value)?);
    }
    if mode.is_some()
        || value.get("extra").is_some()
        || value
            .as_object()
            .is_some_and(|object| object.keys().any(|key| xhttp::is_xhttp_option(key)))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    match kind {
        "tcp" | "raw" | "" if host.is_none() && path.is_none() => Ok(ProxyTransport::Tcp),
        "ws" | "websocket" => xray_websocket(path.unwrap_or("/"), host),
        _ => Err(ClientError::UnsupportedFeature),
    }
}

pub(super) fn v2rayn_security(value: &Value, host: &str) -> Result<ProxySecurity, ClientError> {
    let sni = optional_str(value, "sni")?.filter(|field| !field.is_empty());
    let alpn = link_alpn(optional_str(value, "alpn")?)?;
    let insecure = insecure_flag(value)?;
    match optional_str(value, "tls")?.unwrap_or("") {
        "none" | "" if sni.is_none() && !insecure && alpn.is_empty() => Ok(ProxySecurity::None),
        "tls" => verified_tls(sni.unwrap_or(host), insecure, alpn),
        _ => Err(ClientError::UnsupportedFeature),
    }
}

fn insecure_flag(value: &Value) -> Result<bool, ClientError> {
    let insecure = match value.get("allowInsecure") {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) if matches!(value.as_u64(), Some(0 | 1)) => {
            value.as_u64() == Some(1)
        }
        Some(Value::String(value)) if value.is_empty() => false,
        Some(Value::String(value)) => insecure(Some(value))?,
        None => false,
        _ => return Err(ClientError::InvalidSubscription),
    };
    Ok(insecure)
}
