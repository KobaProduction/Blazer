use super::{ClientError, NativeProxyKind, Value, check_fields, required_string};

type Names = &'static [&'static str];

const WRAPPERS: &[(Names, Names)] = &[
    (
        &["tls"],
        &[
            "type",
            "protocol",
            "fingerprint",
            "verify",
            "vision",
            "sni_hostname",
            "alpn_protocols",
            "alpn_protocol",
            "server_fingerprints",
            "server_fingerprint",
            "key_exchange_groups",
            "tls_buffer_size",
        ],
    ),
    (
        &["reality"],
        &[
            "type",
            "protocol",
            "fingerprint",
            "vision",
            "sni_hostname",
            "short_id",
            "public_key",
            "mldsa65_verify",
            "cipher_suites",
            "cipher_suite",
        ],
    ),
    (
        &["shadowtls"],
        &["type", "protocol", "password", "sni_hostname"],
    ),
    (
        &["ws", "websocket"],
        &[
            "type",
            "protocol",
            "matching_path",
            "matching_headers",
            "max_early_data",
            "early_data_header_name",
            "ping_type",
        ],
    ),
    (
        &["xhttp", "splithttp"],
        &[
            "type",
            "protocol",
            "path",
            "host",
            "mode",
            "http_version",
            "session_id_placement",
            "session_id_key",
            "seq_placement",
            "seq_key",
            "uplink_http_method",
            "uplink_data_placement",
            "uplink_data_key",
            "uplink_chunk_size",
            "session_id_table",
            "session_id_length",
            "x_padding_bytes",
            "x_padding_obfs_mode",
            "x_padding_key",
            "x_padding_header",
            "x_padding_placement",
            "x_padding_method",
            "sc_max_each_post_bytes",
            "sc_min_posts_interval_ms",
            "headers",
            "no_grpc_header",
            "xmux",
            "download_idle_timeout_secs",
            "packet_pipeline_depth",
            "limits",
            "pool",
            "quic_params",
        ],
    ),
    (
        &["sudoku_mask"],
        &[
            "type",
            "protocol",
            "password",
            "ascii",
            "custom_table",
            "custom_tables",
            "padding_min",
            "padding_max",
            "customTable",
            "customTables",
            "paddingMin",
            "paddingMax",
        ],
    ),
];

pub(super) fn wrapper_fields(kind: &str) -> Option<Names> {
    WRAPPERS
        .iter()
        .find_map(|&(names, fields)| names.contains(&kind).then_some(fields))
}

struct Protocol {
    names: Names,
    kind: NativeProxyKind,
    allowed: Names,
    required: Names,
}

const PROTOCOLS: &[Protocol] = &[
    Protocol {
        names: &["socks", "socks5"],
        kind: NativeProxyKind::Socks5,
        allowed: &["type", "username", "password"],
        required: &[],
    },
    Protocol {
        names: &["http"],
        kind: NativeProxyKind::Http,
        allowed: &[
            "type",
            "username",
            "password",
            "resolve_hostname",
            "http_version",
        ],
        required: &[],
    },
    Protocol {
        names: &["vless"],
        kind: NativeProxyKind::Vless,
        allowed: &[
            "type",
            "user_id",
            "vision",
            "encryption",
            "udp_enabled",
            "h2mux",
        ],
        required: &["user_id"],
    },
    Protocol {
        names: &["vmess"],
        kind: NativeProxyKind::Vmess,
        allowed: &["type", "user_id", "cipher", "udp_enabled", "h2mux"],
        required: &["user_id", "cipher"],
    },
    Protocol {
        names: &["trojan"],
        kind: NativeProxyKind::Trojan,
        allowed: &["type", "password", "shadowsocks", "h2mux"],
        required: &["password"],
    },
    Protocol {
        names: &["shadowsocks", "ss"],
        kind: NativeProxyKind::Shadowsocks,
        allowed: &["type", "cipher", "password", "udp_enabled"],
        required: &["cipher", "password"],
    },
    Protocol {
        names: &["snell"],
        kind: NativeProxyKind::Snell,
        allowed: &["type", "cipher", "password", "udp_enabled"],
        required: &["cipher", "password"],
    },
    Protocol {
        names: &["anytls"],
        kind: NativeProxyKind::AnyTls,
        allowed: &[
            "type",
            "password",
            "udp_enabled",
            "padding_scheme",
            "idle_session_check_interval_secs",
            "idle_session_timeout_secs",
            "min_idle_session",
            "disable_reuse",
        ],
        required: &["password"],
    },
    Protocol {
        names: &["naive", "naiveproxy"],
        kind: NativeProxyKind::NaiveProxy,
        allowed: &["type", "username", "password", "padding"],
        required: &["username", "password"],
    },
    Protocol {
        names: &["hysteria2", "hy2"],
        kind: NativeProxyKind::Hysteria2,
        allowed: &["type", "password", "obfs", "hopping", "udp_enabled"],
        required: &["password"],
    },
    Protocol {
        names: &["tuic", "tuicv5"],
        kind: NativeProxyKind::Tuic,
        allowed: &[
            "type",
            "uuid",
            "password",
            "udp_relay_mode",
            "heartbeat_interval_secs",
            "udp_enabled",
        ],
        required: &["uuid", "password"],
    },
    Protocol {
        names: &["portforward", "noop"],
        kind: NativeProxyKind::PortForward,
        allowed: &["type"],
        required: &[],
    },
];

pub(super) fn terminal_protocol(value: &Value, kind: &str) -> Result<NativeProxyKind, ClientError> {
    let schema = PROTOCOLS
        .iter()
        .find(|schema| schema.names.contains(&kind))
        .ok_or(ClientError::UnsupportedFeature)?;
    check_fields(value, schema.allowed)?;
    for field in schema.required {
        required_string(value, field)?;
    }
    Ok(schema.kind)
}
