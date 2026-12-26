use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response};
use opentelemetry_otlp::{
    LogExporter, MetricExporter, Protocol, RetryPolicy, SpanExporter, WithExportConfig,
    WithHttpConfig,
};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::{
    BatchConfigBuilder as LogBatchConfig, BatchLogProcessor, SdkLoggerProvider,
};
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{
    BatchConfigBuilder as SpanBatchConfig, BatchSpanProcessor, Sampler, SdkTracerProvider,
};
use reqwest::header::{
    AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT,
};
use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use vpn_application::client::{Cancellation, ClientError, TelemetrySettings};
use vpn_application::session::TelemetryMode;

const REQUEST_TIMEOUT: Duration = Duration::from_millis(1500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const BATCH_DELAY: Duration = Duration::from_secs(5);
const METRIC_INTERVAL: Duration = Duration::from_secs(30);
const MAX_QUEUE: usize = 256;
const MAX_BATCH: usize = 128;
const MAX_REQUEST_BYTES: usize = 256 * 1024;
const SIGNALS: [&str; 3] = ["TRACES", "METRICS", "LOGS"];
const PROTOBUF_CONTENT_TYPE: &str = "application/x-protobuf";
const EXPORT_USER_AGENT: &str = "Blazer-OTLP";
const BUILD_ENDPOINT: Option<&str> = option_env!("OTEL_ENDPOINT");

pub(super) struct ExportProviders {
    pub(super) tracer: SdkTracerProvider,
    pub(super) meter: SdkMeterProvider,
    pub(super) logger: SdkLoggerProvider,
    revoked: Arc<AtomicBool>,
}

impl ExportProviders {
    pub(super) fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
}

impl Drop for ExportProviders {
    fn drop(&mut self) {
        let tracer = &self.tracer;
        let logger = &self.logger;
        std::thread::scope(|scope| {
            let traces = std::thread::Builder::new()
                .spawn_scoped(scope, || tracer.shutdown_with_timeout(SHUTDOWN_TIMEOUT));
            let logs = std::thread::Builder::new()
                .spawn_scoped(scope, || logger.shutdown_with_timeout(SHUTDOWN_TIMEOUT));

            // The SDK's synchronous periodic reader limits shutdown to five seconds.
            // Run all three shutdowns concurrently so an unreachable collector cannot
            // extend the total wait by stacking these timeouts.
            let _ = self.meter.shutdown();
            if let Ok(worker) = traces {
                let _ = worker.join();
            } else {
                let _ = tracer.shutdown_with_timeout(Duration::ZERO);
            }
            if let Ok(worker) = logs {
                let _ = worker.join();
            } else {
                let _ = logger.shutdown_with_timeout(Duration::ZERO);
            }
        });
    }
}

pub(super) fn configure(
    resource: &Resource,
    settings: &TelemetrySettings,
) -> Option<ExportProviders> {
    if sdk_disabled() {
        return None;
    }
    let endpoints = configured_endpoints(settings)?;
    if endpoints.iter().all(Option::is_none) {
        return None;
    }
    build_providers(resource, endpoints, http_client()?)
}

fn build_providers(
    resource: &Resource,
    endpoints: [Option<Endpoint>; 3],
    client: Client,
) -> Option<ExportProviders> {
    let revoked = Arc::new(AtomicBool::new(false));
    let [traces, metrics, logs] = endpoints;
    let traces = traces.and_then(|e| trace_exporter(e, &client, &revoked));
    let metrics = metrics.and_then(|e| metric_exporter(e, &client, &revoked));
    let logs = logs.and_then(|e| log_exporter(e, &client, &revoked));
    if traces.is_none() && metrics.is_none() && logs.is_none() {
        return None;
    }
    Some(ExportProviders {
        tracer: trace_provider(resource, traces),
        meter: meter_provider(resource, metrics),
        logger: logger_provider(resource, logs),
        revoked,
    })
}

fn trace_exporter(
    endpoint: Endpoint,
    client: &Client,
    revoked: &Arc<AtomicBool>,
) -> Option<SpanExporter> {
    let transport = ExportTransport {
        client: client.clone(),
        headers: endpoint.headers,
        revoked: revoked.clone(),
    };
    SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(endpoint.url)
        .with_timeout(REQUEST_TIMEOUT)
        .with_headers(export_headers())
        .with_http_client(transport)
        .with_retry_policy(RetryPolicy::disabled())
        .with_max_request_body_size(MAX_REQUEST_BYTES)
        .build()
        .ok()
}

fn metric_exporter(
    endpoint: Endpoint,
    client: &Client,
    revoked: &Arc<AtomicBool>,
) -> Option<MetricExporter> {
    let transport = ExportTransport {
        client: client.clone(),
        headers: endpoint.headers,
        revoked: revoked.clone(),
    };
    MetricExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(endpoint.url)
        .with_timeout(REQUEST_TIMEOUT)
        .with_headers(export_headers())
        .with_http_client(transport)
        .with_retry_policy(RetryPolicy::disabled())
        .with_max_request_body_size(MAX_REQUEST_BYTES)
        .build()
        .ok()
}

fn log_exporter(
    endpoint: Endpoint,
    client: &Client,
    revoked: &Arc<AtomicBool>,
) -> Option<LogExporter> {
    let transport = ExportTransport {
        client: client.clone(),
        headers: endpoint.headers,
        revoked: revoked.clone(),
    };
    LogExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(endpoint.url)
        .with_timeout(REQUEST_TIMEOUT)
        .with_headers(export_headers())
        .with_http_client(transport)
        .with_retry_policy(RetryPolicy::disabled())
        .with_max_request_body_size(MAX_REQUEST_BYTES)
        .build()
        .ok()
}

struct Endpoint {
    url: String,
    headers: HeaderPolicy,
}

enum HeaderPolicy {
    Inherited,
    Isolated(Option<HeaderValue>),
}

impl HeaderPolicy {
    fn apply(&self, headers: &mut HeaderMap) {
        if let Self::Isolated(authorization) = self {
            // The OTLP SDK adds environment headers even with an explicit endpoint.
            headers.clear();
            headers.insert(
                CONTENT_TYPE,
                HeaderValue::from_static(PROTOBUF_CONTENT_TYPE),
            );
            if let Some(value) = authorization {
                headers.insert(AUTHORIZATION, value.clone());
            }
        }
    }
}

struct ExportTransport {
    client: Client,
    headers: HeaderPolicy,
    revoked: Arc<AtomicBool>,
}

impl fmt::Debug for ExportTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ExportTransport")
            .finish_non_exhaustive()
    }
}

