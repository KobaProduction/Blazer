use super::*;

fn balanced_xray_configuration() -> serde_json::Value {
    // Synthetic endpoints using Project X's BalancerObject/ObservatoryObject:
    // https://xtls.github.io/config/routing.html#balancerobject
    // https://xtls.github.io/config/observatory.html#observatoryobject
    serde_json::from_str(BALANCED_GRAPH).unwrap()
}

#[test]
fn xray_least_ping_policy_is_not_flattened_and_preserves_the_complete_source() {
    let document = balanced_xray_configuration();
    check_independent(&document);
    let body = serde_json::to_vec(&document).unwrap();
    for source in [body.clone(), STANDARD.encode(&body).into_bytes()] {
        let imported = SubscriptionNormalizer
            .normalize_subscription(&source)
            .unwrap();
        let manual = SubscriptionNormalizer.normalize(&source).unwrap();
        assert!(imported.unavailable_profiles.is_empty());
        assert_eq!(imported.profiles.len(), 1);
        assert_eq!(manual.len(), 1);
        assert_least_ping_profile(&imported.profiles[0], &document);
        assert_least_ping_profile(&manual[0], &document);
    }
}

fn assert_least_ping_profile(profile: &ProxyProfile, document: &serde_json::Value) {
    use vpn_domain::client::GraphStrategy;
    let ProxyProtocol::Graph(graph) = &profile.protocol else {
        panic!("the policy must remain one composite graph");
    };
    assert_eq!(profile.name, "Balanced route");
    assert_eq!(graph.groups[0].members, ["proxy-a", "proxy-b"]);
    assert_eq!(
        graph.groups[0].strategy,
        GraphStrategy::LeastPing {
            fallback: Some("proxy-a".into())
        }
    );
    check_observer(graph);
    let source: serde_json::Value =
        serde_json::from_str(profile.source.as_ref().unwrap().expose()).unwrap();
    assert_eq!(&source, document);
}

#[test]
fn xray_least_ping_policy_keeps_independent_subscription_entries() {
    let document = serde_json::json!([
        balanced_xray_configuration(),
        "socks5://192.0.2.30:1083#Independent%20server"
    ]);
    let imported = SubscriptionNormalizer
        .normalize_subscription(document.to_string().as_bytes())
        .unwrap();
    let [policy, independent] = imported.profiles.as_slice() else {
        panic!("the graph and the separate share link must both remain selectable");
    };
    assert!(matches!(policy.protocol, ProxyProtocol::Graph(_)));
    assert_eq!(policy.name, "Balanced route");
    assert_eq!(independent.name, "Independent server");
    assert_eq!(independent.host, "192.0.2.30");
    assert_eq!(independent.port, 1083);
    assert!(imported.unavailable_profiles.is_empty());
}

fn graph_from_document(document: &serde_json::Value) -> Box<vpn_domain::client::ProxyGraph> {
    let profile = SubscriptionNormalizer
        .normalize(document.to_string().as_bytes())
        .unwrap()
        .remove(0);
    let ProxyProtocol::Graph(graph) = profile.protocol else {
        panic!("expected a graph");
    };
    graph
}

#[test]
fn xray_least_ping_observatory_keeps_its_own_subjects_defaults_and_precise_interval() {
    let mut source = balanced_xray_configuration();
    source["observatory"] = serde_json::json!({"subjectSelector":["proxy-b"]});
    check_defaults(&source);
    check_intervals(&mut source);
    source["observatory"]["probeURL"] = serde_json::json!("https://probe.example/check");
    assert_eq!(
        graph_from_document(&source)
            .observatory
            .unwrap()
            .probe_url
            .expose(),
        "https://probe.example/check"
    );
}

