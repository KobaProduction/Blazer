use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    redirect,
};
use vpn_application::updates::{BuildIdentity, ReleaseChannel, ReleaseVersion};

use super::release_feed::{MAX_LISTING_BYTES, MAX_MANIFEST_BYTES, ReleaseListing};
pub use super::release_feed::{Platform, valid_sha256};
use vpn_application::{APP_NIGHTLY, APP_VERSION};

const API: &str = "https://api.github.com/repos/KobaProduction/Blazer/releases";
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const SETUP_TIMEOUT: Duration = Duration::from_secs(180);
const PROPAGATION_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone)]
pub struct ReleaseAsset {
    pub version: String,
    pub release_url: String,
    pub notes: Arc<str>,
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: String,
}

pub enum CheckResult {
    Current,
    Unpublished,
    Available(ReleaseAsset),
}

pub struct Installed {
    pub version: ReleaseVersion,
    pub channel: ReleaseChannel,
    pub build: Option<BuildIdentity>,
}

impl Installed {
    pub fn is_nightly(&self) -> bool {
        self.channel == ReleaseChannel::Nightly
    }

    pub fn compiled(commit: Option<&str>, sequence: Option<&str>) -> Result<Self, String> {
        let build = commit
            .zip(sequence)
            .and_then(|(commit, sequence)| BuildIdentity::parse(commit, sequence.parse().ok()?));
        if APP_NIGHTLY && build.is_none() {
            return Err("InstalledBuildIdentity: nightly build identity is missing".into());
        }
        Ok(Self {
            version: ReleaseVersion::parse(APP_VERSION).ok_or("InstalledVersion: invalid X.Y")?,
            channel: if APP_NIGHTLY {
                ReleaseChannel::Nightly
            } else {
                ReleaseChannel::Stable
            },
            build,
        })
    }
}

pub fn check(
    platform: Platform,
    installed: &Installed,
    custom_endpoint: Option<&str>,
) -> Result<CheckResult, String> {
    let endpoint = update_endpoint(installed.channel, custom_endpoint);
    check_endpoint(&endpoint, installed, platform)
}

fn update_endpoint(channel: ReleaseChannel, custom: Option<&str>) -> String {
    custom.map_or_else(
        || match channel {
            ReleaseChannel::Stable => format!("{API}/latest"),
            ReleaseChannel::Nightly => format!("{API}/tags/nightly"),
        },
        str::to_owned,
    )
}

fn check_endpoint(
    endpoint: &str,
    installed: &Installed,
    platform: Platform,
) -> Result<CheckResult, String> {
    check_with_transport(
        endpoint,
        installed,
        platform,
        release_response,
        asset_response,
    )
}

fn check_with_transport(
    endpoint: &str,
    installed: &Installed,
    platform: Platform,
    get_release: impl Fn(Url) -> Result<Response, String>,
    get_asset: impl Fn(&str, Duration) -> Result<Response, String>,
) -> Result<CheckResult, String> {
    let url = feed_endpoint(endpoint).ok_or("UpdateFeed: invalid HTTPS endpoint")?;
    let mut retry_manifest = installed.channel == ReleaseChannel::Nightly;
    loop {
        let Some(release) = read_release(get_release(url.clone())?)? else {
            return Ok(CheckResult::Unpublished);
        };
        let Some(manifest_url) = release.manifest_url(installed.channel)? else {
            return Ok(CheckResult::Unpublished);
        };
        let response = get_asset(manifest_url, CHECK_TIMEOUT)?;
        if response.status() == StatusCode::NOT_FOUND && retry_manifest {
            retry_manifest = false;
            std::thread::sleep(PROPAGATION_DELAY);
            continue;
        }
        let bytes = read_response(response, MAX_MANIFEST_BYTES)?;
        return evaluate(&release, &bytes, installed, platform);
    }
}

fn release_response(url: Url) -> Result<Response, String> {
    client()
        .redirect(redirect::Policy::none())
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(network)?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("Cache-Control", "no-cache")
        .send()
        .map_err(network)
}

