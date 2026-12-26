use super::*;

const RAW_LISTING: &[u8] = include_bytes!("fixtures/github-listing.json");
const RAW_MANIFEST: &str = include_str!("fixtures/release-manifest.json");

#[test]
fn raw_registry_selects_one_version_across_desktop_and_android() {
    let listing = ReleaseListing::parse(RAW_LISTING).unwrap();
    check_manifest_url(&listing);
    for (platform, extension, version_code) in [
        (Platform::WindowsX86_64, "-setup.exe", None),
        (Platform::LinuxX86_64, ".deb", None),
        (Platform::LinuxX86_64Rpm, ".rpm", None),
        (Platform::Android, ".apk", Some(1003)),
    ] {
        let release = listing
            .verify(ReleaseChannel::Nightly, RAW_MANIFEST.as_bytes(), platform)
            .unwrap()
            .unwrap();
        assert_eq!(release.display, "Nightly 0.1.2");
        assert_eq!(release.revision, Some(2));
        assert_eq!(release.identity.build.sequence, 11);
        assert_eq!(release.version_code, version_code);
        assert!(release.name.ends_with(extension));
    }
}

fn listing_for_manifest(manifest: &str) -> ReleaseListing {
    // Keep the listing otherwise identical while testing the independently verified manifest.
    let mut listing: serde_json::Value = serde_json::from_slice(RAW_LISTING).unwrap();
    let metadata = listing["assets"]
        .as_array_mut()
        .unwrap()
        .last_mut()
        .unwrap();
    metadata["size"] = manifest.len().into();
    metadata["digest"] = format!("sha256:{:x}", Sha256::digest(manifest.as_bytes())).into();
    let bytes = serde_json::to_vec(&listing).unwrap();
    ReleaseListing::parse(&bytes).unwrap()
}

#[test]
fn raw_registry_has_the_same_missing_and_invalid_target_policy() {
    for (platform, key) in [
        (Platform::WindowsX86_64, "windows-x86_64"),
        (Platform::Android, "android"),
    ] {
        check_missing_target(platform, key);
    }

    for invalid in [
        RAW_MANIFEST.replace("\"android\":", "\"unknown\":"),
        RAW_MANIFEST.replace("\"schema\": 3", "\"schema\": 3, \"schema\": 3"),
        RAW_MANIFEST.replace(
            "\"version_code\": 1003",
            "\"version_code\": 1003, \"version_code\": 1003",
        ),
        RAW_MANIFEST.replace("\"android\":", "\"android\": null, \"android\":"),
        RAW_MANIFEST.replace("0.1.2-android", "0.1.3-android"),
    ] {
        check_invalid_manifest(&invalid);
    }
}

#[test]
fn raw_listing_rejects_duplicate_release_and_asset_fields() {
    let listing = str::from_utf8(RAW_LISTING).unwrap();
    for invalid in [
        listing.replace("\"draft\": false", "\"draft\": false, \"draft\": false"),
        listing.replace(
            "\"state\": \"uploaded\"",
            "\"state\": \"uploaded\", \"state\": \"uploaded\"",
        ),
    ] {
        assert!(ReleaseListing::parse(invalid.as_bytes()).is_err());
    }
}

fn check_manifest_url(listing: &ReleaseListing) {
    assert_eq!(
        listing.manifest_url(ReleaseChannel::Nightly).unwrap(),
        Some(
            "https://github.com/KobaProduction/Blazer/releases/download/nightly/release-manifest.json"
        )
    );
}
fn check_missing_target(platform: Platform, key: &str) {
    let mut manifest: serde_json::Value = serde_json::from_str(RAW_MANIFEST).unwrap();
    manifest["packages"]
        .as_object_mut()
        .unwrap()
        .remove(key)
        .unwrap();
    let manifest = serde_json::to_string(&manifest).unwrap();
    let listing = listing_for_manifest(&manifest);
    assert!(
        listing
            .verify(ReleaseChannel::Nightly, manifest.as_bytes(), platform)
            .unwrap()
            .is_none()
    );
}
fn check_invalid_manifest(invalid: &str) {
    let listing = listing_for_manifest(invalid);
    for platform in [Platform::WindowsX86_64, Platform::Android] {
        assert!(
            listing
                .verify(ReleaseChannel::Nightly, invalid.as_bytes(), platform)
                .is_err()
        );
    }
}
fn fixture(preview: bool) -> (ReleaseListing, Manifest, ReleaseIdentity) {
    let channel = if preview { "nightly" } else { "stable" };
    let stem = if preview {
        "Blazer-nightly-0.1.2-windows-x86_64"
    } else {
        "Blazer-0.1-windows-x86_64"
    };
    let tag = if preview { "nightly" } else { "v0.1" };
    let name = format!("{stem}-setup.exe");
    let digest = "a".repeat(64);
    let commit = "b".repeat(40);
    let release = fixture_listing(tag, preview, &commit, &name, &digest);
    let manifest = fixture_manifest(channel, commit, name, digest);
    let installed = ReleaseIdentity {
        version: ReleaseVersion::parse("0.1").unwrap(),
        channel: ReleaseChannel::Nightly,
        build: BuildIdentity::parse(&"a".repeat(40), 10).unwrap(),
    };
    (release, manifest, installed)
}