#[test]
fn xray_least_ping_rejects_conflicting_urls_missing_fallback_and_unrepresented_observer_policy() {
    let original = balanced_xray_configuration();
    reject_invalid_observer(&original);
    let mut absent = original.clone();
    absent.as_object_mut().unwrap().remove("observatory");
    let mut unsupported = original.clone();
    unsupported["observatory"]["unmappedField"] = serde_json::json!(true);
    let mut long_interval = original.clone();
    long_interval["observatory"]["probeInterval"] = serde_json::json!("25h");
    for source in [absent, unsupported, long_interval] {
        assert_eq!(
            normalize(source.to_string()),
            Err(ClientError::UnsupportedFeature)
        );
    }
}

fn round_robin_xray_configuration() -> serde_json::Value {
    let mut document = balanced_xray_configuration();
    document.as_object_mut().unwrap().remove("observatory");
    let balancer = &mut document["routing"]["balancers"][0];
    balancer.as_object_mut().unwrap().remove("fallbackTag");
    balancer["strategy"]["type"] = serde_json::json!("roundRobin");
    document
}

#[test]
fn xray_round_robin_graph_preserves_members_rules_default_and_complete_editor_source() {
    let document = composite_document();
    let body = serde_json::to_vec(&document).unwrap();
    for input in [body.clone(), STANDARD.encode(&body).into_bytes()] {
        let manual = SubscriptionNormalizer.normalize(&input).unwrap();
        let fetched = SubscriptionNormalizer
            .normalize_subscription(&input)
            .unwrap();
        assert!(fetched.unavailable_profiles.is_empty());
        assert_eq!(manual.len(), 1);
        assert_eq!(fetched.profiles.len(), 1);
        for profile in manual.iter().chain(&fetched.profiles) {
            assert_composite_xray_profile(profile, &document);
        }
    }
}

fn assert_composite_xray_profile(profile: &ProxyProfile, document: &serde_json::Value) {
    assert_eq!(profile.name, "Balanced route");
    assert_eq!((profile.host.as_str(), profile.port), ("192.0.2.10", 1081));
    let source: serde_json::Value =
        serde_json::from_str(profile.source.as_ref().unwrap().expose()).unwrap();
    assert_eq!(&source, document);
    let ProxyProtocol::Graph(graph) = &profile.protocol else {
        panic!("the entire Xray document must become one composite profile");
    };
    assert_round_robin_graph(graph);
}

fn assert_round_robin_graph(graph: &vpn_domain::client::ProxyGraph) {
    use vpn_domain::client::{GraphStrategy, GraphTarget};

    check_graph_outbounds(graph);
    assert_eq!(
        graph.default_target,
        GraphTarget::Outbound("proxy-a".into())
    );
    assert_eq!(graph.groups[0].members, ["proxy-a", "proxy-b"]);
    assert_eq!(graph.groups[0].strategy, GraphStrategy::RoundRobin);
    check_graph_rules(graph);
}

#[test]
fn xray_round_robin_graph_rejects_missing_references_and_unmapped_policy_semantics() {
    let source = round_robin_xray_configuration();
    check_missing_targets(&source);

    let strategies = unsupported_strategies(&source);
    let policies = unsupported_policies(&source);
    for document in strategies.into_iter().chain(policies) {
        assert_eq!(
            normalize(document.to_string()),
            Err(ClientError::UnsupportedFeature)
        );
    }
}

fn check_independent(document: &serde_json::Value) {
    let mut independent = document.clone();
    independent.as_object_mut().unwrap().remove("routing");
    independent.as_object_mut().unwrap().remove("observatory");
    independent.as_object_mut().unwrap().remove("remarks");
    let supported = normalize(independent.to_string()).unwrap();
    assert_eq!(supported.len(), 2);
    assert_eq!(supported[0].name, "proxy-a");
    assert_eq!(supported[1].name, "proxy-b");
}

fn check_observer(graph: &vpn_domain::client::ProxyGraph) {
    let observer = graph.observatory.as_ref().unwrap();
    assert_eq!(observer.members, ["proxy-a", "proxy-b"]);
    assert_eq!(
        observer.probe_url.expose(),
        "https://connectivitycheck.gstatic.com/generate_204"
    );
    assert_eq!(observer.interval, std::time::Duration::from_secs(10));
    assert!(observer.enable_concurrency);
}