fn read_release(response: Response) -> Result<Option<ReleaseListing>, String> {
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = read_response(response, MAX_LISTING_BYTES)?;
    ReleaseListing::parse(&bytes).map(Some)
}

fn evaluate(
    release: &ReleaseListing,
    bytes: &[u8],
    installed: &Installed,
    platform: Platform,
) -> Result<CheckResult, String> {
    let Some(release) = release.verify(installed.channel, bytes, platform)? else {
        return Ok(CheckResult::Unpublished);
    };
    if !release.identity.is_update_for(
        installed.version,
        installed.channel,
        installed.build.as_ref(),
    ) {
        return Ok(CheckResult::Current);
    }
    Ok(CheckResult::Available(ReleaseAsset {
        version: release.display,
        release_url: release.release_url,
        notes: release.notes,
        name: release.name,
        download_url: release.download_url,
        size: release.size,
        sha256: release.sha256,
    }))
}

pub fn download_response(asset: &ReleaseAsset) -> Result<Response, String> {
    download_with_transport(asset, asset_response)
}

fn download_with_transport(
    asset: &ReleaseAsset,
    get_asset: impl Fn(&str, Duration) -> Result<Response, String>,
) -> Result<Response, String> {
    let url = &asset.download_url;
    let started = Instant::now();
    let mut response = get_asset(url, SETUP_TIMEOUT)?;
    // Re-resolve the redirect without changing the setup selected by the user.
    if response.status() == StatusCode::NOT_FOUND
        && started.elapsed() + PROPAGATION_DELAY < SETUP_TIMEOUT
    {
        std::thread::sleep(PROPAGATION_DELAY);
        let remaining = SETUP_TIMEOUT.saturating_sub(started.elapsed());
        if !remaining.is_zero() {
            response = get_asset(url, remaining)?;
        }
    }
    successful(response)
}

pub(crate) fn asset_response(url: &str, timeout: Duration) -> Result<Response, String> {
    client()
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("unexpected GitHub asset redirect")
            }
        }))
        .timeout(timeout)
        .build()
        .map_err(network)?
        .get(url)
        .header("Cache-Control", "no-cache")
        .send()
        .map_err(network)
}

fn successful(response: Response) -> Result<Response, String> {
    if response.status().is_success() {
        return Ok(response);
    }
    Err(format!("UpdateHTTP: {}", response.status()))
}

pub(crate) fn read_response(response: Response, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    successful(response)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("UpdateRead: {error}"))?;
    if bytes.len() as u64 > limit {
        return Err("UpdateRead: response exceeds the size limit".into());
    }
    Ok(bytes)
}

fn client() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .https_only(true)
        .user_agent(format!("Blazer/{APP_VERSION}"))
}

fn feed_endpoint(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn allowed_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
        && url.username().is_empty()
        && url.password().is_none()
}

fn network(error: reqwest::Error) -> String {
    format!("UpdateNetwork: {error}")
}

#[cfg(any(test, feature = "update-test-support"))]
mod transport_tests;

#[cfg(feature = "update-test-support")]
pub use transport_tests::with_update_fixture;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_follow_channel_unless_a_custom_endpoint_is_configured() {
        assert_eq!(
            update_endpoint(ReleaseChannel::Nightly, None),
            format!("{API}/tags/nightly")
        );
        assert_eq!(
            update_endpoint(ReleaseChannel::Stable, None),
            format!("{API}/latest")
        );
        let custom = "https://example.invalid/release";
        assert_eq!(
            update_endpoint(ReleaseChannel::Nightly, Some(custom)),
            custom
        );
    }

    #[test]
    fn network_destinations_fail_closed() {
        assert!(
            feed_endpoint("https://api.github.com/repos/KobaProduction/Blazer/releases/latest")
                .is_some()
        );
        assert!(feed_endpoint("https://private@example.invalid/feed").is_none());
        assert!(!allowed_redirect(
            &Url::parse("https://github.com.example.invalid/setup.exe").unwrap()
        ));
    }
}
