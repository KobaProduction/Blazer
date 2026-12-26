//! Subscription fetch, refresh and provider-change commands.

use std::collections::HashSet;

use super::{
    Cancellation, Catalog, ClientApplication, ClientError, MAX_SUBSCRIPTIONS,
    NormalizedSubscription, ProfileUnavailableReason, ProxyProfile, Subscription,
    UnavailableProfile,
};
use crate::provider::{check_security, resolve_pending};
mod fetch;
use vpn_domain::client::{Secret, preserve_profile_uuids, validate_subscription_user_agent};
use vpn_domain::provider::{ProviderChangeKind, ProviderState};

struct SubscriptionUpdate {
    url: Secret,
    provider: ProviderState,
    profiles: Option<NormalizedSubscription>,
}

impl ClientApplication {
    pub fn add_subscription(
        &mut self,
        title: &str,
        url: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        Subscription::validate_title_override(title)?;
        if self.catalog.subscriptions.len() >= MAX_SUBSCRIPTIONS {
            return Err(ClientError::PayloadTooLarge);
        }
        let update = self.fetch_subscription_update(url, ProviderState::default(), cancel)?;
        let candidate = self.new_subscription(title, update)?;
        cancel.check()?;
        self.commit(candidate)
    }

    fn new_subscription(
        &self,
        title: &str,
        update: SubscriptionUpdate,
    ) -> Result<Catalog, ClientError> {
        let mut entries = update.profiles.ok_or(ClientError::Network)?;
        self.assign_probe_ids(&mut entries.unavailable_profiles, &[]);
        let auto_title = title.is_empty();
        let title = self.subscription_title(title, &update.url, &update.provider)?;
        let subscription = Subscription {
            subscription_uuid: self.services.uuids.new_uuid(),
            title,
            auto_title,
            url: update.url,
            provider: update.provider,
            unavailable_profiles: entries.unavailable_profiles,
        };
        self.insert_subscription(subscription, entries.profiles, entries.routing)
    }

    fn insert_subscription(
        &self,
        subscription: Subscription,
        profiles: Vec<ProxyProfile>,
        routing: Option<crate::session::RoutingInput>,
    ) -> Result<Catalog, ClientError> {
        let subscription_uuid = subscription.subscription_uuid.clone();
        let mut candidate = self.catalog.clone();
        candidate.routing.set_provider(&subscription_uuid, routing);
        candidate.subscriptions.push(subscription);
        self.append_profiles(&mut candidate, profiles, Some(&subscription_uuid), None)?;
        Ok(candidate)
    }

    pub fn refresh_subscription(
        &mut self,
        subscription_uuid: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let subscription = self.subscription(subscription_uuid)?.clone();
        let title = if subscription.auto_title {
            ""
        } else {
            &subscription.title
        };
        self.update_subscription(subscription_uuid, title, subscription.url.expose(), cancel)
    }

