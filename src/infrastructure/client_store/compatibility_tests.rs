use super::*;

#[test]
fn catalog_serialization_stops_at_plaintext_limit() {
    let mut output = CatalogBuffer::default();
    let text = "a".repeat(MAX_CATALOG_BYTES - 2);
    serde_json::to_writer(&mut output, &text).unwrap();
    assert_eq!(output.bytes.len(), MAX_CATALOG_BYTES);

    let mut output = CatalogBuffer::default();
    assert!(serde_json::to_writer(&mut output, &[text]).is_err());
    assert_eq!(output.error(), ClientError::PayloadTooLarge);
    assert!(output.bytes.len() <= MAX_CATALOG_BYTES);
}

#[test]
fn native_wireguard_secure_catalog_roundtrip_preserves_protocol_dns_and_source() {
    use vpn_application::client::ClientNormalizerPort;
    let input = b"[Interface]\nPrivateKey = KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=\nAddress = 10.77.0.2/32\nDNS = 10.77.0.1\n[Peer]\nPublicKey = F9firNML9eGdhhroCYjRf66PZi9dgLAFP2zHPNqx0mQ=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820";
    let profile = crate::client_normalize::SubscriptionNormalizer
        .normalize(input)
        .unwrap()
        .remove(0);
    let row = CatalogProfile {
        subscription_uuid: None,
        profile,
    };
    let serialized =
        Zeroizing::new(serde_json::to_vec(&StoredProfile::from_profile(&row)).unwrap());
    let restored = serde_json::from_slice::<StoredProfile>(&serialized)
        .unwrap()
        .into_profile()
        .unwrap();
    assert_eq!(restored.profile, row.profile);
}

#[test]
fn saved_amnezia_profile_reopens_with_optional_signatures_normalized() {
    use vpn_application::client::ClientNormalizerPort;
    let input = b"[Interface]\nPrivateKey = KioqKioqKioqKioqKioqKioqKioqKioqKioqKioqKio=\nAddress = 10.77.0.2/32\nI1 = <r 5>\n[Peer]\nPublicKey = F9firNML9eGdhhroCYjRf66PZi9dgLAFP2zHPNqx0mQ=\nAllowedIPs = 0.0.0.0/0\nEndpoint = 127.0.0.1:51820";
    let profile = crate::client_normalize::SubscriptionNormalizer
        .normalize(input)
        .unwrap()
        .remove(0);
    let row = CatalogProfile {
        subscription_uuid: None,
        profile,
    };
    let mut stored = StoredProfile::from_profile(&row);
    let ProtocolDto::Native { settings, .. } = &mut stored.protocol else {
        panic!("expected native AmneziaWG");
    };
    let mut old: serde_json::Value = serde_json::from_str(settings).unwrap();
    old["protocol"]["amnezia"]["i2"] = serde_json::Value::from("");
    *settings = old.to_string();
    assert_eq!(stored.into_profile().unwrap().profile, row.profile);
}

#[test]
fn catalog_written_before_provider_fields_loads_without_scheduling_or_fallback() {
    let stored = decode_catalog(ORIGINAL_CATALOG);
    let catalog = stored.into_catalog().unwrap();
    let subscription = &catalog.subscriptions[0];
    assert_eq!(
        subscription.url.expose(),
        "https://example.invalid/sub?key=opaque"
    );
    assert_eq!(subscription.provider, Default::default());
    assert!(subscription.unavailable_profiles.is_empty());
    let encoded = serde_json::to_value(StoredCatalog::from_catalog(&catalog)).unwrap();
    assert!(
        encoded["subscriptions"][0]
            .get("unavailable_profiles")
            .is_none()
    );
    assert_default_settings(&catalog, &encoded);
}

