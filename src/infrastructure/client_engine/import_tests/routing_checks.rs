use super::*;

#[test]
#[ignore = "requires the pinned Windows BlazeCore executable"]
fn approved_blazecore_validates_scoped_routing_and_dns_options() {
    let binary = trusted_binary();
    let temp = FixtureRoot::new();
    let private = private::PrivateDirectory::create(&temp.0).unwrap();
    let profile = SubscriptionNormalizer
        .normalize(b"socks5://proxy.test:1080#Routing")
        .unwrap()
        .remove(0);
    let mut routing = fixture_routing();
    let input = private.0.join("routing.json");
    for dns in dns_policies() {
        routing.input.dns = dns;
        let bytes = config::render(&profile, 40_000, Some(&routing)).unwrap();
        fs::write(&input, bytes).unwrap();
        let mut check = engine_command(&binary, &private.0);
        check.arg("check").arg(&input);
        run_bounded(check, &cancellation(), ClientError::EngineInvalid).unwrap();
    }
}

#[test]
#[ignore = "requires the pinned Windows BlazeCore executable"]
fn approved_blazecore_validates_anti_dpi_subscription() {
    let binary = trusted_binary();
    let temp = FixtureRoot::new();
    let private = private::PrivateDirectory::create(&temp.0).unwrap();
    let entry = anti_dpi_entry();
    let (bytes, document, android) = render_policy(&entry);
    let mut expected = entry["routing"]["egress"]["rules"].clone();
    expected[0]["require_anti_dpi"] = json!(true);
    for doc in [&document, &android] {
        assert_eq!(doc["settings"], entry["settings"]);
        assert_eq!(doc["routing"][config::MAIN_INGRESS]["rules"], expected);
    }
    check_policy(&binary, &private.0, &bytes);
}

fn anti_dpi_entry() -> Value {
    json!({
        "version":1,
        "settings":{"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}}},
        "outbounds":{"vpn":{"protocol":{"type":"socks"},"server":"127.0.0.1:1080"}},
        "inbounds":{"client":{"listen":"127.0.0.1:1081","protocol":{"type":"mixed"},"routing":"egress"}},
        "routing":{"egress":{"rules":[
            {"match":{"domain":["test.example"]},"action":{"type":"route","target":"direct"},"anti_dpi":"web"},
            {"match":{"domain":["blocked.example"]},"action":{"type":"reject"}}
        ],"default":{"type":"route","target":"vpn"}}}
    })
}

fn fixture_routing() -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: "e3005818-0152-4e86-ac8a-4ee982318128".into(),
        revision: 1,
        input: RoutingInput {
            anti_dpi: String::new(),
            title: "Policy".into(),
            rules: fixture_rules(),
            dns: DnsPolicy::Automatic,
        },
    }
}
fn fixture_rules() -> Vec<RouteRule> {
    vec![
        RouteRule {
            target: RouteTarget::Domain("blocked.example".into()),
            action: RouteAction::Block,
        },
        RouteRule {
            target: RouteTarget::DomainSuffix("example.net".into()),
            action: RouteAction::Direct,
        },
        RouteRule {
            target: RouteTarget::Cidr("192.0.2.0/24".into()),
            action: RouteAction::Proxy,
        },
        RouteRule {
            target: RouteTarget::Cidr("2001:db8::/32".into()),
            action: RouteAction::Block,
        },
    ]
}
fn dns_policies() -> [DnsPolicy; 5] {
    [
        DnsPolicy::System,
        DnsPolicy::Bootstrap {
            endpoint: "192.0.2.53:443".parse().unwrap(),
            path: "/dns-query".into(),
        },
        DnsPolicy::Tcp {
            endpoint: "192.0.2.53:53".parse().unwrap(),
        },
        DnsPolicy::Tls {
            endpoint: "[2001:db8::53]:853".parse().unwrap(),
            server_name: "dns.example".into(),
        },
        DnsPolicy::Https {
            endpoint: "[2001:db8::53]:443".parse().unwrap(),
            server_name: "dns.example".into(),
            path: "/dns-query".into(),
        },
    ]
}
fn render_policy(entry: &Value) -> (Vec<u8>, Value, Value) {
    let parsed = SubscriptionNormalizer
        .normalize_subscription(entry.to_string().as_bytes())
        .unwrap();
    let routing = RoutingProfile {
        overlay: None,
        uuid: "test".into(),
        revision: 1,
        input: parsed.routing.unwrap(),
    };
    let profile = &parsed.profiles[0];
    let bytes = config::render(profile, 40_000, Some(&routing)).unwrap();
    let document: Value = serde_json::from_slice(&bytes).unwrap();
    let android = config::render_android_routed(profile, 42, 1080, Some(&routing), || {
        Some(json!(["udp://192.0.2.53:53"]))
    })
    .unwrap();
    (bytes, document, android)
}
fn check_policy(binary: &Path, directory: &Path, bytes: &[u8]) {
    let input = directory.join("routing.json");
    fs::write(&input, bytes).unwrap();
    let mut check = engine_command(binary, directory);
    check.arg("check").arg(&input);
    run_bounded(check, &cancellation(), ClientError::EngineInvalid).unwrap();
}
