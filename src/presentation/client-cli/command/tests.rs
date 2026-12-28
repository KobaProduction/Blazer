use super::*;

#[test]
fn bootstrap_dns_cli_and_routing_input_agree() {
    let dns = parse_dns(&["bootstrap", "192.0.2.1:443", "/dns-query"]).unwrap();
    let input = read_routing(
        &b"dns bootstrap 192.0.2.1:443 /dns-query"[..],
        "home".into(),
    )
    .unwrap();
    assert_eq!(input.dns, dns);
    assert!(parse_dns(&["bootstrap", "dns.example:443", "/dns-query"]).is_err());
}

#[test]
fn routing_edit_preserves_anti_dpi_settings() {
    let policy =
        r#"{"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}},"anti_dpi":"web"}"#;
    let catalog = routing_catalog(policy);
    let command = execute(
        &["routing", "edit", "home", "New"],
        b"direct domain test.example",
        &catalog,
    );
    let ClientCommand::SaveRoutingProfile { profile, .. } = command else {
        panic!()
    };
    assert_eq!(profile.title, "New");
    assert_eq!(profile.anti_dpi, policy);
    assert_eq!(profile.rules.len(), 1);
}

#[test]
fn anti_dpi_source_preserves_independent_routing_choice() {
    let mut catalog = RoutingCatalog::default();
    let routes = RoutingAssignment {
        profile_uuid: Some("home".into()),
        enabled: true,
        ignore_provider: true,
        anti_dpi_source: Some("office".into()),
    };
    catalog.assignments.insert("mobile".into(), routes.clone());
    for (choice, expected) in [
        ("auto", None),
        ("off", Some("off")),
        ("global", Some("global")),
        ("local", Some("local")),
    ] {
        let actual = assignment_for_source(choice, &catalog);
        let mut expected_routes = routes.clone();
        expected_routes.anti_dpi_source = expected.map(str::to_owned);
        assert_eq!(actual, expected_routes);
    }
}

fn probe_command(args: &[&str], input: &[u8]) -> Result<ProbeSettings, ClientError> {
    let Action::Execute(operation) = Action::parse(args).unwrap().unwrap() else {
        panic!("expected a settings operation");
    };
    let (command, _) =
        operation.request(input, &RoutingCatalog::default(), &ProbeSettings::default())?;
    let ClientCommand::SetProbeSettings { settings } = command else {
        panic!("expected the core probe-settings command");
    };
    Ok(settings)
}

#[test]
fn ping_settings_reads_without_consuming_stdin_and_updates_all_preferences() {
    assert!(matches!(
        Action::parse(&["ping-settings"]),
        Ok(Some(Action::PingSettings))
    ));
    for (strategy, expected_strategy) in [
        ("last", ProbeStrategy::Last),
        ("min", ProbeStrategy::Minimum),
        ("average", ProbeStrategy::Average),
        ("median", ProbeStrategy::Median),
    ] {
        let settings = head_settings(strategy);
        assert_head_preferences(&settings);
        assert_eq!(settings.strategy, expected_strategy);
    }
}

#[test]
fn ping_settings_enables_warmup_for_get() {
    let settings = probe_command(
        &[
            "ping-settings",
            "proxy",
            "get",
            "250",
            "warmup",
            "1",
            "last",
        ],
        b"http://connectivity.example/check",
    )
    .unwrap();
    assert_eq!(settings.method, ProbeMethod::Proxy);
    assert_eq!(settings.http_method, ProbeHttpMethod::Get);
    assert!(settings.warmup);
}

#[test]
fn ping_settings_accepts_each_measurement_method() {
    for (argument, method) in [
        ("auto", ProbeMethod::Automatic),
        ("tcp", ProbeMethod::Tcp),
        ("proxy", ProbeMethod::Proxy),
    ] {
        let settings = probe_command(
            &[
                "ping-settings",
                argument,
                "head",
                "5000",
                "warmup",
                "2",
                "last",
            ],
            b"https://connectivity.example/check",
        )
        .unwrap();
        assert_eq!(settings.method, method);
    }
}

#[test]
fn ping_settings_supports_icmp_without_tun() {
    let options = ["icmp", "head", "5000", "warmup", "2", "last"];
    let args = ["ping-settings"]
        .into_iter()
        .chain(options)
        .collect::<Vec<_>>();
    assert_eq!(
        probe_command(&args, b"192.0.2.1").unwrap().method,
        ProbeMethod::Icmp
    );
    let args = ["ping-settings", "tun"]
        .into_iter()
        .chain(options)
        .collect::<Vec<_>>();
    let settings = probe_command(&args, b"192.0.2.1").unwrap();
    assert_eq!(settings.method, ProbeMethod::Automatic);
    assert_eq!(settings.tun_method, ProbeMethod::Icmp);
}

const VALID_PING_ARGS: [&str; 7] = [
    "ping-settings",
    "proxy",
    "get",
    "5000",
    "warmup",
    "1",
    "last",
];

#[test]
fn ping_settings_rejects_invalid_syntax_and_bounds() {
    for (index, value) in [
        (1, "unknown"),
        (2, "post"),
        (3, "249"),
        (3, "10001"),
        (4, "hot"),
        (5, "0"),
        (5, "6"),
        (6, "unknown"),
    ] {
        let mut args = VALID_PING_ARGS;
        args[index] = value;
        assert!(Action::parse(&args).is_err());
    }
}

#[test]
fn ping_settings_rejects_invalid_stdin_urls() {
    for url in ["file:///private", "https://user:password@host/check"] {
        assert_eq!(
            probe_command(&VALID_PING_ARGS, url.as_bytes()),
            Err(ClientError::InvalidUrl)
        );
    }
}

fn routing_catalog(policy: &str) -> RoutingCatalog {
    let mut catalog = RoutingCatalog::default();
    catalog.profiles.push(client_core::RoutingProfile {
        overlay: None,
        uuid: "home".into(),
        revision: 1,
        input: RoutingInput {
            title: "Old".into(),
            anti_dpi: policy.into(),
            ..Default::default()
        },
    });
    catalog
}

fn execute(args: &[&str], input: &[u8], catalog: &RoutingCatalog) -> ClientCommand {
    let Some(Action::Execute(operation)) = Action::parse(args).unwrap() else {
        panic!()
    };
    operation
        .request(input, catalog, &ProbeSettings::default())
        .unwrap()
        .0
}

fn assignment_for_source(choice: &str, catalog: &RoutingCatalog) -> RoutingAssignment {
    let command = execute(&["anti-dpi", "source", "mobile", choice], b"", catalog);
    let ClientCommand::SetRoutingAssignment {
        subscription_uuid,
        assignment,
    } = command
    else {
        panic!()
    };
    assert_eq!(subscription_uuid.as_deref(), Some("mobile"));
    assignment
}

fn head_settings(strategy: &str) -> ProbeSettings {
    probe_command(
        &[
            "ping-settings",
            "proxy",
            "head",
            "1200",
            "cold",
            "3",
            strategy,
        ],
        b"https://connectivity.example/check?expected=204\r\n",
    )
    .unwrap()
}

fn assert_head_preferences(settings: &ProbeSettings) {
    assert_eq!(settings.method, ProbeMethod::Proxy);
    assert_eq!(settings.http_method, ProbeHttpMethod::Head);
    assert_eq!(settings.timeout_ms, 1200);
    assert_eq!(settings.attempts, 3);
    assert!(!settings.warmup);
    assert!(settings.http_warmup_required());
    assert_eq!(
        settings.url,
        "https://connectivity.example/check?expected=204"
    );
}
