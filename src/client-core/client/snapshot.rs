use super::*;
use vpn_application::client::{Catalog, CatalogProfile};

pub(super) enum Progress {
    Started,
    Finished(RequestId),
    Idle,
}

impl Progress {
    fn apply(self, snapshot: &mut ClientSnapshot) {
        snapshot.busy = matches!(self, Self::Started);
        if let Self::Finished(request) = self {
            snapshot.completed_request = Some(request);
        }
    }
}

fn profile_summaries(application: &ClientApplication) -> Vec<ProfileSummary> {
    application
        .catalog()
        .profiles
        .iter()
        .map(|item| profile_summary(item, application.profile_source_hidden(item)))
        .collect()
}

fn profile_summary(item: &CatalogProfile, hidden: bool) -> ProfileSummary {
    let direct = item.profile.profile_uuid == LOCAL_ANTI_DPI;
    ProfileSummary {
        profile_uuid: item.profile.profile_uuid.clone(),
        name: item.profile.name.clone(),
        protocol: if direct {
            "Direct".into()
        } else {
            item.profile.protocol.name().to_owned()
        },
        server: if hidden || direct {
            String::new()
        } else {
            format!("{}:{}", item.profile.host, item.profile.port)
        },
        source: item.profile.source.clone().filter(|_| !hidden),
        subscription_uuid: item.subscription_uuid.clone(),
    }
}

fn profile_count(catalog: &Catalog, item: &Subscription) -> usize {
    catalog
        .profiles
        .iter()
        .filter(|profile| profile.subscription_uuid.as_deref() == Some(&item.subscription_uuid))
        .count()
        + item.unavailable_profiles.len()
}

impl WorkerState {
    pub(super) fn publish(
        &mut self,
        application: &ClientApplication,
        context: &WorkerContext,
        progress: Progress,
        error: Option<ClientError>,
    ) {
        let catalog = application.catalog();
        let provider_subscriptions =
            self.provider_summaries(&catalog.subscriptions, unix_seconds().unwrap_or_default());
        let profiles = profile_summaries(application);
        let subscriptions = self.subscription_summaries(catalog);
        context.publish(|snapshot| {
            snapshot.profiles = profiles;
            self.update_probes(application, snapshot);
            snapshot.subscriptions = subscriptions;
            Self::update_unavailable(catalog, snapshot);
            Self::update_usage(catalog, snapshot);
            snapshot.provider_subscriptions = provider_subscriptions;
            self.update_connection(application, snapshot);
            self.update_settings(catalog, snapshot);
            progress.apply(snapshot);
            snapshot.last_error = error;
            self.update_diagnostics(application, snapshot);
        });
    }

    fn subscription_summaries(&self, catalog: &Catalog) -> Vec<SubscriptionSummary> {
        catalog
            .subscriptions
            .iter()
            .map(|item| SubscriptionSummary {
                subscription_uuid: item.subscription_uuid.clone(),
                title: item.title.clone(),
                auto_title: item.auto_title,
                url: item.url.clone(),
                profile_count: profile_count(catalog, item),
                last_error: self
                    .subscription_errors
                    .get(&item.subscription_uuid)
                    .copied(),
            })
            .collect()
    }

    fn update_probes(&self, application: &ClientApplication, snapshot: &mut ClientSnapshot) {
        snapshot.profile_latencies = application.profile_latencies().clone();
        snapshot.profile_probes.retain(|uuid, status| {
            status.state != ProfileProbeState::Finished
                || snapshot.profile_latencies.contains_key(uuid)
        });
        snapshot.profile_probe_available =
            !self.cleanup_required && application.can_probe_profile();
        snapshot
            .probe_settings
            .clone_from(&application.catalog().settings.probe);
    }

    fn update_unavailable(catalog: &Catalog, snapshot: &mut ClientSnapshot) {
        snapshot.unavailable_profiles = catalog
            .subscriptions
            .iter()
            .filter(|item| !item.unavailable_profiles.is_empty())
            .map(|item| {
                (
                    item.subscription_uuid.clone(),
                    item.unavailable_profiles
                        .iter()
                        .map(UnavailableProfile::for_display)
                        .collect(),
                )
            })
            .collect();
    }

    fn update_usage(catalog: &Catalog, snapshot: &mut ClientSnapshot) {
        snapshot.subscription_usage = catalog
            .subscriptions
            .iter()
            .filter_map(|subscription| {
                let usage =
                    vpn_infrastructure::subscription_usage(&subscription.provider.metadata)?;
                Some((subscription.subscription_uuid.clone(), usage))
            })
            .collect();
    }

    fn update_connection(&self, application: &ClientApplication, snapshot: &mut ClientSnapshot) {
        let catalog = application.catalog();
        snapshot.selected_profile_uuid = catalog.selected_profile_uuid.clone();
        snapshot.active_profile_uuid = application.active_profile_uuid().map(str::to_owned);
        snapshot.language = catalog.settings.language;
        snapshot.selected_mode = catalog.settings.connection_mode;
        snapshot.anti_dpi_failures = if application.active_mode().is_some() {
            self.anti_dpi_failures
        } else {
            0
        };
        snapshot.active_mode = application.active_mode();
        snapshot.mode_capabilities = application.capabilities();
        snapshot.connection = self.connection;
        snapshot.local_proxy = self.local_proxy.clone();
        snapshot.http_proxy = self.local_proxy.clone();
        snapshot.cleanup_required = self.cleanup_required;
    }

    fn update_settings(&self, catalog: &Catalog, snapshot: &mut ClientSnapshot) {
        snapshot.local_proxy_port = catalog.settings.local_proxy_port;
        snapshot.send_subscription_hwid = catalog.settings.send_subscription_hwid;
        snapshot
            .subscription_user_agent
            .clone_from(&catalog.settings.subscription_user_agent);
        snapshot
            .subscription_hwid
            .clone_from(&self.subscription_hwid);
        snapshot.telemetry_settings = (&catalog.settings.telemetry).into();
    }

    fn update_diagnostics(&self, application: &ClientApplication, snapshot: &mut ClientSnapshot) {
        snapshot.diagnostics = self.telemetry.summary();
        snapshot.telemetry_export_configured = self.telemetry.export_configured();
        snapshot.diagnostic_events = self.telemetry.events();
        snapshot.routing = application.routing_snapshot();
        if self.connection != ConnectionStatus::Connected || self.cleanup_required {
            snapshot.routing.pending_reconnect = None;
        }
    }

    pub(super) fn provider_summaries(
        &mut self,
        subscriptions: &[Subscription],
        now_unix: u64,
    ) -> Vec<ProviderSubscriptionSummary> {
        self.next_expiry_notice_unix = subscriptions
            .iter()
            .filter_map(|item| {
                vpn_infrastructure::subscription_expiry_notice_at(&item.provider.metadata)
            })
            .filter(|&deadline| deadline > now_unix)
            .min();
        subscriptions
            .iter()
            .map(|item| provider_summary(item, now_unix))
            .collect()
    }

    pub(super) fn expiry_wait(
        &mut self,
        application: &ClientApplication,
        context: &WorkerContext,
    ) -> Option<Duration> {
        self.next_expiry_notice_unix?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok();
        let wait = expiry_deadline_wait(self.next_expiry_notice_unix, now)?;
        if let Some(now) = now
            && wait.is_zero()
        {
            let summaries =
                self.provider_summaries(&application.catalog().subscriptions, now.as_secs());
            context.publish(|snapshot| snapshot.provider_subscriptions = summaries);
            return expiry_deadline_wait(self.next_expiry_notice_unix, Some(now));
        }
        Some(wait)
    }
}