    pub fn record_automatic_refresh_failure(
        &mut self,
        subscription_uuid: &str,
        unix: u64,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        if self
            .subscription(subscription_uuid)?
            .provider
            .refresh_interval_hours()
            .is_none()
        {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        subscription_mut(&mut candidate, subscription_uuid)?
            .provider
            .last_automatic_failure_unix = Some(unix);
        cancel.check()?;
        self.commit(candidate)
    }

    pub fn update_subscription(
        &mut self,
        subscription_uuid: &str,
        title: &str,
        url: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        Subscription::validate_title_override(title)?;
        let current = self.subscription(subscription_uuid)?;
        if current.url.expose() != url {
            self.reject_active_subscription(subscription_uuid)?;
        }
        let state = if current.url.expose() == url {
            current.provider.clone()
        } else {
            ProviderState::default()
        };
        let update = self.fetch_subscription_update(url, state, cancel)?;
        let candidate = self.updated_subscription(current, title, update)?;
        cancel.check()?;
        self.commit(candidate)
    }

    fn updated_subscription(
        &self,
        current: &Subscription,
        title: &str,
        update: SubscriptionUpdate,
    ) -> Result<Catalog, ClientError> {
        let subscription_uuid = &current.subscription_uuid;
        let auto_title = title.is_empty();
        let title = self.subscription_title(title, &update.url, &update.provider)?;
        let mut candidate = self.catalog.clone();
        let subscription = subscription_mut(&mut candidate, subscription_uuid)?;
        subscription.auto_title = auto_title;
        subscription.title = title;
        subscription.url = update.url;
        subscription.provider = update.provider;
        if let Some(profiles) = update.profiles {
            self.apply_profiles(&mut candidate, current, profiles)?;
        }
        Ok(candidate)
    }

    fn apply_profiles(
        &self,
        candidate: &mut Catalog,
        current: &Subscription,
        mut profiles: NormalizedSubscription,
    ) -> Result<(), ClientError> {
        let subscription_uuid = &current.subscription_uuid;
        let subscription = subscription_mut(candidate, subscription_uuid)?;
        self.assign_probe_ids(
            &mut profiles.unavailable_profiles,
            &current.unavailable_profiles,
        );
        subscription.unavailable_profiles = profiles.unavailable_profiles;
        candidate
            .routing
            .set_provider(subscription_uuid, profiles.routing);
        self.replace_subscription_profiles(candidate, subscription_uuid, profiles.profiles)?;
        self.ensure_active_present(candidate)
    }

    fn ensure_active_present(&self, candidate: &Catalog) -> Result<(), ClientError> {
        if let Some(active) = self.active_profile_uuid()
            && !candidate
                .profiles
                .iter()
                .any(|row| row.profile.profile_uuid == active)
        {
            return Err(ClientError::DisconnectFirst);
        }
        Ok(())
    }

    pub fn rename_subscription(
        &mut self,
        subscription_uuid: &str,
        title: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        Subscription::validate_title_override(title)?;
        cancel.check()?;
        let current = self.subscription(subscription_uuid)?;
        let auto_title = title.is_empty();
        let title = self.subscription_title(title, &current.url, &current.provider)?;
        if current.title == title && current.auto_title == auto_title {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        let subscription = subscription_mut(&mut candidate, subscription_uuid)?;
        subscription.auto_title = auto_title;
        subscription.title = title;
        cancel.check()?;
        self.commit(candidate)
    }

    fn subscription_title(
        &self,
        manual: &str,
        url: &Secret,
        provider: &ProviderState,
    ) -> Result<String, ClientError> {
        if !manual.is_empty() {
            return Ok(manual.to_owned());
        }
        let source = self.services.source.as_ref();
        if let Some(title) = source.provider_title(url.expose(), &provider.metadata) {
            return Ok(title);
        }
        let endpoint = source.endpoint(url.expose())?;
        Ok(Self::host_title(&endpoint.origin))
    }

    fn host_title(origin: &str) -> String {
        let authority = origin.split_once("://").map_or("", |(_, host)| host);
        let host = if authority.starts_with('[') {
            authority.find(']').map_or("", |end| &authority[..=end])
        } else {
            authority.split(':').next().unwrap_or_default()
        };
        if Subscription::validate_title(host).is_ok() {
            host.to_owned()
        } else {
            "Subscription".to_owned()
        }
    }

    fn assign_probe_ids(&self, rows: &mut [UnavailableProfile], previous: &[UnavailableProfile]) {
        let mut used = HashSet::new();
        for row in rows {
            let Some(endpoint) = row.probe_endpoint() else {
                continue;
            };
            let previous_id = previous
                .iter()
                .filter(|old| {
                    old.protocol == row.protocol && old.probe_endpoint() == Some(endpoint)
                })
                .filter_map(|old| old.probe_id.as_ref())
                .find(|id| used.insert(*id));
            row.probe_id = Some(
                previous_id
                    .cloned()
                    .unwrap_or_else(|| self.services.uuids.new_uuid()),
            );
        }
    }

    fn replace_subscription_profiles(
        &self,
        candidate: &mut Catalog,
        subscription_uuid: &str,
        mut profiles: Vec<ProxyProfile>,
    ) -> Result<(), ClientError> {
        let old_profiles: Vec<_> = candidate
            .profiles
            .iter()
            .filter(|item| item.subscription_uuid.as_deref() == Some(subscription_uuid))
            .map(|item| item.profile.clone())
            .collect();
        candidate
            .profiles
            .retain(|item| item.subscription_uuid.as_deref() != Some(subscription_uuid));
        preserve_profile_uuids(&mut profiles, &old_profiles);
        self.append_profiles(candidate, profiles, Some(subscription_uuid), None)
    }

    pub fn resolve_provider_change(
        &mut self,
        subscription_uuid: &str,
        nonce: &str,
        approve: bool,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let mut candidate = self.catalog.clone();
        let subscription = subscription_mut(&mut candidate, subscription_uuid)?;
        let primary = self.services.source.endpoint(subscription.url.expose())?;
        if let Some(url) = resolve_pending(&primary, &mut subscription.provider, nonce, approve)? {
            subscription.url = url;
        }
        cancel.check()?;
        self.commit(candidate)
    }

    pub fn set_subscription_hwid(&mut self, enabled: bool) -> Result<(), ClientError> {
        if self.catalog.settings.send_subscription_hwid == enabled {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.send_subscription_hwid = enabled;
        clear_subscription_validators(&mut candidate);
        self.commit(candidate)
    }

    pub fn set_subscription_user_agent(
        &mut self,
        value: Option<Secret>,
    ) -> Result<(), ClientError> {
        if let Some(value) = &value {
            validate_subscription_user_agent(value.expose())?;
        }
        if self.catalog.settings.subscription_user_agent == value {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.subscription_user_agent = value;
        clear_subscription_validators(&mut candidate);
        self.commit(candidate)
    }

    pub fn set_subscription_fallback(
        &mut self,
        subscription_uuid: &str,
        url: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let mut candidate = self.catalog.clone();
        let subscription = subscription_mut(&mut candidate, subscription_uuid)?;
        let source = self.services.source.as_ref();
        let primary = source.endpoint(subscription.url.expose())?;
        let fallback = url.map(|url| source.endpoint(url)).transpose()?;
        if let Some(fallback) = &fallback {
            check_security(&primary, fallback)?;
            if primary.same_request(fallback) {
                return Err(ClientError::InvalidUrl);
            }
        }
        subscription.provider.fallback_user_set = fallback.is_some();
        subscription.provider.fallback = fallback;
        subscription
            .provider
            .pending
            .retain(|pending| pending.kind != ProviderChangeKind::Fallback);
        cancel.check()?;
        self.commit(candidate)
    }

    fn subscription(&self, uuid: &str) -> Result<&Subscription, ClientError> {
        self.catalog
            .subscriptions
            .iter()
            .find(|item| item.subscription_uuid == uuid)
            .ok_or(ClientError::SubscriptionNotFound)
    }

    pub fn remove_subscription(&mut self, subscription_uuid: &str) -> Result<(), ClientError> {
        self.reject_active_subscription(subscription_uuid)?;
        if !self
            .catalog
            .subscriptions
            .iter()
            .any(|item| item.subscription_uuid == subscription_uuid)
        {
            return Err(ClientError::SubscriptionNotFound);
        }
        let mut candidate = self.catalog.clone();
        candidate
            .subscriptions
            .retain(|item| item.subscription_uuid != subscription_uuid);
        candidate.routing.assignments.remove(subscription_uuid);
        candidate.routing.providers.remove(subscription_uuid);
        candidate
            .profiles
            .retain(|item| item.subscription_uuid.as_deref() != Some(subscription_uuid));
        candidate.repair_selection();
        self.commit(candidate)
    }

    fn reject_active_subscription(&self, subscription_uuid: &str) -> Result<(), ClientError> {
        let active = self.active_profile_uuid();
        if self.catalog.profiles.iter().any(|item| {
            item.subscription_uuid.as_deref() == Some(subscription_uuid)
                && active == Some(item.profile.profile_uuid.as_str())
        }) {
            Err(ClientError::DisconnectFirst)
        } else {
            Ok(())
        }
    }
}

fn clear_subscription_validators(catalog: &mut Catalog) {
    for subscription in &mut catalog.subscriptions {
        subscription.provider.cached_version = None;
    }
}

fn subscription_mut<'a>(
    catalog: &'a mut Catalog,
    uuid: &str,
) -> Result<&'a mut Subscription, ClientError> {
    catalog
        .subscriptions
        .iter_mut()
        .find(|item| item.subscription_uuid == uuid)
        .ok_or(ClientError::SubscriptionNotFound)
}
