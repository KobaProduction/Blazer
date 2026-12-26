use super::*;

pub fn endpoint(text: &str) -> Result<ProviderEndpoint, ClientError> {
    if text.len() > MAX_METADATA_VALUE_BYTES || text.chars().any(char::is_control) {
        return Err(ClientError::InvalidUrl);
    }
    let url = Url::parse(text).map_err(|_| ClientError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > MAX_METADATA_VALUE_BYTES
    {
        return Err(ClientError::InvalidUrl);
    }
    Ok(ProviderEndpoint {
        origin: url.origin().ascii_serialization(),
        url: Secret::new(String::from(url)),
    })
}

pub(crate) fn valid_etag(value: &str) -> bool {
    let opaque = value.strip_prefix("W/").unwrap_or(value);
    value.len() <= MAX_METADATA_VALUE_BYTES
        && opaque
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .is_some_and(|tag| tag.bytes().all(|byte| matches!(byte, 0x21 | 0x23..=0x7e)))
}

pub fn replace_domain(
    primary: &ProviderEndpoint,
    domain: &str,
) -> Result<ProviderEndpoint, ClientError> {
    if domain.is_empty()
        || domain
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || "/:@?#\\%".contains(ch))
    {
        return Err(ClientError::InvalidUrl);
    }
    let Host::Domain(host) = Host::parse(domain).map_err(|_| ClientError::InvalidUrl)? else {
        return Err(ClientError::InvalidUrl);
    };
    let mut url = Url::parse(primary.url.expose()).map_err(|_| ClientError::InvalidUrl)?;
    url.set_host(Some(&host))
        .map_err(|_| ClientError::InvalidUrl)?;
    endpoint(url.as_str())
}
