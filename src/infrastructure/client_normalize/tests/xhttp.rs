use super::*;

#[test]
fn xhttp_json_and_base64_share_links_preserve_modes_authority_and_query() {
    for mode in [
        XhttpMode::Auto,
        XhttpMode::PacketUp,
        XhttpMode::StreamUp,
        XhttpMode::StreamOne,
    ] {
        let (json, link, v2rayn) = mode_inputs(mode);
        let profiles = normalize(URL_SAFE_NO_PAD.encode(json.to_string())).unwrap();
        check_mode(&profiles[0], mode);
        assert_eq!(normalize(link), Ok(profiles.clone()));
        assert_eq!(
            normalize(format!("vmess://{}", STANDARD.encode(v2rayn.to_string()))),
            Ok(profiles)
        );
    }
}

#[test]
fn xhttp_session_and_sequence_metadata_import_across_formats() {
    let (uri_extra, xray) = xray_metadata();
    let (sing_box, v2rayn) = other_metadata();
    let expected = expected_metadata();
    for input in [
        format!("vless://{ID}@localhost:7443?type=xhttp&mode=packet-up&extra={uri_extra}"),
        format!(
            "vless://{ID}@localhost:7443?type=xhttp&mode=packet-up&sessionPlacement=header&sessionKey=X-Visit&seqPlacement=query&seqKey=p&scMaxEachPostBytes=128000-256000&scMinPostsIntervalMs=5-15&uplinkHTTPMethod=POST"
        ),
        xray.to_string(),
        STANDARD.encode(xray.to_string()),
        sing_box.to_string(),
        format!("vmess://{}", STANDARD.encode(v2rayn.to_string())),
    ] {
        assert_eq!(normalize(input).unwrap()[0].transport, expected);
    }
}

#[test]
fn xhttp_rejects_ambiguous_and_invalid_metadata() {
    for options in INVALID_OPTIONS {
        assert!(normalize(format!("vless://{ID}@localhost:7443?{options}")).is_err());
    }
    let conflicting = serde_json::json!({
        "protocol":"vless","settings":{"address":"localhost","port":7443,"id":ID},
        "streamSettings":{"network":"xhttp","xhttpSettings":{
            "extra":{"seqPlacement":"query","seq_placement":"header"}
        }}
    });
    assert_eq!(
        normalize(conflicting.to_string()),
        Err(ClientError::InvalidSubscription)
    );
}

#[test]
fn fetched_xray_wrapper_imports_get_packet_up_and_keeps_unsupported_policies_separate() {
    use vpn_application::client::ProfileUnavailableReason;

    check_stream_upload();
    let mut document = get_document();
    let normalize_wrapper = |document: &serde_json::Value| {
        SubscriptionNormalizer
            .normalize_subscription(document.to_string().as_bytes())
            .unwrap()
    };
    check_get_packet(&document);

    document["routing"]["rules"] = serde_json::json!([{"outboundTag":"blocked","domain":["test"]}]);
    let result = normalize_wrapper(&document);
    assert!(result.profiles.is_empty());
    let row = &result.unavailable_profiles[0];
    assert_eq!(row.reason, ProfileUnavailableReason::Unsupported);
    assert_eq!(
        row.probe_endpoint().map(|endpoint| endpoint.address()),
        Some(("localhost", 7443))
    );
}

#[test]
fn xhttp_rejects_unmapped_transport_options() {
    for options in [
        "type=xhttp&mode=other",
        "type=xhttp&extra=%7B%22downloadSettings%22%3A%7B%7D%7D",
        "type=ws&mode=stream-one",
    ] {
        assert_eq!(
            normalize(format!("vless://{ID}@localhost:7443?{options}")),
            Err(ClientError::UnsupportedFeature)
        );
    }
}

