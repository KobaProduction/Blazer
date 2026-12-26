use std::cell::OnceCell;
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use percent_encoding::percent_decode_str;
use reqwest::header::{
    CACHE_CONTROL, CONTENT_TYPE, ETAG, HeaderMap, HeaderName, HeaderValue, IF_NONE_MATCH, LOCATION,
    USER_AGENT, VARY,
};
use reqwest::{Client, Response, StatusCode, redirect::Policy};
use serde_json::Value;
use tokio::runtime::{Builder, Runtime};
use tokio::time::{Instant, timeout_at};
use url::{Host, Url};
use vpn_application::MAX_SUBSCRIPTION_BYTES;
use vpn_application::client::{Cancellation, ClientError, SubscriptionSourcePort};
use vpn_application::provider::{FetchError, FetchOutcome, FetchRequest};
use vpn_domain::client::{DEFAULT_SUBSCRIPTION_USER_AGENT, Secret, SubscriptionHttpError};
use vpn_domain::provider::{MAX_METADATA_VALUE_BYTES, ProviderEndpoint, ProviderMetadata};

use crate::{client_store, provider};

const MAX_REDIRECTS: usize = 3;
const MAX_ERROR_BODY_BYTES: usize = 1024;
const MAX_ERROR_DETAIL_BYTES: usize = 96;
const ERROR_BODY_READ_BUDGET: Duration = Duration::from_millis(200);
const DEVICE_ID_HEADER: HeaderName = HeaderName::from_static("x-hwid");

pub struct HttpSubscriptionSource {
    data_directory: PathBuf,
    transport: OnceCell<HttpTransport>,
    device_id: OnceCell<HeaderValue>,
}

struct HttpTransport {
    client: Client,
    runtime: Runtime,
}

struct IdentityHeaders<'a> {
    device_id: Option<&'a HeaderValue>,
    user_agent: Option<&'a HeaderValue>,
}

impl IdentityHeaders<'_> {
    fn appears_in(&self, detail: &str) -> bool {
        self.device_id
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| contains_secret(detail, value))
            || self
                .user_agent
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| detail.contains(value))
    }
}

impl HttpSubscriptionSource {
    pub fn new(data_directory: PathBuf) -> Self {
        Self {
            data_directory,
            transport: OnceCell::new(),
            device_id: OnceCell::new(),
        }
    }

    fn transport(&self) -> Result<&HttpTransport, ClientError> {
        if let Some(transport) = self.transport.get() {
            return Ok(transport);
        }
        let transport = HttpTransport::new()?;
        Ok(self.transport.get_or_init(|| transport))
    }

    fn device_id(&self, url: &Url) -> Result<Option<&HeaderValue>, ClientError> {
        if !permits_device_id(url) {
            return Ok(None);
        }
        if let Some(value) = self.device_id.get() {
            return Ok(Some(value));
        }
        let device_id = client_store::subscription_device_id(&self.data_directory)?;
        let mut value =
            HeaderValue::from_str(device_id.expose()).map_err(|_| ClientError::StorageCorrupt)?;
        value.set_sensitive(true);
        Ok(Some(self.device_id.get_or_init(|| value)))
    }

    fn identity<'a>(
        &'a self,
        url: &Url,
        send_hwid: bool,
        user_agent: Option<&'a HeaderValue>,
    ) -> Result<IdentityHeaders<'a>, FetchError> {
        let device_id = if send_hwid {
            self.device_id(url).map_err(rejected)?
        } else {
            None
        };
        Ok(IdentityHeaders {
            device_id,
            user_agent,
        })
    }
}

impl HttpTransport {
    fn new() -> Result<Self, ClientError> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ClientError::Network)?;
        let client = {
            let _guard = runtime.enter();
            let builder = Client::builder();
            #[cfg(target_os = "android")]
            let builder = android_tls(builder)?;
            builder
                .connect_timeout(Duration::from_secs(4))
                .redirect(Policy::none())
                .pool_max_idle_per_host(0)
                .no_proxy()
                .referer(false)
                .user_agent(DEFAULT_SUBSCRIPTION_USER_AGENT)
                .build()
                .map_err(|_| ClientError::Network)?
        };
        Ok(Self { client, runtime })
    }
}

