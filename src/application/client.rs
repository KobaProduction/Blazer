//! Shared client use cases and their transactional catalog.

use std::collections::HashMap;

mod connection;
mod ports;
mod probe;
mod profiles;
mod routing;
mod subscriptions;

use vpn_domain::client::Secret;
pub use vpn_domain::client::{
    Catalog, CatalogProfile, ClientError, ClientSettings, ConnectionMode, Language, MAX_PROFILES,
    MAX_SUBSCRIPTIONS, ProfileUnavailableReason, ProxyProfile, Subscription, TelemetryMode,
    TelemetrySettings, UnavailableProfile,
};

pub use crate::cancellation::{Cancellation, CancellationSignal};
use crate::session::{ModeCapabilities, ProfileLatency, RoutingProfile, TelemetryBearerChange};
pub use ports::*;
pub use probe::{PreparedProfileProbe, ProbeRevision};

pub struct TelemetryChange {
    pub mode: TelemetryMode,
    pub endpoint: String,
    pub bearer: TelemetryBearerChange,
}

pub struct ClientApplication {
    catalog: Catalog,
    saved_network: Option<Box<Catalog>>,
    previous_network: Option<Box<Catalog>>,
    services: ClientServices,
    active: Option<ActiveConnection>,
    profile_latencies: HashMap<String, ProfileLatency>,
    last_saved_routing_uuid: Option<String>,
}

struct ActiveConnection {
    settings_revision: u64,
    update_error: Option<crate::session::RuntimeUpdateError>,
    applied: ProxyProfile,
    connection_id: String,
    profile_uuid: String,
    mode: ConnectionMode,
    routing: Option<RoutingProfile>,
}

impl ClientApplication {
    fn choose_supported_mode(catalog: &mut Catalog, capabilities: ModeCapabilities) {
        if !capabilities.supports(catalog.settings.connection_mode)
            && let Some(mode) = [
                ConnectionMode::LocalProxy,
                ConnectionMode::SystemProxy,
                ConnectionMode::Tun,
            ]
            .into_iter()
            .find(|mode| capabilities.supports(*mode))
        {
            catalog.settings.connection_mode = mode;
        }
    }