fn check_defaults(source: &serde_json::Value) {
    let graph = graph_from_document(source);
    let observer = graph.observatory.unwrap();
    assert_eq!(observer.members, ["proxy-b"]);
    assert_eq!(
        observer.probe_url.expose(),
        "https://www.google.com/generate_204"
    );
    assert_eq!(observer.interval, std::time::Duration::from_secs(10));
    assert!(!observer.enable_concurrency);
}

fn reject_invalid_observer(original: &serde_json::Value) {
    let mut conflict = original.clone();
    conflict["observatory"]["probeURL"] = serde_json::json!("https://other.example/check");
    let mut missing_fallback = original.clone();
    missing_fallback["routing"]["balancers"][0]["fallbackTag"] = serde_json::json!("missing");
    let mut invalid_interval = original.clone();
    invalid_interval["observatory"]["probeInterval"] = serde_json::json!("-1s");
    for source in [conflict, missing_fallback, invalid_interval] {
        assert_eq!(
            normalize(source.to_string()),
            Err(ClientError::InvalidSubscription)
        );
    }
}

fn composite_document() -> serde_json::Value {
    let mut document = round_robin_xray_configuration();
    document["outbounds"].as_array_mut().unwrap().extend([
        serde_json::json!({"tag":"direct", "protocol":"freedom", "settings":{}}),
        serde_json::json!({"tag":"blocked", "protocol":"blackhole", "settings":{}}),
    ]);
    document["routing"]["balancers"][0]["selector"] = serde_json::json!(["proxy-", "proxy-a"]);
    document["routing"]["rules"] = serde_json::json!([
        {"type":"field", "domain":["full:ads.example"], "outboundTag":"blocked"},
        {"type":"field", "ip":["192.0.2.25/24", "2001:db8::12"], "outboundTag":"direct"},
        {"type":"field", "domain":["full:exact.example", "domain:example.net"],
            "network":"tcp,udp", "inboundTag":["local"], "balancerTag":"smart"}
    ]);
    document
}

fn check_graph_outbounds(graph: &vpn_domain::client::ProxyGraph) {
    use vpn_domain::client::GraphOutboundKind;
    assert_eq!(
        graph
            .outbounds
            .iter()
            .map(|outbound| outbound.tag.as_str())
            .collect::<Vec<_>>(),
        ["proxy-a", "proxy-b", "direct", "blocked"]
    );
    assert!(matches!(graph.outbounds[2].kind, GraphOutboundKind::Direct));
    assert!(matches!(graph.outbounds[3].kind, GraphOutboundKind::Block));
}

fn check_graph_rules(graph: &vpn_domain::client::ProxyGraph) {
    use vpn_domain::client::{GraphMatch, GraphNetwork, GraphTarget};
    assert_eq!(
        graph.rules[0].target,
        GraphTarget::Outbound("blocked".into())
    );
    assert_eq!(
        graph.rules[1].condition,
        GraphMatch::Cidr(vec!["192.0.2.0/24".into(), "2001:db8::12/128".into()])
    );
    assert_eq!(
        graph.rules[2].condition,
        GraphMatch::All(vec![
            GraphMatch::Any(vec![
                GraphMatch::Domain(vec!["exact.example".into()]),
                GraphMatch::DomainSuffix(vec!["example.net".into()])
            ]),
            GraphMatch::Network(vec![GraphNetwork::Tcp, GraphNetwork::Udp]),
        ])
    );
    assert_eq!(graph.rules[2].target, GraphTarget::Group("smart".into()));
}

