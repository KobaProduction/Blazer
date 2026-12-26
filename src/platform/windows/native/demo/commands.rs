use super::*;

pub(super) fn completion_event(command: &ClientCommand) -> Option<ClientEventKind> {
    match command {
        ClientCommand::SelectProfile { .. } => Some(ClientEventKind::ProfileSelected),
        ClientCommand::Connect { mode } => Some(ClientEventKind::Connected(*mode)),
        ClientCommand::Disconnect => Some(ClientEventKind::Disconnected),
        ClientCommand::RemoveProfile { .. } => Some(ClientEventKind::ProfileRemoved),
        ClientCommand::RemoveSubscription { .. } => Some(ClientEventKind::SubscriptionRemoved),
        ClientCommand::ImportText { .. } => Some(ClientEventKind::ProfilesImported),
        ClientCommand::UpdateProfile { .. } | ClientCommand::RenameProfile { .. } => {
            Some(ClientEventKind::ProfileUpdated)
        }
        _ => subscription_event(command),
    }
}

fn subscription_event(command: &ClientCommand) -> Option<ClientEventKind> {
    match command {
        ClientCommand::AddSubscription { .. }
        | ClientCommand::UpdateSubscription { .. }
        | ClientCommand::RefreshSubscription { .. } => Some(ClientEventKind::SubscriptionUpdated),
        ClientCommand::RenameSubscription { .. } => {
            Some(ClientEventKind::SubscriptionSettingsSaved)
        }
        ClientCommand::SetLanguage { .. }
        | ClientCommand::SetLocalProxyPort { .. }
        | ClientCommand::SetProbeSettings { .. }
        | ClientCommand::SetSubscriptionHwid { .. }
        | ClientCommand::SetSubscriptionUserAgent { .. }
        | ClientCommand::SetConnectionMode { .. } => Some(ClientEventKind::SettingsSaved),
        _ => None,
    }
}

pub(super) fn apply(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    command: ClientCommand,
) -> Result<(), ClientError> {
    match command {
        ClientCommand::SetLanguage { language } => snapshot.language = language,
        ClientCommand::SetLocalProxyPort { port } => snapshot.local_proxy_port = port,
        ClientCommand::SetNetworkOptions(options) => snapshot.routing.catalog.options = options,
        ClientCommand::SetProbeSettings { settings } => {
            settings.validate()?;
            snapshot.probe_settings = settings;
            snapshot.profile_latencies.clear();
        }
        ClientCommand::SetSubscriptionHwid { enabled } => snapshot.send_subscription_hwid = enabled,
        ClientCommand::SetSubscriptionUserAgent { value } => {
            snapshot.subscription_user_agent = value
        }
        ClientCommand::SetConnectionMode { mode } => snapshot.selected_mode = mode,
        other => return apply_connection(snapshot, request, other),
    }
    Ok(())
}

fn apply_connection(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    command: ClientCommand,
) -> Result<(), ClientError> {
    match command {
        ClientCommand::SelectProfile { profile_uuid } => {
            check_profile(snapshot, &profile_uuid)?;
            snapshot.selected_profile_uuid = Some(profile_uuid);
        }
        ClientCommand::Connect { mode } => connect(snapshot, mode)?,
        ClientCommand::Disconnect => disconnect(snapshot),
        ClientCommand::ProbeProfile { profile_uuid } => {
            check_profile(snapshot, &profile_uuid)?;
            let latency = demo_latency(&profile_uuid);
            snapshot.profile_latencies.insert(profile_uuid, latency);
        }
        ClientCommand::ProbeProfiles { subscription_uuid } => {
            probe_profiles(snapshot, subscription_uuid)
        }
        other => return apply_profile(snapshot, request, other),
    }
    Ok(())
}

fn disconnect(snapshot: &mut ClientSnapshot) {
    snapshot.connection = ConnectionStatus::Disconnected;
    snapshot.active_profile_uuid = None;
    snapshot.active_mode = None;
}

