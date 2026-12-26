use super::*;

#[test]
fn wireguard_conf_preserves_amneziawg_3_1_fields_and_rejects_scripts() {
    let input = amnezia_input();
    assert_amnezia_fields(&input);
    assert_eq!(
        normalize(input.replace("MTU = 1420", "PreUp = echo reject")),
        Err(ClientError::UnsupportedFeature)
    );
    assert_eq!(
        normalize(input.replace("MTU = 1420", "MTU = 1800")),
        Err(ClientError::InvalidSubscription)
    );
}

#[test]
fn native_json_imports_named_outbounds_and_rejects_listener_policies() {
    let document = NATIVE_DOCUMENT;
    let profile = normalize(document).unwrap().remove(0);
    assert_eq!(profile.protocol.name(), "Hysteria2");
    assert_eq!(profile.name, "vpn");
    assert!(!profile.transport.has_tcp_endpoint());
    assert_eq!(
        normalize(document.replace("\"type\": \"route\"", "\"type\": \"reject\"")),
        Err(ClientError::UnsupportedFeature)
    );
}

#[test]
fn amnezia_vpn_imports_qt_compressed_bundle_and_decoded_wireguard() {
    let private = STANDARD.encode([42; 32]);
    let public = STANDARD.encode([41; 32]);
    let config = format!(
        "[Interface]\nPrivateKey = {private}\nAddress = 10.8.0.2/32\n[Peer]\nPublicKey = {public}\nEndpoint = 198.51.100.2:51820\nAllowedIPs = 0.0.0.0/0"
    );
    let bundle = amnezia_bundle(&config, private);
    let compressed = qt_compressed(&bundle);
    let link = |value: &[u8]| format!("vpn://{}", URL_SAFE_NO_PAD.encode(value));
    check_amnezia_editor_roundtrip(&link(&compressed));
    for input in [link(&compressed), link(bundle.as_bytes()), bundle] {
        check_bundle(input);
    }
    assert_eq!(
        normalize(link(config.as_bytes())).unwrap()[0]
            .protocol
            .name(),
        "WireGuard"
    );
    check_bad_bundle(&compressed);
}

fn check_amnezia_editor_roundtrip(input: &str) {
    let imported = SubscriptionNormalizer
        .normalize(input.as_bytes())
        .unwrap()
        .remove(0);
    let mut editor: serde_json::Value =
        serde_json::from_str(imported.source.as_ref().unwrap().expose()).unwrap();
    let protocol = &mut editor["outbounds"][imported.name.as_str()]["protocol"];
    assert_eq!(protocol["type"], "wireguard");
    assert_eq!(protocol["amnezia"]["i1"], "<r 5>");
    for unused in ["i2", "i3", "i4", "i5"] {
        assert!(protocol["amnezia"].get(unused).is_none());
    }
    assert_eq!(protocol["amnezia"]["random_trailers"], true);
    protocol["amnezia"]["random_trailers"] = serde_json::json!(false);
    editor["dns"]["default"]["servers"] = serde_json::json!(["tcp://192.0.2.53"]);
    assert_edited(editor);
}

#[test]
fn amnezia_vpn_imports_structured_wireguard_without_native_conf() {
    let private = STANDARD.encode([42; 32]);
    let public = STANDARD.encode([41; 32]);
    let document = serde_json::json!({
        "hostName":"2001:db8::1","defaultContainer":"amnezia-wireguard",
        "containers":[{"container":"amnezia-wireguard","wireguard":{
            "port":"51820","last_config":{
                "client_ip":"10.8.0.2","client_priv_key":private,"server_pub_key":public,
                "allowed_ips":["0.0.0.0/0"]
            }
        }}]
    });
    let source = format!("vpn://{}", URL_SAFE.encode(document.to_string()));
    let profile = normalize(source).unwrap().remove(0);
    assert_eq!(profile.host, "2001:db8::1");
    assert_eq!(profile.port, 51820);
    assert_eq!(profile.protocol.name(), "WireGuard");
}