#[test]
fn telemetry_settings_round_trip_and_redact_the_bearer() {
    let mut catalog = Catalog::default();
    catalog.settings.telemetry = TelemetrySettings {
        mode: TelemetryMode::Disabled,
        endpoint: Some("https://collector.invalid/custom".to_owned()),
        bearer_token: Some(Secret::new("private-fixture-token")),
    };
    let encoded =
        Zeroizing::new(serde_json::to_vec(&StoredCatalog::from_catalog(&catalog)).unwrap());
    let decoded: StoredCatalog = serde_json::from_slice(&encoded).unwrap();
    let restored = decoded.into_catalog().unwrap();
    assert_eq!(restored.settings.telemetry, catalog.settings.telemetry);
    assert!(!format!("{restored:?}").contains("private-fixture-token"));
}

#[test]
fn catalog_round_trip_preserves_unavailable_profile_summaries() {
    let catalog = unavailable_catalog();
    let wire = serde_json::to_value(StoredCatalog::from_catalog(&catalog)).unwrap();
    assert_eq!(
        wire["subscriptions"][0]["unavailable_profiles"],
        serde_json::json!([
            {"name": "Unsupported transport", "protocol": "vless", "reason": "unsupported"},
            {"name": "Malformed profile", "reason": "invalid"}
        ])
    );
    let restored = serde_json::from_value::<StoredCatalog>(wire)
        .unwrap()
        .into_catalog()
        .unwrap();
    assert_eq!(
        restored.subscriptions[0].unavailable_profiles,
        catalog.subscriptions[0].unavailable_profiles
    );
}

#[test]
fn routing_catalog_round_trip_preserves_order_dns_and_assignments() {
    let stored = decode_catalog(ROUTING_CATALOG);
    let before = serde_json::to_value(&stored).unwrap();
    let catalog = stored.into_catalog().unwrap();
    let after = serde_json::to_value(StoredCatalog::from_catalog(&catalog)).unwrap();
    assert_eq!(after["routing"], before["routing"]);
    assert_eq!(catalog.routing.profiles[0].revision, 2);
    assert_eq!(
        catalog.routing.profiles[0].input.rules[0].action,
        RouteAction::Block
    );
}

#[test]
fn stored_tls_profile_preserves_alpn_and_fingerprint() {
    let mut profile = decode_profile(TLS_PROFILE);
    let ProxySecurity::Tls {
        alpn, fingerprint, ..
    } = &mut profile.profile.security
    else {
        panic!("expected the TLS setting");
    };
    assert!(alpn.is_empty());
    assert_eq!(*fingerprint, None);
    *alpn = AlpnProtocols::new(vec!["h2".into(), "http/1.1".into()]).unwrap();
    *fingerprint = Some(TlsFingerprint::parse("firefox-120").unwrap());
    let bytes = serde_json::to_vec(&StoredProfile::from_profile(&profile)).unwrap();
    assert_eq!(
        serde_json::from_slice::<StoredProfile>(&bytes)
            .unwrap()
            .into_profile(),
        Ok(profile)
    );
}

#[test]
fn catalog_with_unknown_fingerprint_still_loads() {
    let stored = decode_catalog(UNKNOWN_FINGERPRINT);
    let catalog = stored.into_catalog().unwrap();
    assert_eq!(
        catalog.selected_profile_uuid.as_deref(),
        Some("tls-profile")
    );
    check_fingerprint_support(&catalog.profiles);
}
fn check_fingerprint_support(profiles: &[CatalogProfile]) {
    let [saved, other] = profiles else {
        panic!("expected both profiles");
    };
    assert_eq!(
        saved.profile.security.fingerprint().unwrap().name(),
        "future-browser-1"
    );
    assert_eq!(
        crate::client_engine::validate_profile(&saved.profile),
        Err(ClientError::UnsupportedFeature)
    );
    assert_eq!(
        crate::client_engine::validate_profile(&other.profile),
        Ok(())
    );
}

