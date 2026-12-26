use std::time::Duration;

use super::{ClientError, NativeProxyKind, ProxyProtocol, TcpProbeEndpoint};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProbeMethod {
    #[default]
    Automatic,
    Tcp,
    Icmp,
    Proxy,
}

impl ProbeMethod {
    pub fn for_protocol(self, protocol: &ProxyProtocol) -> Self {
        if self != Self::Automatic {
            return self;
        }
        match protocol {
            ProxyProtocol::Socks5 { .. } | ProxyProtocol::Http { .. } => Self::Tcp,
            ProxyProtocol::Native(native)
                if matches!(native.kind, NativeProxyKind::Socks5 | NativeProxyKind::Http) =>
            {
                Self::Tcp
            }
            _ => Self::Proxy,
        }
    }

    pub const fn uses_http_settings(self) -> bool {
        matches!(self, Self::Automatic | Self::Proxy)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProbeHttpMethod {
    Get,
    #[default]
    Head,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProbeStrategy {
    #[default]
    Last,
    Minimum,
    Average,
    Median,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeSettings {
    pub method: ProbeMethod,
    pub tun_method: ProbeMethod,
    pub http_method: ProbeHttpMethod,
    pub url: String,
    pub icmp_target: String,
    pub timeout_ms: u32,
    pub attempts: u8,
    pub warmup: bool,
    pub strategy: ProbeStrategy,
}

impl Default for ProbeSettings {
    fn default() -> Self {
        Self {
            method: ProbeMethod::default(),
            tun_method: ProbeMethod::default(),
            http_method: ProbeHttpMethod::Head,
            url: "https://connectivitycheck.gstatic.com/generate_204".into(),
            icmp_target: "1.1.1.1".into(),
            timeout_ms: 5000,
            attempts: 2,
            warmup: true,
            strategy: ProbeStrategy::Last,
        }
    }
}

impl ProbeSettings {
    /// HTTPS latency is measured only after its TCP/TLS connection is established.
    /// The stored preference controls optional warm-up for plain HTTP.
    pub fn http_warmup_required(&self) -> bool {
        self.method.uses_http_settings() && (self.warmup || self.url.starts_with("https://"))
    }

    pub fn validate(&self) -> Result<(), ClientError> {
        if !(250..=10_000).contains(&self.timeout_ms) || !(1..=5).contains(&self.attempts) {
            return Err(ClientError::InvalidInput);
        }
        self.validate_url()?;
        self.icmp_address().map(|_| ())
    }

    fn validate_url(&self) -> Result<(), ClientError> {
        if self.url.len() > 2048 || self.url.chars().any(char::is_whitespace) {
            return Err(ClientError::InvalidUrl);
        }
        let address = self
            .url
            .strip_prefix("https://")
            .or_else(|| self.url.strip_prefix("http://"))
            .ok_or(ClientError::InvalidUrl)?;
        let authority = address.split(['/', '?']).next().unwrap_or_default();
        if authority.is_empty()
            || authority.contains('@')
            || self.url.contains('#')
            || self.url.chars().any(char::is_control)
        {
            return Err(ClientError::InvalidUrl);
        }
        validate_authority(authority)
    }

    pub fn icmp_address(&self) -> Result<std::net::IpAddr, ClientError> {
        let address: std::net::IpAddr = self
            .icmp_target
            .parse()
            .map_err(|_| ClientError::InvalidInput)?;
        let address = address.to_canonical();
        if address.is_unspecified() || address.is_loopback() || address.is_multicast() {
            return Err(ClientError::InvalidInput);
        }
        Ok(address)
    }

    /// Samples contain measured attempts only; callers discard warm-up work.
    pub fn aggregate(&self, samples: &[Duration]) -> Result<Duration, ClientError> {
        let last = samples.last().copied().ok_or(ClientError::InvalidInput)?;
        match self.strategy {
            ProbeStrategy::Last => Ok(last),
            ProbeStrategy::Minimum => samples
                .iter()
                .copied()
                .min()
                .ok_or(ClientError::InvalidInput),
            ProbeStrategy::Average => Ok(average(samples)),
            ProbeStrategy::Median => {
                let mut sorted = samples.to_vec();
                sorted.sort_unstable();
                let middle = sorted.len() / 2;
                Ok(if sorted.len().is_multiple_of(2) {
                    average(&sorted[middle - 1..=middle])
                } else {
                    sorted[middle]
                })
            }
        }
    }
}

fn parse_ipv6_authority(bracketed: &str) -> Result<(&str, u16), ClientError> {
    let (host, suffix) = bracketed.split_once(']').ok_or(ClientError::InvalidUrl)?;
    host.parse::<std::net::Ipv6Addr>()
        .map_err(|_| ClientError::InvalidUrl)?;
    let port = if suffix.is_empty() {
        80
    } else {
        suffix
            .strip_prefix(':')
            .and_then(|port| port.parse().ok())
            .ok_or(ClientError::InvalidUrl)?
    };
    Ok((host, port))
}
fn validate_authority(authority: &str) -> Result<(), ClientError> {
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        parse_ipv6_authority(bracketed)?
    } else {
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().map_err(|_| ClientError::InvalidUrl)?),
            None => (authority, 80),
        };
        if host.contains(':') {
            return Err(ClientError::InvalidUrl);
        }
        (host, port)
    };
    TcpProbeEndpoint::new(host, port)
        .map(|_| ())
        .ok_or(ClientError::InvalidUrl)
}

fn average(samples: &[Duration]) -> Duration {
    let total = samples
        .iter()
        .fold(0u128, |sum, value| sum.saturating_add(value.as_nanos()));
    let nanos = total / samples.len() as u128;
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_warmup_is_mandatory_while_http_remains_configurable() {
        let mut settings = ProbeSettings {
            warmup: false,
            ..Default::default()
        };
        assert!(settings.http_warmup_required());
        assert_eq!(settings.http_method, ProbeHttpMethod::Head);
        assert_eq!(settings.attempts, 2);
        settings.url = "http://probe.example.test/check".into();
        assert!(!settings.http_warmup_required());
        settings.warmup = true;
        assert!(settings.http_warmup_required());
    }

    #[test]
    fn aggregation_obeys_the_selected_strategy_and_even_median() {
        let samples = [90, 10, 30, 70].map(Duration::from_millis);
        for (strategy, expected) in [
            (ProbeStrategy::Last, 70),
            (ProbeStrategy::Minimum, 10),
            (ProbeStrategy::Average, 50),
            (ProbeStrategy::Median, 50),
        ] {
            let settings = ProbeSettings {
                strategy,
                ..ProbeSettings::default()
            };
            assert_eq!(
                settings.aggregate(&samples),
                Ok(Duration::from_millis(expected))
            );
            assert_eq!(settings.aggregate(&[]), Err(ClientError::InvalidInput));
        }
    }

    #[test]
    fn probe_settings_reject_invalid_urls() {
        for url in [
            "",
            "https://",
            "file:///tmp/resource",
            "https://user:password@host/path",
            "https://host/#fragment",
            "https://[",
            "https://host:notaport",
            "https://host:0",
            "https://host:99999",
            "https://2001:db8::1:443/",
        ] {
            let settings = ProbeSettings {
                url: url.into(),
                ..ProbeSettings::default()
            };
            assert!(settings.validate().is_err(), "{url}");
        }
    }
    #[test]
    fn probe_settings_reject_invalid_bounds() {
        for (timeout_ms, attempts) in [(0, 1), (10_001, 1), (5000, 0), (5000, 6)] {
            assert!(
                ProbeSettings {
                    timeout_ms,
                    attempts,
                    ..ProbeSettings::default()
                }
                .validate()
                .is_err()
            );
        }
    }
    #[test]
    fn probe_settings_accept_http_resources() {
        assert!(ProbeSettings::default().validate().is_ok());
        for url in [
            "https://[::1]:8443/status",
            "http://localhost:1234/path?q=foo",
        ] {
            assert!(
                ProbeSettings {
                    url: url.into(),
                    ..ProbeSettings::default()
                }
                .validate()
                .is_ok()
            );
        }
    }
}
