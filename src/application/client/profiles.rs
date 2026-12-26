//! Manual import and catalog profile commands.

use super::{
    Cancellation, Catalog, CatalogProfile, ClientApplication, ClientError, MAX_PROFILES,
    ProxyProfile, Subscription,
};

impl ClientApplication {
    pub fn update_profile(
        &mut self,
        profile_uuid: &str,
        input: &[u8],
        title: Option<&str>,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        let index = self.manual_profile_index(profile_uuid)?;
        if let Some(title) = title {
            Subscription::validate_title(title)?;
        }
        let mut profile = self.parse_manual_profile(input, cancel)?;
        profile.profile_uuid = profile_uuid.to_owned();
        if let Some(title) = title {
            profile.name = title.to_owned();
        }
        let mut candidate = self.catalog.clone();
        candidate.profiles[index].profile = profile;
        cancel.check()?;
        self.commit(candidate)?;
        self.profile_latencies.remove(profile_uuid);
        Ok(())
    }

    fn parse_manual_profile(
        &self,
        input: &[u8],
        cancel: &Cancellation,
    ) -> Result<ProxyProfile, ClientError> {
        let [profile]: [ProxyProfile; 1] = self
            .normalize_profiles(input)?
            .try_into()
            .map_err(|_| ClientError::InvalidSubscription)?;
        self.services
            .engine
            .validate_network(std::slice::from_ref(&profile), None, cancel)?;
        Ok(profile)
    }

    pub fn rename_profile(
        &mut self,
        profile_uuid: &str,
        title: &str,
        cancel: &Cancellation,
    ) -> Result<(), ClientError> {
        cancel.check()?;
        let index = self.manual_profile_index(profile_uuid)?;
        Subscription::validate_title(title)?;
        if self.catalog.profiles[index].profile.name == title {
            return Ok(());
        }
        let mut candidate = self.catalog.clone();
        candidate.profiles[index].profile.name = title.to_owned();
        cancel.check()?;
        self.commit(candidate)
    }

    fn manual_profile_index(&self, profile_uuid: &str) -> Result<usize, ClientError> {
        let index = self
            .catalog
            .profiles
            .iter()
            .position(|item| item.profile.profile_uuid == profile_uuid)
            .ok_or(ClientError::ProfileNotFound)?;
        if profile_uuid == vpn_domain::routing::LOCAL_ANTI_DPI
            || self.catalog.profiles[index].subscription_uuid.is_some()
        {
            return Err(ClientError::UnsupportedFeature);
        }
        Ok(index)
    }

    pub fn profile_source_hidden(&self, profile: &CatalogProfile) -> bool {
        profile.subscription_uuid.as_deref().is_some_and(|uuid| {
            self.catalog.subscriptions.iter().any(|subscription| {
                subscription.subscription_uuid == uuid && subscription.provider.raw_config_hidden()
            })
        })
    }

    pub fn import_text(&mut self, title: &str, input: &[u8]) -> Result<(), ClientError> {
        Subscription::validate_title(title)?;
        if input.len() > crate::MAX_SUBSCRIPTION_BYTES {
            return Err(ClientError::PayloadTooLarge);
        }
        let profiles = self.normalize_profiles(input)?;
        self.services.engine.validate_network(
            &profiles,
            None,
            &Cancellation::new(Default::default(), 1),
        )?;
        if profiles.is_empty() {
            return Err(ClientError::InvalidSubscription);
        }
        let mut candidate = self.catalog.clone();
        self.append_profiles(&mut candidate, profiles, None, Some(title))?;
        self.commit(candidate)
    }

    pub(super) fn normalize_profiles(
        &self,
        input: &[u8],
    ) -> Result<Vec<ProxyProfile>, ClientError> {
        let profiles = self.services.normalizer.normalize(input)?;
        for profile in &profiles {
            self.services.engine.validate_profile(profile)?;
        }
        Ok(profiles)
    }

    pub(super) fn append_profiles(
        &self,
        candidate: &mut Catalog,
        profiles: Vec<ProxyProfile>,
        subscription_uuid: Option<&str>,
        title: Option<&str>,
    ) -> Result<(), ClientError> {
        if candidate.profile_count().saturating_add(profiles.len()) > MAX_PROFILES {
            return Err(ClientError::PayloadTooLarge);
        }
        for mut profile in profiles {
            if profile.profile_uuid.is_empty() {
                profile.profile_uuid = self.services.uuids.new_uuid();
            }
            if let Some(title) = title.filter(|_| profile.name.is_empty()) {
                profile.name = title.to_owned();
            }
            candidate.profiles.push(CatalogProfile {
                profile,
                subscription_uuid: subscription_uuid.map(str::to_owned),
            });
        }
        candidate.repair_selection();
        Ok(())
    }

    pub fn select_profile(&mut self, profile_uuid: &str) -> Result<(), ClientError> {
        if !self
            .catalog
            .profiles
            .iter()
            .any(|item| item.profile.profile_uuid == profile_uuid)
        {
            return Err(ClientError::ProfileNotFound);
        }
        let mut candidate = self.catalog.clone();
        candidate.selected_profile_uuid = Some(profile_uuid.to_owned());
        self.commit(candidate)
    }

    pub(super) fn catalog_profile<'a>(
        catalog: &'a Catalog,
        profile_uuid: &str,
    ) -> Result<&'a CatalogProfile, ClientError> {
        catalog
            .profiles
            .iter()
            .find(|item| item.profile.profile_uuid == profile_uuid)
            .ok_or(ClientError::ProfileNotFound)
    }

    fn invalidate_subscription(candidate: &mut Catalog, profile: &CatalogProfile) {
        if let Some(uuid) = &profile.subscription_uuid
            && let Some(subscription) = candidate
                .subscriptions
                .iter_mut()
                .find(|item| &item.subscription_uuid == uuid)
        {
            subscription.provider.cached_version = None;
        }
    }

    pub fn remove_profile(&mut self, profile_uuid: &str) -> Result<(), ClientError> {
        if profile_uuid == vpn_domain::routing::LOCAL_ANTI_DPI {
            return Err(ClientError::UnsupportedFeature);
        }
        if self.active_profile_uuid() == Some(profile_uuid) {
            return Err(ClientError::DisconnectFirst);
        }
        let profile = Self::catalog_profile(&self.catalog, profile_uuid)?;
        let mut candidate = self.catalog.clone();
        Self::invalidate_subscription(&mut candidate, profile);
        candidate
            .profiles
            .retain(|item| item.profile.profile_uuid != profile_uuid);
        candidate.repair_selection();
        self.commit(candidate)
    }
}
