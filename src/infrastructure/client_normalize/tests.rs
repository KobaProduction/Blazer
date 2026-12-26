use super::*;
use vpn_domain::client::{
    XhttpMetadata, XhttpMode, XhttpPacketOptions, XhttpPacketRange, XhttpPlacement,
};

const ID: &str = "a5c41b77-fc31-4ab0-a275-1c67aa9aab31";

fn normalize(input: impl AsRef<[u8]>) -> Result<Vec<ProxyProfile>, ClientError> {
    let mut profiles = SubscriptionNormalizer.normalize(input.as_ref())?;
    // The dialect comparisons below assert equivalent connection settings.
    for profile in &mut profiles {
        profile.source = None;
    }
    Ok(profiles)
}

mod wireguard;

#[test]
fn fetched_base64_and_plain_links_keep_usable_profiles_and_safe_labels() {
    let source = format!(
        "socks5://localhost:1080#First\nvless://{ID}@example.test:443?type=xhttp&extra=present#Second%20profile\n\
         vless://fixture-secret@example.test:443#https%3A%2F%2Fexample.test%2Ftoken\nsocks5://localhost:1081#Fourth"
    );
    for input in [source.clone(), URL_SAFE_NO_PAD.encode(&source)] {
        let result = SubscriptionNormalizer
            .normalize_subscription(input.as_bytes())
            .unwrap();
        assert_eq!(profile_names(&result.profiles), ["First", "Fourth"]);
        assert_unavailable_links(&result.unavailable_profiles);
        assert!(normalize(input).is_err());
    }
}

#[test]
fn fetched_xray_configurations_preserve_remarks_without_dropping_dns_or_routing() {
    use vpn_application::client::ProfileUnavailableReason;

    let names = ["One", "Two", "Three", "Four", "Five", "Six"];
    let documents = names.map(routed_document);
    let body = serde_json::to_vec(&documents).unwrap();
    let result = SubscriptionNormalizer
        .normalize_subscription(&body)
        .unwrap();
    assert!(result.profiles.is_empty());
    assert_eq!(result.unavailable_profiles.len(), names.len());
    for (entry, name) in result.unavailable_profiles.iter().zip(names) {
        assert_eq!(entry.name, name);
        assert_eq!(entry.protocol.as_deref(), Some("vless"));
        assert_eq!(entry.reason, ProfileUnavailableReason::Unsupported);
    }
    assert_eq!(normalize(body), Err(ClientError::UnsupportedFeature));
}

#[test]
fn fetched_wrappers_isolate_independent_outbounds_and_keep_single_profile_remarks() {
    use vpn_application::client::ProfileUnavailableReason;

    let input = br#"[
        {"remarks":"Readable name","outbounds":[{"protocol":"http","tag":"proxy","settings":{"address":"localhost","port":80}},{"protocol":"freedom"}]},
        {"outbounds":[{"protocol":"socks","tag":"Second","settings":{"address":"localhost","port":1080}},
            {"protocol":"vmess","tag":"Broken","settings":{}},{"protocol":"blackhole"}]},
        null
    ]"#;
    let result = SubscriptionNormalizer
        .normalize_subscription(input)
        .unwrap();
    assert_eq!(profile_names(&result.profiles), ["Readable name", "Second"]);
    assert_eq!(result.unavailable_profiles.len(), 2);
    assert_eq!(result.unavailable_profiles[0].name, "Broken");
    assert_eq!(
        result.unavailable_profiles[0].reason,
        ProfileUnavailableReason::Invalid
    );
    assert_eq!(result.unavailable_profiles[1].protocol, None);
}

mod balancers;