#[test]
fn websocket_profiles_read_legacy_defaults_and_preserve_early_data() {
    let mut profile = decode_profile(WEBSOCKET_PROFILE);
    let ProxyTransport::WebSocket { early_data, .. } = &mut profile.profile.transport else {
        panic!("expected stored WebSocket profile");
    };
    assert!(early_data.is_none());
    for header in [None, Some("sec-websocket-protocol".to_owned())] {
        let ProxyTransport::WebSocket { early_data, .. } = &mut profile.profile.transport else {
            unreachable!();
        };
        *early_data = Some(WebSocketEarlyData {
            max_bytes: NonZeroU16::new(2560).unwrap(),
            header_name: header,
        });
        assert_restored(&profile);
    }
}

#[test]
fn vless_encryption_survives_catalog_serialization() {
    let setting = Secret::new("synthetic-native-vless-setting");
    let protocol = ProxyProtocol::Vless {
        user_uuid: Secret::new("fixture"),
        vision: true,
        encryption: Some(setting),
    };
    let bytes = Zeroizing::new(serde_json::to_vec(&ProtocolDto::from_protocol(&protocol)).unwrap());
    let restored = serde_json::from_slice::<ProtocolDto>(&bytes).unwrap();
    assert_eq!(restored.into_protocol(), Ok(protocol));
}

#[test]
fn hysteria2_profile_survives_catalog_serialization() {
    let wire = serde_json::json!({
        "profile_uuid":"fixture","subscription_uuid":null,"name":"Hysteria2","host":"localhost","port":443,
        "protocol":{"type":"hysteria2","password":"fixture","salamander_password":"fixture-obfs","udp_enabled":false},
        "transport":{"type":"quic","certificate_sha256":"a1".repeat(32)},
        "security":{"type":"tls","server_name":"localhost","allow_insecure":false,"alpn":["h3"]}
    });
    let profile = serde_json::from_value::<StoredProfile>(wire.clone())
        .unwrap()
        .into_profile()
        .unwrap();
    assert_eq!(
        serde_json::to_value(StoredProfile::from_profile(&profile)).unwrap(),
        wire
    );
}

#[test]
fn xhttp_profile_survives_catalog_serialization() {
    let wire = XHTTP_PROFILE;
    let original: serde_json::Value = serde_json::from_str(wire).unwrap();
    let mut named = original.clone();
    named["transport"]["metadata"] = serde_json::json!({
        "session_id_placement":"query","session_id_key":"visit",
        "seq_placement":"cookie","seq_key":"packet"
    });
    let mut tuned = named.clone();
    tuned["transport"]["packet"] = serde_json::json!({
        "max_post_bytes":[128000,256000], "min_post_interval_ms":[5,15],
        "wire":{"no_grpc_header":true}
    });
    for stored in [original, named, tuned] {
        let profile = serde_json::from_value::<StoredProfile>(stored.clone())
            .unwrap()
            .into_profile()
            .unwrap();
        let serialized = serde_json::to_value(StoredProfile::from_profile(&profile)).unwrap();
        assert_eq!(serialized, stored);
    }
}

fn unavailable_catalog() -> Catalog {
    let summaries = vec![
        UnavailableProfile::new(
            "Unsupported transport",
            Some("vless"),
            ProfileUnavailableReason::Unsupported,
        ),
        UnavailableProfile::new("Malformed profile", None, ProfileUnavailableReason::Invalid),
    ];
    Catalog {
        subscriptions: vec![Subscription {
            subscription_uuid: "source".to_owned(),
            title: "Source".to_owned(),
            auto_title: false,
            url: Secret::new("https://example.invalid/sub"),
            provider: Default::default(),
            unavailable_profiles: summaries,
        }],
        ..Catalog::default()
    }
}
fn assert_default_settings(catalog: &Catalog, encoded: &serde_json::Value) {
    assert!(catalog.routing.profiles.is_empty());
    assert!(catalog.routing.default_profile_uuid.is_none());
    assert!(catalog.routing.assignments.is_empty());
    assert_eq!(catalog.settings.telemetry, TelemetrySettings::default());
    assert!(encoded.get("telemetry").is_none());
}
fn decode_catalog(input: &str) -> StoredCatalog {
    serde_json::from_str(input).unwrap()
}
fn decode_profile(input: &str) -> CatalogProfile {
    serde_json::from_str::<StoredProfile>(input)
        .unwrap()
        .into_profile()
        .unwrap()
}
fn assert_restored(profile: &CatalogProfile) {
    let encoded = serde_json::to_vec(&StoredProfile::from_profile(profile)).unwrap();
    let restored = serde_json::from_slice::<StoredProfile>(&encoded)
        .unwrap()
        .into_profile()
        .unwrap();
    assert_eq!(&restored, profile);
}
const ORIGINAL_CATALOG: &str = r#"{
                "version":1,
                "subscriptions":[{"subscription_uuid":"legacy","title":"Legacy","url":"https://example.invalid/sub?key=opaque"}],
                "profiles":[],
                "selected_profile_uuid":null,
                "language":"en",
                "local_proxy_port":0
            }"#;
