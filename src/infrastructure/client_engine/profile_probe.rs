use std::net::SocketAddr;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use hyper_util::client::legacy::connect::HttpInfo;
use vpn_application::client::Cancellation;

use vpn_domain::client::{ClientError, ProbeHttpMethod, ProbeSettings};
use vpn_domain::client::{NativeProxyKind, ProxyProfile, ProxyProtocol};
use zeroize::Zeroizing;

#[cfg(not(target_os = "android"))]
use super::BlazeCoreProcess;
#[cfg(not(target_os = "android"))]
use vpn_application::client::{ProbeContext, RoutedProfile};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[cfg(not(target_os = "android"))]
impl BlazeCoreProcess {
    #[cfg(test)]
    pub(super) fn probe_tunnel_at(
        &self,
        profile: &ProxyProfile,
        context: ProbeContext<'_>,
        cancel: &Cancellation,
        url: &str,
    ) -> Result<Duration, ClientError> {
        self.probe_tunnel_with_settings(
            RoutedProfile::new(profile, None),
            context,
            &ProbeSettings {
                url: url.to_owned(),
                http_method: ProbeHttpMethod::Get,
                attempts: 1,
                warmup: false,
                ..ProbeSettings::default()
            },
            cancel,
        )
    }

    pub(super) fn probe_tunnel_with_settings(
        &self,
        entry: RoutedProfile<'_>,
        context: ProbeContext<'_>,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        settings.validate()?;
        cancel.check()?;
        let profile = entry.profile;
        let active = context.active;
        if self.connection.is_some() && active.is_none() {
            return Err(ClientError::DisconnectFirst);
        }
        if let Some(active) = active
            && same_wireguard_identity(profile, active)
        {
            if active == profile && self.connection.is_some() {
                return self.measure_probe_endpoint(settings, cancel);
            }
            return Err(ClientError::DisconnectFirst);
        }
        #[cfg(any(windows, target_os = "linux"))]
        return self.measure_route(profile, settings, entry.routing, cancel);
        #[cfg(not(any(windows, target_os = "linux")))]
        Err(ClientError::UnsupportedMode)
    }

    fn measure_probe_endpoint(
        &self,
        settings: &ProbeSettings,
        cancel: &Cancellation,
    ) -> Result<Duration, ClientError> {
        self.probes
            .endpoint
            .as_ref()
            .ok_or(ClientError::UnsupportedFeature)?
            .measure(settings, cancel)
    }
}

pub(crate) fn same_wireguard_identity(first: &ProxyProfile, second: &ProxyProfile) -> bool {
    let second_keys: Vec<_> = profile_members(second).filter_map(wireguard_key).collect();
    profile_members(first)
        .filter_map(wireguard_key)
        .any(|key| second_keys.contains(&key))
}

fn profile_members(profile: &ProxyProfile) -> impl Iterator<Item = &ProxyProfile> {
    let graph = match &profile.protocol {
        ProxyProtocol::Graph(graph) => Some(graph.as_ref()),
        _ => None,
    };
    std::iter::once(profile).chain(graph.into_iter().flat_map(|graph| {
        graph.outbounds.iter().filter_map(|outbound| {
            if let vpn_domain::client::GraphOutboundKind::Proxy(profile) = &outbound.kind {
                Some(profile.as_ref())
            } else {
                None
            }
        })
    }))
}

fn wireguard_key(profile: &ProxyProfile) -> Option<Zeroizing<[u8; 33]>> {
    let ProxyProtocol::Native(native) = &profile.protocol else {
        return None;
    };
    if !matches!(
        native.kind,
        NativeProxyKind::WireGuard | NativeProxyKind::AmneziaWg
    ) {
        return None;
    }
    let settings = crate::client_normalize::parse_json_value(native.settings.expose()).ok()?;
    let encoded = settings.get("protocol")?.get("private_key")?.as_str()?;
    let mut key = Zeroizing::new([0_u8; 33]);
    if STANDARD.decode_slice(encoded, &mut key[..]).ok()? != 32 {
        return None;
    }
    // X25519 clamps these bits before deriving the peer identity.
    key[0] &= 248;
    key[31] = (key[31] & 127) | 64;
    Some(key)
}

