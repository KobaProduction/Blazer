use super::*;
use crate::client_normalize::SubscriptionNormalizer;
use vpn_application::client::ClientNormalizerPort;
use vpn_domain::client::{GraphGroup, GraphOutbound, GraphRule, ProxyProfile};
use vpn_domain::routing::{RouteRule, RouteTarget, RoutingInput};

fn profile() -> ProxyProfile {
    let first = SubscriptionNormalizer
        .normalize(b"socks5://127.0.0.1:1081#A")
        .unwrap()
        .remove(0);
    let second = SubscriptionNormalizer
        .normalize(b"socks5://127.0.0.1:1082#B")
        .unwrap()
        .remove(0);
    let mut container = first.clone();
    container.protocol = ProxyProtocol::Graph(Box::new(fixture_graph(first, second)));
    container
}

#[test]
fn probe_ingress_cannot_use_a_direct_graph_default_or_fallback() {
    let mut profile = profile();
    let ProxyProtocol::Graph(graph) = &mut profile.protocol else {
        unreachable!();
    };
    assert!(can_probe_default(graph));
    graph.groups[0].strategy = GraphStrategy::LeastPing {
        fallback: Some("system-direct".into()),
    };
    assert!(!can_probe_default(graph));
    graph.default_target = GraphTarget::Outbound("system-direct".into());
    assert!(!can_probe_default(graph));
}

#[test]
fn least_ping_uses_a_selector_with_explicit_initial_fallback() {
    let mut profile = profile();
    let ProxyProtocol::Graph(provider) = &mut profile.protocol else {
        unreachable!()
    };
    provider.groups[0].strategy = GraphStrategy::LeastPing {
        fallback: Some("system-direct".into()),
    };
    provider.observatory = Some(vpn_domain::client::GraphObservatory {
        members: vec!["direct".into(), "blazer-outbound".into()],
        probe_url: vpn_domain::client::Secret::new("http://probe.fixture.invalid/"),
        interval: std::time::Duration::from_millis(200),
        enable_concurrency: true,
    });
    let document: Value =
        serde_json::from_slice(&config::render(&profile, 19080, None).unwrap()).unwrap();
    let group = &document["groups"]["blazer-graph-group-0"];
    assert_eq!(group["type"], "selector");
    assert_eq!(group["default"], "blazer-graph-outbound-2");
    assert_eq!(group["client_chains"].as_array().unwrap().len(), 3);
    assert!(document.get("management").is_none());
}

#[test]
fn full_graph_preserves_every_outbound_group_and_ordered_policy() {
    let document: Value =
        serde_json::from_slice(&config::render(&profile(), 19080, None).unwrap()).unwrap();
    check_outbounds(&document);
    let group = &document["groups"]["blazer-graph-group-0"];
    assert_eq!(group["type"], "round-robin");
    assert_eq!(
        group["client_chains"],
        json!([
            {"chain": ["blazer-graph-outbound-0"]}, {"chain": ["blazer-graph-outbound-1"]}
        ])
    );
    let rules = document["routing"]["blazer-ingress"]["rules"]
        .as_array()
        .unwrap();
    assert_provider_rules(rules);
}

fn assert_provider_rules(rules: &[Value]) {
    assert_eq!(rules.len(), 6);
    assert_eq!(
        rules[0]["match"],
        json!({"domain": ["first.route.invalid"]})
    );
    assert_eq!(
        rules[1]["match"],
        json!({"domain_suffix": ["route.invalid"]})
    );
    assert_eq!(rules[2]["action"]["target"], "blazer-graph-group-0");
    assert_eq!(
        rules[3]["match"]["all"][1]["any"][1],
        json!({"ip_cidr": ["2001:db8::/32"]})
    );
    assert_eq!(rules[4]["action"]["type"], "reject");
    assert!(rules[4]["action"].get("target").is_none());
    assert_eq!(rules[5]["match"], json!({"any_destination": true}));
    assert_eq!(rules[5]["action"]["target"], "blazer-graph-group-0");
    assert!(rules.iter().all(|rule| rule["no_resolve"] == true));
}

