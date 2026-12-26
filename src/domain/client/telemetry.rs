use super::{ClientError, Secret};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetrySettings {
    pub mode: TelemetryMode,
    pub endpoint: Option<String>,
    pub bearer_token: Option<Secret>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryMode {
    #[default]
    Default,
    Disabled,
    Manual,
}

impl TelemetrySettings {
    pub fn validate(&self) -> Result<(), ClientError> {
        if self.mode == TelemetryMode::Manual && self.endpoint.is_none() {
            return Err(ClientError::InvalidUrl);
        }
        if let Some(endpoint) = self.endpoint.as_deref() {
            Self::validate_endpoint(endpoint)?;
        }
        if let Some(bearer) = &self.bearer_token {
            Self::validate_bearer_token(bearer.expose())?;
        }
        Ok(())
    }

    pub fn validate_bearer_token(token: &str) -> Result<(), ClientError> {
        if token.is_empty()
            || token.len() > 4096
            || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(ClientError::InvalidInput);
        }
        Ok(())
    }

    pub fn validate_transport(endpoint: &str, has_credentials: bool) -> Result<(), ClientError> {
        let (scheme, location) = endpoint.split_once("://").ok_or(ClientError::InvalidUrl)?;
        let authority = location.split('/').next().unwrap_or_default();
        if has_credentials && scheme.eq_ignore_ascii_case("http") && !telemetry_loopback(authority)
        {
            return Err(ClientError::InvalidUrl);
        }
        Ok(())
    }

    pub fn validate_endpoint(endpoint: &str) -> Result<(), ClientError> {
        let (scheme, location) = endpoint.split_once("://").ok_or(ClientError::InvalidUrl)?;
        let authority = location.split('/').next().unwrap_or_default();
        if !["http", "https"]
            .iter()
            .any(|name| scheme.eq_ignore_ascii_case(name))
            || authority.is_empty()
            || authority.contains('@')
            || endpoint.contains(['?', '#', '\\'])
            || endpoint.len() > crate::provider::MAX_METADATA_VALUE_BYTES
            || endpoint
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err(ClientError::InvalidUrl);
        }
        Ok(())
    }
}

fn telemetry_loopback(authority: &str) -> bool {
    if let Some(ipv6) = authority.strip_prefix('[') {
        return ipv6
            .split_once(']')
            .and_then(|(host, _)| host.parse::<std::net::Ipv6Addr>().ok())
            .is_some_and(|host| host.is_loopback());
    }
    authority
        .split(':')
        .next()
        .and_then(|host| host.parse::<std::net::Ipv4Addr>().ok())
        .is_some_and(|host| host.is_loopback())
}
