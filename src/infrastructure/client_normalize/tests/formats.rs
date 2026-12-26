use super::*;

#[test]
fn happ_socks_forms_preserve_wire_credentials_and_ipv6() {
    let credentials = "fixture:literal%25:/?@+";
    let userinfo = STANDARD.encode(credentials);
    let authority = URL_SAFE_NO_PAD.encode(format!("{credentials}@[::1]:21080"));
    let direct = "socks5://fixture:literal%2525%3A%2F%3F%40%2B@[::1]:21080#Example";
    let inner = STANDARD.encode(direct.strip_suffix("#Example").unwrap());
    for link in [
        direct.to_owned(),
        format!("socks://{userinfo}@[::1]:21080#Example"),
        format!("socks://{authority}#Example"),
        format!("socks://{inner}#Example"),
    ] {
        assert_eq!(normalize(link).unwrap(), normalize(direct).unwrap());
    }
    reject_invalid_socks();
}

#[test]
fn wrapped_json_subscription_preserves_order_and_checks_total_profile_count() {
    let source = serde_json::json!([
        wrapper(vec![leaf("First"), leaf("Second")]),
        "socks5://localhost:1081#Third",
        wrapper(vec![leaf("Fourth")])
    ]);
    let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&source).unwrap());
    let profiles = normalize(encoded).unwrap();
    assert_eq!(
        profile_names(&profiles),
        ["First", "Second", "Third", "Fourth"]
    );

    check_wrapper_overflow();
    let routed = serde_json::json!([source[0].clone(), {"outbounds":[leaf("Route")],"routing":{"rules":[{}]}}]);
    assert_eq!(
        normalize(routed.to_string()),
        Err(ClientError::InvalidSubscription)
    );
}

#[test]
fn imports_xray_server_and_the_simple_blazecore_export() {
    let (xray, blazecore) = server_documents();
    for document in [xray, blazecore] {
        let [server]: [ProxyProfile; 1] = SubscriptionNormalizer
            .normalize(document)
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(server.host, "example.test");
        assert_eq!(server.port, 1081);
        assert!(matches!(server.protocol, ProxyProtocol::Socks5 { .. }));
    }
}

#[test]
fn shadowsocks_legacy_and_sip002_preserve_percent_in_passwords() {
    let credentials = "aes-128-gcm:fixture%25:pass";
    let old = STANDARD.encode(format!("{credentials}@localhost:8388"));
    let current = URL_SAFE_NO_PAD.encode(credentials);
    let inputs = [
        format!("ss://{old}#Fixture"),
        format!("ss://{current}@localhost:8388/#Fixture"),
        "ss://aes-128-gcm:fixture%2525%3Apass@localhost:8388#Fixture".to_owned(),
    ];
    for input in inputs {
        let [profile]: [ProxyProfile; 1] = normalize(input)
            .expect("import Shadowsocks")
            .try_into()
            .unwrap();
        assert!(matches!(
            profile.protocol,
            ProxyProtocol::Shadowsocks { password, .. }
                if password.expose() == "fixture%25:pass"
        ));
    }
}

#[test]
fn websocket_early_data_preserves_xray_and_sing_box_carriers() {
    let xray = xray_early_data();
    check_xray_carrier(&xray);
    let mut sing_box = serde_json::json!({
        "type":"vless","server":"::1","server_port":7443,"uuid":ID,
        "transport":{"type":"ws","path":"/ws","headers":{"Host":""},"max_early_data":2048}
    });
    check_sing_box_carriers(&mut sing_box);
    sing_box["transport"]["max_early_data"] = serde_json::json!("0");
    sing_box["transport"]["early_data_header_name"] = serde_json::json!("");
    assert!(matches!(
        normalize(sing_box.to_string()).unwrap()[0].transport,
        ProxyTransport::WebSocket {
            early_data: None,
            ..
        }
    ));
}

#[test]
fn malformed_or_unmapped_security_transport_and_routing_fail_closed() {
    let rejected = REJECTED;
    for (index, case) in rejected.into_iter().enumerate() {
        assert!(normalize(case).is_err(), "negative fixture {index}");
    }
}

#[test]
fn hysteria2_links_and_sing_box_preserve_auth_tls_and_salamander() {
    let uri = "hy2://fixture-user:fixture%3Apass@localhost/?sni=edge.example.test&obfs=salamander&obfs-password=shared%26secret#Hysteria2";
    let outbound = serde_json::json!({
        "type":"hysteria2","tag":"Hysteria2","server":"localhost","server_port":443,
        "password":"fixture-user:fixture:pass","tls":{"enabled":true,"server_name":"edge.example.test"},
        "obfs":{"type":"salamander","password":"shared&secret"}
    });
    let expected = normalize(uri).unwrap();
    assert_eq!(
        normalize(STANDARD.encode(outbound.to_string())),
        Ok(expected.clone())
    );
    assert_eq!(
        normalize(uri.replace("hy2://", "hysteria2://")),
        Ok(expected.clone())
    );
    check_salamander(&expected[0]);
    check_hysteria_pin();
}

