use super::*;

#[test]
fn dns_endpoints_apply_ipv4_checks_to_mapped_addresses() {
    for ip in ["0.0.0.0", "224.0.0.1", "255.255.255.255"] {
        let endpoint = format!("[::ffff:{ip}]:443").parse().unwrap();
        let policy = DnsPolicy::Bootstrap {
            endpoint,
            path: "/dns-query".into(),
        };
        assert_eq!(policy.validate(), Err(ClientError::InvalidInput));
    }
    assert!(valid_endpoint("[::ffff:192.0.2.1]:443".parse().unwrap()));
}

#[test]
fn cidrs_require_canonical_network_addresses_and_family_prefixes() {
    for valid in [
        "0.0.0.0/0",
        "192.0.2.0/24",
        "192.0.2.1/32",
        "::/0",
        "2001:db8::/32",
        "::1/128",
    ] {
        assert!(valid_cidr(valid), "{valid}");
    }
    for invalid in [
        "192.0.2.1/24",
        "::1/0",
        "127.0.0.1/33",
        "2001:db8::/129",
        "192.0.2.0/+24",
    ] {
        assert!(!valid_cidr(invalid), "{invalid}");
    }
}

fn input(name: &str) -> RoutingInput {
    RoutingInput {
        title: name.into(),
        anti_dpi: name.into(),
        ..Default::default()
    }
}

fn local_catalog(uuid: &str) -> RoutingCatalog {
    let mut catalog = RoutingCatalog::default();
    catalog.profiles.push(RoutingProfile {
        overlay: None,
        uuid: uuid.into(),
        revision: 1,
        input: input("local"),
    });
    catalog
}
#[test]
fn anti_dpi_overrides_survive_provider_refresh() {
    let mut catalog = local_catalog("mine");
    catalog.set_provider("a", Some(input("remote")));
    assert_eq!(catalog.resolved(Some("a")).unwrap().input, input("remote"));
    assert!(catalog.resolved(Some("b")).is_none());
    let assignment = RoutingAssignment {
        anti_dpi_source: Some("mine".into()),
        ..Default::default()
    };
    catalog.assignments.insert("a".into(), assignment);
    catalog.set_provider("a", Some(input("changed")));
    let selected = catalog.resolved(Some("a")).unwrap();
    assert_eq!(selected.input.title, "changed");
    assert_eq!(selected.input.anti_dpi, "local");
    assert_eq!(selected.revision, 2);
    catalog.assignments.get_mut("a").unwrap().anti_dpi_source = Some("off".into());
    let selected = catalog.resolved(Some("a")).unwrap();
    assert!(selected.input.anti_dpi.is_empty());
}
#[test]
fn routing_sources_are_independent_and_debug_hides_provider_data() {
    let mut catalog = local_catalog("home");
    catalog.default_profile_uuid = Some("home".into());
    catalog.set_provider("a", Some(input("sensitive-url")));
    assert!(!format!("{catalog:?}").contains("sensitive-url"));
    let mut choice = RoutingAssignment {
        ignore_provider: true,
        ..Default::default()
    };
    catalog.assignments.insert("a".into(), choice.clone());
    let resolved = catalog.resolved(Some("a")).unwrap();
    assert_eq!(resolved.input.title, "local");
    assert_eq!(resolved.input.anti_dpi, "sensitive-url");
    choice.enabled = true;
    catalog.assignments.insert("a".into(), choice);
    assert!(catalog.resolved(Some("a")).is_none());
}
#[test]
fn global_policy_overrides_provider_anti_dpi() {
    let mut catalog = local_catalog("home");
    catalog.default_profile_uuid = Some("home".into());
    catalog.set_provider("a", Some(input("sensitive-url")));
    catalog.assignments.insert(
        "a".into(),
        RoutingAssignment {
            anti_dpi_source: Some("global".into()),
            ..Default::default()
        },
    );
    let resolved = catalog.resolved(Some("a")).unwrap();
    assert_eq!(resolved.input.title, "sensitive-url");
    assert_eq!(resolved.input.anti_dpi, "local");
    catalog.set_provider("a", None);
    assert_eq!(catalog.resolved(Some("a")).unwrap().input, input("local"));
}

fn profile(uuid: &str) -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: uuid.into(),
        revision: 1,
        input: RoutingInput {
            title: uuid.into(),
            ..Default::default()
        },
    }
}

fn assigned_catalog() -> RoutingCatalog {
    RoutingCatalog {
        options: Default::default(),
        providers: BTreeMap::new(),
        profiles: vec![profile("global"), profile("assigned")],
        default_profile_uuid: Some("global".into()),
        assignments: BTreeMap::from([(
            "subscription".into(),
            RoutingAssignment {
                enabled: true,
                profile_uuid: Some("assigned".into()),
                ..Default::default()
            },
        )]),
    }
}
#[test]
fn effective_policy_prefers_enabled_subscription_assignment() {
    let mut routing = assigned_catalog();
    assert_eq!(
        routing.effective(Some("subscription")).unwrap().uuid,
        "assigned"
    );
    assert_eq!(routing.effective(None).unwrap().uuid, "global");
    routing.assignments.get_mut("subscription").unwrap().enabled = false;
    assert_eq!(
        routing.effective(Some("subscription")).unwrap().uuid,
        "global"
    );
    routing.default_profile_uuid = None;
    assert!(routing.effective(Some("subscription")).is_none());
    assert!(
        routing.is_assigned("assigned"),
        "disabled assignments still refer to this profile"
    );
}