    pub fn load(services: ClientServices) -> Result<Self, ClientError> {
        let mut catalog = services.store.load()?.unwrap_or_default();
        catalog.validate()?;
        Self::choose_supported_mode(&mut catalog, services.engine.capabilities());
        Ok(Self {
            catalog,
            saved_network: None,
            previous_network: None,
            services,
            active: None,
            profile_latencies: HashMap::new(),
            last_saved_routing_uuid: None,
        })
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn active_profile_uuid(&self) -> Option<&str> {
        self.active
            .as_ref()
            .map(|active| active.profile_uuid.as_str())
    }

    pub fn active_subscription_uuid(&self) -> Option<&str> {
        let active = self.active_profile_uuid()?;
        self.catalog
            .profiles
            .iter()
            .find(|item| item.profile.profile_uuid == active)?
            .subscription_uuid
            .as_deref()
    }

    pub fn active_mode(&self) -> Option<ConnectionMode> {
        self.active.as_ref().map(|active| active.mode)
    }

    pub fn capabilities(&self) -> ModeCapabilities {
        self.services.engine.capabilities()
    }

    fn commit(&mut self, candidate: Catalog) -> Result<(), ClientError> {
        candidate.validate()?;
        let change = self.network_change(&candidate);
        self.persist_or_stage(&candidate, change.is_some())?;
        if change.is_some() {
            self.previous_network = self
                .saved_network
                .as_ref()
                .map(|_| Box::new(self.catalog.clone()));
        }
        if let Some(change) = change {
            self.apply_runtime_change(change);
        }
        self.publish_catalog(candidate);
        Ok(())
    }

    fn persist_or_stage(&mut self, candidate: &Catalog, changed: bool) -> Result<(), ClientError> {
        if self.saved_network.is_none() {
            if !changed {
                return self.services.store.save(candidate);
            }
            self.saved_network = Some(Box::new(self.catalog.clone()));
        }
        let Some(saved) = self.saved_network.as_mut() else {
            return Ok(());
        };
        // Changing UI preferences must never implicitly save a draft.
        if saved.settings != candidate.settings {
            let mut preferences = saved.as_ref().clone();
            preferences.settings.clone_from(&candidate.settings);
            self.services.store.save(&preferences)?;
            **saved = preferences;
        }
        if saved.as_ref() == candidate {
            self.saved_network = None;
        }
        Ok(())
    }

    pub fn save_runtime(&mut self) -> Result<(), ClientError> {
        if self.routing_reconnect_pending().is_some() {
            return Err(ClientError::DisconnectFirst);
        }
        if self.saved_network.is_some() {
            self.services.store.save(&self.catalog)?;
            self.saved_network = None;
            self.previous_network = None;
        }
        Ok(())
    }

    pub fn rollback_runtime(&mut self) -> Result<(), ClientError> {
        let previous = self
            .previous_network
            .as_deref()
            .ok_or(ClientError::InvalidInput)?;
        if self.active_profile_uuid().is_some_and(|id| {
            !previous
                .profiles
                .iter()
                .any(|row| row.profile.profile_uuid == id)
        }) {
            return Err(ClientError::DisconnectFirst);
        }
        let mut candidate = previous.clone();
        candidate.settings.clone_from(&self.catalog.settings);
        self.commit(candidate)
    }

    pub fn revert_runtime(&mut self) -> Result<(), ClientError> {
        let Some(saved) = self.saved_network.as_ref() else {
            return Ok(());
        };
        if let Some(uuid) = self.active_profile_uuid()
            && !saved
                .profiles
                .iter()
                .any(|row| row.profile.profile_uuid == uuid)
        {
            return Err(ClientError::DisconnectFirst);
        }
        let saved = saved.as_ref().clone();
        self.commit(saved)?;
        self.previous_network = None;
        self.last_saved_routing_uuid = None;
        Ok(())
    }

    fn profile_index(catalog: &Catalog) -> HashMap<&str, &CatalogProfile> {
        catalog
            .profiles
            .iter()
            .map(|item| (item.profile.profile_uuid.as_str(), item))
            .collect()
    }

    fn same_probe_target(
        previous: &Catalog,
        old: &CatalogProfile,
        candidate: &Catalog,
        new: &CatalogProfile,
    ) -> bool {
        old.profile.host == new.profile.host
            && old.profile.port == new.profile.port
            && old.profile.same_connection_settings(&new.profile)
            && previous.routing.for_profile(old) == candidate.routing.for_profile(new)
    }

    fn publish_catalog(&mut self, candidate: Catalog) {
        if !self.profile_latencies.is_empty() {
            let old_profiles = Self::profile_index(&self.catalog);
            let new_profiles = Self::profile_index(&candidate);
            self.profile_latencies.retain(|uuid, _| {
                if let Some(new) = new_profiles.get(uuid.as_str()) {
                    return old_profiles.get(uuid.as_str()).is_some_and(|old| {
                        Self::same_probe_target(&self.catalog, old, &candidate, new)
                    });
                }
                candidate
                    .subscriptions
                    .iter()
                    .flat_map(|subscription| &subscription.unavailable_profiles)
                    .any(|row| row.probe_id.as_ref() == Some(uuid))
            });
        }
        self.catalog = candidate;
    }

    pub fn set_language(&mut self, language: Language) -> Result<(), ClientError> {
        let mut candidate = self.catalog.clone();
        candidate.settings.language = language;
        self.commit(candidate)
    }

    fn manual_settings(
        &self,
        mut settings: TelemetrySettings,
        change: TelemetryChange,
    ) -> Result<TelemetrySettings, ClientError> {
        let endpoint = change.endpoint.trim_matches(' ');
        TelemetrySettings::validate_endpoint(endpoint)?;
        let canonical = self.services.source.endpoint(endpoint)?;
        let canonical = canonical.url.expose();
        settings.bearer_token = match change.bearer {
            TelemetryBearerChange::Keep if settings.endpoint.as_deref() == Some(canonical) => {
                settings.bearer_token
            }
            TelemetryBearerChange::Keep | TelemetryBearerChange::Clear => None,
            TelemetryBearerChange::Replace(token) => Some(Secret::new(token)),
        };
        settings.endpoint = Some(canonical.to_owned());
        settings.validate()?;
        TelemetrySettings::validate_transport(canonical, settings.bearer_token.is_some())?;
        Ok(settings)
    }

    pub fn set_telemetry_settings(
        &mut self,
        change: TelemetryChange,
        cancel: &Cancellation,
        verify_manual: impl FnOnce(&TelemetrySettings, &Cancellation) -> Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        let current = &self.catalog.settings.telemetry;
        let mut settings = current.clone();
        settings.mode = change.mode;
        if change.mode == TelemetryMode::Manual {
            settings = self.manual_settings(settings, change)?;
            verify_manual(&settings, cancel)?;
        }
        cancel.check()?;
        if &settings == current {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.settings.telemetry = settings;
        self.commit(candidate)
    }
}