pub(super) fn check_request(
    proxy_url: &str,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<Duration, ClientError> {
    settings.validate()?;
    cancel.check()?;
    let proxy = reqwest::Proxy::all(proxy_url).map_err(|_| ClientError::Network)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(u64::from(settings.timeout_ms)));
    #[cfg(target_os = "android")]
    let client = crate::client_http::android_tls(client)?;
    #[cfg(not(target_os = "android"))]
    let client = client.tls_backend_native();
    let client = client.build().map_err(|_| ClientError::Network)?;
    run_probe(collect_samples(&client, settings, cancel))
}

pub(super) fn run_probe(
    task: impl std::future::Future<Output = Result<Duration, ClientError>>,
) -> Result<Duration, ClientError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ClientError::Network)?;
    let result = runtime.block_on(task);
    runtime.shutdown_background();
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConnectionIdentity {
    local: SocketAddr,
    remote: SocketAddr,
}

struct ProbeResponse {
    elapsed: Duration,
    connection: Option<ConnectionIdentity>,
}

async fn collect_samples(
    client: &reqwest::Client,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<Duration, ClientError> {
    let mut anchor = warmup(client, settings, cancel).await?;
    let mut samples = Vec::with_capacity(usize::from(settings.attempts));
    let mut cold = 0u8;
    while samples.len() < usize::from(settings.attempts) {
        let response = measure_request(client, settings, cancel).await?;
        if reused_connection(&mut anchor, &response)? {
            samples.push(response.elapsed);
        } else {
            cold += 1;
            if cold > settings.attempts {
                return Err(ClientError::ProbeConnectionNotReusable);
            }
        }
    }
    settings.aggregate(&samples)
}

async fn warmup(
    client: &reqwest::Client,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<Option<ConnectionIdentity>, ClientError> {
    if !settings.http_warmup_required() {
        return Ok(None);
    }
    connection_identity(measure_request(client, settings, cancel).await?).map(Some)
}

fn reused_connection(
    anchor: &mut Option<ConnectionIdentity>,
    response: &ProbeResponse,
) -> Result<bool, ClientError> {
    let Some(previous) = anchor else {
        return Ok(true);
    };
    let current = connection_identity_ref(response)?;
    let reused = *previous == current;
    *previous = current;
    Ok(reused)
}

fn connection_identity(response: ProbeResponse) -> Result<ConnectionIdentity, ClientError> {
    connection_identity_ref(&response)
}

fn connection_identity_ref(response: &ProbeResponse) -> Result<ConnectionIdentity, ClientError> {
    response
        .connection
        .ok_or(ClientError::ProbeConnectionNotReusable)
}

async fn measure_request(
    client: &reqwest::Client,
    settings: &ProbeSettings,
    cancel: &Cancellation,
) -> Result<ProbeResponse, ClientError> {
    cancel.check()?;
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(ClientError::Cancelled),
        result = timed_request(client, settings) => result,
    }
}

async fn timed_request(
    client: &reqwest::Client,
    settings: &ProbeSettings,
) -> Result<ProbeResponse, ClientError> {
    let start = Instant::now();
    let method = request_method(settings.http_method);
    let mut response = client
        .request(method, &settings.url)
        .send()
        .await
        .map_err(network_error)?;
    if !response.status().is_success() {
        return Err(ClientError::Network);
    }
    let connection = response_connection(&response);
    drain_response(&mut response).await?;
    Ok(ProbeResponse {
        elapsed: start.elapsed(),
        connection,
    })
}
fn request_method(method: ProbeHttpMethod) -> reqwest::Method {
    match method {
        ProbeHttpMethod::Get => reqwest::Method::GET,
        ProbeHttpMethod::Head => reqwest::Method::HEAD,
    }
}
fn response_connection(response: &reqwest::Response) -> Option<ConnectionIdentity> {
    response
        .extensions()
        .get::<HttpInfo>()
        .map(|info| ConnectionIdentity {
            local: info.local_addr(),
            remote: info.remote_addr(),
        })
}

async fn drain_response(response: &mut reqwest::Response) -> Result<(), ClientError> {
    let mut read = 0usize;
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        read = read.checked_add(chunk.len()).ok_or(ClientError::Network)?;
        if read > MAX_RESPONSE_BYTES {
            return Err(ClientError::Network);
        }
    }
    Ok(())
}

#[cfg(all(test, not(target_os = "android")))]
mod tests;

fn network_error(error: reqwest::Error) -> ClientError {
    if error.is_timeout() {
        ClientError::Timeout
    } else {
        ClientError::Network
    }
}
