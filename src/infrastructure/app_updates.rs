use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    redirect,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use vpn_application::updates::{BuildIdentity, ReleaseChannel, ReleaseIdentity, ReleaseVersion};
use vpn_application::{APP_NIGHTLY, APP_VERSION};

const REPOSITORY: &str = "https://github.com/KobaProduction/Blazer";
const API: &str = "https://api.github.com/repos/KobaProduction/Blazer/releases";
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
const MAX_RELEASE_NOTES_BYTES: usize = 16 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const SETUP_TIMEOUT: Duration = Duration::from_secs(180);
const PROPAGATION_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    WindowsX86_64,
    LinuxX86_64,
}

impl Platform {
    const fn key(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "windows-x86_64",
            Self::LinuxX86_64 => "linux-x86_64",
        }
    }

    const fn package_suffix(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "-setup.exe",
            Self::LinuxX86_64 => ".bin",
        }
    }
}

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

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
}

struct Candidate<'a> {
    metadata: &'a Asset,
    package: &'a Asset,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    version: String,
    channel: String,
    sequence: u32,
    commit: String,
    platform: String,
    package: Package,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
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
        let Some(candidate) = select_candidate(&release, installed.channel, platform)? else {
            return Ok(CheckResult::Unpublished);
        };
        let response = get_asset(&candidate.metadata.browser_download_url, CHECK_TIMEOUT)?;
        if response.status() == StatusCode::NOT_FOUND && retry_manifest {
            retry_manifest = false;
            std::thread::sleep(PROPAGATION_DELAY);
            continue;
        }
        let bytes = read_response(response, MAX_MANIFEST_BYTES)?;
        verify_metadata(candidate.metadata, &bytes)?;
        let manifest: Manifest =
            serde_json::from_slice(&bytes).map_err(|_| "UpdateManifest: invalid JSON")?;
        return evaluate(&release, manifest, candidate, installed, platform);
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

fn read_release(response: Response) -> Result<Option<Release>, String> {
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = read_response(response, 512 * 1024)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| "UpdateFeed: invalid release JSON".into())
}

fn release_channel(release: &Release) -> Result<ReleaseChannel, String> {
    if release.draft {
        return Err("UpdateFeed: draft release rejected".into());
    }
    match (release.tag_name.as_str(), release.prerelease) {
        ("nightly", true) => Ok(ReleaseChannel::Nightly),
        (tag, false)
            if tag
                .strip_prefix('v')
                .and_then(ReleaseVersion::parse)
                .is_some() =>
        {
            Ok(ReleaseChannel::Stable)
        }
        _ => Err("UpdateFeed: release channel mismatch".into()),
    }
}

fn select_candidate(
    release: &Release,
    channel: ReleaseChannel,
    platform: Platform,
) -> Result<Option<Candidate<'_>>, String> {
    if release_channel(release)? != channel {
        return Ok(None);
    }
    let mut candidates: Vec<_> = release
        .assets
        .iter()
        .filter(|asset| asset.state != "starter")
        .filter_map(|asset| {
            metadata_order(&asset.name, release, platform).map(|sequence| (sequence, asset))
        })
        .collect();
    candidates.sort_unstable_by_key(|(sequence, _)| std::cmp::Reverse(*sequence));
    let mut candidates = candidates.into_iter().peekable();
    while let Some((sequence, metadata)) = candidates.next() {
        if candidates
            .peek()
            .is_some_and(|candidate| candidate.0 == sequence)
        {
            return Err("UpdateFeed: ambiguous manifest sequence".into());
        }
        validate_asset(metadata, &release.tag_name, MAX_MANIFEST_BYTES)?;
        if let Some(package) = matching_package(release, metadata, platform)? {
            return Ok(Some(Candidate { metadata, package }));
        }
        if channel == ReleaseChannel::Stable {
            return Err("UpdateManifest: expected one uploaded package asset".into());
        }
    }
    Ok(None)
}

fn matching_package<'a>(
    release: &'a Release,
    metadata: &Asset,
    platform: Platform,
) -> Result<Option<&'a Asset>, String> {
    let stem = metadata
        .name
        .strip_suffix("-update.json")
        .ok_or("UpdateManifest: invalid manifest asset name")?;
    let name = format!("{stem}{}", platform.package_suffix());
    let mut matches = release
        .assets
        .iter()
        .filter(|asset| asset.name == name && asset.state != "starter");
    let Some(asset) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err("UpdateManifest: ambiguous package asset".into());
    }
    validate_asset(asset, &release.tag_name, MAX_PACKAGE_BYTES)?;
    Ok(Some(asset))
}