#[test]
fn hysteria2_rejects_options_that_cannot_be_mapped() {
    check_unmapped_links();
    let base = serde_json::json!({
        "type":"hysteria2","server":"localhost","server_port":443,"password":"fixture",
        "tls":{"enabled":true}
    });
    for (key, value) in [
        ("network", serde_json::json!("udp")),
        ("up_mbps", serde_json::json!(100)),
        ("server_ports", serde_json::json!(["20000:30000"])),
        ("tls", serde_json::json!({"enabled":false})),
    ] {
        let mut outbound = base.clone();
        outbound[key] = value;
        assert_eq!(
            normalize(outbound.to_string()),
            Err(ClientError::UnsupportedFeature)
        );
    }
}

#[test]
fn empty_json_tls_server_name_preserves_the_endpoint_name_default() {
    let xray = r#"{"protocol":"http","settings":{"address":"localhost","port":443},"streamSettings":{"security":"tls","tlsSettings":{"serverName":""}}}"#;
    let sing_box = r#"{"type":"http","server":"localhost","server_port":443,"tls":{"enabled":true,"server_name":""}}"#;
    let profiles = normalize(xray).unwrap();
    assert_eq!(normalize(sing_box), Ok(profiles.clone()));
    assert_eq!(
        profiles[0].security,
        ProxySecurity::Tls {
            server_name: "localhost".to_owned(),
            allow_insecure: false,
            alpn: AlpnProtocols::default(),
            fingerprint: None,
        },
    );
}

#[test]
fn lists_preserve_order_and_enforce_profile_count() {
    let link = "socks5://localhost:1080";
    let list =
        format!("[\"{link}\",{{\"type\":\"http\",\"server\":\"localhost\",\"server_port\":80}}]");
    let imported = normalize(list).expect("JSON URI and outbound list");
    assert_eq!(imported[0].protocol.name(), "SOCKS5");
    assert_eq!(imported[1].protocol.name(), "HTTP");
    let repeated = format!("{link}\n").repeat(MAX_PROFILES);
    assert_eq!(normalize(&repeated).unwrap().len(), MAX_PROFILES);
    let too_many = format!("{repeated}{link}");
    assert_eq!(normalize(too_many), Err(ClientError::PayloadTooLarge));
}

fn reject_invalid_socks() {
    for encoded in [
        STANDARD.encode("http://fixture:secret@localhost:8080"),
        STANDARD.encode("fixture:secret@localhost:1080?security=tls"),
        STANDARD.encode("socks://fixture:secret@local\thost:1080"),
    ] {
        assert!(normalize(format!("socks://{encoded}#Example")).is_err());
    }
    assert!(normalize("socks://localhost:1080").is_ok());
    assert!(normalize("socks://invalid@localhost:1080").is_err());
}

fn xray_early_data() -> ProxyProfile {
    let xray = serde_json::json!({
        "protocol":"vmess","tag":"fixture","settings":{"address":"127.0.0.1","port":443,"id":ID},
        "streamSettings":{"network":"ws","security":"tls","tlsSettings":{"serverName":"edge.example.test"},
            "wsSettings":{"path":"/ws?token=a%2Bb&e%64=2560"}}
    });
    let xray = normalize(xray.to_string()).unwrap().remove(0);
    let v2ray = serde_json::json!({
        "v":"2","ps":"fixture","add":"127.0.0.1","port":"443","id":ID,
        "net":"ws","tls":"tls","sni":"edge.example.test","path":"/ws?token=a%2Bb&ed=2560"
    });
    let v2ray = normalize(format!("vmess://{}", STANDARD.encode(v2ray.to_string()))).unwrap();
    assert_eq!(v2ray[0], xray);
    xray
}

fn check_xray_carrier(xray: &ProxyProfile) {
    assert_eq!(
        xray.transport,
        ProxyTransport::WebSocket {
            path: "/ws?token=a%2Bb".into(),
            host: Some("edge.example.test".into()),
            early_data: Some(WebSocketEarlyData {
                max_bytes: NonZeroU16::new(2560).unwrap(),
                header_name: Some("sec-websocket-protocol".into()),
            }),
        }
    );
}

fn check_hysteria_pin() {
    let pin = "AB:".repeat(31) + "AB";
    let pinned = normalize(format!(
        "hy2://fixture@localhost?insecure=1&pinSHA256={pin}"
    ))
    .unwrap();
    assert_eq!(
        pinned[0].transport,
        ProxyTransport::Quic {
            certificate_sha256: Some("ab".repeat(32))
        }
    );
    assert!(matches!(
        pinned[0].security,
        ProxySecurity::Tls {
            allow_insecure: true,
            ..
        }
    ));
}