fn fixture_listing(
    tag: &str,
    preview: bool,
    commit: &str,
    name: &str,
    digest: &str,
) -> ReleaseListing {
    ReleaseListing {
        tag_name: tag.into(),
        draft: false,
        prerelease: preview,
        body: preview.then(|| {
            format!(
                "Установщик Blazer Nightly 0.1.2 из ветки main. Коммит {commit},\r\n\r\n- Improved updating"
            )
        }),
        assets: vec![
            uploaded_asset(tag, name.into(), digest),
            uploaded_asset(tag, "release-manifest.json".into(), digest),
        ],
    }
}
fn fixture_manifest(channel: &str, commit: String, name: String, digest: String) -> Manifest {
    Manifest {
        schema: 3,
        version: "0.1".into(),
        channel: channel.into(),
        sequence: 11,
        commit,
        packages: Packages {
            windows: Some(Package {
                name,
                size: 100,
                sha256: digest,
            }),
            ..Packages::default()
        },
    }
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
    release: &ReleaseListing,
    manifest: Manifest,
    installed: &ReleaseIdentity,
) -> Result<Option<VerifiedRelease>, String> {
    Ok(release
        .verify_manifest(manifest, Platform::WindowsX86_64)?
        .filter(|next| {
            next.identity.is_update_for(
                installed.version,
                installed.channel,
                Some(&installed.build),
            )
        }))
}

fn manifest_candidate(
    release: &ReleaseListing,
    channel: ReleaseChannel,
) -> Result<Option<&Asset>, String> {
    select_metadata(release, channel)
}
#[test]
fn one_registry_selects_only_the_requested_platform() {
    let (mut release, mut manifest, _) = fixture(true);
    let name = "Blazer-nightly-0.1.2-linux-x86_64.deb".to_owned();
    let digest = "d".repeat(64);
    release
        .assets
        .push(uploaded_asset("nightly", name.clone(), &digest));
    manifest.packages.linux = Some(Package {
        name: name.clone(),
        size: 100,
        sha256: digest,
    });
    let result = release
        .verify_manifest(manifest, Platform::LinuxX86_64)
        .unwrap();
    assert!(matches!(result, Some(asset) if asset.name == name));
}

#[test]
fn nightly_ignores_staged_registries_and_rejects_duplicate_final_registry() {
    let (mut release, _, _) = fixture(true);
    let digest = "a".repeat(64);
    release.assets.push(uploaded_asset(
        "nightly",
        "release-manifest.json.pending".into(),
        &digest,
    ));
    assert_eq!(
        manifest_candidate(&release, ReleaseChannel::Nightly)
            .unwrap()
            .unwrap()
            .name,
        "release-manifest.json"
    );
    release.assets.push(uploaded_asset(
        "nightly",
        "release-manifest.json".into(),
        &digest,
    ));
    assert!(manifest_candidate(&release, ReleaseChannel::Nightly).is_err());
}
#[test]
fn nightly_notes_match_the_selected_full_commit_and_sequence() {
    let (mut release, manifest, installed) = fixture(true);
    let other_commit = format!("{}{}", &manifest.commit[..12], "c".repeat(28));
    release.body = Some(format!(
        "Установщик Blazer Nightly 0.1.2 из ветки main. Коммит {other_commit}, другое описание."
    ));
    let Some(update) = evaluate_fixture(&release, manifest, &installed).unwrap() else {
        panic!("expected nightly update");
    };
    assert!(update.notes.is_empty());
}