fn check_missing_targets(source: &serde_json::Value) {
    let mut missing_group = source.clone();
    missing_group["routing"]["rules"][0]["balancerTag"] = serde_json::json!("missing");
    let mut missing_outbound = source.clone();
    missing_outbound["routing"]["rules"][0]
        .as_object_mut()
        .unwrap()
        .remove("balancerTag");
    missing_outbound["routing"]["rules"][0]["outboundTag"] = serde_json::json!("missing");
    let mut empty_selector = source.clone();
    empty_selector["routing"]["balancers"][0]["selector"] = serde_json::json!(["missing-"]);
    for document in [missing_group, missing_outbound, empty_selector] {
        assert_eq!(
            normalize(document.to_string()),
            Err(ClientError::InvalidSubscription)
        );
    }
}

fn unsupported_strategies(source: &serde_json::Value) -> [serde_json::Value; 3] {
    let mut unknown_strategy = source.clone();
    unknown_strategy["routing"]["balancers"][0]["strategy"]["type"] = serde_json::json!("random");
    let mut default_random = source.clone();
    default_random["routing"]["balancers"][0]
        .as_object_mut()
        .unwrap()
        .remove("strategy");
    let mut fallback = source.clone();
    fallback["routing"]["balancers"][0]["fallbackTag"] = serde_json::json!("proxy-a");
    [unknown_strategy, default_random, fallback]
}

fn unsupported_policies(source: &serde_json::Value) -> [serde_json::Value; 4] {
    let mut conflicting_inbounds = source.clone();
    let mut inbound = conflicting_inbounds["inbounds"][0].clone();
    inbound["tag"] = serde_json::json!("second");
    conflicting_inbounds["inbounds"]
        .as_array_mut()
        .unwrap()
        .push(inbound);
    let mut custom_dns = source.clone();
    custom_dns["dns"] = serde_json::json!({"servers":["1.1.1.1"]});
    let mut geo_rule = source.clone();
    geo_rule["routing"]["rules"][0]["domain"] = serde_json::json!(["geosite:private"]);
    let mut authenticated_inbound = source.clone();
    authenticated_inbound["inbounds"][0]["settings"] =
        serde_json::json!({"auth":"password", "accounts":[{"user":"fixture", "pass":"fixture"}]});
    [
        conflicting_inbounds,
        custom_dns,
        geo_rule,
        authenticated_inbound,
    ]
}

fn check_intervals(source: &mut serde_json::Value) {
    for (value, expected) in [
        ("200ms", 200_000_000),
        (".5s", 500_000_000),
        ("1m30.5s", 90_500_000_000),
        ("1\u{b5}s", 1_000),
        ("0s", 10_000_000_000),
    ] {
        source["observatory"]["probeInterval"] = serde_json::json!(value);
        assert_eq!(
            graph_from_document(source).observatory.unwrap().interval,
            std::time::Duration::from_nanos(expected)
        );
    }
}
const BALANCED_GRAPH: &str = r#"{
        "remarks": "Balanced route",
        "log": {"loglevel": "warning"},
        "inbounds": [{
            "tag": "local", "listen": "127.0.0.1", "port": 1080,
            "protocol": "socks", "settings": {"auth": "noauth", "udp": true}
        }],
        "outbounds": [
            {"tag": "proxy-a", "protocol": "socks", "settings": {
                "servers": [{"address": "192.0.2.10", "port": 1081}]
            }},
            {"tag": "proxy-b", "protocol": "socks", "settings": {
                "servers": [{"address": "192.0.2.20", "port": 1082}]
            }}
        ],
        "routing": {
            "domainStrategy": "AsIs",
            "rules": [{"type": "field", "inboundTag": ["local"], "balancerTag": "smart"}],
            "balancers": [{
                "tag": "smart", "selector": ["proxy-"], "fallbackTag": "proxy-a",
                "strategy": {"type": "leastPing"}
            }]
        },
        "observatory": {
            "subjectSelector": ["proxy-"],
            "probeUrl": "https://connectivitycheck.gstatic.com/generate_204",
            "probeInterval": "10s", "enableConcurrency": true
        }
}"#;
