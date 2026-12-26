use std::sync::{Arc, Mutex};

use client_ui::{AppBuildChannel, AppUpdateStatus, AppUpdates, UpdateRelease};
use eframe::egui;
use vpn_infrastructure::app_updates::{CheckResult, Installed, Platform, check};
use vpn_presentation::{APP_VERSION, compiled_nightly_revision, nightly_version_label};

fn installed() -> Result<Installed, String> {
    Installed::compiled(
        option_env!("BLAZER_RELEASE_COMMIT"),
        option_env!("BLAZER_RELEASE_SEQUENCE"),
    )
}

pub(super) fn version_line() -> Result<String, String> {
    let installed = installed()?;
    Ok(match &installed.build {
        Some(build) if installed.is_nightly() => format!(
            "Blazer {} {}",
            nightly_version_label(
                APP_VERSION,
                compiled_nightly_revision().ok_or("Missing Nightly revision")?
            ),
            build.commit
        ),
        Some(build) => format!(
            "Blazer {APP_VERSION} Stable {} {}",
            build.sequence, build.commit
        ),
        None => format!("Blazer {APP_VERSION} Local"),
    })
}

fn build_channel(installed: &Installed) -> AppBuildChannel {
    match &installed.build {
        Some(_) if installed.is_nightly() => compiled_nightly_revision()
            .map_or(AppBuildChannel::Local, |revision| {
                AppBuildChannel::Nightly { revision }
            }),
        Some(_) => AppBuildChannel::Stable,
        None => AppBuildChannel::Local,
    }
}

pub(super) fn controls(context: &egui::Context) -> Option<AppUpdates> {
    let installed = installed().ok()?;
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    let build_channel = build_channel(&installed);
    let updater = Arc::new(Updater {
        status: Mutex::new(AppUpdateStatus::Idle),
        context: context.clone(),
        installed,
    });
    let status = Arc::clone(&updater);
    Some(AppUpdates {
        build_channel,
        check: Arc::new(move || updater.check()),
        download: None,
        install: Arc::new(|| {}),
        status: Arc::new(move || status.current_status()),
    })
}

struct Updater {
    status: Mutex<AppUpdateStatus>,
    context: egui::Context,
    installed: Installed,
}

impl Updater {
    fn current_status(&self) -> AppUpdateStatus {
        self.status.lock().map_or_else(
            |_| AppUpdateStatus::Failed {
                details: "UpdateState: lock unavailable".into(),
            },
            |status| status.clone(),
        )
    }
    fn check(self: &Arc<Self>) {
        {
            let Ok(mut status) = self.status.lock() else {
                return;
            };
            if matches!(*status, AppUpdateStatus::Checking) {
                return;
            }
            *status = AppUpdateStatus::Checking;
        }
        self.context.request_repaint();
        let updater = Arc::clone(self);
        let result = std::thread::Builder::new()
            .name("blazer-linux-update".into())
            .spawn(move || updater.publish(check_status(&updater.installed)));
        if let Err(error) = result {
            self.publish(AppUpdateStatus::Failed {
                details: format!("UpdateWorker: {error}"),
            });
        }
    }

    fn publish(&self, status: AppUpdateStatus) {
        if let Ok(mut current) = self.status.lock() {
            *current = status;
        }
        self.context.request_repaint();
    }
}

fn check_status(installed: &Installed) -> AppUpdateStatus {
    match check(
        Platform::LinuxX86_64,
        installed,
        option_env!("BLAZER_RELEASE_FEED_URL"),
    ) {
        Ok(CheckResult::Current) => AppUpdateStatus::Current,
        Ok(CheckResult::Unpublished) => AppUpdateStatus::Unpublished,
        Ok(CheckResult::Available(asset)) => AppUpdateStatus::Available {
            release: UpdateRelease {
                version: asset.version,
                release_url: asset.release_url,
                notes: asset.notes,
            },
        },
        Err(details) => AppUpdateStatus::Failed { details },
    }
}
