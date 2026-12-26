//! Shared schema 3 and GitHub release metadata verification.

use std::sync::Arc;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use vpn_application::updates::nightly_version_label;

pub use vpn_application::updates::{
    BuildIdentity, ReleaseChannel, ReleaseIdentity, ReleaseVersion,
};

pub(super) const REPOSITORY: &str = "https://github.com/KobaProduction/Blazer";
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
const RELEASE_MANIFEST_NAME: &str = "release-manifest.json";
pub const MAX_LISTING_BYTES: u64 = 512 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
pub const ANDROID_MAX_VERSION_CODE: u32 = 2_100_000_000;
const MAX_RELEASE_NOTES_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    WindowsX86_64,
    LinuxX86_64,
    LinuxX86_64Rpm,
    Android,
}

impl Platform {
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "windows-x86_64",
            Self::LinuxX86_64 => "linux-x86_64",
            Self::LinuxX86_64Rpm => "linux-x86_64-rpm",
            Self::Android => "android",
        }
    }

    pub(super) fn filename_target(self) -> &'static str {
        match self {
            Self::LinuxX86_64Rpm => Self::LinuxX86_64.key(),
            _ => self.key(),
        }
    }

    pub(super) const fn package_suffix(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "-setup.exe",
            Self::LinuxX86_64 => ".deb",
            Self::LinuxX86_64Rpm => ".rpm",
            Self::Android => ".apk",
        }
    }
}

#[derive(Deserialize)]
pub struct ReleaseListing {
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    version: String,
    channel: String,
    sequence: u32,
    commit: String,
    packages: Packages,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packages {
    #[serde(
        rename = "windows-x86_64",
        default,
        deserialize_with = "present_package"
    )]
    windows: Option<Package>,
    #[serde(rename = "linux-x86_64", default, deserialize_with = "present_package")]
    linux: Option<Package>,
    #[serde(
        rename = "linux-x86_64-rpm",
        default,
        deserialize_with = "present_package"
    )]
    linux_rpm: Option<Package>,
    #[serde(default, deserialize_with = "present_package")]
    android: Option<AndroidPackage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AndroidPackage {
    name: String,
    size: u64,
    sha256: String,
    version_code: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
}

fn present_package<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

struct PackageRef<'a> {
    name: &'a str,
    size: u64,
    sha256: &'a str,
    version_code: Option<u32>,
}

impl Packages {
    fn android_package(&self) -> Option<PackageRef<'_>> {
        let apk = self.android.as_ref()?;
        Some(PackageRef {
            name: &apk.name,
            size: apk.size,
            sha256: &apk.sha256,
            version_code: Some(apk.version_code),
        })
    }
    fn get(&self, platform: Platform) -> Option<PackageRef<'_>> {
        let desktop = match platform {
            Platform::WindowsX86_64 => &self.windows,
            Platform::LinuxX86_64 => &self.linux,
            Platform::LinuxX86_64Rpm => &self.linux_rpm,
            Platform::Android => return self.android_package(),
        };
        let package = desktop.as_ref()?;
        Some(PackageRef {
            name: &package.name,
            size: package.size,
            sha256: &package.sha256,
            version_code: None,
        })
    }

    fn revision(
        &self,
        manifest: &Manifest,
        identity: &ReleaseIdentity,
    ) -> Result<Option<u32>, String> {
        let mut revision = None;
        for platform in [
            Platform::WindowsX86_64,
            Platform::LinuxX86_64,
            Platform::LinuxX86_64Rpm,
            Platform::Android,
        ] {
            let Some(package) = self.get(platform) else {
                continue;
            };
            validate_package(&package, identity.version)?;
            let candidate = package_revision(manifest, package.name, platform, identity.channel)?;
            if revision.is_some() && candidate != revision {
                return Err("UpdateManifest: package revisions differ".into());
            }
            revision = candidate;
        }
        Ok(revision)
    }
}

fn validate_package(package: &PackageRef<'_>, version: ReleaseVersion) -> Result<(), String> {
    if package
        .version_code
        .is_some_and(|code| code == 0 || code > ANDROID_MAX_VERSION_CODE || !version.fits_android())
        || package.size == 0
        || package.size > MAX_PACKAGE_BYTES
        || !valid_sha256(package.sha256)
    {
        return Err("UpdateManifest: invalid package metadata".into());
    }
    Ok(())
}

pub struct VerifiedRelease {
    pub identity: ReleaseIdentity,
    pub revision: Option<u32>,
    pub version_code: Option<u32>,
    pub display: String,
    pub release_url: String,
    pub notes: Arc<str>,
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: String,
}

