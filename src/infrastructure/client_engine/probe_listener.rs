use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::time::Duration;

use hyper_util::client::legacy::connect::{HttpConnector, proxy::SocksV5};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower_service::Service;
use vpn_application::client::Cancellation;
use vpn_domain::client::{
    ClientError, NativeProxyKind, ProbeMethod, ProbeSettings, ProxyProfile, ProxyProtocol, Secret,
};

use super::{config, graph, profile_probe, routing};

const PROBE_USER: &str = "blazer-probe";

#[derive(Clone)]
pub(crate) struct ProbeEndpoint {
    address: SocketAddr,
    password: Secret,
    icmp_address: Option<SocketAddr>,
}

impl ProbeEndpoint {
    #[cfg(all(test, not(target_os = "android")))]
    pub(super) fn for_test(address: SocketAddr, password: &str) -> Self {
        Self {
            address,
            password: Secret::new(password.to_owned()),
            icmp_address: None,
        }
    }

    pub(crate) fn supports_icmp(&self) -> bool {
        self.icmp_address.is_some()
    }

    pub(crate) fn measure(
        &self,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        match settings.method {
            ProbeMethod::Tcp => self.measure_tcp(settings, cancel),
            ProbeMethod::Icmp => profile_probe::run_probe(self.measure_icmp(settings, cancel)),
            ProbeMethod::Automatic | ProbeMethod::Proxy => {
                let proxy = zeroize::Zeroizing::new(format!(
                    "socks5h://{PROBE_USER}:{}@{}",
                    self.password.expose(),
                    self.address
                ));
                profile_probe::check_request(&proxy, settings, cancel)
            }
        }
    }

    async fn measure_icmp(
        &self,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        settings.validate()?;
        let endpoint = self.icmp_address.ok_or(ClientError::ProbeIcmpUnsupported)?;
        let request = self.icmp_request(settings)?;
        let timeout = Duration::from_millis(u64::from(settings.timeout_ms) + 1_000);
        let mut samples = Vec::with_capacity(usize::from(settings.attempts));
        for _ in 0..settings.attempts {
            let response = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(ClientError::Cancelled),
                response = tokio::time::timeout(timeout, icmp_sample(endpoint, request.as_ref())) => response,
            };
            samples.push(response.map_err(|_| ClientError::Timeout)??);
        }
        settings.aggregate(&samples)
    }
    fn icmp_request(
        &self,
        settings: &ProbeSettings,
    ) -> Result<zeroize::Zeroizing<[u8; 82]>, ClientError> {
        let target = match settings.icmp_address()? {
            std::net::IpAddr::V4(address) => address.to_ipv6_mapped(),
            std::net::IpAddr::V6(address) => address,
        };
        let mut request = zeroize::Zeroizing::new([0u8; 82]);
        request[..64].copy_from_slice(self.password.expose().as_bytes());
        request[64..80].copy_from_slice(&target.octets());
        request[80..].copy_from_slice(&(settings.timeout_ms as u16).to_be_bytes());
        Ok(request)
    }
    fn measure_tcp(
        &self,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        settings.validate()?;
        cancel.check()?;
        let url = url::Url::parse(&settings.url).map_err(|_| ClientError::InvalidUrl)?;
        let host = url.host_str().ok_or(ClientError::InvalidUrl)?;
        let port = url.port_or_known_default().ok_or(ClientError::InvalidUrl)?;
        let destination = format!("{}://{host}:{port}", url.scheme());
        let proxy = format!("http://{}", self.address)
            .parse()
            .map_err(|_| ClientError::EngineInvalid)?;
        let connector = SocksV5::new(proxy, HttpConnector::new())
            .with_auth(PROBE_USER.to_owned(), self.password.expose().to_owned());
        profile_probe::run_probe(tcp_samples(connector, &destination, settings, cancel))
    }
}

async fn icmp_sample(endpoint: SocketAddr, request: &[u8]) -> Result<Duration, ClientError> {
    let mut stream = tokio::net::TcpStream::connect(endpoint)
        .await
        .map_err(|_| ClientError::Network)?;
    stream
        .write_all(request)
        .await
        .map_err(|_| ClientError::Network)?;
    let mut response = [0; 9];
    stream
        .read_exact(&mut response)
        .await
        .map_err(|_| ClientError::Network)?;
    icmp_response(response)
}
fn icmp_response(response: [u8; 9]) -> Result<Duration, ClientError> {
    match response[0] {
        0 => Ok(Duration::from_micros(u64::from_be_bytes(
            response[1..].try_into().expect("fixed reply size"),
        ))),
        1 => Err(ClientError::Timeout),
        _ => Err(ClientError::Network),
    }
}