type ExportResponse<'a> =
    std::pin::Pin<Box<dyn Future<Output = Result<Response<Bytes>, HttpError>> + Send + 'a>>;

impl HttpClient for ExportTransport {
    fn send_bytes<'a, 'future>(&'a self, mut request: Request<Bytes>) -> ExportResponse<'future>
    where
        'a: 'future,
        Self: 'future,
    {
        Box::pin(async move {
            self.headers.apply(request.headers_mut());
            self.check_request(&request)?;
            self.client.send_bytes(request).await
        })
    }
}

impl ExportTransport {
    fn check_request(&self, request: &Request<Bytes>) -> Result<(), HttpError> {
        if self.revoked.load(Ordering::Acquire) {
            return Err(
                io::Error::new(io::ErrorKind::Interrupted, "telemetry export disabled").into(),
            );
        }
        TelemetrySettings::validate_transport(
            &request.uri().to_string(),
            has_credentials(request.headers()),
        )
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe telemetry transport",
            )
        })?;
        Ok(())
    }
}

fn export_headers() -> HashMap<String, String> {
    HashMap::from([("User-Agent".into(), EXPORT_USER_AGENT.into())])
}

fn has_credentials(headers: &HeaderMap) -> bool {
    // Exporter metadata may use any header name, including standard names.
    headers.iter().any(|(name, value)| {
        !((name == CONTENT_TYPE && value == PROTOBUF_CONTENT_TYPE)
            || (name == CONTENT_ENCODING && matches!(value.to_str(), Ok("gzip" | "zstd")))
            || (name == USER_AGENT && value == EXPORT_USER_AGENT))
    })
}

fn configured_endpoints(settings: &TelemetrySettings) -> Option<[Option<Endpoint>; 3]> {
    match settings.mode {
        TelemetryMode::Disabled => None,
        TelemetryMode::Default => Some(SIGNALS.map(default_endpoint)),
        TelemetryMode::Manual => {
            let (endpoint, authorization) = manual_credentials(settings)?;
            Some(SIGNALS.map(|signal| isolated_endpoint(endpoint, signal, authorization.clone())))
        }
    }
}

fn manual_credentials(settings: &TelemetrySettings) -> Option<(&str, Option<HeaderValue>)> {
    settings.validate().ok()?;
    let endpoint = settings.endpoint.as_deref()?;
    let authorization = match &settings.bearer_token {
        Some(token) => Some(bearer_header(token.expose())?),
        None => None,
    };
    Some((endpoint, authorization))
}