fn probe_profiles(snapshot: &mut ClientSnapshot, subscription_uuid: Option<String>) {
    let profiles = snapshot.profiles.iter().filter(|profile| {
        subscription_uuid
            .as_ref()
            .is_none_or(|uuid| profile.subscription_uuid.as_ref() == Some(uuid))
    });
    snapshot.profile_latencies.extend(profiles.map(|profile| {
        (
            profile.profile_uuid.clone(),
            demo_latency(&profile.profile_uuid),
        )
    }));
}

fn apply_profile(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    command: ClientCommand,
) -> Result<(), ClientError> {
    match command {
        ClientCommand::ImportText { title, text } => {
            import_profile(snapshot, request, title, text)?
        }
        ClientCommand::UpdateProfile {
            profile_uuid,
            text,
            title,
        } => update_profile(snapshot, profile_uuid, text, title)?,
        ClientCommand::RenameProfile {
            profile_uuid,
            title,
        } => {
            manual_profile_mut(snapshot, &profile_uuid)?.name = title;
        }
        ClientCommand::RemoveProfile { profile_uuid } => remove_profile(snapshot, profile_uuid)?,
        other => return apply_subscription(snapshot, request, other),
    }
    Ok(())
}

fn import_profile(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    title: String,
    text: String,
) -> Result<(), ClientError> {
    let protocol = import_protocol(&text)?;
    snapshot.profiles.push(demo_profile(
        request,
        title,
        protocol,
        None,
        Secret::new(text),
    ));
    Ok(())
}

fn remove_profile(snapshot: &mut ClientSnapshot, profile_uuid: String) -> Result<(), ClientError> {
    check_profile(snapshot, &profile_uuid)?;
    snapshot
        .profiles
        .retain(|profile| profile.profile_uuid != profile_uuid);
    keep_valid_selection(snapshot);
    Ok(())
}

fn update_profile(
    snapshot: &mut ClientSnapshot,
    profile_uuid: String,
    text: Secret,
    title: Option<String>,
) -> Result<(), ClientError> {
    if snapshot.active_profile_uuid.as_deref() == Some(profile_uuid.as_str()) {
        return Err(ClientError::DisconnectFirst);
    }
    let protocol = import_protocol(text.expose())?;
    let profile = manual_profile_mut(snapshot, &profile_uuid)?;
    profile.protocol = protocol;
    profile.source = Some(text);
    if let Some(title) = title {
        profile.name = title;
    }
    Ok(())
}

fn apply_subscription(
    snapshot: &mut ClientSnapshot,
    request: RequestId,
    command: ClientCommand,
) -> Result<(), ClientError> {
    match command {
        ClientCommand::AddSubscription { title, url } => {
            add_subscription(snapshot, request, title, url);
        }
        ClientCommand::RefreshSubscription { subscription_uuid } => {
            refresh_subscription(snapshot, subscription_uuid)?;
        }
        ClientCommand::RemoveSubscription { subscription_uuid } => {
            remove_subscription(snapshot, subscription_uuid)
        }
        other => return change_subscription(snapshot, other),
    }
    Ok(())
}

fn change_subscription(
    snapshot: &mut ClientSnapshot,
    command: ClientCommand,
) -> Result<(), ClientError> {
    match command {
        ClientCommand::RenameSubscription {
            subscription_uuid,
            title,
        } => edit_subscription(snapshot, &subscription_uuid, title, None)?,
        ClientCommand::UpdateSubscription {
            subscription_uuid,
            title,
            url,
        } => edit_subscription(snapshot, &subscription_uuid, title, Some(url))?,
        _ => return Err(ClientError::UnsupportedMode),
    }
    Ok(())
}

fn remove_subscription(snapshot: &mut ClientSnapshot, subscription_uuid: String) {
    snapshot
        .subscriptions
        .retain(|row| row.subscription_uuid != subscription_uuid);
    snapshot
        .provider_subscriptions
        .retain(|row| row.subscription_uuid != subscription_uuid);
    snapshot.subscription_usage.remove(&subscription_uuid);
    snapshot
        .profiles
        .retain(|profile| profile.subscription_uuid.as_ref() != Some(&subscription_uuid));
    keep_valid_selection(snapshot);
}
