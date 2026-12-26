use super::*;

pub(super) fn provider_summary(item: &Subscription, now_unix: u64) -> ProviderSubscriptionSummary {
    let policy = &item.provider;
    ProviderSubscriptionSummary {
        subscription_uuid: item.subscription_uuid.clone(),
        raw_config_hidden: policy.raw_config_hidden(),
        has_committed_fallback: policy.fallback.is_some(),
        last_success_unix: policy.last_success_unix,
        last_update_used_fallback: policy.last_update_used_fallback,
        pending: policy
            .pending
            .iter()
            .map(|pending| ProviderChangePreview {
                kind: pending.kind,
                nonce: pending.nonce.clone(),
                from_origin: pending.from_origin.clone(),
                target_origin: pending.endpoint.origin.clone(),
            })
            .collect(),
        recognized_keys: policy.metadata.values.keys().copied().collect(),
        display: vpn_infrastructure::subscription_display(&policy.metadata, now_unix),
    }
}

pub(super) fn execute(
    application: &mut ClientApplication,
    command: ClientCommand,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    Executor {
        app: application,
        cancel,
    }
    .subscription(command)
}

struct Executor<'a> {
    app: &'a mut ClientApplication,
    cancel: &'a Cancellation,
}

impl Executor<'_> {
    fn subscription(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            AddSubscription { title, url } => app.add_subscription(&title, &url, cancel),
            UpdateSubscription {
                subscription_uuid: id,
                title,
                url,
            } => app.update_subscription(&id, &title, &url, cancel),
            RenameSubscription {
                subscription_uuid: id,
                title,
            } => app.rename_subscription(&id, &title, cancel),
            RefreshSubscription { subscription_uuid } => {
                app.refresh_subscription(&subscription_uuid, cancel)
            }
            other => self.provider(other),
        }
    }

    fn provider(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            ApproveProviderChange {
                subscription_uuid: id,
                nonce,
            } => app.resolve_provider_change(&id, &nonce, true, cancel),
            RejectProviderChange {
                subscription_uuid: id,
                nonce,
            } => app.resolve_provider_change(&id, &nonce, false, cancel),
            SetSubscriptionFallback {
                subscription_uuid: id,
                url,
            } => app.set_subscription_fallback(&id, url.as_deref(), cancel),
            RemoveSubscription { subscription_uuid } => app.remove_subscription(&subscription_uuid),
            other => self.profile(other),
        }
    }

    fn profile(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            ImportText { title, text } => app.import_text(&title, text.as_bytes()),
            UpdateProfile {
                profile_uuid,
                text,
                title,
            } => app.update_profile(
                &profile_uuid,
                text.expose().as_bytes(),
                title.as_deref(),
                cancel,
            ),
            RenameProfile {
                profile_uuid,
                title,
            } => app.rename_profile(&profile_uuid, &title, cancel),
            other => self.selection(other),
        }
    }

    fn selection(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            SelectProfile { profile_uuid } => app.select_profile(&profile_uuid),
            ProbeProfile { profile_uuid } => app.probe_profile(&profile_uuid, cancel),
            ProbeProfiles { subscription_uuid } => {
                app.probe_profiles(subscription_uuid.as_deref(), cancel)
            }
            RemoveProfile { profile_uuid } => app.remove_profile(&profile_uuid),
            other => self.runtime(other),
        }
    }

    fn runtime(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            Connect { mode } => app.connect(mode, cancel),
            ReconnectRouting { pending } => app.reconnect_routing(&pending, cancel, |_| {}),
            SaveRuntime => app.save_runtime(),
            RevertRuntime => app.revert_runtime(),
            RollbackRuntime => app.rollback_runtime(),
            Disconnect => app.disconnect(),
            other => self.settings(other),
        }
    }

    fn settings(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let app = &mut self.app;
        match command {
            SetLanguage { language } => app.set_language(language),
            SetConnectionMode { mode } => app.set_connection_mode(mode),
            SetLocalProxyPort { port } => app.set_local_proxy_port(port),
            SetNetworkOptions(options) => app.set_network_options(options),
            SetProbeSettings { settings } => app.set_probe_settings(settings),
            SetSubscriptionHwid { enabled } => app.set_subscription_hwid(enabled),
            SetSubscriptionUserAgent { value } => app.set_subscription_user_agent(value),
            other => self.telemetry(other),
        }
    }

    fn telemetry(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            SetTelemetrySettings {
                mode,
                endpoint,
                bearer,
            } => app.set_telemetry_settings(
                vpn_application::client::TelemetryChange {
                    mode,
                    endpoint,
                    bearer,
                },
                cancel,
                Telemetry::verify_manual_settings,
            ),
            other => self.routing(other),
        }
    }

    fn routing(&mut self, command: ClientCommand) -> Result<(), ClientError> {
        use ClientCommand::*;
        let Self { app, cancel } = self;
        match command {
            SaveRoutingProfile { uuid, profile } => app.save_routing_profile(uuid, profile, cancel),
            RemoveRoutingProfile { profile_uuid } => app.remove_routing_profile(&profile_uuid),
            SetRoutingAssignment {
                subscription_uuid: id,
                assignment,
            } => app.set_routing_assignment(id, assignment),
            SetDnsPolicy {
                profile_uuid,
                policy,
            } => app.set_dns_policy(profile_uuid, policy, cancel),
            _ => Err(ClientError::InvalidInput),
        }
    }
}

