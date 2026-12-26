use super::*;
use crate::provider::{FetchOutcome, fetch_update, record_success, stage_provider};
use vpn_domain::client::TcpProbeEndpoint;
use vpn_domain::provider::ProviderEndpoint;

struct ProviderResponse {
    primary: ProviderEndpoint,
    state: ProviderState,
    used_fallback: bool,
}
impl ProviderResponse {
    fn modified(
        self,
        app: &ClientApplication,
        metadata: vpn_domain::provider::ProviderMetadata,
        version: Option<Secret>,
        profiles: NormalizedSubscription,
    ) -> Result<SubscriptionUpdate, ClientError> {
        let Self {
            primary,
            state,
            used_fallback,
        } = self;
        let request_url = primary.url.clone();
        let (url, mut state) =
            stage_provider(&app.services, primary, state, metadata, used_fallback)?;
        state.cached_version = version.filter(|_| !used_fallback && url == request_url);
        Ok(SubscriptionUpdate {
            url,
            provider: state,
            profiles: Some(profiles),
        })
    }
}
impl ClientApplication {
    pub(super) fn fetch_subscription_update(
        &self,
        url: &str,
        state: ProviderState,
        cancel: &Cancellation,
    ) -> Result<SubscriptionUpdate, ClientError> {
        let source = self.services.source.as_ref();
        let primary = source.endpoint(url)?;
        let (outcome, used_fallback) =
            fetch_update(source, &primary, &state, &self.catalog.settings, cancel)?;
        match outcome {
            FetchOutcome::Modified { document, version } => {
                let profiles = self.parse_document(&document.body, cancel)?;
                let response = ProviderResponse {
                    primary,
                    state,
                    used_fallback,
                };
                response.modified(self, document.metadata, version, profiles)
            }
            FetchOutcome::Unchanged { .. } if used_fallback => Err(ClientError::Network),
            FetchOutcome::Unchanged { retain_version } => unchanged(primary, state, retain_version),
        }
    }
    fn parse_document(
        &self,
        body: &[u8],
        cancel: &Cancellation,
    ) -> Result<NormalizedSubscription, ClientError> {
        let profiles = self.validate_subscription_profiles(
            self.services.normalizer.normalize_subscription(body)?,
        )?;
        cancel.check()?;
        self.services.engine.validate_network(
            &profiles.profiles,
            profiles.routing.as_ref(),
            cancel,
        )?;
        Ok(profiles)
    }
    fn validate_subscription_profiles(
        &self,
        mut entries: NormalizedSubscription,
    ) -> Result<NormalizedSubscription, ClientError> {
        for profile in std::mem::take(&mut entries.profiles) {
            match self.services.engine.validate_profile(&profile) {
                Ok(()) => entries.profiles.push(profile),
                Err(error) => entries
                    .unavailable_profiles
                    .push(unavailable(&profile, error)?),
            }
        }
        if entries.profiles.is_empty() && entries.unavailable_profiles.is_empty() {
            return Err(ClientError::InvalidSubscription);
        }
        Ok(entries)
    }
}

fn unchanged(
    primary: ProviderEndpoint,
    mut state: ProviderState,
    retain_version: bool,
) -> Result<SubscriptionUpdate, ClientError> {
    if state.cached_version.is_none() {
        return Err(ClientError::Network);
    }
    record_success(&mut state, false);
    if !retain_version {
        state.cached_version = None;
    }
    Ok(SubscriptionUpdate {
        url: primary.url,
        provider: state,
        profiles: None,
    })
}
fn unavailable(
    profile: &ProxyProfile,
    error: ClientError,
) -> Result<UnavailableProfile, ClientError> {
    let reason = unavailable_reason(error)?;
    let protocol = profile.protocol.name();
    let label = if profile.name == format!("{protocol} {}", profile.host) {
        ""
    } else {
        &profile.name
    };
    let endpoint = if !profile.transport.has_tcp_endpoint() {
        None
    } else {
        TcpProbeEndpoint::new(&profile.host, profile.port)
    };
    Ok(UnavailableProfile::new(label, Some(protocol), reason).with_probe_endpoint(endpoint))
}

fn unavailable_reason(error: ClientError) -> Result<ProfileUnavailableReason, ClientError> {
    Ok(match error {
        ClientError::UnsupportedXhttpUploadMethod => {
            ProfileUnavailableReason::UnsupportedXhttpUploadMethod
        }
        ClientError::UnsupportedFeature
        | ClientError::UnsupportedFormat
        | ClientError::UnsupportedMode => ProfileUnavailableReason::Unsupported,
        ClientError::InvalidInput
        | ClientError::InvalidSubscription
        | ClientError::EngineInvalid => ProfileUnavailableReason::Invalid,
        error => return Err(error),
    })
}
