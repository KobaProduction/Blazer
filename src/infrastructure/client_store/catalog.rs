use super::*;

impl StoredCatalog {
    pub(super) fn from_catalog(catalog: &Catalog) -> Self {
        let settings = &catalog.settings;
        let agent = settings.subscription_user_agent.as_ref();
        Self {
            version: 1,
            subscriptions: catalog.subscriptions.iter().map(Into::into).collect(),
            profiles: catalog
                .profiles
                .iter()
                .map(StoredProfile::from_profile)
                .collect(),
            selected_profile_uuid: catalog.selected_profile_uuid.clone(),
            language: language_code(settings.language).to_owned(),
            local_proxy_port: settings.local_proxy_port,
            connection_mode: settings.connection_mode.into(),
            send_subscription_hwid: (!settings.send_subscription_hwid).then_some(false),
            subscription_user_agent: agent.map(|v| v.expose().to_owned()),
            telemetry: TelemetrySettingsDto::from_settings(&settings.telemetry),
            probe: ProbeSettingsDto::from_settings(&settings.probe),
            routing: RoutingCatalogDto::from_catalog(&catalog.routing),
        }
    }
    pub(super) fn into_catalog(mut self) -> Result<Catalog, ClientError> {
        self.validate_header()?;
        let subscriptions = std::mem::take(&mut self.subscriptions);
        let profiles = std::mem::take(&mut self.profiles);
        Ok(Catalog {
            subscriptions: subscriptions
                .into_iter()
                .map(StoredSubscription::into_subscription)
                .collect::<Result<_, _>>()?,
            profiles: profiles
                .into_iter()
                .map(StoredProfile::into_profile)
                .collect::<Result<_, _>>()?,
            selected_profile_uuid: self.selected_profile_uuid.take(),
            routing: self
                .routing
                .take()
                .map(RoutingCatalogDto::into_catalog)
                .unwrap_or_default(),
            settings: self.into_settings()?,
        })
    }
    fn validate_header(&self) -> Result<(), ClientError> {
        if self.version != 1 {
            return Err(ClientError::StorageCorrupt);
        }
        if let Some(value) = &self.subscription_user_agent {
            validate_subscription_user_agent(value).map_err(|_| ClientError::StorageCorrupt)?;
        }
        Ok(())
    }
    fn into_settings(self) -> Result<ClientSettings, ClientError> {
        let language = if self.language == "ru" {
            Language::Russian
        } else {
            Language::English
        };
        Ok(ClientSettings {
            language,
            local_proxy_port: self.local_proxy_port,
            send_subscription_hwid: self.send_subscription_hwid.unwrap_or(true),
            subscription_user_agent: self.subscription_user_agent.map(Secret::new),
            telemetry: load_optional(self.telemetry, TelemetrySettingsDto::into_settings)?,
            probe: load_optional(self.probe, ProbeSettingsDto::into_settings)?,
            connection_mode: self.connection_mode.into(),
        })
    }
}
fn load_optional<T, U: Default>(
    value: Option<T>,
    decode: impl FnOnce(T) -> Result<U, ClientError>,
) -> Result<U, ClientError> {
    Ok(value.map(decode).transpose()?.unwrap_or_default())
}
fn language_code(language: Language) -> &'static str {
    match language {
        Language::Russian => "ru",
        Language::English => "en",
    }
}
impl From<ConnectionMode> for ModeDto {
    fn from(mode: ConnectionMode) -> Self {
        match mode {
            ConnectionMode::LocalProxy => ModeDto::LocalProxy,
            ConnectionMode::SystemProxy => ModeDto::SystemProxy,
            ConnectionMode::Tun => ModeDto::Tun,
        }
    }
}
impl From<ModeDto> for ConnectionMode {
    fn from(mode: ModeDto) -> Self {
        match mode {
            ModeDto::LocalProxy => ConnectionMode::LocalProxy,
            ModeDto::SystemProxy => ConnectionMode::SystemProxy,
            ModeDto::Tun => ConnectionMode::Tun,
        }
    }
}

impl TelemetrySettingsDto {
    pub(super) fn from_settings(settings: &TelemetrySettings) -> Option<Self> {
        if settings == &TelemetrySettings::default() {
            return None;
        }
        Some(Self {
            mode: match settings.mode {
                TelemetryMode::Default => TelemetryModeDto::Default,
                TelemetryMode::Disabled => TelemetryModeDto::Disabled,
                TelemetryMode::Manual => TelemetryModeDto::Manual,
            },
            endpoint: settings.endpoint.clone(),
            bearer_token: settings
                .bearer_token
                .as_ref()
                .map(|token| token.expose().to_owned()),
        })
    }

    pub(super) fn into_settings(self) -> Result<TelemetrySettings, ClientError> {
        let settings = TelemetrySettings {
            mode: match self.mode {
                TelemetryModeDto::Default => TelemetryMode::Default,
                TelemetryModeDto::Disabled => TelemetryMode::Disabled,
                TelemetryModeDto::Manual => TelemetryMode::Manual,
            },
            endpoint: self.endpoint,
            bearer_token: self.bearer_token.map(Secret::new),
        };
        settings
            .validate()
            .map_err(|_| ClientError::StorageCorrupt)?;
        if let Some(endpoint) = &settings.endpoint {
            crate::provider::endpoint(endpoint).map_err(|_| ClientError::StorageCorrupt)?;
        }
        Ok(settings)
    }
}