#[test]
fn same_version_nightly_update_requires_same_channel_and_new_commit() {
    let (release, manifest, installed) = fixture(true);
    let Some(preview) = evaluate_fixture(&release, manifest, &installed).unwrap() else {
        panic!("expected nightly update");
    };
    assert_eq!(preview.display, "Nightly 0.1.2");
    assert!(preview.notes.ends_with(",\n\n- Improved updating"));
    let (release, manifest, installed) = fixture(false);
    assert!(matches!(
        evaluate_fixture(&release, manifest, &installed),
        Ok(None)
    ));
    let (release, manifest, mut installed) = fixture(true);
    installed.channel = ReleaseChannel::Stable;
    assert!(matches!(
        evaluate_fixture(&release, manifest, &installed),
        Ok(None)
    ));
}

#[test]
fn unstamped_portable_client_can_discover_a_newer_stable_release() {
    let (release, manifest, _) = fixture(false);
    let stable = release
        .verify_manifest(manifest, Platform::WindowsX86_64)
        .unwrap()
        .unwrap();
    assert!(stable.identity.is_update_for(
        ReleaseVersion::parse("0.0").unwrap(),
        ReleaseChannel::Stable,
        None
    ));
    assert_eq!(stable.display, "0.1 · Stable");
    assert!(stable.notes.is_empty());
}

#[test]
fn release_body_is_optional_and_notes_are_bounded_at_a_utf8_boundary() {
    let input = r#"{"tag_name":"v0.1","draft":false,"prerelease":false,"assets":[]}"#;
    let release: ReleaseListing = serde_json::from_str(input).unwrap();
    assert!(release_notes(release.body.as_deref()).is_empty());

    let prefix = "x".repeat(MAX_RELEASE_NOTES_BYTES - 2);
    let input = serde_json::json!({
        "tag_name": "v0.1",
        "draft": false,
        "prerelease": false,
        "assets": [],
        "body": format!("\0{prefix}Ж")
    });
    let release: ReleaseListing = serde_json::from_value(input).unwrap();
    assert_eq!(&*release_notes(release.body.as_deref()), prefix);
}

#[test]
fn manifest_cannot_substitute_setup_identity_repository_or_source() {
    let (mut release, manifest, installed) = fixture(true);
    release.assets[0].browser_download_url = "https://example.invalid/setup.exe".into();
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    let (release, mut manifest, installed) = fixture(true);
    manifest.packages.windows.as_mut().unwrap().sha256 = "c".repeat(64);
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    let (release, mut manifest, installed) = fixture(true);
    manifest.commit = "B".repeat(40);
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    let (mut release, manifest, installed) = fixture(true);
    release.tag_name = "v0.1".into();
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    let (release, mut manifest, installed) = fixture(true);
    manifest.packages.windows.as_mut().unwrap().name = "../setup.exe".into();
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
    let (release, mut manifest, installed) = fixture(true);
    manifest.packages.windows.as_mut().unwrap().size += 1;
    assert!(evaluate_fixture(&release, manifest, &installed).is_err());
}

#[test]
fn metadata_digest_fails_closed() {
    let asset = Asset {
        name: String::new(),
        state: "uploaded".into(),
        browser_download_url: String::new(),
        size: 2,
        digest: Some(format!("sha256:{:x}", Sha256::digest(b"{}"))),
    };
    assert!(verify_metadata(&asset, b"{}").is_ok());
    assert!(verify_metadata(&asset, b"[]").is_err());
}

#[test]
fn feed_ignores_other_channel_and_rejects_malformed_release() {
    let (nightly, _, _) = fixture(true);
    let (mut stable, _, _) = fixture(false);
    assert!(matches!(
        manifest_candidate(&nightly, ReleaseChannel::Stable),
        Ok(None)
    ));
    assert!(matches!(
        manifest_candidate(&stable, ReleaseChannel::Nightly),
        Ok(None)
    ));

    stable.prerelease = true;
    assert!(manifest_candidate(&stable, ReleaseChannel::Nightly).is_err());
}
