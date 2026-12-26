use super::*;

impl From<&Subscription> for StoredSubscription {
    fn from(value: &Subscription) -> Self {
        Self {
            subscription_uuid: value.subscription_uuid.clone(),
            title: value.title.clone(),
            auto_title: value.auto_title,
            url: value.url.expose().to_owned(),
            provider: Some(StoredProviderState::from_state(&value.provider)),
            unavailable_profiles: value
                .unavailable_profiles
                .iter()
                .map(StoredUnavailableProfile::from)
                .collect(),
        }
    }
}

impl StoredSubscription {
    pub(super) fn into_subscription(self) -> Result<Subscription, ClientError> {
        let provider = load_provider(self.provider, &self.url)?;
        Ok(Subscription {
            subscription_uuid: self.subscription_uuid,
            title: self.title,
            auto_title: self.auto_title,
            url: Secret::new(self.url),
            provider,
            unavailable_profiles: self
                .unavailable_profiles
                .into_iter()
                .map(UnavailableProfile::try_from)
                .collect::<Result<_, _>>()?,
        })
    }
}
fn load_provider(
    stored: Option<StoredProviderState>,
    url: &str,
) -> Result<vpn_domain::provider::ProviderState, ClientError> {
    Ok(stored
        .map(|provider| provider.into_state(url))
        .transpose()
        .map_err(|_| ClientError::StorageCorrupt)?
        .unwrap_or_default())
}
impl From<&UnavailableProfile> for StoredUnavailableProfile {
    fn from(profile: &UnavailableProfile) -> Self {
        Self {
            probe: stored_probe(profile),
            name: profile.name.clone(),
            protocol: profile.protocol.clone(),
            reason: match profile.reason {
                ProfileUnavailableReason::Unsupported => UnavailableReasonDto::Unsupported,
                ProfileUnavailableReason::UnsupportedXhttpUploadMethod => {
                    UnavailableReasonDto::UnsupportedXhttpUploadMethod
                }
                ProfileUnavailableReason::Invalid => UnavailableReasonDto::Invalid,
            },
        }
    }
}
fn stored_probe(profile: &UnavailableProfile) -> Option<StoredUnavailableProbe> {
    profile
        .probe_id
        .as_ref()
        .zip(profile.probe_endpoint())
        .map(|(uuid, endpoint)| {
            let (host, port) = endpoint.address();
            StoredUnavailableProbe {
                uuid: uuid.clone(),
                host: host.to_owned(),
                port,
            }
        })
}

impl TryFrom<StoredUnavailableProfile> for UnavailableProfile {
    type Error = ClientError;

    fn try_from(profile: StoredUnavailableProfile) -> Result<Self, Self::Error> {
        let reason = match profile.reason {
            UnavailableReasonDto::Unsupported => ProfileUnavailableReason::Unsupported,
            UnavailableReasonDto::UnsupportedXhttpUploadMethod => {
                ProfileUnavailableReason::UnsupportedXhttpUploadMethod
            }
            UnavailableReasonDto::Invalid => ProfileUnavailableReason::Invalid,
        };
        let mut row = Self::new(&profile.name, profile.protocol.as_deref(), reason);
        if let Some(probe) = profile.probe {
            let endpoint = vpn_domain::client::TcpProbeEndpoint::new(&probe.host, probe.port)
                .ok_or(ClientError::StorageCorrupt)?;
            row = row.with_probe_endpoint(Some(endpoint));
            row.probe_id = Some(probe.uuid);
        }
        Ok(row)
    }
}