#[test]
fn user_proxy_rule_enters_provider_graph_before_later_user_rules() {
    let routing = local_policy();
    let document: Value =
        serde_json::from_slice(&config::render(&profile(), 19080, Some(&routing)).unwrap())
            .unwrap();
    let listener = &document["inbounds"]["blazer-ingress"];
    let rules = document["routing"]["blazer-ingress"]["rules"]
        .as_array()
        .unwrap();
    check_rule_order(rules);
    assert_eq!(listener["dns"], json!({"servers": ["system"]}));
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn managed_tunnel_dns_references_the_group_without_flattening_its_members() {
    let document = super::super::managed_tunnel::document(&profile(), None).unwrap();
    let inbound = &document["inbounds"]["blazer-ingress"];
    assert_eq!(inbound["tun"]["auto_route"], true);
    assert_eq!(
        inbound["dns"]["servers"][0]["client_chain"],
        "blazer-graph-group-0"
    );
    assert_eq!(
        document["routing"]["blazer-ingress"]["rules"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert!(inbound.get("protocol").is_none());
}

#[test]
fn a_block_outbound_cannot_be_silently_used_as_a_proxy_group_member() {
    let mut profile = profile();
    let ProxyProtocol::Graph(graph) = &mut profile.protocol else {
        unreachable!()
    };
    graph.groups[0].members.push("reject".into());
    assert_eq!(
        config::validate(&profile),
        Err(ClientError::UnsupportedFeature)
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires the pinned Windows BlazeCore binary via BLAZER_TEST_BLAZECORE_EXE"]
fn native_blazecore_accepts_full_graph_for_proxy_and_managed_tun() {
    let executable = trusted_engine();
    let directory =
        std::env::temp_dir().join(format!("blazer-graph-render-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("profile.json");
    let documents = [
        config::render(&profile(), 19080, None).unwrap(),
        super::super::managed_tunnel::render(&profile(), None).unwrap(),
    ];
    for document in documents {
        check_native(&path, &executable, &document);
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

fn check_outbounds(document: &Value) {
    assert_eq!(document["version"], 1);
    assert_eq!(document["outbounds"].as_object().unwrap().len(), 3);
    assert_eq!(
        document["outbounds"]["blazer-graph-outbound-0"]["server"],
        "127.0.0.1:1081"
    );
    assert_eq!(
        document["outbounds"]["blazer-graph-outbound-1"]["server"],
        "127.0.0.1:1082"
    );
    assert_eq!(
        document["outbounds"]["blazer-graph-outbound-2"]["protocol"]["type"],
        "direct"
    );
}

fn local_policy() -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: "local-policy".into(),
        revision: 1,
        input: RoutingInput {
            anti_dpi: String::new(),
            title: "Local policy".into(),
            dns: DnsPolicy::System,
            rules: local_rules(),
        },
    }
}

fn check_rule_order(rules: &[Value]) {
    assert_eq!(rules.len(), 14);
    assert_eq!(
        rules[0]["match"],
        json!({"all": [{"domain_suffix": ["route.invalid"]}, {"domain": ["first.route.invalid"]}]})
    );
    assert_eq!(rules[0]["action"]["target"], "blazer-graph-outbound-0");
    assert_eq!(
        rules[5]["match"],
        json!({"domain_suffix": ["route.invalid"]})
    );
    assert_eq!(rules[5]["action"]["target"], "blazer-graph-group-0");
    assert_eq!(rules[6]["action"]["type"], "reject");
    assert_eq!(rules[7]["action"]["target"], "direct");
    assert_eq!(
        rules[8]["match"],
        json!({"domain": ["first.route.invalid"]})
    );
}

fn fixture_graph(first: ProxyProfile, second: ProxyProfile) -> ProxyGraph {
    ProxyGraph {
        outbounds: graph_outbounds(first, second),
        groups: vec![GraphGroup {
            tag: "balanced".into(),
            members: vec!["direct".into(), "blazer-outbound".into()],
            strategy: GraphStrategy::RoundRobin,
        }],
        rules: graph_rules(),
        default_target: GraphTarget::Group("balanced".into()),
        dns: DnsPolicy::Automatic,
        observatory: None,
    }
}
fn graph_outbounds(first: ProxyProfile, second: ProxyProfile) -> Vec<GraphOutbound> {
    vec![
        GraphOutbound {
            tag: "direct".into(),
            kind: GraphOutboundKind::Proxy(Box::new(first)),
        },
        GraphOutbound {
            tag: "blazer-outbound".into(),
            kind: GraphOutboundKind::Proxy(Box::new(second)),
        },
        GraphOutbound {
            tag: "system-direct".into(),
            kind: GraphOutboundKind::Direct,
        },
        GraphOutbound {
            tag: "reject".into(),
            kind: GraphOutboundKind::Block,
        },
    ]
}
fn graph_rules() -> Vec<GraphRule> {
    vec![
        GraphRule {
            condition: GraphMatch::Domain(vec!["first.route.invalid".into()]),
            target: GraphTarget::Outbound("direct".into()),
        },
        GraphRule {
            condition: GraphMatch::DomainSuffix(vec!["route.invalid".into()]),
            target: GraphTarget::Outbound("blazer-outbound".into()),
        },
        GraphRule {
            condition: GraphMatch::Cidr(vec!["198.51.100.0/24".into()]),
            target: GraphTarget::Group("balanced".into()),
        },
        nested_rule(),
        GraphRule {
            condition: GraphMatch::Domain(vec!["blocked.invalid".into()]),
            target: GraphTarget::Outbound("reject".into()),
        },
    ]
}
fn nested_rule() -> GraphRule {
    GraphRule {
        condition: GraphMatch::All(vec![
            GraphMatch::Network(vec![GraphNetwork::Tcp]),
            GraphMatch::Any(vec![
                GraphMatch::Domain(vec!["nested.invalid".into()]),
                GraphMatch::Cidr(vec!["2001:db8::/32".into()]),
            ]),
        ]),
        target: GraphTarget::Outbound("system-direct".into()),
    }
}
fn local_rules() -> Vec<RouteRule> {
    vec![
        RouteRule {
            target: RouteTarget::DomainSuffix("route.invalid".into()),
            action: RouteAction::Proxy,
        },
        RouteRule {
            target: RouteTarget::Cidr("198.51.100.0/24".into()),
            action: RouteAction::Block,
        },
        RouteRule {
            target: RouteTarget::Domain("first.route.invalid".into()),
            action: RouteAction::Direct,
        },
    ]
}
#[cfg(windows)]
fn trusted_engine() -> std::path::PathBuf {
    let executable =
        std::path::PathBuf::from(std::env::var_os("BLAZER_TEST_BLAZECORE_EXE").unwrap());
    assert_eq!(
        super::super::file_sha256(&executable).unwrap(),
        super::super::APPROVED_ENGINE_SHA256
    );
    executable
}
#[cfg(windows)]
fn check_native(path: &std::path::Path, executable: &std::path::Path, document: &[u8]) {
    std::fs::write(path, document).unwrap();
    let checked = super::super::private::hidden_command(executable)
        .arg("check")
        .arg(path)
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "native graph rejected: {}",
        String::from_utf8_lossy(&checked.stdout)
    );
}
