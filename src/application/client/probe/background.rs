use super::*;
use crate::client::OwnedProbeTask;
use vpn_domain::client::{NativeProxyKind, ProxyProtocol};

pub struct PreparedProfileProbe {
    pub profile_uuid: String,
    pub method: ProbeMethod,
    pub exclusive: bool,
    pub revision: ProbeRevision,
    pub task: Result<OwnedProbeTask, ClientError>,
}

/// Opaque catalog/connection identity; never exposed to UI or telemetry.
#[derive(PartialEq, Eq)]
pub struct ProbeRevision {
    uuid: String,
    profile: Option<ProxyProfile>,
    settings: ProbeSettings,
    configured_method: ProbeMethod,
    connection: Option<String>,
    routing: Option<crate::session::RoutingProfile>,
}

impl ClientApplication {
    pub fn prepare_profile_probes(
        &self,
        profile_uuid: Option<&str>,
        subscription_uuid: Option<&str>,
    ) -> Result<Vec<PreparedProfileProbe>, ClientError> {
        self.catalog.settings.probe.validate()?;
        if !self.can_probe_profile() {
            return Err(ClientError::UnsupportedMode);
        }
        let ids = match profile_uuid {
            Some(uuid) => vec![uuid.to_owned()],
            None => self.probe_ids(subscription_uuid)?,
        };
        let jobs = ids
            .into_iter()
            .map(|uuid| self.prepare_one_probe(uuid))
            .collect::<Vec<_>>();
        if profile_uuid.is_some()
            && let Err(error) = jobs[0].task
        {
            return Err(error);
        }
        Ok(jobs)
    }

    fn prepare_one_probe(&self, uuid: String) -> PreparedProfileProbe {
        let profile = self.saved_probe_profile(&uuid);
        let revision = ProbeRevision {
            uuid: uuid.clone(),
            routing: self.probe_routing(&uuid),
            profile: profile.cloned(),
            settings: self.catalog.settings.probe.clone(),
            configured_method: self.configured_probe_method(),
            connection: self.active.as_ref().map(|item| item.connection_id.clone()),
        };
        let task = self.prepare_probe_task(&uuid);
        PreparedProfileProbe {
            profile_uuid: uuid,
            method: profile.map_or(revision.configured_method, |profile| {
                self.resolved_probe_settings(profile)
                    .map_or(revision.configured_method, |s| s.method)
            }),
            exclusive: profile.is_some_and(wireguard_profile),
            revision,
            task,
        }
    }

    fn probe_routing(&self, uuid: &str) -> Option<crate::session::RoutingProfile> {
        let item = self
            .catalog
            .profiles
            .iter()
            .find(|item| item.profile.profile_uuid == uuid)?;
        self.catalog.routing.for_profile(item)
    }

    fn prepare_probe_task(&self, uuid: &str) -> Result<OwnedProbeTask, ClientError> {
        let profile = self.checked_probe_profile(uuid)?;
        let settings = self.resolved_probe_settings(profile)?;
        self.services.engine.prepare_profile_probe(
            profile,
            crate::client::ProbeContext {
                active: self.active_probe_profile(),
                reuse_active_proxy: self.reuse_active_proxy(),
            },
            &settings,
            self.probe_routing(uuid),
        )
    }

    pub fn profile_probe_revision_is_current(&self, revision: &ProbeRevision) -> bool {
        if revision.settings != self.catalog.settings.probe
            || revision.configured_method != self.configured_probe_method()
            || revision.connection.as_deref()
                != self.active.as_ref().map(|item| item.connection_id.as_str())
            || revision.routing != self.probe_routing(&revision.uuid)
            || revision.profile.as_ref() != self.saved_probe_profile(&revision.uuid)
        {
            return false;
        }
        true
    }

    pub fn accept_profile_probe(
        &mut self,
        revision: &ProbeRevision,
        result: Result<Duration, ClientError>,
        _method: ProbeMethod,
    ) -> Option<ProfileLatency> {
        if !self.profile_probe_revision_is_current(revision) {
            return None;
        }
        let value = proxy_latency(result).unwrap_or_else(ProfileLatency::Failed);
        self.profile_latencies.insert(revision.uuid.clone(), value);
        Some(value)
    }
}

fn wireguard_profile(profile: &ProxyProfile) -> bool {
    match &profile.protocol {
        ProxyProtocol::Native(native) => matches!(native.kind, NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg),
        ProxyProtocol::Graph(graph) => graph.outbounds.iter().any(|outbound| {
            matches!(&outbound.kind, vpn_domain::client::GraphOutboundKind::Proxy(profile) if wireguard_profile(profile))
        }),
        _ => false,
    }
}
