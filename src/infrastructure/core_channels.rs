//! Catalog and cache for the explicitly approved, unprivileged Windows proxy cores.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use vpn_application::updates::ReleaseChannel;

use crate::app_updates::{asset_response, read_response, valid_sha256};
use crate::client_engine::TrustedEngineSpec;

const PINS: &str = include_str!("../../scripts/blazecore-release-pins.json");
const ASSET: &str = "blazecore-windows-amd64.zip";
const DOWNLOAD_ROOT: &str = "https://github.com/KobaProduction/BlazeCore/releases/download";
const MAX_COMPRESSED: u64 = 128 * 1024 * 1024;
const MAX_EXTRACTED: u64 = 192 * 1024 * 1024;
const EXECUTABLE: &str = "blazecore.exe";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    channels: Channels,
    releases: std::collections::BTreeMap<String, Release>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Channels {
    stable: String,
    nightly: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    commit: String,
    proxy_contract: u32,
    #[serde(rename = "windows-x86_64")]
    windows: Digests,
    #[serde(rename = "linux-x86_64")]
    linux: Digests,
    #[serde(rename = "android-arm64")]
    android: Digests,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Digests {
    archive_sha256: String,
    executable_sha256: String,
}

impl Release {
    fn valid(&self) -> bool {
        self.commit.len() == 40
            && self.commit.bytes().all(is_lower_hex)
            && self.proxy_contract == 1
            && [&self.windows, &self.linux, &self.android]
                .iter()
                .all(|asset| {
                    valid_sha256(&asset.archive_sha256) && valid_sha256(&asset.executable_sha256)
                })
    }
}

struct Pin {
    tag: String,
    version: String,
    archive_sha256: String,
    executable_sha256: String,
}

impl Pin {
    fn specification(&self, path: PathBuf) -> TrustedEngineSpec {
        TrustedEngineSpec {
            source_path: path,
            expected_sha256: self.executable_sha256.clone(),
            expected_version: self.version.clone(),
        }
    }
}

fn is_lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn numeric_version(value: &str) -> bool {
    let mut parts = value.split('.');
    parts.clone().count() == 2
        && parts.all(|part| {
            part.parse::<u32>()
                .is_ok_and(|number| number.to_string() == part)
        })
        && !value.ends_with(".0")
}

fn release_version(tag: &str) -> Result<String, &'static str> {
    Ok(tag
        .strip_prefix('v')
        .filter(|v| numeric_version(v))
        .ok_or("CoreCatalog: invalid release tag")?
        .to_owned())
}
fn pin(channel: ReleaseChannel) -> Result<Pin, &'static str> {
    let mut catalog: Catalog =
        serde_json::from_str(PINS).map_err(|_| "CoreCatalog: invalid JSON")?;
    let tag = match channel {
        ReleaseChannel::Stable => catalog.channels.stable,
        ReleaseChannel::Nightly => catalog.channels.nightly,
    };
    let version = release_version(&tag)?;
    let release = catalog
        .releases
        .remove(&tag)
        .filter(|release| catalog.schema == 2 && release.valid())
        .ok_or("CoreCatalog: invalid release pins")?;
    Ok(Pin {
        tag,
        version,
        archive_sha256: release.windows.archive_sha256,
        executable_sha256: release.windows.executable_sha256,
    })
}

#[cfg(test)]
pub(crate) fn test_engine_spec(path: &Path) -> TrustedEngineSpec {
    let channel = match std::env::var("BLAZER_TEST_BLAZECORE_CHANNEL") {
        Ok(value) => ReleaseChannel::parse(&value).expect("unknown BlazeCore test channel"),
        Err(std::env::VarError::NotPresent) => ReleaseChannel::Nightly,
        Err(error) => panic!("invalid BlazeCore test channel: {error}"),
    };
    pin(channel)
        .expect("approved BlazeCore test release")
        .specification(path.to_owned())
}

fn channel_name(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Stable => "stable",
        ReleaseChannel::Nightly => "nightly",
    }
}

pub fn approved_version(channel: ReleaseChannel) -> Option<String> {
    pin(channel).ok().map(|value| value.version)
}

pub fn download_present(data: &Path, channel: ReleaseChannel) -> bool {
    let directory = slot(data, channel);
    directory.join(ASSET).is_file() && directory.join(EXECUTABLE).is_file()
}

pub fn preference(data: &Path) -> Option<ReleaseChannel> {
    selected_pin(data).map(|(channel, _)| channel)
}

fn read_preference(data: &Path) -> Option<(ReleaseChannel, String)> {
    let file = fs::File::open(data.join("preferred-core-channel")).ok()?;
    let mut choice = String::new();
    file.take(80).read_to_string(&mut choice).ok()?;
    let (channel, digest) = choice.split_once(':')?;
    let channel = match channel {
        "stable" => ReleaseChannel::Stable,
        "nightly" => ReleaseChannel::Nightly,
        _ => return None,
    };
    valid_sha256(digest).then_some((channel, digest.to_owned()))
}

fn selected_pin(data: &Path) -> Option<(ReleaseChannel, Pin)> {
    let (channel, digest) = read_preference(data)?;
    let pin = pin(channel).ok()?;
    (pin.archive_sha256 == digest && slot(data, channel).join(EXECUTABLE).is_file())
        .then_some((channel, pin))
}

pub fn selected_proxy(data: &Path) -> Option<TrustedEngineSpec> {
    let (channel, pin) = selected_pin(data)?;
    let executable = slot(data, channel).join(EXECUTABLE);
    Some(pin.specification(executable))
}