fn check_unmapped_links() {
    for uri in [
        "hy2://fixture@localhost?obfs=gecko&obfs-password=shared",
        "hy2://fixture@localhost?obfs=salamander",
        "hy2://fixture@localhost?pinSHA256=wrong",
        "hysteria2://fixture@localhost?ech=unknown",
        "hy2://fixture@localhost:443,20000-30000",
    ] {
        assert!(normalize(uri).is_err());
    }
}

fn leaf(name: &str) -> serde_json::Value {
    serde_json::json!({
        "protocol":"socks", "tag":name, "settings":{"address":"localhost","port":1080}
    })
}
fn wrapper(outbounds: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({"outbounds":outbounds,"inbounds":[],"log":{}})
}
fn server_documents() -> (&'static [u8], &'static [u8]) {
    let xray = br#"{
        "log":{"loglevel":"warning"},
        "inbounds":[{"port":1080,"protocol":"socks"}],
        "outbounds":[
            {"tag":"proxy","protocol":"socks","settings":{"servers":[{"address":"example.test","port":1081}]}},
            {"tag":"direct","protocol":"freedom","settings":{}},
            {"tag":"block","protocol":"blackhole","settings":{}}
        ]
    }"#;
    let blazecore = br#"{
        "version": 1,
        "outbounds": {"proxy": {"server": "example.test:1081", "protocol": {"type": "socks"}}},
        "inbounds": {"local": {"listen": "127.0.0.1:1080", "protocol": {"type": "mixed"}, "routing": "main"}},
        "routing": {"main": {"rules": [], "default": {"type": "route", "target": "proxy"}}}
    }"#;
    (xray, blazecore)
}
fn check_sing_box_carriers(sing_box: &mut serde_json::Value) {
    for header in [None, Some("X-Initial-Data")] {
        if let Some(header) = header {
            sing_box["transport"]["early_data_header_name"] = serde_json::json!(header);
        }
        let encoded = URL_SAFE_NO_PAD.encode(sing_box.to_string());
        let profile = normalize(encoded).unwrap().remove(0);
        assert_eq!(
            profile.transport,
            ProxyTransport::WebSocket {
                path: "/ws".into(),
                host: Some("[::1]:7443".into()),
                early_data: Some(WebSocketEarlyData {
                    max_bytes: NonZeroU16::new(2048).unwrap(),
                    header_name: header.map(str::to_ascii_lowercase),
                }),
            }
        );
    }
}
fn check_salamander(profile: &ProxyProfile) {
    assert!(matches!(
        &profile.protocol,
        ProxyProtocol::Hysteria2 { password, salamander_password: Some(secret), udp_enabled: true }
            if password.expose() == "fixture-user:fixture:pass" && secret.expose() == "shared&secret"
    ));
}
const REJECTED: [&str; 21] = [
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"security":true}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"security":"none","tlsSettings":{"serverName":"example.test"}}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"security":"tls","tlsSettings":{"pinnedPeerCertificateChainSha256":["pin"]}}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","address":"example.test","port":80}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"method":"raw","rawSettings":{"header":{"type":"http"}}}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"network":"ws","wsSettings":{"path":"/?ed=2048&e%64=0"}}}"#,
    r#"{"protocol":"http","settings":{"address":"localhost","port":80},"streamSettings":{"network":"ws","wsSettings":{"path":"/?ed=-1"}}}"#,
    r#"{"type":"socks","server":"localhost","server_port":1080,"detour":"other"}"#,
    r#"{"type":"socks","server":"localhost","server_port":1080,"network":"tcp"}"#,
    r#"{"type":"http","server":"localhost","server_port":443,"tls":{"enabled":true,"utls":{"enabled":true,"fingerprint":"chrome"}}}"#,
    r#"{"type":"http","server":"localhost","server_port":443,"tls":{"enabled":false,"server_name":"tls.example.test"}}"#,
    r#"{"type":"http","server":"localhost","server_port":443,"tls":{"enabled":true,"disable_sni":true}}"#,
    r#"{"outbounds":[{"type":"socks","server":"localhost","server_port":1080}],"route":{"final":"direct"}}"#,
    r#"{"outbounds":[{"type":"socks","server":"localhost","server_port":1080},{"type":"direct"}]}"#,
    "https://localhost:7443?security=none",
    "http://localhost:8080?security=tls&%73ecurity=none",
    "http://localhost:8080?path=/unexpected",
    "http://localhost:8080?security=tls&sni=bad%GGname",
    "http://user%3Aalias:fixture@localhost:8080",
    r#"{"type":"http","server":"localhost","server_port":8080,"username":"fixture","password":"unsafe\rvalue"}"#,
    "ss://aes-128-gcm:fixture@localhost:8388?plugin=obfs-local",
];

fn check_wrapper_overflow() {
    let full = wrapper(vec![leaf("One"); MAX_PROFILES]);
    let overflow = serde_json::json!([full, wrapper(vec![leaf("Two")])]);
    assert_eq!(
        normalize(overflow.to_string()),
        Err(ClientError::PayloadTooLarge)
    );
}
