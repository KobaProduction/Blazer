//! Catalog and cache for the explicitly approved, unprivileged Windows proxy cores.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use vpn_application::updates::ReleaseChannel;

use crate::app_updates::{asset_response, read_response, valid_sha256};
use crate::client_engine::TrustedEngineSpec;

const PINS: &str = include_str!("../../scripts/blazecore-release-pins.json");
const ASSET: &str = "blazecore-x86_64-pc-windows-msvc.tar.gz";
const DOWNLOAD_ROOT: &str = "https://github.com/ArthurKoba/BlazeCore/releases/download";
const MAX_COMPRESSED: u64 = 128 * 1024 * 1024;
const MAX_EXTRACTED: u64 = 192 * 1024 * 1024;
const EXECUTABLE: &str = "blazecore.exe";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    #[serde(rename = "windows-x86_64")]
    windows: DesktopPins,
    #[serde(rename = "linux-x86_64")]
    linux: DesktopPins,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopPins {
    #[serde(deserialize_with = "present_pin")]
    stable: Option<Pin>,
    #[serde(deserialize_with = "present_pin")]
    nightly: Option<Pin>,
}

fn present_pin<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<Pin>, D::Error> {
    Option::deserialize(input)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
    tag: String,
    commit: String,
    version: String,
    archive_sha256: String,
    executable_sha256: String,
    proxy_contract: u32,
}

impl Pin {
    fn valid(&self, channel: ReleaseChannel) -> bool {
        self.valid_tag(channel)
            && self.commit.len() == 40
            && self.commit.bytes().all(is_lower_hex)
            && valid_sha256(&self.archive_sha256)
            && valid_sha256(&self.executable_sha256)
            && self.proxy_contract == 1
    }

    fn valid_tag(&self, channel: ReleaseChannel) -> bool {
        let prefix = match channel {
            ReleaseChannel::Stable => "stable-",
            ReleaseChannel::Nightly => "nightly-",
        };
        self.tag.strip_prefix(prefix) == Some(self.version.as_str())
            && numeric_version(&self.version)
    }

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
    parts.clone().count() == 3
        && parts.all(|part| {
            part.parse::<u32>()
                .is_ok_and(|number| number.to_string() == part)
        })
        && !value.ends_with(".0")
}

fn pin(channel: ReleaseChannel) -> Result<Pin, &'static str> {
    let catalog: Catalog = serde_json::from_str(PINS).map_err(|_| "CoreCatalog: invalid JSON")?;
    if catalog.schema != 1
        || [&catalog.windows, &catalog.linux].into_iter().any(|pins| {
            pins.stable
                .as_ref()
                .is_some_and(|pin| !pin.valid(ReleaseChannel::Stable))
                || pins
                    .nightly
                    .as_ref()
                    .is_some_and(|pin| !pin.valid(ReleaseChannel::Nightly))
        })
    {
        return Err("CoreCatalog: invalid release pins");
    }
    match channel {
        ReleaseChannel::Stable => catalog.windows.stable,
        ReleaseChannel::Nightly => catalog.windows.nightly,
    }
    .ok_or("CoreCatalog: no approved release for this channel")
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
    const REQUIRED: [&str; 4] = [
        EXECUTABLE,
        "LICENSE",
        "THIRD_PARTY_NOTICES.md",
        "licenses/dependencies.txt",
    ];
    let mut archive = tar::Archive::new(GzDecoder::new(bytes).take(MAX_EXTRACTED));
    let mut present = [false; REQUIRED.len()];
    let mut executable = Vec::new();
    for entry in archive.entries().map_err(archive_error)? {
        let mut entry = entry.map_err(archive_error)?;
        let path = entry.path().map_err(archive_error)?;
        let path = path.strip_prefix(".").unwrap_or(&path);
        let Some(index) = REQUIRED.iter().position(|name| path == Path::new(name)) else {
            continue;
        };
        if !entry.header().entry_type().is_file()
            || present[index]
            || entry.size() == 0
            || entry.size() > MAX_COMPRESSED
        {
            return Err("CoreArchive: invalid or duplicate required entry".into());
        }
        present[index] = true;
        if index == 0 {
            entry.read_to_end(&mut executable).map_err(archive_error)?;
        }
    }
    if !present.into_iter().all(|found| found) {
        return Err("CoreArchive: executable or required notices are missing".into());
    }
    Ok(executable)
}

fn archive_error(error: std::io::Error) -> String {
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
    use flate2::{Compression, write::GzEncoder};

    #[test]
    fn both_channels_resolve_to_numbered_releases() {
        for channel in [ReleaseChannel::Stable, ReleaseChannel::Nightly] {
            let version = approved_version(channel).expect("approved release");
            assert!(numeric_version(&version));
        }
    }

    fn bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(name, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o644);
            header.set_size(bytes.len() as u64);
            header.set_cksum();
            archive.append_data(&mut header, name, bytes).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn requires_notices_and_rejects_duplicate_binary() {
        let entries: [(&str, &[u8]); 4] = [
            ("blazecore.exe", b"fixture"),
            ("LICENSE", b"MIT"),
            ("THIRD_PARTY_NOTICES.md", b"notice"),
            ("licenses/dependencies.txt", b"dependencies"),
        ];
        let bytes = bundle(&entries);
        assert_eq!(extract_engine(&bytes).unwrap(), b"fixture");
        assert!(verify_digest(&bytes, &"a".repeat(64)).is_err());
        assert!(extract_engine(&bundle(&entries[..3])).is_err());
        assert!(extract_engine(&bundle(&[entries[0], entries[0]])).is_err());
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
