//! Persist policies and track which changes the active engine has confirmed.

use crate::session::{
    DnsPolicy, RoutingAssignment, RoutingInput, RoutingProfile, RoutingReconnect, RoutingSelection,
    RoutingSnapshot,
};

use super::{ActiveConnection, Cancellation, ClientApplication, ClientError, ConnectionMode};

pub(super) struct NetworkChange<'a> {
    profile: &'a super::ProxyProfile,
    policy: Option<RoutingProfile>,
    options: &'a vpn_domain::routing::NetworkOptions,
}

impl ActiveConnection {
    fn refresh_matching_profile(&mut self, change: &NetworkChange<'_>) -> bool {
        if same_peer(&self.applied, change.profile)
            && same_policy(self.routing.as_ref(), change.policy.as_ref())
        {
            self.profile_uuid.clone_from(&change.profile.profile_uuid);
            self.applied = change.profile.clone();
            self.update_error = None;
            return true;
        }
        false
    }
    fn update_blocked(&self) -> bool {
        matches!(
            self.update_error,
            Some(
                crate::session::RuntimeUpdateError::Unknown
                    | crate::session::RuntimeUpdateError::Conflict
            )
        )
    }

    fn confirm_change(&mut self, change: NetworkChange<'_>) {
        self.profile_uuid.clone_from(&change.profile.profile_uuid);
        self.applied = change.profile.clone();
        self.routing = change.policy;
        self.update_error = None;
    }
}

