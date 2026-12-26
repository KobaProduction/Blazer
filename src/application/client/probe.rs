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
        let mut jobs = self.prepare_profile_probes(Some(profile_uuid), None)?;
        let task = jobs.pop().ok_or(ClientError::ProfileNotFound)?.task?;
        let result = proxy_latency(task(cancel))?;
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
        for job in self.prepare_profile_probes(None, subscription_uuid)? {
            cancel.check()?;
            let uuid = job.profile_uuid;
            let result = match job.task.and_then(|task| proxy_latency(task(cancel))) {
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

    fn check_probe_group(&self, subscription_uuid: Option<&str>) -> Result<(), ClientError> {
        if let Some(uuid) = subscription_uuid
            && uuid != crate::session::MANUAL_GROUP
            && !self
                .catalog
                .subscriptions
                .iter()
                .any(|entry| entry.subscription_uuid == uuid)
        {
            return Err(ClientError::SubscriptionNotFound);
        }
        Ok(())
    }

    fn probe_ids(&self, subscription_uuid: Option<&str>) -> Result<Vec<String>, ClientError> {
        self.check_probe_group(subscription_uuid)?;
        let ids = self
            .catalog
            .profiles
            .iter()
            .filter(|item| match subscription_uuid {
                Some(crate::session::MANUAL_GROUP) => item.subscription_uuid.is_none(),
                Some(uuid) => item.subscription_uuid.as_deref() == Some(uuid),
                None => true,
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
        self.active.as_ref().map(|active| &active.applied)
    }

    fn reuse_active_proxy(&self) -> bool {
        !self.use_active_tunnel_probe() && self.active.is_some()
    }

    fn resolved_probe_settings(
        &self,
        profile: &ProxyProfile,
    ) -> Result<ProbeSettings, ClientError> {
        let mut settings = self.catalog.settings.probe.clone();
        settings.method = self
            .configured_probe_method()
            .for_protocol(&profile.protocol);
        if settings.method == ProbeMethod::Icmp
            && (!profile.protocol.is_wireguard() || !self.icmp_available(profile))
        {
            settings.method = ProbeMethod::Automatic.for_protocol(&profile.protocol);
        }
        Ok(settings)
    }

    fn icmp_available(&self, profile: &ProxyProfile) -> bool {
        if self.active_probe_profile() == Some(profile) {
            self.services.engine.supports_active_icmp_probe()
        } else {
            self.services.engine.supports_icmp_probe()
        }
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