#[test]
fn wireguard_editor_json_fits_the_remaining_normalization_budget() {
    let (input, raw, settings_bytes) = budget_input();
    let normalizer = SubscriptionNormalizer;
    let expected = normalizer.normalize(input.as_bytes()).unwrap().remove(0);
    let source = expected.source.as_ref().unwrap().expose();
    let exact_budget = settings_bytes + source.len();
    let mut profiles = Vec::new();

    for limit in [settings_bytes, exact_budget - 1] {
        assert_eq!(
            NormalizationBudget(limit).retain(raw.clone(), &mut profiles),
            Err(ClientError::PayloadTooLarge)
        );
        assert!(profiles.is_empty());
    }

    let mut budget = NormalizationBudget(exact_budget);
    budget.retain(raw, &mut profiles).unwrap();
    assert_eq!(budget.0, 0);
    assert_eq!(profiles.as_slice(), std::slice::from_ref(&expected));
    assert_eq!(normalizer.normalize(source.as_bytes()).unwrap(), [expected]);
}

#[test]
fn wireguard_dns_limits_apply_to_conf_links_and_native_json() {
    let (valid, invalid) = dns_inputs();
    let json = excess_dns(&valid);

    for input in [
        invalid.clone(),
        format!("vpn://{}", URL_SAFE_NO_PAD.encode(invalid)),
        json.to_string(),
    ] {
        assert_eq!(normalize(&input), Err(ClientError::PayloadTooLarge));
        assert!(matches!(
            SubscriptionNormalizer.normalize_subscription(input.as_bytes()),
            Err(ClientError::PayloadTooLarge)
        ));
    }
}

fn amnezia_input() -> String {
    let client_key = STANDARD.encode([42; 32]);
    let server_key = STANDARD.encode([41; 32]);
    format!(
        "# Note\n[Interface]\nPrivateKey = {client_key}\nAddress = 10.8.0.2/32, fd00::2/128\nDNS = 10.8.0.1\nMTU = 1420\n\
         Jc = 8\nJmin = 75\nJmax = 123\nS1 = 40\nS2 = 97\nS3 = 20\nS4 = 16\n\
         H1 = 1000000-1000999\nH2 = 2000000-2000999\nH3 = 3000000-3000999\nH4 = 4000000-4000999\n\
         I1 = <b 0x160301><r 32>\nI2 = <r 28>\nHeaderProtectionKey = {client_key}\n\
         ContentPaddingAddition = 0-64\nRekeyAfterTime = 121-155\nRekeyTimeout = 5\nRejectAfterTime = 185-201\n\
         KeepaliveTimeout = 12-26\nMaxHandshakeAttempts = 18\nRandomTrailers = on\nDisableCookies = off\n\
         [Peer]\nPublicKey = {server_key}\nEndpoint = [2001:db8::1]:51820\n\
         AllowedIPs = 0.0.0.0/0, ::/0\nPersistentKeepalive = 20-30\n"
    )
}

fn assert_amnezia_fields(input: &str) {
    let profile = normalize(input).unwrap().remove(0);
    let ProxyProtocol::Native(native) = &profile.protocol else {
        panic!("expected native AmneziaWG");
    };
    let protocol: serde_json::Value = serde_json::from_str(native.settings.expose()).unwrap();
    let awg = &protocol["protocol"]["amnezia"];
    assert_eq!(profile.protocol.name(), "AmneziaWG");
    assert_eq!(profile.host, "2001:db8::1");
    assert_eq!(profile.transport, ProxyTransport::Udp);
    assert_eq!(native.dns_servers[0].to_string(), "10.8.0.1");
    assert_eq!(awg["header_protection_key"], "2a".repeat(32));
    assert_eq!(awg["content_padding_addition"], "0-64");
    assert_eq!(awg["rekey_after_time"], "121-155");
    assert_eq!(awg["persistent_keepalive_interval"], "20-30");
    assert_eq!(awg["random_trailers"], true);
    assert_eq!(awg["disable_cookies"], false);
}

fn amnezia_bundle(config: &str, private: String) -> String {
    let settings = serde_json::json!({
        "config": config.replace("[Peer]", "DNS = $PRIMARY_DNS, 192.0.2.53, $SECONDARY_DNS\nI2 =\nI3 = \nI4 =\nI5 =\n[Peer]"),
        "Jc":"2", "Jmin":"12", "Jmax":"20",
        "HeaderProtectionKey":private, "S1":12, "S2":"12", "S3":12, "S4":12,
        "RandomTrailers":"on", "I1":"<r 5>", "I2":"", "I3":"  ", "I4":"", "I5":""
    });
    serde_json::json!({
        "description":"Amnezia fixture", "defaultContainer":"amnezia-awg2",
        "dns1":"10.8.0.1", "dns2":"2001:db8::53",
        "containers":[
            {"container":"amnezia-openvpn"},
            {"container":"amnezia-awg2","awg":{"last_config":settings.to_string()}}
        ]
    })
    .to_string()
}

