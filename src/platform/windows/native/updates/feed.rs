use client_ui::{AppBuildChannel, UpdateRelease};
pub(super) use vpn_infrastructure::app_updates::{CheckResult, ReleaseAsset, download_response};
use vpn_infrastructure::app_updates::{Installed, Platform, check as check_platform};

use vpn_application::{APP_NIGHTLY, updates::compiled_nightly_revision};

fn compiled_build() -> Result<Installed, String> {
    Installed::compiled(
        option_env!("BLAZER_RELEASE_COMMIT"),
        option_env!("BLAZER_RELEASE_SEQUENCE"),
    )
}

pub(super) fn build_channel() -> AppBuildChannel {
    match compiled_build().ok().and_then(|installed| installed.build) {
        Some(_) if APP_NIGHTLY => compiled_nightly_revision()
            .map_or(AppBuildChannel::Local, |revision| {
                AppBuildChannel::Nightly { revision }
            }),
        Some(_) => AppBuildChannel::Stable,
        None => AppBuildChannel::Local,
    }
}

pub(super) fn release_summary(asset: &ReleaseAsset) -> UpdateRelease {
    UpdateRelease {
        version: asset.version.clone(),
        release_url: asset.release_url.clone(),
        notes: asset.notes.clone(),
    }
}

pub(super) fn check() -> Result<CheckResult, String> {
    check_platform(
        Platform::WindowsX86_64,
        &compiled_build()?,
        option_env!("BLAZER_RELEASE_FEED_URL"),
    )
}