fn metadata_order(name: &str, release: &Release, platform: Platform) -> Option<u32> {
    let platform = platform.key();
    if release.tag_name != "nightly" {
        let version = release.tag_name.strip_prefix('v')?;
        ReleaseVersion::parse(version)?;
        return (name == format!("Blazer-{version}-{platform}-update.json")).then_some(1);
    }
    let identity = name
        .strip_prefix("Blazer-nightly-")?
        .strip_suffix(&format!("-{platform}-update.json"))?;
    let (commit, sequence) = identity.split_once('-')?;
    if commit.len() != 12
        || !commit
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let parsed: u32 = sequence.parse().ok()?;
    (parsed > 0 && parsed <= i32::MAX as u32 && parsed.to_string() == sequence).then_some(parsed)
}

fn evaluate(
    release: &Release,
    manifest: Manifest,
    candidate: Candidate<'_>,
    installed: &Installed,
    platform: Platform,
) -> Result<CheckResult, String> {
    let identity = manifest_identity(&manifest, release)?;
    let platform = platform.key();
    if manifest.platform != platform {
        return Err("UpdateManifest: platform mismatch".into());
    }
    let stem = if identity.channel == ReleaseChannel::Nightly {
        format!(
            "Blazer-nightly-{}-{}-{platform}",
            &manifest.commit[..12],
            manifest.sequence
        )
    } else {
        format!("Blazer-{}-{platform}", manifest.version)
    };
    let asset = candidate.package;
    if candidate.metadata.name != format!("{stem}-update.json")
        || manifest.package.name != asset.name
    {
        return Err("UpdateManifest: build and asset names differ".into());
    }
    if asset.size != manifest.package.size
        || asset.digest.as_deref() != Some(&format!("sha256:{}", manifest.package.sha256))
    {
        return Err("UpdateManifest: package digest or size differs from GitHub".into());
    }
    if !identity.is_update_for(
        installed.version,
        installed.channel,
        installed.build.as_ref(),
    ) {
        return Ok(CheckResult::Current);
    }
    let display = if identity.channel == ReleaseChannel::Nightly {
        format!("{} · Nightly {}", manifest.version, manifest.sequence)
    } else {
        format!("{} · Stable", manifest.version)
    };
    Ok(CheckResult::Available(ReleaseAsset {
        version: display,
        release_url: format!("{REPOSITORY}/releases/tag/{}", release.tag_name),
        notes: release_notes(notes_for_build(release, &manifest)),
        name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256: manifest.package.sha256,
    }))
}

fn notes_for_build<'a>(release: &'a Release, manifest: &Manifest) -> Option<&'a str> {
    let body = release.body.as_deref()?;
    if release.tag_name == "nightly" {
        let heading = format!(
            "Установщик Blazer {} Nightly {} из ветки main. Коммит {},",
            manifest.version, manifest.sequence, manifest.commit
        );
        return body.starts_with(&heading).then_some(body);
    }
    Some(body)
}

fn release_notes(body: Option<&str>) -> Arc<str> {
    let text = body.unwrap_or_default();
    let limited = &text[..text.floor_char_boundary(MAX_RELEASE_NOTES_BYTES)];
    let cleaned: String = limited
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect();
    Arc::from(cleaned.trim())
}

fn manifest_identity(manifest: &Manifest, release: &Release) -> Result<ReleaseIdentity, String> {
    let channel = match manifest.channel.as_str() {
        "nightly" if release.prerelease && release.tag_name == "nightly" => ReleaseChannel::Nightly,
        "stable" if !release.prerelease && release.tag_name == format!("v{}", manifest.version) => {
            ReleaseChannel::Stable
        }
        _ => return Err("UpdateManifest: channel mismatch".into()),
    };
    if manifest.schema != 2 {
        return Err("UpdateManifest: unsupported schema".into());
    }
    Ok(ReleaseIdentity {
        version: ReleaseVersion::parse(&manifest.version)
            .ok_or("UpdateManifest: invalid X.Y version")?,
        channel,
        build: BuildIdentity::parse(&manifest.commit, manifest.sequence)
            .ok_or("UpdateManifest: invalid build identity")?,
    })
}

fn verify_metadata(asset: &Asset, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != asset.size
        || asset.digest.as_deref() != Some(&format!("sha256:{:x}", Sha256::digest(bytes)))
    {
        return Err("UpdateManifest: SHA-256 or size mismatch".into());
    }
    Ok(())
}