async fn tcp_samples(
    mut connector: SocksV5<HttpConnector>,
    destination: &str,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<Duration, ClientError> {
    let timeout = Duration::from_millis(u64::from(settings.timeout_ms));
    let warmup = u8::from(settings.warmup);
    let mut samples = Vec::with_capacity(usize::from(settings.attempts));
    for attempt in 0..settings.attempts + warmup {
        let elapsed = tcp_sample(&mut connector, destination, timeout, cancel).await?;
        if attempt >= warmup {
            samples.push(elapsed);
        }
    }
    settings.aggregate(&samples)
}
async fn tcp_sample(
    connector: &mut SocksV5<HttpConnector>,
    destination: &str,
    timeout: Duration,
    cancel: &Cancellation,
) -> Result<Duration, ClientError> {
    cancel.check()?;
    let target = destination.parse().map_err(|_| ClientError::InvalidUrl)?;
    let start = std::time::Instant::now();
    let reply = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(ClientError::Cancelled),
        reply = tokio::time::timeout(timeout, connector.call(target)) => reply,
    };
    reply
        .map_err(|_| ClientError::Timeout)?
        .map_err(|_| ClientError::Network)?;
    Ok(start.elapsed())
}
pub(crate) struct ProbeListener {
    reservation: TcpListener,
    icmp_reservation: Option<TcpListener>,
    endpoint: ProbeEndpoint,
    target: String,
}

impl ProbeListener {
    pub(crate) fn reserve(profile: &ProxyProfile) -> Result<Option<Self>, ClientError> {
        if let ProxyProtocol::Graph(provider) = &profile.protocol
            && !graph::can_probe_default(provider)
        {
            return Ok(None);
        }
        let target = config::entry_chain(profile)?
            .as_str()
            .ok_or(ClientError::UnsupportedFeature)?
            .to_owned();
        let (reservation, endpoint) = Self::reserve_endpoint()?;
        Ok(Some(Self {
            reservation,
            icmp_reservation: None,
            endpoint,
            target,
        }))
    }
    fn reserve_endpoint() -> Result<(TcpListener, ProbeEndpoint), ClientError> {
        let reservation =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ClientError::EngineStart)?;
        let address = reservation
            .local_addr()
            .map_err(|_| ClientError::EngineStart)?;
        let password = Secret::new(format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        Ok((
            reservation,
            ProbeEndpoint {
                address,
                password,
                icmp_address: None,
            },
        ))
    }
    pub(crate) fn enable_icmp(&mut self, profile: &ProxyProfile) -> Result<(), ClientError> {
        let ProxyProtocol::Native(native) = &profile.protocol else {
            return Ok(());
        };
        if !matches!(
            native.kind,
            NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg
        ) {
            return Ok(());
        }
        let reservation =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| ClientError::EngineStart)?;
        self.endpoint.icmp_address = Some(
            reservation
                .local_addr()
                .map_err(|_| ClientError::EngineStart)?,
        );
        self.icmp_reservation = Some(reservation);
        Ok(())
    }

    #[cfg(not(target_os = "android"))]
    pub(super) fn remove_icmp(&mut self, document: &mut Value) -> bool {
        if self.icmp_reservation.take().is_none() {
            return false;
        }
        self.endpoint.icmp_address = None;
        if let Some(tun) = document["inbounds"][config::MAIN_INGRESS]["tun"].as_object_mut() {
            tun.remove("icmp_probe");
        }
        true
    }

    pub(crate) fn decorate(&self, document: &mut Value) {
        if let Some(address) = self.endpoint.icmp_address {
            document["inbounds"][config::MAIN_INGRESS]["tun"]["icmp_probe"] = json!({
                "listen": address.to_string(),
                "secret": self.endpoint.password.expose(),
                "outbound": self.target,
            });
        }
        config::add_ingress(
            document,
            "blazer-profile-probe",
            self.socks_listener(),
            Vec::new(),
            routing::route(&self.target),
        );
    }
    fn socks_listener(&self) -> Value {
        json!({
            "listen": self.endpoint.address.to_string(),
            "protocol": {
                "type": "socks",
                "username": PROBE_USER,
                "password": self.endpoint.password.expose()
            }
        })
    }
    pub(crate) fn release(self) -> ProbeEndpoint {
        drop(self.reservation);
        self.endpoint
    }
}
