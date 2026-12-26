use super::*;

pub(super) fn demo_latency(uuid: &str) -> ProfileLatency {
    if uuid == "preview-3" {
        return ProfileLatency::TimedOut;
    }
    let milliseconds = match uuid {
        "preview-2" => 224,
        "preview-4" => 368,
        _ => 36 + uuid.bytes().map(u64::from).sum::<u64>() % 100,
    };
    ProfileLatency::Reachable { milliseconds }
}

pub(super) fn refresh_subscription(
    snapshot: &mut ClientSnapshot,
    uuid: String,
) -> Result<(), ClientError> {
    let row = snapshot
        .subscriptions
        .iter_mut()
        .find(|row| row.subscription_uuid == uuid)
        .ok_or(ClientError::SubscriptionNotFound)?;
    row.last_error = None;
    record_refresh(snapshot, uuid);
    Ok(())
}

fn record_refresh(snapshot: &mut ClientSnapshot, uuid: String) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs());
    if let Some(provider) = snapshot
        .provider_subscriptions
        .iter_mut()
        .find(|row| row.subscription_uuid == uuid)
    {
        provider.last_success_unix = now;
    } else {
        snapshot
            .provider_subscriptions
            .push(provider_summary(uuid, now));
    }
}

fn provider_summary(uuid: String, now: Option<u64>) -> ProviderSubscriptionSummary {
    ProviderSubscriptionSummary {
        subscription_uuid: uuid,
        raw_config_hidden: false,
        has_committed_fallback: false,
        last_success_unix: now,
        last_update_used_fallback: false,
        pending: Vec::new(),
        recognized_keys: Vec::new(),
        display: Default::default(),
    }
}

pub(super) fn keep_valid_selection(snapshot: &mut ClientSnapshot) {
    snapshot.profile_latencies.retain(|uuid, _| {
        snapshot
            .profiles
            .iter()
            .any(|profile| &profile.profile_uuid == uuid)
    });
    if snapshot.selected_profile_uuid.as_ref().is_some_and(|uuid| {
        !snapshot
            .profiles
            .iter()
            .any(|profile| &profile.profile_uuid == uuid)
    }) {
        snapshot.selected_profile_uuid = snapshot
            .profiles
            .first()
            .map(|profile| profile.profile_uuid.clone());
    }
    update_counts(snapshot);
}
fn update_counts(snapshot: &mut ClientSnapshot) {
    for subscription in &mut snapshot.subscriptions {
        subscription.profile_count = snapshot
            .profiles
            .iter()
            .filter(|profile| {
                profile.subscription_uuid.as_ref() == Some(&subscription.subscription_uuid)
            })
            .count();
    }
}

pub(super) fn manual_profile_mut<'a>(
    snapshot: &'a mut ClientSnapshot,
    uuid: &str,
) -> Result<&'a mut ProfileSummary, ClientError> {
    let profile = snapshot
        .profiles
        .iter_mut()
        .find(|profile| profile.profile_uuid == uuid)
        .ok_or(ClientError::ProfileNotFound)?;
    if profile.subscription_uuid.is_some() {
        return Err(ClientError::UnsupportedFeature);
    }
    Ok(profile)
}

pub(super) fn check_profile(snapshot: &ClientSnapshot, uuid: &str) -> Result<(), ClientError> {
    if snapshot
        .profiles
        .iter()
        .any(|profile| profile.profile_uuid == uuid)
    {
        Ok(())
    } else {
        Err(ClientError::ProfileNotFound)
    }
}

pub(super) fn connect(
    snapshot: &mut ClientSnapshot,
    mode: ConnectionMode,
) -> Result<(), ClientError> {
    if !snapshot.mode_capabilities.supports(mode) {
        return Err(ClientError::UnsupportedMode);
    }
    let selected = snapshot
        .selected_profile_uuid
        .as_deref()
        .ok_or(ClientError::ProfileNotFound)?;
    check_profile(snapshot, selected)?;
    snapshot.active_profile_uuid = Some(selected.to_owned());
    snapshot.active_mode = Some(mode);
    snapshot.connection = ConnectionStatus::Connected;
    Ok(())
}

pub(super) fn import_protocol(text: &str) -> Result<String, ClientError> {
    let text = text.trim();
    if text.starts_with('{') || text.starts_with('[') {
        return Ok("JSON".to_owned());
    }
    let (scheme, _) = text
        .split_once("://")
        .ok_or(ClientError::UnsupportedFormat)?;
    if scheme.is_empty()
        || scheme.len() > 16
        || !scheme.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(ClientError::UnsupportedFormat);
    }
    Ok(scheme.to_ascii_uppercase())
}

pub(super) fn demo_profile(
    request: RequestId,
    name: String,
    protocol: String,
    subscription_uuid: Option<String>,
    source: Secret,
) -> ProfileSummary {
    let profile_uuid = format!("demo-profile-{}", request.0);
    ProfileSummary {
        profile_uuid,
        name,
        protocol,
        server: "203.0.113.4:443".to_owned(),
        source: Some(source),
        subscription_uuid,
    }
}

pub(super) fn add_subscription(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    title: String,
    url: String,
) {
    let subscription_uuid = format!("demo-subscription-{}", request.0);
    let locale = vpn_presentation::model::locale(snapshot.language);
    let (title, auto_title) = demo_subscription_title(locale, title);
    snapshot.subscriptions.push(SubscriptionSummary {
        subscription_uuid: subscription_uuid.clone(),
        title: title.clone(),
        auto_title,
        url: Secret::new(url),
        profile_count: 1,
        last_error: None,
    });
    snapshot.profiles.push(demo_profile(
        request,
        title,
        "SOCKS5".to_owned(),
        Some(subscription_uuid),
        Secret::new("socks5://203.0.113.4:443"),
    ));
}

pub(super) fn edit_subscription(
    snapshot: &mut ClientSnapshot,
    uuid: &str,
    title: String,
    url: Option<String>,
) -> Result<(), ClientError> {
    let locale = vpn_presentation::model::locale(snapshot.language);
    let (title, auto_title) = demo_subscription_title(locale, title);
    let subscription = snapshot
        .subscriptions
        .iter_mut()
        .find(|row| row.subscription_uuid == uuid)
        .ok_or(ClientError::SubscriptionNotFound)?;
    subscription.title = title;
    subscription.auto_title = auto_title;
    if let Some(url) = url {
        subscription.url = Secret::new(url);
    }
    Ok(())
}

pub(super) fn demo_subscription_title(locale: Locale, title: String) -> (String, bool) {
    if title.is_empty() {
        let fallback = vpn_presentation::import::ImportKind::Subscription.default_title(locale);
        (fallback.to_owned(), true)
    } else {
        (title, false)
    }
}
