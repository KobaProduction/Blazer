use super::*;

pub(super) fn validate_command(command: &ClientCommand) -> Result<(), ClientError> {
    validate_routing_command(command)?;
    if command_subscription(command).is_some_and(|identifier| identifier.len() > 64) {
        return Err(ClientError::InvalidInput);
    }
    validate_profile_command(command)?;
    validate_subscription_command(command)?;
    validate_provider_command(command)?;
    validate_settings_command(command)
}

fn validate_profile_command(command: &ClientCommand) -> Result<(), ClientError> {
    use ClientCommand::*;
    match command {
        ImportText { title, text } => {
            check_size(text.len(), MAX_SUBSCRIPTION_BYTES)?;
            Subscription::validate_title(title)?;
        }
        _ => return validate_profile_edit(command),
    }
    Ok(())
}

fn validate_profile_edit(command: &ClientCommand) -> Result<(), ClientError> {
    use ClientCommand::*;
    match command {
        UpdateProfile {
            profile_uuid,
            text,
            title,
        } => validate_update(profile_uuid, text, title.as_deref())?,
        RenameProfile {
            profile_uuid,
            title,
        } => {
            require_id(profile_uuid)?;
            Subscription::validate_title(title)?;
        }
        _ => return validate_selection(command),
    }
    Ok(())
}

fn validate_update(
    profile_uuid: &str,
    text: &Secret,
    title: Option<&str>,
) -> Result<(), ClientError> {
    check_id_length(profile_uuid)?;
    check_size(text.expose().len(), MAX_SUBSCRIPTION_BYTES)?;
    if let Some(title) = title {
        Subscription::validate_title(title)?;
    }
    Ok(())
}

fn validate_selection(command: &ClientCommand) -> Result<(), ClientError> {
    use ClientCommand::*;
    match command {
        SelectProfile { profile_uuid }
        | ProbeProfile { profile_uuid }
        | RemoveProfile { profile_uuid } => check_id_length(profile_uuid),
        ProbeProfiles {
            subscription_uuid: Some(id),
        } => check_id_length(id),
        _ => Ok(()),
    }
}

fn validate_subscription_command(command: &ClientCommand) -> Result<(), ClientError> {
    use ClientCommand::*;
    match command {
        AddSubscription { title, url } | UpdateSubscription { title, url, .. } => {
            check_size(url.len(), 8192)?;
            Subscription::validate_title_override(title)?;
            if url.is_empty() {
                return Err(ClientError::InvalidInput);
            }
        }
        RenameSubscription {
            subscription_uuid,
            title,
        } => {
            check_id_length(subscription_uuid)?;
            Subscription::validate_title_override(title)?;
        }
        _ => {}
    }
    Ok(())
}

fn validate_provider_command(command: &ClientCommand) -> Result<(), ClientError> {
    match command {
        ClientCommand::ApproveProviderChange { nonce, .. }
        | ClientCommand::RejectProviderChange { nonce, .. }
            if nonce.len() != 36
                || !nonce
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() || byte == b'-') =>
        {
            return Err(ClientError::InvalidInput);
        }
        ClientCommand::SetSubscriptionFallback { url: Some(url), .. } if url.len() > 8192 => {
            return Err(ClientError::PayloadTooLarge);
        }
        _ => {}
    }
    Ok(())
}

fn validate_settings_command(command: &ClientCommand) -> Result<(), ClientError> {
    match command {
        ClientCommand::SetSubscriptionUserAgent { value: Some(value) } => {
            validate_subscription_user_agent(value.expose())?;
        }
        ClientCommand::SetProbeSettings { settings } => settings.validate()?,
        ClientCommand::SetTelemetrySettings {
            endpoint, bearer, ..
        } if endpoint.len() > 8192
            || matches!(bearer, TelemetryBearerChange::Replace(value) if value.len() > 4096) =>
        {
            return Err(ClientError::PayloadTooLarge);
        }
        _ => {}
    }
    Ok(())
}

fn check_size(size: usize, limit: usize) -> Result<(), ClientError> {
    (size <= limit)
        .then_some(())
        .ok_or(ClientError::PayloadTooLarge)
}

fn check_id_length(id: &str) -> Result<(), ClientError> {
    (id.len() <= 64)
        .then_some(())
        .ok_or(ClientError::InvalidInput)
}

fn require_id(id: &str) -> Result<(), ClientError> {
    if id.is_empty() {
        return Err(ClientError::InvalidInput);
    }
    check_id_length(id)
}

fn validate_routing_command(command: &ClientCommand) -> Result<(), ClientError> {
    use ClientCommand::*;
    let id = match command {
        SaveRoutingProfile { uuid, profile } => {
            profile.validate()?;
            uuid.as_deref()
        }
        RemoveRoutingProfile { profile_uuid } => Some(profile_uuid.as_str()),
        SetDnsPolicy {
            profile_uuid,
            policy,
        } => {
            policy.validate()?;
            Some(profile_uuid.as_str())
        }
        _ => return validate_assignment(command),
    };
    id.map_or(Ok(()), require_id)
}

fn validate_assignment(command: &ClientCommand) -> Result<(), ClientError> {
    match command {
        ClientCommand::SetRoutingAssignment {
            subscription_uuid,
            assignment,
        } => {
            if let Some(id) = subscription_uuid {
                check_id_length(id)?;
            }
            assignment
                .profile_uuid
                .as_deref()
                .map_or(Ok(()), require_id)
        }
        ClientCommand::ReconnectRouting { pending } => validate_reconnect(pending),
        _ => Ok(()),
    }
}

fn validate_reconnect(pending: &RoutingReconnect) -> Result<(), ClientError> {
    require_id(&pending.connection_id)?;
    if let Some(target) = &pending.target {
        if target.revision == 0 {
            return Err(ClientError::InvalidInput);
        }
        require_id(&target.profile_uuid)?;
    }
    Ok(())
}
