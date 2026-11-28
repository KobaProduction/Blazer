use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use client_ui::{AppBuildChannel, AppUpdateStatus, AppUpdates, UpdateRelease};
use eframe::egui;
use vpn_infrastructure::app_updates::{
    CheckResult, Installed, Platform, ReleaseAsset, check, download_response,
};
use vpn_presentation::APP_VERSION;

mod installation;

use installation::{ManagedInstall, ReplacedBinary, StagedBinary};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Default)]
pub(super) struct Restart(Arc<Mutex<RestartState>>);

#[derive(Default)]
enum RestartState {
    #[default]
    Idle,
    Pending(ReplacedBinary),
    Closed,
}

impl Restart {
    fn schedule(&self, staged: StagedBinary) -> Result<(), String> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| "UpdateRestart: lock unavailable")?;
        if !matches!(*state, RestartState::Idle) {
            return Err("UpdateRestart: the application is closing".into());
        }
        *state = RestartState::Pending(staged.replace()?);
        Ok(())
    }

    pub(super) fn finish(&self, relaunch: bool) -> Result<(), String> {
        let state = {
            let mut slot = self
                .0
                .lock()
                .map_err(|_| "UpdateRestart: lock unavailable")?;
            std::mem::replace(&mut *slot, RestartState::Closed)
        };
        if let RestartState::Pending(mut replacement) = state {
            if relaunch {
                return replacement.restart();
            }
            replacement.restore()?;
        }
        Ok(())
    }
}

fn installed() -> Result<Installed, String> {
    Installed::compiled(
        option_env!("BLAZER_RELEASE_COMMIT"),
        option_env!("BLAZER_RELEASE_SEQUENCE"),
    )
}

pub(super) fn version_line() -> Result<String, String> {
    let installed = installed()?;
    let channel = if installed.is_nightly() {
        "Nightly"
    } else {
        "Stable"
    };
    Ok(match installed.build {
        Some(build) => format!(
            "Blazer {APP_VERSION} {channel} {} {}",
            build.sequence, build.commit
        ),
        None => format!("Blazer {APP_VERSION} Local"),
    })
}

fn build_channel(installed: &Installed) -> AppBuildChannel {
    match &installed.build {
        Some(build) if installed.is_nightly() => AppBuildChannel::Nightly {
            sequence: build.sequence,
        },
        Some(_) => AppBuildChannel::Stable,
        None => AppBuildChannel::Local,
    }
}

pub(super) fn controls(context: &egui::Context, restart: Restart) -> Option<AppUpdates> {
    let installed = installed().ok()?;
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    let channel = build_channel(&installed);
    let managed = installed
        .build
        .as_ref()
        .and_then(|_| ManagedInstall::current(installed.is_nightly()).ok());
    let updater = Arc::new(Updater {
        state: Mutex::new(State::Idle),
        context: context.clone(),
        installed,
        managed,
        restart,
    });
    let for_check = Arc::clone(&updater);
    let for_install = Arc::clone(&updater);
    let for_status = Arc::clone(&updater);
    let download = updater
        .managed
        .is_some()
        .then(|| Arc::new(move || updater.download()) as Arc<dyn Fn() + Send + Sync>);
    Some(AppUpdates {
        build_channel: channel,
        check: Arc::new(move || for_check.check()),
        download,
        install: Arc::new(move || for_install.install()),
        status: Arc::new(move || {
            for_status.state.lock().map_or_else(
                |_| AppUpdateStatus::Failed {
                    details: "UpdateState: lock unavailable".into(),
                },
                |state| state.status(),
            )
        }),
    })
}

struct Updater {
    state: Mutex<State>,
    context: egui::Context,
    installed: Installed,
    managed: Option<Arc<ManagedInstall>>,
    restart: Restart,
}

enum State {
    Idle,
    Checking,
    Current,
    Unpublished,
    Failed(String),
    Available(ReleaseAsset),
    Downloading {
        release: UpdateRelease,
        fraction: f32,
    },
    Ready {
        release: UpdateRelease,
        staged: StagedBinary,
    },
    Installing,
}