fn qt_compressed(bundle: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(
        (bundle.len() as u32).to_be_bytes().to_vec(),
        flate2::Compression::default(),
    );
    encoder.write_all(bundle.as_bytes()).unwrap();
    encoder.finish().unwrap()
}

fn check_bundle(input: String) {
    let profile = normalize(input).unwrap().remove(0);
    assert_eq!(profile.name, "Amnezia fixture");
    let ProxyProtocol::Native(proxy) = profile.protocol else {
        panic!("expected native AmneziaWG");
    };
    assert_eq!(proxy.kind.name(), "AmneziaWG");
    let settings: serde_json::Value = serde_json::from_str(proxy.settings.expose()).unwrap();
    assert_eq!(settings["protocol"]["amnezia"]["random_trailers"], true);
    let servers = proxy
        .dns_servers
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    assert_eq!(servers, ["10.8.0.1", "192.0.2.53", "2001:db8::53"]);
}

fn check_bad_bundle(compressed: &[u8]) {
    let link = |value: &[u8]| format!("vpn://{}", URL_SAFE_NO_PAD.encode(value));
    assert_eq!(
        normalize(link(&compressed[..compressed.len() - 2])),
        Err(ClientError::InvalidSubscription)
    );
    assert_eq!(
        normalize(link(&u32::MAX.to_be_bytes())),
        Err(ClientError::PayloadTooLarge)
    );
}

fn assert_edited(editor: serde_json::Value) {
    let edited = normalize(editor.to_string()).unwrap().remove(0);
    let ProxyProtocol::Native(edited) = edited.protocol else {
        panic!("the edited profile keeps AmneziaWG");
    };
    assert_eq!(edited.dns_servers[0].to_string(), "192.0.2.53");
    let updated: serde_json::Value = serde_json::from_str(edited.settings.expose()).unwrap();
    assert_eq!(updated["protocol"]["type"], "wireguard");
    assert_eq!(updated["protocol"]["amnezia"]["random_trailers"], false);
}

fn budget_input() -> (String, ProxyProfile, usize) {
    let private = STANDARD.encode([42; 32]);
    let public = STANDARD.encode([41; 32]);
    let input = format!(
        "[Interface]\nPrivateKey = {private}\nAddress = 10.8.0.2/32\n\
         [Peer]\nPublicKey = {public}\nEndpoint = 198.51.100.2:51820\nAllowedIPs = 0.0.0.0/0"
    );
    let raw = super::super::wireguard::parse(&input).unwrap();
    let ProxyProtocol::Native(native) = &raw.protocol else {
        panic!("expected native WireGuard");
    };
    let settings_bytes = native.settings.expose().len();
    (input, raw, settings_bytes)
}

fn dns_inputs() -> (String, String) {
    let private = STANDARD.encode([42; 32]);
    let public = STANDARD.encode([41; 32]);
    let servers = vec!["192.0.2.53"; super::super::wireguard::MAX_DNS_SERVERS];
    let config = |dns: &str| {
        format!(
            "[Interface]\nPrivateKey = {private}\nAddress = 10.8.0.2/32\nDNS = {dns}\n\
             [Peer]\nPublicKey = {public}\nEndpoint = 198.51.100.2:51820\nAllowedIPs = 0.0.0.0/0"
        )
    };
    let valid = config(&servers.join(", "));
    assert!(normalize(&valid).is_ok());
    let invalid = config(&format!("{}, 2001:db8::53", servers.join(", ")));
    (valid, invalid)
}

fn excess_dns(valid: &str) -> serde_json::Value {
    let mut profile = SubscriptionNormalizer
        .normalize(valid.as_bytes())
        .unwrap()
        .remove(0);
    let source = profile.source.take().unwrap();
    let mut json = json::parse_value(source.expose()).unwrap();
    json["dns"]["default"]["servers"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("tcp://[2001:db8::53]"));
    json
}

const NATIVE_DOCUMENT: &str = r#"{
        "version": 1,
        "outbounds": {"vpn": {
            "server": "127.0.0.1:443",
            "protocol": {"type": "hysteria2", "password": "secret",
                "hopping": {"ports": "443, 8000-8003", "interval_secs": 15}}
        }},
        "groups": {"edge": {"client_chains": [{"chain": ["vpn"]}]}},
        "inbounds": {"local": {
            "listen": "127.0.0.1:1080", "protocol": {"type": "socks"}, "routing": "main"
        }},
        "routing": {"main": {"rules": [], "default": {"type": "route", "target": "edge"}}}
    }"#;