pub(super) fn command_subscription(command: &ClientCommand) -> Option<&str> {
    match command {
        ClientCommand::UpdateSubscription {
            subscription_uuid, ..
        }
        | ClientCommand::RefreshSubscription { subscription_uuid }
        | ClientCommand::ApproveProviderChange {
            subscription_uuid, ..
        }
        | ClientCommand::RejectProviderChange {
            subscription_uuid, ..
        }
        | ClientCommand::SetSubscriptionFallback {
            subscription_uuid, ..
        }
        | ClientCommand::RemoveSubscription { subscription_uuid } => Some(subscription_uuid),
        _ => None,
    }
}

pub(super) fn refresh_or_removal(command: &ClientCommand) -> Option<&str> {
    match command {
        ClientCommand::UpdateSubscription {
            subscription_uuid, ..
        }
        | ClientCommand::RefreshSubscription { subscription_uuid }
        | ClientCommand::RemoveSubscription { subscription_uuid } => Some(subscription_uuid),
        _ => None,
    }
}

pub(super) fn refresh_event(
    application: &ClientApplication,
    subscription_uuid: &str,
    result: Result<(), ClientError>,
) -> ClientEventKind {
    if let Err(error) = result {
        return ClientEventKind::SubscriptionFailed(error);
    }
    let used_fallback = application
        .catalog()
        .subscriptions
        .iter()
        .any(|subscription| {
            subscription.subscription_uuid == subscription_uuid
                && subscription.provider.last_update_used_fallback
        });
    if used_fallback {
        ClientEventKind::SubscriptionFallbackUsed
    } else {
        ClientEventKind::SubscriptionUpdated
    }
}

pub(super) fn final_command_event(
    application: &ClientApplication,
    event: Option<ClientEventKind>,
    refreshing_uuid: Option<&str>,
    result: Result<(), ClientError>,
) -> Option<ClientEventKind> {
    if let Some(uuid) = refreshing_uuid {
        return Some(refresh_event(application, uuid, result));
    }
    match (result, event) {
        (Ok(()), event) => event,
        (Err(error), Some(ClientEventKind::SubscriptionUpdated)) => {
            Some(ClientEventKind::SubscriptionFailed(error))
        }
        (
            Err(error),
            Some(ClientEventKind::SubscriptionSettingsSaved | ClientEventKind::SubscriptionRemoved),
        ) => Some(ClientEventKind::SubscriptionSettingsFailed(error)),
        (Err(error), _) => Some(ClientEventKind::Failed(error)),
    }
}

pub(super) fn command_event(command: &ClientCommand) -> Option<ClientEventKind> {
    use ClientCommand::*;
    let event = match command {
        AddSubscription { .. } | UpdateSubscription { .. } | RefreshSubscription { .. } => {
            ClientEventKind::SubscriptionUpdated
        }
        RenameSubscription { .. }
        | ApproveProviderChange { .. }
        | RejectProviderChange { .. }
        | SetSubscriptionFallback { .. } => ClientEventKind::SubscriptionSettingsSaved,
        RemoveSubscription { .. } => ClientEventKind::SubscriptionRemoved,
        _ => return profile_event(command),
    };
    Some(event)
}

fn profile_event(command: &ClientCommand) -> Option<ClientEventKind> {
    use ClientCommand::*;
    let event = match command {
        ImportText { .. } => ClientEventKind::ProfilesImported,
        UpdateProfile { .. } | RenameProfile { .. } => ClientEventKind::ProfileUpdated,
        SelectProfile { .. } => ClientEventKind::ProfileSelected,
        ProbeProfile { .. }
        | ProbeProfiles { .. }
        | RollbackRuntime
        | RevertRuntime
        | ReconnectRouting { .. } => return None,
        SaveRuntime => ClientEventKind::SettingsSaved,
        RemoveProfile { .. } => ClientEventKind::ProfileRemoved,
        Connect { mode } => ClientEventKind::Connected(*mode),
        Disconnect => ClientEventKind::Disconnected,
        _ => ClientEventKind::SettingsSaved,
    };
    Some(event)
}
