use std::collections::HashMap;
use std::time::Duration;

use super::{Cancellation, ClientApplication, ClientError, ConnectionMode, ProxyProfile};
use crate::session::ProfileLatency;
use vpn_domain::client::{ProbeMethod, ProbeSettings};

mod background;
pub use background::{PreparedProfileProbe, ProbeRevision};

impl ClientApplication {
    pub fn set_probe_settings(&mut self, settings: ProbeSettings) -> Result<(), ClientError> {
        settings.validate()?;
        if settings.method == ProbeMethod::Icmp {
            return Err(ClientError::ProbeIcmpRequiresTun);
        }
        if settings == self.catalog.settings.probe {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.probe = settings;
        self.commit(candidate)?;
        self.profile_latencies.clear();
        Ok(())
    }

    pub fn profile_latencies(&self) -> &HashMap<String, ProfileLatency> {
        &self.profile_latencies
    }

    pub fn can_probe_profile(&self) -> bool {
        if self.use_active_tunnel_probe() {
            self.services.engine.supports_active_tunnel_probe()
        } else {
            self.services.engine.supports_tunnel_probe()
        }
    }

    pub fn probe_profile(
        &mut self,
        profile_uuid: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.check_probe_allowed(cancel)?;
        let result = self.measure_profile(profile_uuid, cancel)?;
        cancel.check()?;
        self.profile_latencies
            .insert(profile_uuid.to_owned(), result);
        Ok(())
    }

    pub fn probe_profiles(
        &mut self,
        subscription_uuid: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.check_probe_allowed(cancel)?;
        let mut results = Vec::new();
        for uuid in self.probe_ids(subscription_uuid)? {
            cancel.check()?;
            let result = match self.measure_profile(&uuid, cancel) {
                Ok(latency) => latency,
                Err(ClientError::Cancelled) => return Err(ClientError::Cancelled),
                Err(error) => ProfileLatency::Failed(error),
            };
            results.push((uuid, result));
        }
        cancel.check()?;
        self.profile_latencies.extend(results);
        Ok(())
    }

    fn probe_ids(&self, subscription_uuid: Option<&str>) -> Result<Vec<String>, ClientError> {
        if let Some(uuid) = subscription_uuid
            && !self
                .catalog
                .subscriptions
                .iter()
                .any(|entry| entry.subscription_uuid == uuid)
        {
            return Err(ClientError::SubscriptionNotFound);
        }
        let ids = self
            .catalog
            .profiles
            .iter()
            .filter(|item| {
                subscription_uuid.is_none_or(|uuid| item.subscription_uuid.as_deref() == Some(uuid))
            })
            .map(|item| item.profile.profile_uuid.clone())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Err(ClientError::UnsupportedFeature);
        }
        Ok(ids)
    }

    fn saved_probe_profile(&self, profile_uuid: &str) -> Option<&ProxyProfile> {
        self.catalog
            .profiles
            .iter()
            .find(|item| item.profile.profile_uuid == profile_uuid)
            .map(|item| &item.profile)
    }

    fn checked_probe_profile(&self, uuid: &str) -> Result<&ProxyProfile, ClientError> {
        if self.use_active_tunnel_probe() && self.active_profile_uuid() != Some(uuid) {
            return Err(ClientError::DisconnectFirst);
        }
        if let Some(profile) = self.saved_probe_profile(uuid) {
            return Ok(profile);
        }
        let unavailable = self
            .catalog
            .subscriptions
            .iter()
            .flat_map(|entry| &entry.unavailable_profiles)
            .any(|profile| profile.probe_id.as_deref() == Some(uuid));
        Err(if unavailable {
            ClientError::UnsupportedFeature
        } else {
            ClientError::ProfileNotFound
        })
    }

    fn active_probe_profile(&self) -> Option<&ProxyProfile> {
        self.active_profile_uuid()
            .and_then(|uuid| self.saved_probe_profile(uuid))
    }

    fn reuse_active_proxy(&self) -> bool {
        !self.use_active_tunnel_probe() && self.active.is_some()
    }

    fn measure_profile(
        &self,
        uuid: &str,
        cancel: &Cancellation,
    ) -> Result<ProfileLatency, ClientError> {
        let profile = self.checked_probe_profile(uuid)?;
        let settings = self.resolved_probe_settings(profile)?;
        proxy_latency(self.services.engine.probe_tunnel(
            profile,
            self.active_probe_profile(),
            self.reuse_active_proxy(),
            &settings,
            cancel,
        ))
    }

    fn resolved_probe_settings(
        &self,
        profile: &ProxyProfile,
    ) -> Result<ProbeSettings, ClientError> {
        let mut settings = self.catalog.settings.probe.clone();
        settings.method = self
            .configured_probe_method()
            .for_protocol(&profile.protocol);
        if settings.method == ProbeMethod::Icmp && !self.use_active_tunnel_probe() {
            return Err(ClientError::ProbeIcmpRequiresTun);
        }
        if settings.method == ProbeMethod::Icmp && !self.services.engine.supports_icmp_probe() {
            return Err(ClientError::ProbeIcmpUnsupported);
        }
        Ok(settings)
    }

    fn check_probe_allowed(&self, cancel: &Cancellation) -> Result<(), ClientError> {
        cancel.check()?;
        if !self.can_probe_profile() {
            return Err(ClientError::UnsupportedMode);
        }
        Ok(())
    }

    fn configured_probe_method(&self) -> ProbeMethod {
        let mode = self
            .active_mode()
            .unwrap_or(self.catalog.settings.connection_mode);
        let settings = &self.catalog.settings.probe;
        if mode == ConnectionMode::Tun {
            settings.tun_method
        } else {
            settings.method
        }
    }

    fn use_active_tunnel_probe(&self) -> bool {
        self.active_mode() == Some(ConnectionMode::Tun)
    }
}

fn proxy_latency(result: Result<Duration, ClientError>) -> Result<ProfileLatency, ClientError> {
    match result {
        Ok(elapsed) => Ok(ProfileLatency::Reachable {
            milliseconds: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        }),
        Err(ClientError::Timeout) => Ok(ProfileLatency::TimedOut),
        Err(ClientError::Network) => Ok(ProfileLatency::CheckUnreachable),
        Err(error) => Err(error),
    }
}