#[test]
fn xhttp_preserves_protocol_and_tls_settings_for_engine_validation() {
    let profiles = normalize(format!(
        "vless://{ID}@localhost:7443?type=xhttp&security=tls&flow=xtls-rprx-vision&alpn=h2%2Chttp%2F1.1"
    ))
    .expect("normalize settings independently of the engine");
    let profile = &profiles[0];
    assert!(matches!(profile.transport, ProxyTransport::Xhttp { .. }));
    assert!(matches!(
        profile.protocol,
        ProxyProtocol::Vless { vision: true, .. }
    ));
    assert!(matches!(
        &profile.security,
        ProxySecurity::Tls { alpn, .. } if alpn.as_slice() == ["h2", "http/1.1"]
    ));
}

fn mode_inputs(mode: XhttpMode) -> (serde_json::Value, String, serde_json::Value) {
    let json = serde_json::json!({
        "tag":"Fixture", "protocol":"vmess", "settings":{"address":"localhost","port":7443,"id":ID},
        "streamSettings":{"network":"splithttp","splithttpSettings":{"path":"/sessions?trace=1","host":"gateway.example.test:8443","mode":mode.name()}}
    });
    let link = format!(
        "vmess://{ID}@localhost:7443?type=xhttp&path=%2Fsessions%3Ftrace%3D1&host=gateway.example.test%3A8443&mode={}#Fixture",
        mode.name()
    );
    let v2rayn = serde_json::json!({"ps":"Fixture","add":"localhost","port":"7443","id":ID,"net":"xhttp","path":"/sessions?trace=1","host":"gateway.example.test:8443","mode":mode.name()});
    (json, link, v2rayn)
}

fn xray_metadata() -> (String, serde_json::Value) {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

    let extra = serde_json::json!({
        "sessionIDPlacement":"header","sessionIDKey":"X-Visit",
        "seqPlacement":"query","seqKey":"p",
        "scMaxEachPostBytes":"128000-256000","scMinPostsIntervalMs":"5-15","uplinkHTTPMethod":"post"
    });
    let uri_extra = utf8_percent_encode(&extra.to_string(), NON_ALPHANUMERIC).to_string();
    let xray = serde_json::json!({
        "protocol":"vless","settings":{"address":"localhost","port":7443,"id":ID},
        "streamSettings":{"network":"xhttp","xhttpSettings":{"mode":"packet-up","extra":extra}}
    });
    (uri_extra, xray)
}

fn other_metadata() -> (serde_json::Value, serde_json::Value) {
    let sing_box = serde_json::json!({
        "type":"vless","server":"localhost","server_port":7443,"uuid":ID,
        "transport":{"type":"xhttp","mode":"packet-up","session_placement":"header",
            "session_key":"X-Visit","seq_placement":"query","seq_key":"p",
            "sc_max_each_post_bytes":"128000-256000","sc_min_posts_interval_ms":"5-15",
            "uplink_http_method":"POST"}
    });
    let v2rayn = serde_json::json!({
        "add":"localhost","port":"7443","id":ID,"net":"splithttp","mode":"packet-up",
        "session_placement":"header","session_key":"X-Visit","seqPlacement":"query","seqKey":"p",
        "scMaxEachPostBytes":"128000-256000","scMinPostsIntervalMs":"5-15","uplinkHTTPMethod":""
    });
    (sing_box, v2rayn)
}

fn expected_metadata() -> ProxyTransport {
    ProxyTransport::Xhttp {
        path: "/".into(),
        host: None,
        mode: XhttpMode::PacketUp,
        metadata: XhttpMetadata {
            session_id_placement: XhttpPlacement::Header,
            session_id_key: Some("X-Visit".into()),
            seq_placement: XhttpPlacement::Query,
            seq_key: Some("p".into()),
        },
        packet: XhttpPacketOptions {
            max_post_bytes: Some(XhttpPacketRange::new(128_000, 256_000).unwrap()),
            min_post_interval_ms: Some(XhttpPacketRange::new(5, 15).unwrap()),
            ..Default::default()
        },
    }
}

fn check_stream_upload() {
    let link =
        format!("vless://{ID}@localhost:7443?type=xhttp&mode=stream-up&uplinkHTTPMethod=GET");
    assert_eq!(
        normalize(link),
        Err(ClientError::UnsupportedXhttpUploadMethod)
    );
}