impl ReleaseListing {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_LISTING_BYTES {
            return Err("UpdateFeed: listing exceeds the size limit".into());
        }
        serde_json::from_slice(bytes).map_err(|_| "UpdateFeed: invalid release JSON".into())
    }

    pub fn manifest_url(&self, channel: ReleaseChannel) -> Result<Option<&str>, String> {
        Ok(select_metadata(self, channel)?.map(|asset| asset.browser_download_url.as_str()))
    }

    pub fn verify(
        &self,
        channel: ReleaseChannel,
        bytes: &[u8],
        platform: Platform,
    ) -> Result<Option<VerifiedRelease>, String> {
        let Some(asset) = select_metadata(self, channel)? else {
            return Ok(None);
        };
        verify_metadata(asset, bytes)?;
        let manifest = serde_json::from_slice(bytes).map_err(|_| "UpdateManifest: invalid JSON")?;
        self.verify_manifest(manifest, platform)
    }

    fn release_label(identity: &ReleaseIdentity, revision: Option<u32>) -> String {
        revision.map_or_else(
            || format!("{} · Stable", identity.version),
            |number| nightly_version_label(&identity.version.to_string(), number),
        )
    }
    fn verify_manifest(
        &self,
        manifest: Manifest,
        platform: Platform,
    ) -> Result<Option<VerifiedRelease>, String> {
        let identity = manifest_identity(&manifest, self)?;
        let revision = manifest.packages.revision(&manifest, &identity)?;
        let Some(package) = manifest.packages.get(platform) else {
            return Ok(None);
        };
        let asset = matching_package(self, &package)?;
        let display = Self::release_label(&identity, revision);
        let notes = notes_for_build(self, &display, &identity.build.commit, revision);
        Ok(Some(VerifiedRelease {
            identity,
            revision,
            version_code: package.version_code,
            display,
            release_url: format!("{REPOSITORY}/releases/tag/{}", self.tag_name),
            notes: release_notes(notes),
            name: asset.name.clone(),
            download_url: asset.browser_download_url.clone(),
            size: asset.size,
            sha256: package.sha256.to_owned(),
        }))
    }
}

fn release_channel(release: &ReleaseListing) -> Result<ReleaseChannel, String> {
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

fn select_metadata(
    release: &ReleaseListing,
    channel: ReleaseChannel,
) -> Result<Option<&Asset>, String> {
    if release_channel(release)? != channel {
        return Ok(None);
    }
    named_asset(release, RELEASE_MANIFEST_NAME, MAX_MANIFEST_BYTES)
}

fn named_asset<'a>(
    release: &'a ReleaseListing,
    name: &str,
    limit: u64,
) -> Result<Option<&'a Asset>, String> {
    let mut assets = release
        .assets
        .iter()
        .filter(|asset| asset.name == name && asset.state != "starter");
    let Some(asset) = assets.next() else {
        return Ok(None);
    };
    if assets.next().is_some() {
        return Err("UpdateFeed: duplicate release asset".into());
    }
    validate_asset(asset, &release.tag_name, limit)?;
    Ok(Some(asset))
}

fn package_revision(
    manifest: &Manifest,
    name: &str,
    platform: Platform,
    channel: ReleaseChannel,
) -> Result<Option<u32>, String> {
    let suffix = format!(
        "-{}{}",
        platform.filename_target(),
        platform.package_suffix()
    );
    let invalid_name = "UpdateManifest: build and asset names differ";
    if channel == ReleaseChannel::Stable {
        return (name == format!("Blazer-{}{suffix}", manifest.version))
            .then_some(None)
            .ok_or_else(|| invalid_name.into());
    }
    let prefix = format!("Blazer-nightly-{}.", manifest.version);
    name.strip_prefix(&prefix)
        .and_then(|name| name.strip_suffix(&suffix))
        .and_then(|revision| {
            let number: u32 = revision.parse().ok()?;
            (number > 0 && number <= manifest.sequence && revision == number.to_string())
                .then_some(Some(number))
        })
        .ok_or_else(|| invalid_name.into())
}

fn matching_package<'a>(
    release: &'a ReleaseListing,
    package: &PackageRef<'_>,
) -> Result<&'a Asset, String> {
    let asset = named_asset(release, package.name, MAX_PACKAGE_BYTES)?
        .ok_or("UpdateManifest: matching package is absent")?;
    if asset.size != package.size
        || asset.digest.as_deref() != Some(&format!("sha256:{}", package.sha256))
    {
        return Err("UpdateManifest: package digest or size differs from GitHub".into());
    }
    Ok(asset)
}

fn notes_for_build<'a>(
    release: &'a ReleaseListing,
    display: &str,
    commit: &str,
    revision: Option<u32>,
) -> Option<&'a str> {
    let body = release.body.as_deref()?;
    if revision.is_some() {
        let heading = format!("Установщик Blazer {display} из ветки main. Коммит {commit},");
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

fn manifest_identity(
    manifest: &Manifest,
    release: &ReleaseListing,
) -> Result<ReleaseIdentity, String> {
    let channel = match manifest.channel.as_str() {
        "nightly" if release.prerelease && release.tag_name == "nightly" => ReleaseChannel::Nightly,
        "stable" if !release.prerelease && release.tag_name == format!("v{}", manifest.version) => {
            ReleaseChannel::Stable
        }
        _ => return Err("UpdateManifest: channel mismatch".into()),
    };
    if manifest.schema != 3 {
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

#[cfg(test)]
mod tests;
