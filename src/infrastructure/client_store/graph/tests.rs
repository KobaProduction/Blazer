use super::*;
#[cfg(windows)]
use vpn_domain::client::Catalog;
use vpn_domain::client::{ProxyProfile, ProxyProtocol, ProxySecurity, ProxyTransport, Secret};
use vpn_domain::routing::DnsPolicy;

fn fixture() -> ProxyGraph {
    ProxyGraph {
        outbounds: outbounds(),
        groups: vec![GraphGroup {
            tag: "balanced".into(),
            members: vec!["first".into(), "second".into()],
            strategy: GraphStrategy::RoundRobin,
        }],
        rules: rules(),
        default_target: GraphTarget::Group("balanced".into()),
        dns: DnsPolicy::Https {
            endpoint: "1.1.1.1:443".parse().unwrap(),
            server_name: "dns.invalid".into(),
            path: "/dns-query".into(),
        },
        observatory: None,
    }
}

fn proxy(port: u16) -> GraphOutboundKind {
    GraphOutboundKind::Proxy(Box::new(ProxyProfile {
        profile_uuid: format!("endpoint-{port}"),
        name: format!("private-name-{port}"),
        source: Some(Secret::new("private-fixture-source")),
        host: "private-host.invalid".into(),
        port,
        protocol: ProxyProtocol::Socks5 {
            username: Some(Secret::new("private-user")),
            password: Some(Secret::new("private-password")),
        },
        transport: ProxyTransport::Tcp,
        security: ProxySecurity::None,
    }))
}
fn outbounds() -> Vec<GraphOutbound> {
    vec![
        GraphOutbound {
            tag: "first".into(),
            kind: proxy(1080),
        },
        GraphOutbound {
            tag: "second".into(),
            kind: proxy(1081),
        },
        GraphOutbound {
            tag: "direct".into(),
            kind: GraphOutboundKind::Direct,
        },
        GraphOutbound {
            tag: "block".into(),
            kind: GraphOutboundKind::Block,
        },
    ]
}
fn rules() -> Vec<GraphRule> {
    vec![
        GraphRule {
            condition: GraphMatch::All(vec![
                GraphMatch::Any(vec![
                    GraphMatch::Domain(vec!["one.invalid".into()]),
                    GraphMatch::DomainSuffix(vec!["two.invalid".into()]),
                ]),
                GraphMatch::Network(vec![GraphNetwork::Tcp, GraphNetwork::Udp]),
                GraphMatch::Cidr(vec!["192.0.2.0/24".into()]),
            ]),
            target: GraphTarget::Outbound("direct".into()),
        },
        GraphRule {
            condition: GraphMatch::AnyDestination,
            target: GraphTarget::Outbound("block".into()),
        },
    ]
}
#[test]
fn full_graph_storage_roundtrip_preserves_members_groups_rules_and_dns() {
    let graph = fixture();
    graph.validate().unwrap();
    let encoded = serde_json::to_vec(&GraphDto::from_graph(&graph)).unwrap();
    let restored = serde_json::from_slice::<GraphDto>(&encoded)
        .unwrap()
        .into_graph()
        .unwrap();
    assert_eq!(restored, graph);
    assert!(!format!("{restored:?}").contains("private-"));
}

fn least_ping_fixture() -> ProxyGraph {
    let mut graph = fixture();
    graph.groups[0].strategy = GraphStrategy::LeastPing {
        fallback: Some("direct".into()),
    };
    graph.observatory = Some(GraphObservatory {
        members: vec!["first".into()],
        probe_url: Secret::new("https://probe.invalid/check?private-url-token=fixture"),
        interval: std::time::Duration::from_millis(250),
        enable_concurrency: false,
    });
    graph
}

#[test]
fn least_ping_storage_preserves_strategy_shared_observer_and_nanosecond_precision() {
    let mut graph = least_ping_fixture();
    graph.observatory.as_mut().unwrap().interval = std::time::Duration::from_nanos(250_000_001);
    graph.validate().unwrap();
    let encoded = serde_json::to_vec(&GraphDto::from_graph(&graph)).unwrap();
    let restored = serde_json::from_slice::<GraphDto>(&encoded)
        .unwrap()
        .into_graph()
        .unwrap();
    assert_eq!(restored, graph);
    assert!(!format!("{restored:?}").contains("private-url-token"));
}