struct Transfer<'a> {
    original_url: &'a Url,
    version: Option<HeaderValue>,
    identity: IdentityHeaders<'a>,
    follow: bool,
    cancel: &'a Cancellation,
    deadline: Instant,
}

impl Transfer<'_> {
    async fn response(&self, client: &Client) -> Result<Response, FetchError> {
        let mut url = self.original_url.clone();
        for hop in 0..=MAX_REDIRECTS {
            let condition = self.version.as_ref().filter(|_| hop == 0);
            let request = self.request(client, &url, condition);
            let response = self.send(request, url.scheme()).await?;
            let status = response.status();
            if status.is_success() || (status == StatusCode::NOT_MODIFIED && condition.is_some()) {
                return Ok(response);
            }
            if let Some(next) = self.redirect(&url, &response, hop) {
                url = next;
                continue;
            }
            let error = response_error(response, self, condition).await?;
            return Err(FetchError::HttpStatus(error));
        }
        Err(rejected(ClientError::Network))
    }

    fn request(
        &self,
        client: &Client,
        url: &Url,
        condition: Option<&HeaderValue>,
    ) -> reqwest::RequestBuilder {
        let mut request = client.get(url.clone());
        if let Some(value) = condition {
            request = request.header(IF_NONE_MATCH, value);
        }
        if let Some(value) = self.identity.device_id {
            request = request.header(DEVICE_ID_HEADER, value);
        }
        if let Some(value) = self.identity.user_agent {
            request = request.header(USER_AGENT, value);
        }
        request
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        scheme: &str,
    ) -> Result<Response, FetchError> {
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => Err(rejected(ClientError::Cancelled)),
            response = timeout_at(self.deadline, request.send()) => {
                response.map_err(|_| FetchError::Timeout)?
                    .map_err(|error| http_error(&error, scheme))
            },
        }
    }

    fn redirect(&self, url: &Url, response: &Response, hop: usize) -> Option<Url> {
        let status = response.status();
        if self.follow
            && hop < MAX_REDIRECTS
            && status.is_redirection()
            && status != StatusCode::NOT_MODIFIED
        {
            same_origin_redirect(url, response)
        } else {
            None
        }
    }

    async fn fetch(&self, client: &Client, source: &Url) -> Result<FetchOutcome, FetchError> {
        let response = self.response(client).await?;
        timeout_at(self.deadline, self.decode(response, source))
            .await
            .map_err(|_| FetchError::Timeout)?
    }

    async fn decode(
        &self,
        mut response: Response,
        source: &Url,
    ) -> Result<FetchOutcome, FetchError> {
        let cancel = self.cancel;
        cancel.check().map_err(rejected)?;
        let cacheable = permits_validation(response.headers());
        if response.status() == StatusCode::NOT_MODIFIED {
            return Ok(FetchOutcome::Unchanged {
                retain_version: cacheable,
            });
        }
        let version = (cacheable
            && response.status() == StatusCode::OK
            && response.url() == self.original_url)
            .then(|| response_version(response.headers()))
            .flatten();
        let bytes = read_body(&mut response, cancel).await?;
        let document =
            provider::parse_document(source, response.headers(), bytes).map_err(rejected)?;
        cancel.check().map_err(rejected)?;
        Ok(FetchOutcome::Modified { document, version })
    }
}

#[cfg(target_os = "android")]
pub(crate) fn android_tls(
    builder: reqwest::ClientBuilder,
) -> Result<reqwest::ClientBuilder, ClientError> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| ClientError::Tls)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(builder.tls_backend_preconfigured(config))
}

impl SubscriptionSourcePort for HttpSubscriptionSource {
    fn provider_title(&self, url: &str, metadata: &ProviderMetadata) -> Option<String> {
        provider::provider_title(url, metadata)
    }

    fn endpoint(&self, url: &str) -> Result<ProviderEndpoint, ClientError> {
        provider::endpoint(url)
    }

    fn replace_domain(
        &self,
        primary: &ProviderEndpoint,
        domain: &str,
    ) -> Result<ProviderEndpoint, ClientError> {
        provider::replace_domain(primary, domain)
    }

