use super::*;
use crate::client_normalize::SubscriptionNormalizer;
use vpn_application::client::ClientNormalizerPort;
use vpn_domain::routing::{DnsPolicy, RouteAction, RouteRule, RouteTarget, RoutingInput};

fn normalized(input: Value) -> ProxyProfile {
    SubscriptionNormalizer
        .normalize(input.to_string().as_bytes())
        .unwrap()
        .remove(0)
}

fn shared_policy() -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: "fixture".into(),
        revision: 1,
        input: RoutingInput {
            anti_dpi: String::new(),
            title: "Shared outbound".into(),
            rules: ["one.example", "two.example"]
                .into_iter()
                .map(|name| RouteRule {
                    target: RouteTarget::Domain(name.into()),
                    action: RouteAction::Proxy,
                })
                .collect(),
            dns: DnsPolicy::Automatic,
        },
    }
}

#[test]
fn routing_serializes_shared_upstream_credentials_once() {
    let profile = SubscriptionNormalizer
        .normalize(b"trojan://routing-fixture-credential@127.0.0.1:443#Probe")
        .unwrap()
        .remove(0);
    let policy = shared_policy();
    let rendered = String::from_utf8(render(&profile, 1080, Some(&policy)).unwrap()).unwrap();
    assert_eq!(rendered.matches("routing-fixture-credential").count(), 1);
}

#[test]
fn websocket_early_data_validates_the_selected_carrier() {
    let settings = [
        ("/ws", 2560, "Sec-WebSocket-Protocol", Ok(())),
        ("/ws", 2560, "", Ok(())),
        ("/ws?token=value", 2560, "X-Start", Ok(())),
        (
            "/ws?token=value",
            2560,
            "",
            Err(ClientError::UnsupportedFeature),
        ),
        ("/ws", 8192, "X-Start", Err(ClientError::UnsupportedFeature)),
        ("/ws", 2048, "Host", Err(ClientError::UnsupportedFeature)),
        ("/ws", 2048, "bad\r\nname", Err(ClientError::InvalidInput)),
    ];
    for (path, max, header, expected) in settings {
        let profile = websocket_profile(path, max, header);
        assert_eq!(validate(&profile), expected, "{path}, {max}, {header:?}");
    }
}

fn websocket_profile(path: &str, max: usize, header: &str) -> ProxyProfile {
    let input = json!({
        "type":"trojan","server":"localhost","server_port":443,"password":"fixture",
        "transport":{"type":"ws","path":path,"max_early_data":max,"early_data_header_name":header}
    });
    normalized(input)
}

#[test]
fn xhttp_renders_nondefault_metadata_as_blazecore_options() {
    let input = json!({
        "type":"vless","server":"localhost","server_port":7443,
        "uuid":"fa9c41b7-fc31-4ab0-a275-1c67aa9aab31",
        "transport":{"type":"xhttp","mode":"packet-up","path":"/api",
            "session_placement":"cookie","seq_placement":"header","seq_key":"X-Packet",
            "sc_max_each_post_bytes":"128000-256000","sc_min_posts_interval_ms":5,
            "uplink_http_method":"POST"}
    });
    let profile = normalized(input);
    let protocol = &client_chain(&profile).unwrap()["protocol"];
    assert_eq!(protocol["session_id_placement"], "cookie");
    assert!(protocol.get("session_id_key").is_none());
    assert_eq!(protocol["seq_placement"], "header");
    assert_eq!(protocol["seq_key"], "X-Packet");
    assert_eq!(protocol["path"], "/api");
    assert_eq!(protocol["sc_max_each_post_bytes"], "128000-256000");
    assert_eq!(protocol["sc_min_posts_interval_ms"], 5);
    assert!(protocol.get("uplink_http_method").is_none());
    assert!(protocol.get("seqPlacement").is_none());
}

#[test]
fn hysteria2_uses_quic_with_tls_validation_and_tcp_only_forwarding() {
    let input = json!({
        "type":"hysteria2","server":"localhost","server_port":7443,"password":"fixture",
        "network":"tcp","tls":{"enabled":true,"server_name":"edge.example.test"},
        "obfs":{"type":"salamander","password":"fixture-obfs"}
    });
    let mut bad = normalized(input);
    let chain = client_chain(&bad).unwrap();
    assert_eq!(
        chain,
        json!({
            "address":"localhost:7443","transport":"quic",
            "quic_settings":{"sni_hostname":"edge.example.test","verify":true,"alpn_protocols":["h3"]},
            "protocol":{"type":"hysteria2","password":"fixture","udp_enabled":false,
                "obfs":{"type":"salamander","password":"fixture-obfs"}}
        })
    );

    bad.security = ProxySecurity::None;
    assert_eq!(client_chain(&bad), Err(ClientError::UnsupportedFeature));
}

#[test]
fn vless_and_vmess_preserve_xray_uuid_identifiers_on_windows_and_android() {
    for protocol in ["vless", "vmess"] {
        for id in [
            "a5c41b77-fc31-4ab0-a275-1c67aa9aab31",
            "a5c41b77-fc31-1ab0-a275-1c67aa9aab31",
            "feb54431-301b-52bb-a6dd-e1e93e81bb9e",
            "a5c41b77-fc31-7ab0-a275-1c67aa9aab31",
            "a5c41b77-fc31-4ab0-0275-1c67aa9aab31",
            "a5c41b77-fc31-4ab0-c275-1c67aa9aab31",
            "00000000-0000-0000-0000-000000000000",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ] {
            check_uuid(protocol, id);
        }
    }
}

fn check_uuid(protocol: &str, id: &str) {
    let document = json!({
        "protocol":protocol,
        "settings":{"id":id,"address":"localhost","port":7443}
    });
    let profile = &normalized(document);
    assert_eq!(validate(profile), Ok(()), "{protocol}");
    let windows: Value = serde_json::from_slice(&render(profile, 1080, None).unwrap()).unwrap();
    assert_eq!(
        windows["outbounds"][routing::PROXY_OUTBOUND]["protocol"]["user_id"],
        id
    );
    assert_eq!(
        super::super::android_profile::validate_android_profile(profile, false),
        Ok(())
    );
    let android = render_android_tunnel_document(profile, 42, 1080).unwrap();
    assert_eq!(
        android["outbounds"][routing::PROXY_OUTBOUND]["protocol"]["user_id"],
        id
    );
}

#[test]
fn vless_and_vmess_still_reject_malformed_uuid_identifiers() {
    for kind in ["vless", "vmess"] {
        let document = json!({
            "protocol":kind,
            "settings":{"id":"a5c41b77-fc31-4ab0-a275-1c67aa9aab31","address":"localhost","port":7443}
        });
        let mut profile = SubscriptionNormalizer
            .normalize(document.to_string().as_bytes())
            .unwrap()
            .remove(0);
        for id in ["", "not-a-uuid", "a5c41b77-fc31-4ab0-a275-1c67aa9aab3g"] {
            match &mut profile.protocol {
                ProxyProtocol::Vless { user_uuid, .. } | ProxyProtocol::Vmess { user_uuid, .. } => {
                    *user_uuid = vpn_domain::client::Secret::new(id);
                }
                _ => unreachable!(),
            }
            assert_eq!(validate(&profile), Err(ClientError::InvalidInput));
        }
    }
}