pub fn select(data: &Path, channel: Option<ReleaseChannel>) -> Result<(), String> {
    fs::create_dir_all(data).map_err(|error| error.to_string())?;
    let value = if let Some(channel) = channel {
        let pin = pin(channel)?;
        install(data, channel, &pin)?;
        format!("{}:{}", channel_name(channel), pin.archive_sha256)
    } else {
        "bundled".to_owned()
    };
    write_atomic(data, "preferred-core-channel", value.as_bytes())
}

fn slot(data: &Path, channel: ReleaseChannel) -> PathBuf {
    data.join("cores").join(channel_name(channel))
}

fn install(data: &Path, channel: ReleaseChannel, pin: &Pin) -> Result<(), String> {
    let directory = slot(data, channel);
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let exe = directory.join(EXECUTABLE);
    let archive_path = directory.join(ASSET);
    if file_has_digest(&exe, &pin.executable_sha256)
        && file_has_digest(&archive_path, &pin.archive_sha256)
    {
        return Ok(());
    }
    let url = format!("{DOWNLOAD_ROOT}/{}/{ASSET}", pin.tag);
    let response = asset_response(&url, Duration::from_secs(120))?;
    let archive = read_response(response, MAX_COMPRESSED)?;
    verify_digest(&archive, &pin.archive_sha256)?;
    let executable = extract_engine(&archive)?;
    verify_digest(&executable, &pin.executable_sha256)?;
    write_atomic(&directory, ASSET, &archive)?;
    write_atomic(&directory, EXECUTABLE, &executable)
}

fn file_has_digest(path: &Path, expected: &str) -> bool {
    fn digest(path: &Path) -> Option<String> {
        let file = fs::File::open(path).ok()?;
        if file.metadata().ok()?.len() > MAX_COMPRESSED {
            return None;
        }
        let mut hasher = Sha256::new();
        std::io::copy(&mut file.take(MAX_COMPRESSED + 1), &mut hasher).ok()?;
        Some(format!("{:x}", hasher.finalize()))
    }
    digest(path).is_some_and(|actual| actual == expected)
}

fn verify_digest(bytes: &[u8], expected: &str) -> Result<(), String> {
    if format!("{:x}", Sha256::digest(bytes)) == expected {
        Ok(())
    } else {
        Err("CoreIntegrity: SHA-256 mismatch".into())
    }
}

fn extract_engine(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(archive_error)?;
    if archive.len() != 1 {
        return Err("CoreArchive: expected one executable".into());
    }
    let entry = archive.by_index(0).map_err(archive_error)?;
    let size = entry.size();
    if entry.name() != EXECUTABLE || !entry.is_file() || !(1..=MAX_EXTRACTED).contains(&size) {
        return Err("CoreArchive: invalid executable".into());
    }
    let mut executable = Vec::new();
    entry
        .take(size + 1)
        .read_to_end(&mut executable)
        .map_err(archive_error)?;
    if executable.len() as u64 != size {
        return Err("CoreArchive: incorrect executable size".into());
    }
    Ok(executable)
}

fn archive_error(error: impl std::fmt::Display) -> String {
    format!("CoreArchive: {error}")
}

fn write_atomic(directory: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let mut staging =
        tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    staging
        .write_all(bytes)
        .and_then(|()| staging.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    staging
        .persist(directory.join(name))
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    #[test]
    fn default_engine_matches_an_approved_windows_release() {
        use crate::client_engine::{
            APPROVED_ENGINE_REVISION, APPROVED_ENGINE_SHA256, APPROVED_ENGINE_VERSION,
        };

        let catalog: Catalog = serde_json::from_str(PINS).unwrap();
        let tag = format!("v{APPROVED_ENGINE_VERSION}");
        assert!([catalog.channels.stable, catalog.channels.nightly].contains(&tag));
        let release = &catalog.releases[&tag];
        assert_eq!(release.commit, APPROVED_ENGINE_REVISION);
        assert_eq!(
            release.windows.executable_sha256.to_ascii_uppercase(),
            APPROVED_ENGINE_SHA256
        );
    }

    #[test]
    fn both_channels_resolve_to_numbered_releases() {
        for channel in [ReleaseChannel::Stable, ReleaseChannel::Nightly] {
            let version = approved_version(channel).expect("approved release");
            assert!(numeric_version(&version));
        }
    }

    fn bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for &(name, bytes) in entries {
            archive
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    #[test]
    fn only_accepts_the_pinned_executable_layout() {
        let bytes = bundle(&[(EXECUTABLE, b"fixture")]);
        assert_eq!(extract_engine(&bytes).unwrap(), b"fixture");
        assert!(verify_digest(&bytes, &"a".repeat(64)).is_err());
        assert!(extract_engine(&bundle(&[(EXECUTABLE, b"")])).is_err());
        assert!(extract_engine(&bundle(&[("nested/blazecore.exe", b"x")])).is_err());
        assert!(extract_engine(&bundle(&[(EXECUTABLE, b"x"), ("extra", b"x")])).is_err());
        assert!(extract_engine(&bytes[..8]).is_err());
        assert!(!numeric_version("0.1.2"));
    }

    #[test]
    fn bundled_selection_replaces_the_preference_atomically() {
        let data = tempfile::tempdir().unwrap();
        let digest = "f".repeat(64);
        let stored = format!("nightly:{digest}");
        write_atomic(data.path(), "preferred-core-channel", stored.as_bytes()).unwrap();
        assert_eq!(
            read_preference(data.path()),
            Some((ReleaseChannel::Nightly, digest))
        );
        assert!(selected_proxy(data.path()).is_none());
        select(data.path(), None).unwrap();
        assert_eq!(read_preference(data.path()), None);
    }
}