    fn fetch(
        &self,
        request: FetchRequest<'_>,
        cancel: &Cancellation,
    ) -> Result<FetchOutcome, FetchError> {
        cancel.check().map_err(rejected)?;
        let source = Url::parse(request.endpoint.url.expose())
            .map_err(|_| rejected(ClientError::InvalidUrl))?;
        let version = request.known_version.and_then(condition_header);
        let user_agent = request.user_agent.map(user_agent_header).transpose()?;
        let mut request_url = source.clone();
        request_url.set_fragment(None);
        let transport = self.transport().map_err(rejected)?;
        let identity = self.identity(&request_url, request.send_hwid, user_agent.as_ref())?;
        let transfer = Transfer {
            original_url: &request_url,
            version,
            identity,
            follow: request.follow_same_origin_redirects,
            cancel,
            deadline: Instant::now() + request.timeout,
        };
        transport
            .runtime
            .block_on(transfer.fetch(&transport.client, &source))
    }
}

fn user_agent_header(value: &Secret) -> Result<HeaderValue, FetchError> {
    let mut header =
        HeaderValue::from_str(value.expose()).map_err(|_| rejected(ClientError::InvalidInput))?;
    header.set_sensitive(true);
    Ok(header)
}

fn permits_device_id(url: &Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(Host::Domain("localhost")) => true,
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        },
        _ => false,
    }
}

fn condition_header(version: &Secret) -> Option<HeaderValue> {
    let value = version.expose();
    if !provider::valid_etag(value) {
        return None;
    }
    let mut header = HeaderValue::from_str(value).ok()?;
    header.set_sensitive(true);
    Some(header)
}

fn response_version(headers: &HeaderMap) -> Option<Secret> {
    let mut tags = headers.get_all(ETAG).iter();
    let first = tags.next()?.to_str().ok()?;
    (tags.next().is_none() && provider::valid_etag(first)).then(|| Secret::new(first))
}

fn permits_validation(headers: &HeaderMap) -> bool {
    !has_directive(headers, CACHE_CONTROL, "no-store") && !has_directive(headers, VARY, "*")
}

fn has_directive(headers: &HeaderMap, name: HeaderName, expected: &str) -> bool {
    headers.get_all(name).iter().any(|value| {
        value.to_str().map_or(true, |text| {
            text.split(',')
                .any(|directive| directive.trim().eq_ignore_ascii_case(expected))
        })
    })
}

mod response_error;
use response_error::*;

async fn read_body(response: &mut Response, cancel: &Cancellation) -> Result<Vec<u8>, FetchError> {
    let mut bytes = Vec::new();
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(rejected(ClientError::Cancelled)),
            chunk = response.chunk() => chunk.map_err(|error| http_error(&error, response.url().scheme()))?,
        };
        let Some(chunk) = chunk else {
            return Ok(bytes);
        };
        if bytes.len().saturating_add(chunk.len()) > MAX_SUBSCRIPTION_BYTES {
            return Err(rejected(ClientError::PayloadTooLarge));
        }
        bytes.extend_from_slice(&chunk);
    }
}

fn same_origin_redirect(previous: &Url, response: &Response) -> Option<Url> {
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    let next = previous.join(location).ok()?;
    if next.origin() == previous.origin()
        && next.username().is_empty()
        && next.password().is_none()
        && next.as_str().len() <= MAX_METADATA_VALUE_BYTES
    {
        return Some(next);
    }
    None
}

fn rejected(error: ClientError) -> FetchError {
    FetchError::Rejected(error)
}

fn http_error(error: &reqwest::Error, scheme: &str) -> FetchError {
    if error.is_timeout() {
        return FetchError::Timeout;
    }
    if error.is_builder() {
        return rejected(ClientError::InvalidUrl);
    }
    if error.is_connect() && scheme == "https" && !has_socket_error(error) {
        return rejected(ClientError::Network);
    }
    FetchError::Transport
}

fn has_socket_error(error: &reqwest::Error) -> bool {
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(error) = cause.downcast_ref::<io::Error>()
            && matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
                    | io::ErrorKind::AddrNotAvailable
            )
        {
            return true;
        }
        source = cause.source();
    }
    false
}

#[cfg(test)]
mod tests;