impl ClientApplication {
    pub(super) fn network_change<'a>(
        &self,
        candidate: &'a super::Catalog,
    ) -> Option<NetworkChange<'a>> {
        self.active.as_ref()?;
        let old = selected(&self.catalog)?;
        let new = selected(candidate)?;
        let previous = self.catalog.routing.for_profile(old);
        let policy = candidate.routing.for_profile(new);
        if old.profile.profile_uuid == new.profile.profile_uuid
            && same_peer(&old.profile, &new.profile)
            && same_policy(previous.as_ref(), policy.as_ref())
        {
            return None;
        }
        Some(NetworkChange {
            profile: &new.profile,
            options: &candidate.routing.options,
            policy,
        })
    }

    pub(super) fn apply_runtime_change(&mut self, change: NetworkChange<'_>) {
        let Some(active) = self.active.as_mut() else {
            return;
        };
        active.settings_revision += 1;
        if active.update_blocked() {
            return;
        }
        if active.refresh_matching_profile(&change) {
            return;
        }
        let policy = change
            .options
            .switch(&active.profile_uuid, &change.profile.profile_uuid);
        let old = crate::client::RoutedProfile::new(&active.applied, active.routing.as_ref());
        let next = crate::client::RoutedProfile::new(change.profile, change.policy.as_ref());
        match self.services.engine.try_update(old, next, policy) {
            Ok(()) => active.confirm_change(change),
            Err(error) => active.update_error = Some(error),
        }
    }

    pub fn runtime_update_unknown(&self) -> bool {
        self.active.as_ref().is_some_and(|active| {
            active.update_error == Some(crate::session::RuntimeUpdateError::Unknown)
        })
    }

    pub fn routing_snapshot(&self) -> RoutingSnapshot {
        let active_routing = self.routing_for_active();
        RoutingSnapshot {
            dirty: self.saved_network.is_some(),
            update_error: self.active.as_ref().and_then(|a| a.update_error.clone()),
            can_rollback: self.previous_network.is_some(),
            saved: self.selected_routing(),
            saved_for_active: active_routing
                .as_ref()
                .and_then(|(_, target)| target.as_ref())
                .map(RoutingSelection::from),
            active: self.active_selection(),
            active_mode_available: self.active_routing_available(),
            pending_reconnect: active_routing
                .and_then(|(active, target)| self.pending_routing_change(active, target.as_ref())),
            ..self.routing_capabilities()
        }
    }

    fn selected_routing(&self) -> Option<RoutingSelection> {
        selected(&self.catalog)
            .and_then(|item| self.catalog.routing.for_profile(item))
            .as_ref()
            .map(RoutingSelection::from)
    }

    fn active_selection(&self) -> Option<RoutingSelection> {
        self.active
            .as_ref()
            .and_then(|active| active.routing.as_ref())
            .map(RoutingSelection::from)
    }

    fn active_routing_available(&self) -> bool {
        self.active_mode()
            .is_some_and(|mode| self.services.engine.supports_routing(mode))
    }

    fn routing_capabilities(&self) -> RoutingSnapshot {
        let engine = &self.services.engine;
        RoutingSnapshot {
            local_proxy_available: engine.supports_routing(ConnectionMode::LocalProxy),
            system_proxy_available: engine.supports_routing(ConnectionMode::SystemProxy),
            tun_available: engine.supports_routing(ConnectionMode::Tun),
            last_saved_profile_uuid: self.last_saved_routing_uuid.clone(),
            catalog: self.catalog.routing.clone(),
            ..Default::default()
        }
    }

    pub(super) fn routing_reconnect_pending(&self) -> Option<RoutingReconnect> {
        let (active, target) = self.routing_for_active()?;
        self.pending_routing_change(active, target.as_ref())
    }

    fn routing_for_active(&self) -> Option<(&ActiveConnection, Option<RoutingProfile>)> {
        let active = self.active.as_ref()?;
        let profile = selected(&self.catalog)?;
        let target = self.catalog.routing.for_profile(profile);
        Some((active, target))
    }

    fn pending_routing_change(
        &self,
        active: &ActiveConnection,
        target: Option<&RoutingProfile>,
    ) -> Option<RoutingReconnect> {
        if !self.services.engine.supports_routing(active.mode)
            || !self.capabilities().supports(active.mode)
        {
            return None;
        }
        let equal = same_policy(active.routing.as_ref(), target);
        let changed = selected(&self.catalog).is_some_and(|row| {
            row.profile.profile_uuid != active.profile_uuid
                || !same_peer(&active.applied, &row.profile)
        });
        (!equal || changed || active.update_error.is_some()).then(|| RoutingReconnect {
            settings_revision: active.settings_revision,
            connection_id: active.connection_id.clone(),
            target: target.map(RoutingSelection::from),
        })
    }

    pub fn set_network_options(
        &mut self,
        options: vpn_domain::routing::NetworkOptions,
    ) -> Result<(), ClientError> {
        use vpn_domain::routing::{LOCAL_ANTI_DPI, standalone_profile};
        if !options.enabled && self.active_profile_uuid() == Some(LOCAL_ANTI_DPI) {
            return Err(ClientError::DisconnectFirst);
        }
        let mut candidate = self.catalog.clone();
        candidate.routing.options = options;
        candidate.routing.check_options()?;
        candidate
            .profiles
            .retain(|p| p.profile.profile_uuid != LOCAL_ANTI_DPI);
        if candidate.routing.options.enabled {
            candidate.profiles.push(standalone_profile());
        }
        candidate.repair_selection();
        self.commit(candidate)
    }

    pub fn save_routing_profile(
        &mut self,
        uuid: Option<String>,
        input: RoutingInput,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        self.validate_routing_input(&input, cancel)?;
        let profile = self.routing_profile_update(uuid, input)?;
        let uuid = profile.uuid.clone();
        if self.catalog.routing.lookup(&uuid) != Some(&profile) {
            let mut candidate = self.catalog.clone();
            let profiles = &mut candidate.routing.profiles;
            if let Some(existing) = profiles.iter_mut().find(|existing| existing.uuid == uuid) {
                *existing = profile;
            } else {
                profiles.push(profile);
            }
            cancel.check()?;
            self.commit(candidate)?;
        }
        self.last_saved_routing_uuid = Some(uuid);
        Ok(())
    }

    fn validate_routing_input(
        &self,
        input: &RoutingInput,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        input.validate()?;
        self.services
            .normalizer
            .validate_anti_dpi(&input.anti_dpi)?;
        cancel.check()?;
        self.services
            .engine
            .validate_network(&[], Some(input), cancel)
    }

    fn routing_profile_update(
        &self,
        uuid: Option<String>,
        input: RoutingInput,
    ) -> Result<RoutingProfile, ClientError> {
        let Some(uuid) = uuid else {
            return self.new_routing_profile(input);
        };
        let existing = self
            .catalog
            .routing
            .lookup(&uuid)
            .ok_or(ClientError::RoutingProfileMissing)?;
        let policy_changed = !same_runtime_policy(&existing.input, &input);
        let revision = existing
            .revision
            .checked_add(u64::from(policy_changed))
            .ok_or(ClientError::StorageWrite)?;
        Ok(RoutingProfile {
            overlay: None,
            uuid,
            revision,
            input,
        })
    }

    fn new_routing_profile(&self, input: RoutingInput) -> Result<RoutingProfile, ClientError> {
        let uuid = self.services.uuids.new_uuid();
        if self.catalog.routing.lookup(&uuid).is_some() {
            return Err(ClientError::StorageWrite);
        }
        Ok(RoutingProfile {
            overlay: None,
            uuid,
            revision: 1,
            input,
        })
    }
    pub fn remove_routing_profile(&mut self, uuid: &str) -> Result<(), ClientError> {
        if self.catalog.routing.lookup(uuid).is_none() {
            return Err(ClientError::RoutingProfileMissing);
        }
        let active = self.active.as_ref().and_then(|a| a.routing.as_ref());
        if self.catalog.routing.is_assigned(uuid)
            || active.is_some_and(|profile| profile.uuid == uuid)
        {
            return Err(ClientError::RoutingProfileAssigned);
        }
        let mut candidate = self.catalog.clone();
        candidate
            .routing
            .profiles
            .retain(|profile| profile.uuid != uuid);
        self.commit(candidate)?;
        if self.last_saved_routing_uuid.as_deref() == Some(uuid) {
            self.last_saved_routing_uuid = None;
        }
        Ok(())
    }

    pub fn set_routing_assignment(
        &mut self,
        subscription_uuid: Option<String>,
        assignment: RoutingAssignment,
    ) -> Result<(), ClientError> {
        if let Some(uuid) = &assignment.profile_uuid
            && self.catalog.routing.lookup(uuid).is_none()
        {
            return Err(ClientError::RoutingProfileMissing);
        }
        let mut candidate = self.catalog.clone();
        if let Some(uuid) = subscription_uuid {
            Self::assign_subscription(&mut candidate, uuid, assignment)?;
        } else {
            candidate.routing.default_profile_uuid =
                assignment.profile_uuid.filter(|_| assignment.enabled);
        }
        if candidate.routing == self.catalog.routing {
            return Ok(());
        }
        self.commit(candidate)
    }

    fn assign_subscription(
        candidate: &mut super::Catalog,
        uuid: String,
        assignment: RoutingAssignment,
    ) -> Result<(), ClientError> {
        if !candidate
            .subscriptions
            .iter()
            .any(|subscription| subscription.subscription_uuid == uuid)
        {
            return Err(ClientError::SubscriptionNotFound);
        }
        if assignment == RoutingAssignment::default() {
            candidate.routing.assignments.remove(&uuid);
        } else {
            candidate.routing.assignments.insert(uuid, assignment);
        }
        Ok(())
    }

    pub fn set_dns_policy(
        &mut self,
        uuid: String,
        policy: DnsPolicy,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        let mut input = self
            .catalog
            .routing
            .lookup(&uuid)
            .ok_or(ClientError::RoutingProfileMissing)?
            .input
            .clone();
        input.dns = policy;
        self.save_routing_profile(Some(uuid), input, cancel)
    }
}

fn selected(catalog: &super::Catalog) -> Option<&super::CatalogProfile> {
    let uuid = catalog.selected_profile_uuid.as_deref()?;
    catalog
        .profiles
        .iter()
        .find(|row| row.profile.profile_uuid == uuid)
}

fn same_peer(left: &super::ProxyProfile, right: &super::ProxyProfile) -> bool {
    left.host == right.host && left.port == right.port && left.same_connection_settings(right)
}

fn same_policy(left: Option<&RoutingProfile>, right: Option<&RoutingProfile>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => {
            a.uuid == b.uuid && a.overlay == b.overlay && same_runtime_policy(&a.input, &b.input)
        }
        (None, None) => true,
        _ => false,
    }
}

fn same_runtime_policy(left: &RoutingInput, right: &RoutingInput) -> bool {
    left.rules == right.rules && left.dns == right.dns && left.anti_dpi == right.anti_dpi
}
