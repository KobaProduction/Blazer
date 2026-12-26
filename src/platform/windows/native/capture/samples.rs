use super::*;

pub(in super::super) fn sample_catalog() -> ClientSnapshot {
    let source = "preview-subscription";
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut snapshot = ClientSnapshot {
        profiles: sample_profiles(source),
        subscriptions: vec![sample_subscription(source)],
        subscription_usage: [(source.to_owned(), usage(now))].into(),
        provider_subscriptions: vec![sample_provider(source, now)],
        selected_profile_uuid: Some("preview-1".to_owned()),
        profile_probe_available: true,
        mode_capabilities: sample_modes(),
        busy: false,
        ..ClientSnapshot::default()
    };
    snapshot.profile_latencies.extend(sample_latencies());
    snapshot
}

fn sample_modes() -> ModeCapabilities {
    ModeCapabilities {
        local_proxy: true,
        local_http_proxy: true,
        tun: true,
        ..ModeCapabilities::default()
    }
}

fn sample_profiles(source: &str) -> Vec<ProfileSummary> {
    let profiles = [
        ("preview-1", "🇩🇪 Франкфурт", "VLESS"),
        (
            "preview-2",
            "🇳🇱 Амстердам · резервный сервер с длинным названием",
            "Shadowsocks",
        ),
        ("preview-3", "🇫🇮 Хельсинки", "SOCKS5"),
        ("preview-4", "🇯🇵 Токио (вручную)", "VMess"),
        ("preview-5", "Сервер без страны", "SOCKS5"),
    ];
    profiles
        .into_iter()
        .map(|(uuid, name, protocol)| sample_profile(source, uuid, name, protocol))
        .collect()
}

fn sample_profile(source: &str, uuid: &str, name: &str, protocol: &str) -> ProfileSummary {
    ProfileSummary {
        profile_uuid: uuid.to_owned(),
        name: name.to_owned(),
        protocol: protocol.to_owned(),
        server: "203.0.113.1:443".to_owned(),
        source: (uuid == "preview-1").then(|| {
            Secret::new(
                "vless://b3d0b458-169c-411a-8b11-df426441a001@203.0.113.1:443?security=tls#Sample",
            )
        }),
        subscription_uuid: (uuid != "preview-4" && uuid != "preview-5").then(|| source.to_owned()),
    }
}

fn sample_subscription(source: &str) -> SubscriptionSummary {
    SubscriptionSummary {
        subscription_uuid: source.to_owned(),
        title: "Пример подписки".to_owned(),
        auto_title: false,
        url: Secret::new("https://provider.example/subscription"),
        profile_count: 3,
        last_error: None,
    }
}

fn usage(now: u64) -> vpn_presentation::session::SubscriptionUsage {
    vpn_presentation::session::SubscriptionUsage {
        used_bytes: Some(27_000_000_000),
        total_bytes: Some(100_000_000_000),
        expires_at: vpn_presentation::session::SubscriptionExpiry::from_unix_seconds(
            now + 14 * 86_400,
        ),
    }
}

fn sample_provider(source: &str, now: u64) -> ProviderSubscriptionSummary {
    ProviderSubscriptionSummary {
        subscription_uuid: source.to_owned(),
        raw_config_hidden: false,
        has_committed_fallback: false,
        last_success_unix: Some(now.saturating_sub(3 * 3600)),
        last_update_used_fallback: false,
        pending: Vec::new(),
        recognized_keys: Vec::new(),
        display: sample_display(),
    }
}

fn sample_display() -> ProviderDisplay {
    ProviderDisplay {
        info: Some(ProviderNotice {
            text: "У подписки обновились адреса серверов".to_owned(),
            color: ProviderNoticeColor::Blue,
            button: Some(ProviderNoticeButton {
                label: "Подробнее".to_owned(),
                url: "https://support.example/news".to_owned(),
            }),
        }),
        announcement: Some("Если сервер недоступен, выберите другой из списка.".to_owned()),
        support_url: Some("https://support.example/".to_owned()),
        ..ProviderDisplay::default()
    }
}

fn sample_latencies() -> [(String, ProfileLatency); 4] {
    [
        (
            "preview-1".to_owned(),
            ProfileLatency::Reachable { milliseconds: 73 },
        ),
        (
            "preview-2".to_owned(),
            ProfileLatency::Reachable { milliseconds: 224 },
        ),
        ("preview-3".to_owned(), ProfileLatency::TimedOut),
        (
            "preview-4".to_owned(),
            ProfileLatency::Reachable { milliseconds: 368 },
        ),
    ]
}

pub(super) fn sample_connection(status: ConnectionStatus) -> ClientSnapshot {
    let mut snapshot = sample_catalog();
    snapshot.connection = status;
    snapshot.active_profile_uuid = snapshot.selected_profile_uuid.clone();
    snapshot.active_mode = Some(ConnectionMode::LocalProxy);
    snapshot
}

pub(super) fn sample_logs() -> ClientSnapshot {
    ClientSnapshot {
        diagnostic_events: sample_log_events(),
        busy: false,
        ..ClientSnapshot::default()
    }
}

pub(in super::super) fn sample_log_events() -> Vec<ClientEvent> {
    let kinds = [
        ClientEventKind::Started,
        ClientEventKind::ProfilesImported,
        ClientEventKind::SubscriptionUpdated,
        ClientEventKind::ProfileSelected,
        ClientEventKind::SettingsSaved,
    ];
    kinds
        .into_iter()
        .enumerate()
        .map(|(index, kind)| ClientEvent {
            sequence: index as u64 + 1,
            kind,
        })
        .collect()
}

pub(super) fn sample_routing() -> ClientSnapshot {
    let mut snapshot = sample_catalog();
    let profile = routing_profile();
    snapshot.routing.catalog.assignments.insert(
        snapshot.subscriptions[0].subscription_uuid.clone(),
        RoutingAssignment {
            enabled: true,
            profile_uuid: Some(profile.uuid.clone()),
            ..Default::default()
        },
    );
    snapshot.routing.saved = Some((&profile).into());
    snapshot.routing.catalog.profiles.push(profile);
    snapshot.routing.local_proxy_available = true;
    snapshot
}

fn routing_profile() -> RoutingProfile {
    RoutingProfile {
        overlay: None,
        uuid: "preview-routing-profile".to_owned(),
        revision: 1,
        input: RoutingInput {
            anti_dpi: String::new(),
            title: "Пример правил".to_owned(),
            rules: vec![RouteRule {
                target: RouteTarget::DomainSuffix("example.org".to_owned()),
                action: RouteAction::Direct,
            }],
            ..Default::default()
        },
    }
}

pub(super) fn sample_provider_settings() -> ClientSnapshot {
    let mut snapshot = sample_catalog();
    let provider = &mut snapshot.provider_subscriptions[0];
    provider.raw_config_hidden = true;
    provider.pending.push(ProviderChangePreview {
        kind: ProviderChangeKind::Migration,
        nonce: "preview-only".to_owned(),
        from_origin: "https://primary.example".to_owned(),
        target_origin: "https://new.example".to_owned(),
    });
    snapshot
}