#[test]
fn fetched_subscription_rejects_malformed_documents_and_checks_combined_limit() {
    let malformed = [
        &b"<html><a href=\"socks5://localhost:1080\">Expired</a></html>"[..],
        br#"{"error":"expired","outbounds":[{"protocol":"socks","settings":{"address":"localhost","port":1080}}]}"#,
        br#"[{"type":"error","description":"expired"}]"#,
        br#"[{"protocol":"socks","settings":{"address":"localhost","port":1080}},{"type":"vless","type":"socks"}]"#,
        b"\xff",
    ];
    for input in malformed {
        assert!(matches!(
            SubscriptionNormalizer.normalize_subscription(input),
            Err(ClientError::InvalidSubscription)
        ));
    }
    let oversized = "socks5://localhost:1080#First\n".to_owned()
        + &"tuic://fixture-secret@example.test:443#Other\n".repeat(MAX_PROFILES);
    assert!(matches!(
        SubscriptionNormalizer.normalize_subscription(oversized.as_bytes()),
        Err(ClientError::PayloadTooLarge)
    ));
}

#[test]
fn plain_and_four_base64_variants_share_one_bounded_dispatcher() {
    let text = "\u{feff}http://fixture-user:fixture-pass@127.0.0.1:8273#HTTP\r\n\r\nsocks5://[::1]:1080#SOCKS\r\n";
    let expected = normalize(text).expect("plain URI bundle");
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[1].host, "::1");
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        let encoded = engine.encode(text);
        let wrapped = format!("\u{feff}{}\r\n \t{}", &encoded[..20], &encoded[20..]);
        assert_eq!(normalize(wrapped), Ok(expected.clone()));
    }
    let double_encoded = STANDARD.encode(STANDARD.encode(text));
    assert!(normalize(double_encoded).is_err());
    let mut max = vec![b'\n'; MAX_SUBSCRIPTION_BYTES];
    max[..text.len()].copy_from_slice(text.as_bytes());
    assert_eq!(normalize(&max), Ok(expected));
    max.push(b'\n');
    assert_eq!(normalize(max), Err(ClientError::PayloadTooLarge));
}

#[test]
fn xray_modern_legacy_and_base64_json_have_equal_profiles() {
    let modern = format!(
        r#"{{"protocol":"vmess","tag":"Fixture","settings":{{"address":"localhost","port":7443,"id":"{ID}","security":"aes-128-gcm","level":0,"experiments":""}},"streamSettings":{{"method":"websocket","wsSettings":{{"path":"/vmess","host":"frontend.example.test"}},"security":"tls","tlsSettings":{{"serverName":"edge.example.test"}}}}}}"#
    );
    let legacy = format!(
        r#"{{"outbounds":[{{"tag":"Fixture","protocol":"vmess","settings":{{"vnext":[{{"address":"localhost","port":7443,"users":[{{"id":"{ID}","alterId":0,"security":"aes-128-gcm"}}]}}]}},"streamSettings":{{"network":"ws","security":"tls","wsSettings":{{"path":"/vmess","headers":{{"Host":"frontend.example.test"}}}},"tlsSettings":{{"serverName":"edge.example.test","allowInsecure":false}}}}}}],"log":{{}},"inbounds":[]}}"#
    );
    let expected = normalize(&modern).expect("flat Xray VMess");
    assert_eq!(normalize(&legacy), Ok(expected.clone()));
    assert_eq!(
        normalize(URL_SAFE_NO_PAD.encode(legacy)),
        Ok(expected.clone())
    );
    check_vmess(&expected);
}