impl State {
    fn status(&self) -> AppUpdateStatus {
        match self {
            Self::Idle => AppUpdateStatus::Idle,
            Self::Checking => AppUpdateStatus::Checking,
            Self::Current => AppUpdateStatus::Current,
            Self::Unpublished => AppUpdateStatus::Unpublished,
            Self::Failed(details) => AppUpdateStatus::Failed {
                details: details.clone(),
            },
            Self::Available(asset) => AppUpdateStatus::Available {
                release: update_release(asset),
            },
            Self::Downloading { release, fraction } => AppUpdateStatus::Downloading {
                release: release.clone(),
                fraction: *fraction,
            },
            Self::Ready { release, .. } => AppUpdateStatus::Ready {
                release: release.clone(),
            },
            Self::Installing => AppUpdateStatus::Installing,
        }
    }
}

fn update_release(asset: &ReleaseAsset) -> UpdateRelease {
    UpdateRelease {
        version: asset.version.clone(),
        release_url: asset.release_url.clone(),
        notes: Arc::clone(&asset.notes),
    }
}

impl Updater {
    fn check(self: &Arc<Self>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if matches!(
            *state,
            State::Checking | State::Downloading { .. } | State::Installing
        ) {
            return;
        }
        *state = State::Checking;
        drop(state);
        self.run_job(|updater| {
            let result = check(
                Platform::LinuxX86_64,
                &updater.installed,
                option_env!("BLAZER_RELEASE_FEED_URL"),
            )?;
            Ok(match result {
                CheckResult::Current => State::Current,
                CheckResult::Unpublished => State::Unpublished,
                CheckResult::Available(asset) => State::Available(asset),
            })
        });
    }

    fn download(self: &Arc<Self>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let State::Available(asset) = &*state else {
            return;
        };
        let asset = asset.clone();
        let release = update_release(&asset);
        *state = State::Downloading {
            release: release.clone(),
            fraction: 0.0,
        };
        drop(state);
        self.run_job(move |updater| {
            let managed = updater
                .managed
                .as_ref()
                .ok_or("ManagedInstallationRequired: install in the user channel directory")?;
            managed.ensure_current()?;
            let response = download_response(&asset)?;
            let mut last_repaint = Instant::now();
            let staged = StagedBinary::download(managed, &asset, response, |received| {
                if received <= asset.size
                    && (received == asset.size || last_repaint.elapsed() >= PROGRESS_INTERVAL)
                {
                    updater.progress(received as f32 / asset.size as f32);
                    last_repaint = Instant::now();
                }
            })?;
            Ok(State::Ready { release, staged })
        });
    }

    fn install(self: &Arc<Self>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !matches!(*state, State::Ready { .. }) {
            return;
        }
        let State::Ready { staged, .. } = std::mem::replace(&mut *state, State::Installing) else {
            return;
        };
        drop(state);
        self.run_job(move |updater| {
            updater.restart.schedule(staged)?;
            updater
                .context
                .send_viewport_cmd(egui::ViewportCommand::Close);
            Ok(State::Installing)
        });
    }

    fn run_job(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<State, String> + Send + 'static,
    ) {
        self.context.request_repaint();
        let updater = Arc::clone(self);
        let result = std::thread::Builder::new()
            .name("blazer-linux-update".into())
            .spawn(move || {
                updater.publish(work(&updater).unwrap_or_else(State::Failed));
            });
        if let Err(error) = result {
            self.publish(State::Failed(format!("UpdateWorker: {error}")));
        }
    }

    fn publish(&self, state: State) {
        if let Ok(mut current) = self.state.lock() {
            *current = state;
        }
        self.context.request_repaint();
    }

    fn progress(&self, progress: f32) {
        if let Ok(mut state) = self.state.lock()
            && let State::Downloading { fraction, .. } = &mut *state
        {
            *fraction = progress;
        }
        self.context.request_repaint();
    }
}