fn check_mode(profile: &ProxyProfile, mode: XhttpMode) {
    assert_eq!(
        profile.transport,
        ProxyTransport::Xhttp {
            path: "/sessions?trace=1".into(),
            host: Some("gateway.example.test:8443".into()),
            mode,
            metadata: XhttpMetadata::default(),
            packet: Default::default(),
        }
    );
}
const INVALID_OPTIONS: [&str; 15] = [
    "type=xhttp&seqPlacement=query&seq_placement=query",
    "type=xhttp&sessionIDKey=a&sessionKey=b",
    "type=xhttp&seqPlacement=query&extra=%7B%7D",
    "type=xhttp&seqPlacement=body",
    "type=xhttp&seqPlacement=header&seqKey=Content-Length",
    "type=xhttp&sessionIDPlacement=header&seqPlacement=header&seqKey=x-session",
    "type=xhttp&seqPlacement=cookie&seqKey=bad%3Dcookie",
    "type=xhttp&seqPlacement=query&seqKey=bad%0Dkey",
    "type=ws&seqPlacement=header",
    "type=ws&scMaxEachPostBytes=128000",
    "type=xhttp&scMaxEachPostBytes=256000-128000",
    "type=xhttp&scMinPostsIntervalMs=0-15",
    "type=xhttp&scMinPostsIntervalMs=-1",
    "type=xhttp&scMaxEachPostBytes=2147483648",
    "type=xhttp&scMinPostsIntervalMs=5&sc_min_posts_interval_ms=10",
];
fn get_document() -> serde_json::Value {
    let extra = packet_options();
    serde_json::json!({
        "remarks":"Fixture",
        "dns":{"servers":["192.0.2.53"]},
        "routing":{"domainStrategy":"AsIs","rules":[]},
        "outbounds":[{
            "protocol":"vless","tag":"proxy",
            "settings":{"address":"localhost","port":7443,"id":ID},
            "streamSettings":{
                "network":"xhttp","security":"tls",
                "tlsSettings":{"fingerprint":"firefox","alpn":["h2"]},
    "xhttpSettings":{"mode":"packet-up","extra":extra}
            }
        },{"protocol":"freedom","tag":"direct"},{"protocol":"blackhole","tag":"blocked"}]
    })
}
fn check_get_packet(document: &serde_json::Value) {
    let imported = SubscriptionNormalizer
        .normalize_subscription(document.to_string().as_bytes())
        .unwrap();
    assert!(imported.unavailable_profiles.is_empty());
    let profile = &imported.profiles[0];
    assert_eq!(profile.name, "Fixture");
    assert_eq!(
        profile.security.fingerprint().unwrap().name(),
        "firefox-148"
    );
    check_wire(profile);
}
fn check_wire(profile: &ProxyProfile) {
    let ProxyTransport::Xhttp { packet, .. } = &profile.transport else {
        panic!("expected XHTTP transport");
    };
    let rendered = crate::xhttp_wire::render(&packet.wire);
    assert_eq!(rendered["uplink_http_method"], "GET");
    assert_eq!(rendered["session_id_length"], "18-24");
    assert_eq!(rendered["x_padding_bytes"], "100-1000");
    assert_eq!(rendered["xmux"]["max_connections"], 3);
    assert_eq!(crate::xhttp_wire::restore(&rendered).unwrap(), packet.wire);
    assert_eq!(
        normalize(profile.source.as_ref().unwrap().expose()).unwrap()[0].transport,
        profile.transport
    );
}

fn packet_options() -> serde_json::Value {
    serde_json::json!({
"seqPlacement":"header","scMaxEachPostBytes":"128000-256000",
                    "scMinPostsIntervalMs":"5-15","uplinkHTTPMethod":"GET",
                    "sessionIDLength":"18-24","sessionIDTable":"base36",
                    "xPaddingBytes":"100-1000","xPaddingMethod":"tokenish",
                    "xPaddingObfsMode":true,"xPaddingPlacement":"queryInHeader",
                    "xPaddingHeader":"Referer","xPaddingKey":"padding",
                    "xmux":{"maxConnections":"3-3","hMaxRequestTimes":"50-100"}})
}