fn sdk_disabled() -> bool {
    env::var("OTEL_SDK_DISABLED").is_ok_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

pub(super) fn verify_manual_settings(
    settings: &TelemetrySettings,
    cancel: &Cancellation,
) -> Result<(), ClientError> {
    cancel.check()?;
    let unavailable = ClientError::TelemetryEndpointUnavailable;
    if sdk_disabled() {
        return Err(unavailable);
    }
    let (base, authorization) = manual_credentials(settings).ok_or(unavailable)?;
    let endpoint = isolated_endpoint(base, "LOGS", authorization).ok_or(unavailable)?;
    let client = http_client().ok_or(unavailable)?;
    cancel.check()?;
    let acknowledged = check_collector_ack(&client, endpoint);
    cancel.check()?;
    if acknowledged {
        Ok(())
    } else {
        Err(unavailable)
    }
}

fn check_collector_ack(client: &Client, endpoint: Endpoint) -> bool {
    // A default ExportLogsServiceRequest serializes to zero bytes and contains no records.
    let mut headers = HeaderMap::new();
    endpoint.headers.apply(&mut headers);
    let response = client.post(endpoint.url).headers(headers).body("").send();
    let Ok(mut response) = response else {
        return false;
    };
    response.status() == StatusCode::OK
        && response.headers().get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| {
                let media_type = value.split(';').next().unwrap_or_default().trim();
                media_type.eq_ignore_ascii_case(PROTOBUF_CONTENT_TYPE)
            })
        // A full success response, with partial_success unset, is the empty Protobuf message.
        && response.read(&mut [0; 1]).is_ok_and(|bytes| bytes == 0)
}

fn default_endpoint(signal: &str) -> Option<Endpoint> {
    if env::var(format!("OTEL_{signal}_EXPORTER"))
        .is_ok_and(|exporter| exporter.trim().eq_ignore_ascii_case("none"))
    {
        return None;
    }
    if let Some(endpoint) = env_option("OTEL_ENDPOINT") {
        return isolated_endpoint(endpoint.to_str()?, signal, operator_authorization()?);
    }
    if let Some(endpoint) = env_option(&format!("OTEL_EXPORTER_OTLP_{signal}_ENDPOINT")) {
        return inherited_endpoint(endpoint.to_str()?, signal, None);
    }
    if let Some(base) = env_option("OTEL_EXPORTER_OTLP_ENDPOINT") {
        return inherited_endpoint(base.to_str()?, signal, Some(&signal.to_ascii_lowercase()));
    }
    isolated_endpoint(BUILD_ENDPOINT?, signal, operator_authorization()?)
}

fn inherited_endpoint(endpoint: &str, signal: &str, path: Option<&str>) -> Option<Endpoint> {
    if let Some(protocol) = signal_option(signal, "PROTOCOL")
        && protocol != "http/protobuf"
    {
        return None;
    }
    let url = endpoint_url(endpoint, path)?;
    let has_headers = env::var(format!("OTEL_EXPORTER_OTLP_{signal}_HEADERS"))
        .or_else(|_| env::var("OTEL_EXPORTER_OTLP_HEADERS"))
        .is_ok_and(|headers| !headers.trim().is_empty());
    TelemetrySettings::validate_transport(&url, has_headers).ok()?;
    Some(Endpoint {
        url,
        headers: HeaderPolicy::Inherited,
    })
}

fn isolated_endpoint(
    endpoint: &str,
    signal: &str,
    authorization: Option<HeaderValue>,
) -> Option<Endpoint> {
    let url = endpoint_url(endpoint, Some(&signal.to_ascii_lowercase()))?;
    TelemetrySettings::validate_transport(&url, authorization.is_some()).ok()?;
    Some(Endpoint {
        url,
        headers: HeaderPolicy::Isolated(authorization),
    })
}

fn operator_authorization() -> Option<Option<HeaderValue>> {
    let Some(token) = env_option("OTEL_BEARER_TOKEN") else {
        return Some(None);
    };
    let token = token.to_str()?;
    if token.trim().is_empty() {
        return Some(None);
    }
    bearer_header(token).map(Some)
}

fn bearer_header(token: &str) -> Option<HeaderValue> {
    TelemetrySettings::validate_bearer_token(token).ok()?;
    let mut header = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn env_option(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|value| !value.is_empty())
}

fn signal_option(signal: &str, option: &str) -> Option<OsString> {
    env_option(&format!("OTEL_EXPORTER_OTLP_{signal}_{option}"))
        .or_else(|| env_option(&format!("OTEL_EXPORTER_OTLP_{option}")))
}

fn endpoint_url(endpoint: &str, signal: Option<&str>) -> Option<String> {
    TelemetrySettings::validate_endpoint(endpoint).ok()?;
    let mut url = Url::parse(endpoint).ok()?;
    if let Some(signal) = signal {
        url.path_segments_mut()
            .ok()?
            .pop_if_empty()
            .extend(["v1", signal]);
    }
    Some(url.into())
}

fn http_client() -> Option<Client> {
    // Constructed on the backend's OS thread. The SDK invokes this blocking
    // transport on its own batch and periodic reader threads.
    let builder = Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .redirect(Policy::none())
        .no_proxy()
        .retry(reqwest::retry::never());
    #[cfg(not(target_os = "android"))]
    let builder = builder.tls_backend_native();
    #[cfg(target_os = "android")]
    let builder = builder.tls_backend_preconfigured(android_tls()?);
    builder.build().ok()
}

#[cfg(target_os = "android")]
fn android_tls() -> Option<rustls::ClientConfig> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .ok()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Some(config)
}

mod providers;
use providers::{logger_provider, meter_provider, trace_provider};

#[cfg(test)]
mod tests;