#[test]
fn sing_box_outbound_list_and_share_link_map_the_same_vless_reality_fields() {
    let key = URL_SAFE_NO_PAD.encode([42; 32]);
    let outbound = format!(
        r#"{{"type":"vless","tag":"Fixture","server":"2001:db8::1","server_port":7443,"uuid":"{ID}","flow":"xtls-rprx-vision","packet_encoding":"xudp","multiplex":{{"enabled":false}},"tls":{{"enabled":true,"server_name":"tls.example.test","utls":{{"enabled":false}},"reality":{{"enabled":true,"public_key":"{key}","short_id":"ABCD"}}}}}}"#
    );
    let link = format!(
        "vless://{ID}@[2001:db8::1]:7443?type=raw&encryption=none&flow=xtls-rprx-vision&security=reality&sni=tls.example.test&pbk={key}&sid=ABCD#Fixture"
    );
    let expected = normalize(&link).expect("basic REALITY URI");
    assert_eq!(normalize(&outbound), Ok(expected.clone()));
    assert_eq!(normalize(format!("[{outbound}]")), Ok(expected.clone()));
    assert_eq!(
        normalize(STANDARD.encode(format!(r#"{{"outbounds":[{outbound}]}}"#))),
        Ok(expected.clone())
    );
    check_reality(&expected);
}

#[test]
fn vless_encryption_is_preserved_by_xray_uri_and_base64() {
    let x25519 = URL_SAFE_NO_PAD.encode([42; 32]);
    let mlkem = URL_SAFE_NO_PAD.encode([37; 1184]);
    let encryption = format!("mlkem768x25519plus.xorpub.1rtt.100-35-50.{x25519}.{mlkem}");
    let (modern, legacy) = encrypted_documents(&encryption);
    let uri = format!(
        "vless://{ID}@localhost:7443?encryption={encryption}&flow=xtls-rprx-vision#Encrypted"
    );
    let profiles = normalize(modern.to_string()).unwrap();
    assert_eq!(
        normalize(STANDARD.encode(legacy.to_string())),
        Ok(profiles.clone())
    );
    assert_eq!(normalize(URL_SAFE_NO_PAD.encode(uri)), Ok(profiles.clone()));
    check_encryption(&profiles, &encryption);
}

#[test]
fn v2rayn_and_xray_vmess_share_links_preserve_aead_and_ws() {
    let body = format!(
        r#"{{"v":"2","ps":"Fixture","add":"localhost","port":"7443","id":"{ID}","aid":"0","scy":"auto","net":"ws","type":"none","host":"ws.example.test","path":"/via","tls":"tls","sni":"tls.example.test","alpn":"","fp":""}}"#
    );
    let legacy = format!("vmess://{}", STANDARD.encode(body));
    let uri = format!(
        "vmess://{ID}@localhost:7443?encryption=auto&type=ws&host=ws.example.test&path=%2Fvia&security=tls&sni=tls.example.test#Fixture"
    );
    let first = normalize(legacy).expect("v2rayN legacy VMess");
    assert_eq!(normalize(uri), Ok(first));
}

#[test]
fn tls_alpn_preserves_order_across_json_links_and_base64() {
    let [xray, sing_box, v2rayn] = alpn_fixtures();
    let direct = format!("vmess://{ID}@localhost:7443?security=tls&alpn=h2%2Chttp%2F1.1#Fixture");
    let expected = normalize(direct).expect("VMess TLS share link with ALPN");
    assert!(matches!(
        &expected[0].security,
        ProxySecurity::Tls { alpn, .. } if alpn.as_slice() == ["h2", "http/1.1"]
    ));
    for input in [
        xray.to_string(),
        URL_SAFE_NO_PAD.encode(sing_box.to_string()),
        format!("vmess://{}", STANDARD.encode(v2rayn.to_string())),
    ] {
        assert_eq!(normalize(input), Ok(expected.clone()));
    }
}

#[test]
fn tls_alpn_rejects_invalid_values_and_other_security_modes() {
    for invalid in [
        serde_json::json!("http/1.1"),
        serde_json::json!([false]),
        serde_json::json!([""]),
        serde_json::json!(["x".repeat(256)]),
    ] {
        let outbound = serde_json::json!({"type":"http","server":"localhost","server_port":443,"tls":{"enabled":true,"alpn":invalid}});
        assert_eq!(
            normalize(outbound.to_string()),
            Err(ClientError::InvalidSubscription)
        );
    }
    let key = URL_SAFE_NO_PAD.encode([42; 32]);
    for link in [
        "http://localhost:8080?alpn=http%2F1.1".to_owned(),
        format!("vless://{ID}@localhost:7443?security=reality&pbk={key}&alpn=h2"),
    ] {
        assert_eq!(normalize(link), Err(ClientError::UnsupportedFeature));
    }
}

mod xhttp;

mod formats;

fn check_vmess(expected: &[ProxyProfile]) {
    assert_eq!(
        expected[0].transport,
        ProxyTransport::WebSocket {
            path: "/vmess".to_owned(),
            host: Some("frontend.example.test".to_owned()),
            early_data: None,
        },
    );
    assert_eq!(
        expected[0].security,
        ProxySecurity::Tls {
            server_name: "edge.example.test".to_owned(),
            allow_insecure: false,
            alpn: AlpnProtocols::default(),
            fingerprint: None,
        }
    );
}

fn check_reality(expected: &[ProxyProfile]) {
    assert_eq!(expected[0].host, "2001:db8::1");
    assert!(matches!(
        expected[0].protocol,
        ProxyProtocol::Vless { vision: true, .. }
    ));
    assert!(
        matches!(&expected[0].security, ProxySecurity::Reality { short_id, .. } if short_id == "abcd")
    );
}

fn check_encryption(profiles: &[ProxyProfile], encryption: &str) {
    let protocol = &profiles[0].protocol;
    assert!(matches!(
        protocol,
        ProxyProtocol::Vless { vision: true, encryption: Some(setting), .. }
            if setting.expose() == encryption
    ));
    assert!(!format!("{protocol:?}").contains(encryption));
}

fn alpn_fixtures() -> [serde_json::Value; 3] {
    let xray = serde_json::json!({
        "tag":"Fixture", "protocol":"vmess", "settings":{"address":"localhost", "port":7443, "id":ID},
        "streamSettings":{"security":"tls", "tlsSettings":{"alpn":["h2","http/1.1"]}}
    });
    let sing_box = serde_json::json!({
        "tag":"Fixture", "type":"vmess", "server":"localhost", "server_port":7443, "uuid":ID,
        "tls":{"enabled":true,"alpn":["h2","http/1.1"],"reality":{"enabled":false}}
    });
    let v2rayn = serde_json::json!({
        "ps":"Fixture", "add":"localhost", "port":7443, "id":ID,
        "net":"tcp", "tls":"tls", "alpn":"h2,http/1.1"
    });
    [xray, sing_box, v2rayn]
}

fn profile_names(profiles: &[ProxyProfile]) -> Vec<&str> {
    profiles.iter().map(|p| p.name.as_str()).collect()
}
fn assert_unavailable_links(unavailable: &[vpn_application::client::UnavailableProfile]) {
    use vpn_application::client::{ProfileUnavailableReason, UnavailableProfile};
    assert_eq!(
        unavailable,
        [
            UnavailableProfile::new(
                "Second profile",
                Some("vless"),
                ProfileUnavailableReason::Unsupported
            )
            .with_probe_endpoint(vpn_domain::client::TcpProbeEndpoint::new(
                "example.test",
                443
            )),
            UnavailableProfile::new("", Some("vless"), ProfileUnavailableReason::Invalid),
        ]
    );
}
fn routed_document(name: &str) -> serde_json::Value {
    serde_json::json!({
        "remarks": name,
        "dns": {"servers": ["example.test"]},
        "routing": {"rules": [{"outboundTag": "proxy"}]},
        "outbounds": [
            {
                "protocol": "vless", "tag": "proxy",
                "settings": {"vnext": [{"address": "example.test", "port": 443, "users": [{"id": ID}]}]},
                "streamSettings": {
                    "network": "xhttp", "xhttpSettings": {"path": "/", "extra": {"scMaxBufferedPosts": 12}},
                    "security": "tls", "tlsSettings": {"fingerprint": "chrome"}
                }
            },
            {"protocol": "freedom", "tag": "direct"},
            {"protocol": "blackhole", "tag": "blocked"}
        ]
    })
}

fn encrypted_documents(encryption: &str) -> (serde_json::Value, serde_json::Value) {
    let modern = serde_json::json!({
        "protocol":"vless","tag":"Encrypted",
        "settings":{"address":"localhost","port":7443,"id":ID,"encryption":encryption,"flow":"xtls-rprx-vision"}
    });
    let legacy = serde_json::json!({"outbounds":[{
        "protocol":"vless","tag":"Encrypted",
        "settings":{"vnext":[{"address":"localhost","port":7443,"users":[{
            "id":ID,"encryption":encryption,"flow":"xtls-rprx-vision"
        }]}]}
    }]});
    (modern, legacy)
}
