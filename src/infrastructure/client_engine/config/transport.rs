use super::*;

pub(super) fn quic_chain(
    profile: &ProxyProfile,
    address: String,
    protocol: Value,
    fingerprint: Option<&str>,
) -> Result<Value, ClientError> {
    if profile.security.fingerprint().is_some() {
        return Err(ClientError::UnsupportedFeature);
    }
    let ProxySecurity::Tls {
        server_name,
        allow_insecure,
        ..
    } = &profile.security
    else {
        return Err(ClientError::UnsupportedFeature);
    };
    let mut settings = json!({
        "sni_hostname":server_name,"verify":!allow_insecure,"alpn_protocols":["h3"]
    });
    if let Some(fingerprint) = fingerprint {
        settings["server_fingerprints"] = json!([fingerprint]);
    }
    Ok(json!({"address":address,"transport":"quic","quic_settings":settings,"protocol":protocol}))
}

pub(super) fn wrap_transport(profile: &ProxyProfile) -> Value {
    let protocol = protocol(&profile.protocol);
    match &profile.transport {
        ProxyTransport::Tcp | ProxyTransport::Udp | ProxyTransport::Quic { .. } => protocol,
        ProxyTransport::WebSocket {
            path,
            host,
            early_data,
        } => websocket(protocol, path, host.as_deref(), early_data.as_ref()),
        ProxyTransport::Xhttp {
            path,
            host,
            mode,
            metadata,
            packet,
        } => {
            let authority = host.clone().unwrap_or_else(|| xhttp_authority(profile));
            xhttp(protocol, path, mode.name(), authority, (metadata, packet))
        }
    }
}
fn xhttp(
    protocol: Value,
    path: &str,
    mode: &str,
    authority: String,
    (metadata, packet): (&XhttpMetadata, &XhttpPacketOptions),
) -> Value {
    let mut wrapper =
        json!({"type":"xhttp","path":path,"mode":mode,"protocol":protocol,"host":authority});
    write_xhttp_metadata(&mut wrapper, metadata);
    write_xhttp_packet(&mut wrapper, packet);
    if wrapper.get("headers").is_none() {
        wrapper["headers"] = stream_headers(&wrapper);
    }
    wrapper
}

fn stream_headers(xhttp: &Value) -> Value {
    let agent = format!("Blazer/{}", vpn_application::APP_VERSION);
    let defaults = [
        ("User-Agent", agent.as_str()),
        ("Accept", "*/*"),
        ("Cache-Control", "no-cache"),
        ("Pragma", "no-cache"),
    ];
    Value::Object(
        defaults
            .into_iter()
            .filter(|(name, _)| !uses_header(xhttp, name))
            .map(|(name, value)| (name.to_owned(), json!(value)))
            .collect(),
    )
}

fn uses_header(xhttp: &Value, name: &str) -> bool {
    let matches = |field: &str| {
        xhttp[field]
            .as_str()
            .is_some_and(|key| key.eq_ignore_ascii_case(name))
    };
    let padding = xhttp["x_padding_placement"].as_str();
    (xhttp["session_id_placement"] == "header" && matches("session_id_key"))
        || (xhttp["seq_placement"] == "header" && matches("seq_key"))
        || (xhttp["x_padding_obfs_mode"] == true
            && !matches!(padding, Some("query" | "cookie"))
            && matches("x_padding_header"))
}
fn websocket(
    protocol: Value,
    path: &str,
    host: Option<&str>,
    early_data: Option<&WebSocketEarlyData>,
) -> Value {
    let mut wrapper = json!({"type":"ws","matching_path":path,"protocol":protocol});
    if let Some(host) = host {
        wrapper["matching_headers"] = json!({"Host":host});
    }
    if let Some(early_data) = early_data {
        wrapper["max_early_data"] = json!(early_data.max_bytes);
        if let Some(header) = &early_data.header_name {
            wrapper["early_data_header_name"] = json!(header);
        }
    }
    wrapper
}

pub(super) fn write_xhttp_metadata(wrapper: &mut Value, metadata: &XhttpMetadata) {
    let fields = [
        (
            "session_id_placement",
            "session_id_key",
            metadata.session_id_placement,
            &metadata.session_id_key,
        ),
        (
            "seq_placement",
            "seq_key",
            metadata.seq_placement,
            &metadata.seq_key,
        ),
    ];
    for (field, key_field, placement, key) in fields {
        write_placement(wrapper, field, key_field, placement, key.as_deref());
    }
}

fn write_placement(
    wrapper: &mut Value,
    placement_field: &str,
    key_field: &str,
    placement: XhttpPlacement,
    key: Option<&str>,
) {
    if placement != XhttpPlacement::Path {
        wrapper[placement_field] = json!(placement.name());
        if let Some(key) = key {
            wrapper[key_field] = json!(key);
        }
    }
}

pub(super) fn write_xhttp_packet(wrapper: &mut Value, packet: &XhttpPacketOptions) {
    for (field, value) in crate::xhttp_wire::render(&packet.wire) {
        wrapper[&field] = value;
    }
    for (field, range) in [
        ("sc_max_each_post_bytes", packet.max_post_bytes),
        ("sc_min_posts_interval_ms", packet.min_post_interval_ms),
    ] {
        if let Some(range) = range {
            let (min, max) = range.bounds();
            wrapper[field] = crate::xhttp_wire::render_range(min, max);
        }
    }
}

pub(in super::super) fn xhttp_authority(profile: &ProxyProfile) -> String {
    let host = match &profile.security {
        ProxySecurity::Tls { server_name, .. } | ProxySecurity::Reality { server_name, .. } => {
            server_name
        }
        ProxySecurity::None => &profile.host,
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.clone()
    }
}