fn validate_asset(asset: &Asset, tag: &str, maximum: u64) -> Result<(), String> {
    if asset.state != "uploaded" {
        return Err("UpdateAsset: unknown upload state".into());
    }
    let expected_url = format!("{REPOSITORY}/releases/download/{tag}/{}", asset.name);
    let digest = asset
        .digest
        .as_deref()
        .and_then(|value| value.strip_prefix("sha256:"));
    if asset.browser_download_url != expected_url
        || asset.size == 0
        || asset.size > maximum
        || !digest.is_some_and(valid_sha256)
    {
        return Err("UpdateAsset: invalid repository URL, size or digest".into());
    }
    Ok(())
}

pub fn valid_sha256(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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

fn asset_response(url: &str, timeout: Duration) -> Result<Response, String> {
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

fn read_response(response: Response, limit: u64) -> Result<Vec<u8>, String> {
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

    fn fixture(preview: bool) -> (Release, Manifest, Installed) {
        let channel = if preview { "nightly" } else { "stable" };
        let stem = if preview {
            format!("Blazer-nightly-{}-11-windows-x86_64", "b".repeat(12))
        } else {
            "Blazer-0.1-windows-x86_64".into()
        };
        let tag = if preview { "nightly" } else { "v0.1" };
        let name = format!("{stem}-setup.exe");
        let digest = "a".repeat(64);
        let commit = "b".repeat(40);
        let release = Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: preview,
            body: preview.then(|| {
                format!(
                    "Установщик Blazer 0.1 Nightly 11 из ветки main. Коммит {commit},\r\n\r\n- Improved updating"
                )
            }),
            assets: vec![
                uploaded_asset(tag, name.clone(), &digest),
                uploaded_asset(tag, format!("{stem}-update.json"), &digest),
            ],
        };
        let manifest = Manifest {
            schema: 2,
            version: "0.1".into(),
            channel: channel.into(),
            sequence: 11,
            commit,
            platform: "windows-x86_64".into(),
            package: Package {
                name,
                size: 100,
                sha256: digest,
            },
        };
        let installed = Installed {
            version: ReleaseVersion::parse("0.1").unwrap(),
            channel: ReleaseChannel::Nightly,
            build: BuildIdentity::parse(&"a".repeat(40), 10),
        };
        (release, manifest, installed)
    }

    fn uploaded_asset(tag: &str, name: String, digest: &str) -> Asset {
        Asset {
            state: "uploaded".into(),
            size: 100,
            browser_download_url: format!("{REPOSITORY}/releases/download/{tag}/{name}"),
            digest: Some(format!("sha256:{digest}")),
            name,
        }
    }

    fn evaluate_fixture(
        release: &Release,
        manifest: Manifest,
        installed: &Installed,
    ) -> Result<CheckResult, String> {
        let channel = if manifest.channel == "nightly" {
            ReleaseChannel::Nightly
        } else {
            ReleaseChannel::Stable
        };
        let candidate =
            windows_candidate(release, channel)?.ok_or("test fixture missing assets")?;
        evaluate(
            release,
            manifest,
            candidate,
            installed,
            Platform::WindowsX86_64,
        )
    }

    fn windows_candidate(
        release: &Release,
        channel: ReleaseChannel,
    ) -> Result<Option<Candidate<'_>>, String> {
        select_candidate(release, channel, Platform::WindowsX86_64)
    }

    #[test]
    fn mixed_release_selects_only_the_requested_platform() {
        let (mut release, mut manifest, installed) = fixture(true);
        let linux = manifest
            .package
            .name
            .replace("-windows-x86_64-setup.exe", "-linux-x86_64.bin");
        let apk = linux.replace("-linux-x86_64.bin", "-android.apk");
        for (payload, suffix) in [(&linux, ".bin"), (&apk, ".apk")] {
            let stem = payload.strip_suffix(suffix).unwrap();
            release.assets.extend([
                uploaded_asset("nightly", payload.to_string(), &manifest.package.sha256),
                uploaded_asset(
                    "nightly",
                    format!("{stem}-update.json"),
                    &manifest.package.sha256,
                ),
            ]);
        }
        let channel = ReleaseChannel::Nightly;
        let selected = windows_candidate(&release, channel).unwrap().unwrap();
        assert_eq!(selected.package.name, manifest.package.name);
        let selected = select_candidate(&release, channel, Platform::LinuxX86_64)
            .unwrap()
            .unwrap();
        assert_eq!(selected.package.name, linux);
        assert_eq!(
            evaluate(
                &release,
                fixture(true).1,
                selected,
                &installed,
                Platform::LinuxX86_64
            )
            .err()
            .as_deref(),
            Some("UpdateManifest: platform mismatch")
        );
        manifest.platform = "linux-x86_64".into();
        manifest.package.name = linux.clone();
        let selected = select_candidate(&release, channel, Platform::LinuxX86_64)
            .unwrap()
            .unwrap();
        let CheckResult::Available(update) = evaluate(
            &release,
            manifest,
            selected,
            &installed,
            Platform::LinuxX86_64,
        )
        .unwrap() else {
            panic!("expected Linux Nightly update");
        };
        assert_eq!(update.name, linux);
    }

    fn nightly_assets(short_commit: char, sequence: u32) -> [Asset; 2] {
        let commit: String = std::iter::repeat_n(short_commit, 12).collect();
        let stem = format!("Blazer-nightly-{commit}-{sequence}-windows-x86_64");
        let digest = "c".repeat(64);
        [
            uploaded_asset("nightly", format!("{stem}-setup.exe"), &digest),
            uploaded_asset("nightly", format!("{stem}-update.json"), &digest),
        ]
    }

    fn mark_starter(asset: &mut Asset) {
        asset.state = "starter".into();
        asset.size = 0;
        asset.digest = None;
    }

    #[test]
    fn nightly_keeps_previous_complete_pair_until_successor_is_uploaded() {
        let (mut release, manifest, installed) = fixture(true);
        let [setup, metadata] = nightly_assets('c', 12);
        release.assets.push(metadata);
        let channel = ReleaseChannel::Nightly;
        assert_eq!(
            windows_candidate(&release, channel)
                .unwrap()
                .unwrap()
                .package
                .name,
            manifest.package.name
        );
        release.assets.insert(0, setup);
        mark_starter(&mut release.assets[0]);
        assert_eq!(
            windows_candidate(&release, channel)
                .unwrap()
                .unwrap()
                .package
                .name,
            manifest.package.name
        );
        let [setup, mut metadata] = nightly_assets('c', 12);
        release.assets[0] = setup;
        mark_starter(&mut metadata);
        *release.assets.last_mut().unwrap() = metadata;
        let mut installed = installed;
        installed.build = BuildIdentity::parse(&manifest.commit, manifest.sequence);
        assert!(matches!(
            evaluate_fixture(&release, manifest, &installed),
            Ok(CheckResult::Current)
        ));

        let [_, metadata] = nightly_assets('c', 12);
        *release.assets.last_mut().unwrap() = metadata;
        release.assets.reverse();
        let selected = windows_candidate(&release, channel).unwrap().unwrap();
        assert!(selected.package.name.contains("-12-windows-"));
        assert!(selected.metadata.name.contains("-12-windows-"));
    }

    #[test]
    fn nightly_rejects_conflicting_uploaded_pairs() {
        for same_sequence_commit in ['b', 'c'] {
            let (mut release, _, _) = fixture(true);
            let [_, duplicate] = nightly_assets(same_sequence_commit, 11);
            release.assets.push(duplicate);
            assert!(windows_candidate(&release, ReleaseChannel::Nightly).is_err());
        }
        let (mut release, _, _) = fixture(true);
        let [duplicate, mut starter] = nightly_assets('b', 11);
        mark_starter(&mut starter);
        release.assets.push(starter);
        assert!(
            windows_candidate(&release, ReleaseChannel::Nightly)
                .unwrap()
                .is_some()
        );
        release.assets.push(duplicate);
        assert!(windows_candidate(&release, ReleaseChannel::Nightly).is_err());
    }

    #[test]
    fn nightly_does_not_fall_back_from_invalid_uploaded_metadata() {
        let (mut release, _, _) = fixture(true);
        let [setup, mut metadata] = nightly_assets('c', 12);
        metadata.digest = None;
        release.assets.extend([setup, metadata]);
        assert!(windows_candidate(&release, ReleaseChannel::Nightly).is_err());
    }

    #[test]
    fn nightly_notes_match_the_selected_full_commit_and_sequence() {
        let (mut release, manifest, installed) = fixture(true);
        let other_commit = format!("{}{}", &manifest.commit[..12], "c".repeat(28));
        release.body = Some(format!(
            "Установщик Blazer 0.1 Nightly 11 из ветки main. Коммит {other_commit}, другое описание."
        ));
        let CheckResult::Available(update) =
            evaluate_fixture(&release, manifest, &installed).unwrap()
        else {
            panic!("expected nightly update");
        };
        assert!(update.notes.is_empty());
    }

    #[test]
    fn same_version_nightly_update_requires_same_channel_and_new_commit() {
        let (release, manifest, installed) = fixture(true);
        let CheckResult::Available(preview) =
            evaluate_fixture(&release, manifest, &installed).unwrap()
        else {
            panic!("expected nightly update");
        };
        assert!(preview.notes.ends_with(",\n\n- Improved updating"));
        let (release, manifest, installed) = fixture(false);
        assert!(matches!(
            evaluate_fixture(&release, manifest, &installed),
            Ok(CheckResult::Current)
        ));
        let (release, manifest, mut installed) = fixture(true);
        installed.channel = ReleaseChannel::Stable;
        assert!(matches!(
            evaluate_fixture(&release, manifest, &installed),
            Ok(CheckResult::Current)
        ));
    }

    #[test]
    fn unstamped_portable_client_can_discover_a_newer_stable_release() {
        let (release, manifest, _) = fixture(false);
        let portable = Installed {
            version: ReleaseVersion::parse("0.0").unwrap(),
            channel: ReleaseChannel::Stable,
            build: None,
        };
        let CheckResult::Available(stable) =
            evaluate_fixture(&release, manifest, &portable).unwrap()
        else {
            panic!("expected stable update");
        };
        assert_eq!(stable.version, "0.1 · Stable");
        assert!(stable.notes.is_empty());
    }

    #[test]
    fn release_body_is_optional_and_notes_are_bounded_at_a_utf8_boundary() {
        let input = r#"{"tag_name":"v0.1","draft":false,"prerelease":false,"assets":[]}"#;
        let release: Release = serde_json::from_str(input).unwrap();
        assert!(release_notes(release.body.as_deref()).is_empty());

        let prefix = "x".repeat(MAX_RELEASE_NOTES_BYTES - 2);
        let input = serde_json::json!({
            "tag_name": "v0.1",
            "draft": false,
            "prerelease": false,
            "assets": [],
            "body": format!("\0{prefix}Ж")
        });
        let release: Release = serde_json::from_value(input).unwrap();
        assert_eq!(&*release_notes(release.body.as_deref()), prefix);
    }

    #[test]
    fn manifest_cannot_substitute_setup_identity_repository_or_source() {
        let (mut release, manifest, installed) = fixture(true);
        release.assets[0].browser_download_url = "https://example.invalid/setup.exe".into();
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
        let (release, mut manifest, installed) = fixture(true);
        manifest.package.sha256 = "c".repeat(64);
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
        let (release, mut manifest, installed) = fixture(true);
        manifest.commit = "B".repeat(40);
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
        let (mut release, manifest, installed) = fixture(true);
        release.tag_name = "v0.1".into();
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
        let (release, mut manifest, installed) = fixture(true);
        manifest.package.name = "../setup.exe".into();
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
        let (release, mut manifest, installed) = fixture(true);
        manifest.package.size += 1;
        assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    }

    #[test]
    fn metadata_digest_and_network_destinations_fail_closed() {
        let asset = Asset {
            name: String::new(),
            state: "uploaded".into(),
            browser_download_url: String::new(),
            size: 2,
            digest: Some(format!("sha256:{:x}", Sha256::digest(b"{}"))),
        };
        assert!(verify_metadata(&asset, b"{}").is_ok());
        assert!(verify_metadata(&asset, b"[]").is_err());
        assert!(
            feed_endpoint("https://api.github.com/repos/KobaProduction/Blazer/releases/latest")
                .is_some()
        );
        assert!(feed_endpoint("https://private@example.invalid/feed").is_none());
        assert!(!allowed_redirect(
            &Url::parse("https://github.com.example.invalid/setup.exe").unwrap()
        ));
    }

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
    fn feed_ignores_other_channel_and_rejects_malformed_release() {
        let (nightly, _, _) = fixture(true);
        let (mut stable, _, _) = fixture(false);
        assert!(matches!(
            windows_candidate(&nightly, ReleaseChannel::Stable),
            Ok(None)
        ));
        assert!(matches!(
            windows_candidate(&stable, ReleaseChannel::Nightly),
            Ok(None)
        ));

        stable.prerelease = true;
        assert!(windows_candidate(&stable, ReleaseChannel::Nightly).is_err());
    }
}