#[test]
fn least_ping_storage_rejects_corrupt_observation_and_fallback_references() {
    let baseline = serde_json::to_value(GraphDto::from_graph(&least_ping_fixture())).unwrap();
    for (field, value) in [
        ("interval_nanos", serde_json::json!(0)),
        ("members", serde_json::json!(["missing"])),
        ("probe_url", serde_json::json!("file:///private")),
    ] {
        let mut encoded = baseline.clone();
        encoded["observatory"][field] = value;
        let stored: GraphDto = serde_json::from_value(encoded).unwrap();
        assert_eq!(stored.into_graph(), Err(ClientError::StorageCorrupt));
    }
    let mut encoded = baseline;
    encoded["groups"][0]["strategy"]["least_ping"]["fallback"] = serde_json::json!("missing");
    let stored: GraphDto = serde_json::from_value(encoded).unwrap();
    assert_eq!(stored.into_graph(), Err(ClientError::StorageCorrupt));
}

#[test]
fn least_ping_storage_rejects_unknown_strategy_options() {
    let mut encoded = serde_json::to_value(GraphDto::from_graph(&least_ping_fixture())).unwrap();
    encoded["groups"][0]["strategy"]["least_ping"]["unmapped"] = serde_json::json!(true);
    assert!(serde_json::from_value::<GraphDto>(encoded).is_err());
}

#[test]
fn graph_storage_rejects_invalid_references_and_nested_graph_members() {
    let mut encoded = serde_json::to_value(GraphDto::from_graph(&fixture())).unwrap();
    encoded["groups"][0]["members"] = serde_json::json!(["missing"]);
    let stored: GraphDto = serde_json::from_value(encoded).unwrap();
    assert_eq!(stored.into_graph(), Err(ClientError::StorageCorrupt));
    let mut encoded = serde_json::to_value(GraphDto::from_graph(&fixture())).unwrap();
    let nested = serde_json::to_value(GraphDto::from_graph(&fixture())).unwrap();
    encoded["outbounds"][0]["kind"]["profile"]["protocol"] =
        serde_json::json!({"type":"graph", "graph":nested});
    let stored: GraphDto = serde_json::from_value(encoded).unwrap();
    assert_eq!(stored.into_graph(), Err(ClientError::StorageCorrupt));
}

#[test]
fn graph_storage_rejects_deep_match_trees_before_domain_conversion() {
    let mut encoded = serde_json::to_value(GraphDto::from_graph(&fixture())).unwrap();
    let mut condition = serde_json::json!({"type":"any_destination"});
    for _ in 0..8 {
        condition = serde_json::json!({"type":"any", "conditions":[condition]});
    }
    encoded["rules"][0]["condition"] = condition;
    let stored: GraphDto = serde_json::from_value(encoded).unwrap();
    assert_eq!(stored.into_graph(), Err(ClientError::StorageCorrupt));
}

#[cfg(windows)]
#[test]
fn windows_dpapi_catalog_preserves_graph_without_plaintext_credentials() {
    use super::super::{SealedCatalogStore, StateStorePort};

    let directory = Directory(
        std::env::temp_dir().join(format!("blazer-graph-store-{}", uuid::Uuid::new_v4())),
    );
    let store = SealedCatalogStore::new(directory.0.clone()).unwrap();
    let catalog = graph_catalog();
    store.save(&catalog).unwrap();
    let ciphertext = std::fs::read(directory.0.join("catalog.sealed")).unwrap();
    assert!(
        !ciphertext
            .windows(b"private-password".len())
            .any(|window| window == b"private-password")
    );
    let restored = store.load().unwrap().unwrap();
    assert_eq!(restored.profiles, catalog.profiles);
}

#[cfg(windows)]
struct Directory(std::path::PathBuf);
#[cfg(windows)]
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[cfg(windows)]
fn graph_catalog() -> Catalog {
    let graph = least_ping_fixture();
    Catalog {
        profiles: vec![CatalogProfile {
            subscription_uuid: None,
            profile: ProxyProfile {
                profile_uuid: "graph".into(),
                name: "Graph fixture".into(),
                source: None,
                host: "graph.invalid".into(),
                port: 443,
                protocol: ProxyProtocol::Graph(Box::new(graph)),
                transport: ProxyTransport::Tcp,
                security: ProxySecurity::None,
            },
        }],
        ..Catalog::default()
    }
}