const ROUTING_CATALOG: &str = r#"{
            "version": 1,
            "subscriptions":[{"subscription_uuid":"source","title":"Source","url":"https://example.invalid/sub"}],
            "profiles": [],
            "selected_profile_uuid": null,
            "language": "en",
            "local_proxy_port": 0,
            "routing": {
                "default_profile_uuid": "default",
                "providers": {"source": {"uuid":"provider:source","revision":1,"title":"Source","rules":[],"dns":{"type":"system"},"anti_dpi":""}},
                "profiles": [{
                    "anti_dpi": "",
                    "uuid": "default",
                    "revision": 2,
                    "title": "Saved profile",
                    "rules": [
                        {"target": {"type": "domain", "value": "blocked.example"}, "action": "block"},
                        {"target": {"type": "domain_suffix", "value": "example"}, "action": "direct"},
                        {"target": {"type": "cidr", "value": "2001:db8::/32"}, "action": "proxy"}
                    ],
                    "dns": {"type": "https", "endpoint": "[2001:db8::53]:443",
                        "server_name": "dns.example", "path": "/dns-query"}
                }],
                "assignments": {
                    "source": {"profile_uuid": "default", "enabled": true, "ignore_provider": true, "anti_dpi_source": "off"}
                }
            }
}"#;
const UNKNOWN_FINGERPRINT: &str = r#"{
                "version":1,"subscriptions":[],"selected_profile_uuid":"tls-profile",
                "language":"en","local_proxy_port":0,
                "profiles":[
                    {"profile_uuid":"tls-profile","name":"TLS fixture","host":"localhost","port":443,
                     "protocol":{"type":"http","username":null,"password":null},
                     "transport":{"type":"tcp"},
                     "security":{"type":"tls","server_name":"localhost","allow_insecure":false,
                                 "fingerprint":"future-browser-1"}},
                    {"profile_uuid":"other-profile","name":"Other","host":"localhost","port":1080,
                     "protocol":{"type":"socks5","username":null,"password":null},
                     "transport":{"type":"tcp"},"security":{"type":"none"}}
                ]
            }"#;
const TLS_PROFILE: &str = r#"{
            "profile_uuid":"test-profile","name":"TLS fixture","host":"localhost","port":443,
            "protocol":{"type":"http","username":null,"password":null},
            "transport":{"type":"tcp"},
            "security":{"type":"tls","server_name":"localhost","allow_insecure":false}
        }"#;
const WEBSOCKET_PROFILE: &str = r#"{
            "profile_uuid":"test-profile","name":"WebSocket fixture","host":"localhost","port":443,
            "protocol":{"type":"http","username":null,"password":null},
            "transport":{"type":"web_socket","path":"/ws","host":"localhost"},
            "security":{"type":"none"}
        }"#;
const XHTTP_PROFILE: &str = r#"{
            "profile_uuid":"fixture","subscription_uuid":null,"name":"XHTTP","host":"localhost","port":443,
            "protocol":{"type":"vless","user_uuid":"fixture","vision":false},
            "transport":{"type":"xhttp","path":"/proxy?cache=stable","host":"edge.example.test","mode":"stream-up"},
            "security":{"type":"tls","server_name":"localhost","allow_insecure":false,"alpn":["h3"]}
        }"#;
