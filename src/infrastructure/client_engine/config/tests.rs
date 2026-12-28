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

fn socks(host: &str) -> ProxyProfile {
    SubscriptionNormalizer
        .normalize(format!("socks5://{host}:1080#dns").as_bytes())
        .unwrap()
        .remove(0)
}

#[test]
fn android_dns_keeps_resolvers_on_the_proxy_and_bootstraps_only_names() {
    for host in ["proxy.test", "192.0.2.1", "[2001:db8::1]"] {
        let doc = render_android_tunnel_document(&socks(host), 42, 1080).unwrap();
        let servers = doc["inbounds"][MAIN_INGRESS]["dns"]["servers"]
            .as_array()
            .unwrap();
        assert_eq!(servers.len(), 3);
        assert_eq!(servers[0]["url"], "tcp://1.1.1.1");
        assert_eq!(servers[1]["url"], "tcp://9.9.9.9");
        assert_eq!(servers[2]["url"], "https://1.1.1.1/dns-query");
        assert_eq!(doc.get("dns").is_some(), host == "proxy.test");
        for server in servers {
            assert_eq!(server["client_chain"], routing::PROXY_OUTBOUND);
            assert_eq!(server["attempts"], 1);
            assert_eq!(server["bootstrap_url"], doc["dns"]["proxy_bootstrap"]);
        }
    }
}

#[test]
fn android_system_dns_requires_the_underlying_network() {
    let mut policy = shared_policy();
    policy.input.dns = DnsPolicy::System;
    let profile = socks("proxy.test");
    let render = |value| render_android_routed(&profile, 42, 1080, Some(&policy), || value);
    assert_eq!(render(None), Err(ClientError::EngineReadiness));
    assert_eq!(render(Some(json!([]))), Err(ClientError::EngineReadiness));
    let servers = json!([{"url":"tls://[2001:db8::2]:853","server_name":"private.example"}]);
    let doc = render(Some(servers.clone())).unwrap();
    let name = doc["dns"]["proxy_bootstrap"].as_str().unwrap();
    assert_eq!(
        doc["inbounds"][MAIN_INGRESS]["dns"]["servers"],
        json!([name])
    );
    assert_eq!(doc["dns"]["groups"][name]["servers"], servers);
    let next = json!(["udp://192.0.2.53:53"]);
    let edit = android_dns::android_system_dns_edit(&next);
    assert_eq!(doc.pointer(edit["path"].as_str().unwrap()), Some(&servers));
    assert_eq!(edit["value"], next);
}

#[test]
fn android_explicit_dns_never_uses_automatic_or_system_servers() {
    let mut policy = shared_policy();
    policy.input.dns = DnsPolicy::Tcp {
        endpoint: "192.0.2.53:53".parse().unwrap(),
    };
    let doc = render_android_routed(
        &socks("proxy.test"),
        42,
        1080,
        Some(&policy),
        || unreachable!(),
    )
    .unwrap();
    let explicit = json!(["tcp://192.0.2.53:53"]);
    assert_eq!(doc["inbounds"][MAIN_INGRESS]["dns"]["servers"], explicit);
    assert_eq!(doc["dns"]["groups"][dns::BOOTSTRAP]["servers"], explicit);
}

#[test]
fn bootstrap_policy_is_shared_by_the_proxy_and_all_tunnels() {
    let mut policy = shared_policy();
    policy.input.dns = DnsPolicy::Bootstrap {
        endpoint: "[2001:db8::53]:4443".parse().unwrap(),
        path: "/my-dns".into(),
    };
    let p = socks("proxy.test");
    let rules = Some(&policy);
    let proxy: Value = serde_json::from_slice(&render(&p, 1080, rules).unwrap()).unwrap();
    let apple = super::super::apple_tunnel::render_apple_tunnel(&p, rules).unwrap();
    let apple: Value = serde_json::from_slice(&apple).unwrap();
    let android = render_android_routed(&p, 42, 1080, rules, || unreachable!()).unwrap();
    for doc in [&proxy, &apple["configuration"], &android] {
        assert_bootstrap(doc);
    }
    #[cfg(any(windows, target_os = "linux"))]
    assert_bootstrap(&super::super::managed_tunnel::document(&p, rules).unwrap());
}

fn assert_bootstrap(document: &Value) {
    let servers = document["inbounds"][MAIN_INGRESS]["dns"]["servers"]
        .as_array()
        .unwrap();
    let name = document["dns"]["proxy_bootstrap"].as_str().unwrap();
    let group = document["dns"]["groups"][name]["servers"]
        .as_array()
        .unwrap();
    assert_eq!(group.len(), 1);
    assert_eq!(group[0]["url"], "https://[2001:db8::53]:4443/my-dns");
    assert_eq!(servers.len(), 3);
    for server in servers {
        assert_eq!(server["bootstrap_url"], name);
        assert_eq!(server["client_chain"], routing::PROXY_OUTBOUND);
    }
    assert_eq!(
        document["outbounds"][routing::PROXY_OUTBOUND]["server"],
        "proxy.test:1080"
    );
}

#[test]
fn custom_bootstrap_rejects_an_invalid_ip_or_path() {
    for (ip, path) in [
        ("0.0.0.0:443", "/dns-query"),
        ("1.1.1.1:0", "/dns-query"),
        ("1.1.1.1:443", "//bad"),
    ] {
        let dns = DnsPolicy::Bootstrap {
            endpoint: ip.parse().unwrap(),
            path: path.into(),
        };
        assert_eq!(dns.validate(), Err(ClientError::InvalidInput));
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "android"))]
#[test]
fn android_runtime_switches_system_dns_and_bootstrap_together() {
    use super::super::runtime_edit::document_edits;
    let mut policy = shared_policy();
    let profile = socks("192.0.2.1");
    let render = |policy: &RoutingProfile| {
        render_android_routed(&profile, 42, 1080, Some(policy), || {
            Some(json!(["udp://192.0.2.53:53"]))
        })
        .unwrap()
    };
    let auto = render(&policy);
    policy.input.dns = DnsPolicy::System;
    let system = render(&policy);
    for (from, to, op) in [(&auto, &system, "set"), (&system, &auto, "remove")] {
        let edits = document_edits(from.clone(), to.clone()).unwrap();
        assert_eq!(edits.len(), 2);
        assert!(edits.iter().any(|e| e["path"] == "/dns" && e["op"] == op));
        let path = "/inbounds/blazer-ingress/dns";
        assert!(edits.iter().any(|e| e["path"] == path));
    }
}
