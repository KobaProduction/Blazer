use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use client_ui::{CoreSelectionStatus, ProxyCoreSelection};
use vpn_application::{APP_NIGHTLY, updates::ReleaseChannel};
use vpn_infrastructure::core_channels;

struct Selector {
    data: PathBuf,
    bundled_channel: ReleaseChannel,
    status: Mutex<CoreSelectionStatus>,
    context: eframe::egui::Context,
}

pub(super) fn controls(
    context: &eframe::egui::Context,
    data: PathBuf,
) -> Option<ProxyCoreSelection> {
    let bundled_version = option_env!("BLAZER_WINDOWS_CORE_VERSION")?;
    let bundled_channel = if APP_NIGHTLY {
        ReleaseChannel::Nightly
    } else {
        ReleaseChannel::Stable
    };
    let selector = Arc::new(Selector {
        status: Mutex::new(initial_status(&data, bundled_channel)),
        data,
        bundled_channel,
        context: context.clone(),
    });
    Some(channel_controls(selector, bundled_version))
}

fn channel_controls(selector: Arc<Selector>, bundled_version: &str) -> ProxyCoreSelection {
    let bundled_channel = selector.bundled_channel;
    let version = |channel| {
        if channel == bundled_channel {
            Some(bundled_version.to_owned())
        } else {
            core_channels::approved_version(channel)
        }
    };
    let status = Arc::clone(&selector);
    ProxyCoreSelection {
        stable: version(ReleaseChannel::Stable),
        nightly: version(ReleaseChannel::Nightly),
        select: Arc::new(move |channel| selector.select(channel)),
        status: Arc::new(move || status.snapshot()),
    }
}

impl Selector {
    fn snapshot(&self) -> CoreSelectionStatus {
        self.status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

fn initial_status(data: &Path, bundled: ReleaseChannel) -> CoreSelectionStatus {
    let ready = |channel| bundled == channel || core_channels::download_present(data, channel);
    CoreSelectionStatus {
        selected: core_channels::preference(data).unwrap_or(bundled),
        pending_channel: None,
        stable_ready: ready(ReleaseChannel::Stable),
        nightly_ready: ready(ReleaseChannel::Nightly),
        error: None,
    }
}

impl Selector {
    fn select(self: &Arc<Self>, channel: ReleaseChannel) {
        let Ok(mut status) = self.status.lock() else {
            return;
        };
        if status.pending_channel.is_some() || status.selected == channel {
            return;
        }
        status.pending_channel = Some(channel);
        status.error = None;
        drop(status);
        self.context.request_repaint();

        self.start_selection(channel);
    }

    fn start_selection(self: &Arc<Self>, channel: ReleaseChannel) {
        let selector = Arc::clone(self);
        let job = std::thread::Builder::new()
            .name("blazer-core-selection".into())
            .spawn(move || {
                let download = (channel != selector.bundled_channel).then_some(channel);
                let result = core_channels::select(&selector.data, download);
                selector.complete(channel, result);
            });
        if let Err(error) = job {
            self.complete(channel, Err(error.to_string()));
        }
    }

    fn complete(&self, channel: ReleaseChannel, result: Result<(), String>) {
        let ready =
            channel == self.bundled_channel || core_channels::download_present(&self.data, channel);
        if let Ok(mut status) = self.status.lock() {
            status.pending_channel = None;
            match channel {
                ReleaseChannel::Stable => status.stable_ready = ready,
                ReleaseChannel::Nightly => status.nightly_ready = ready,
            }
            match result {
                Ok(()) => status.selected = channel,
                Err(error) => status.error = Some(error),
            }
        }
        self.context.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nightly_defaults_to_its_installed_core_without_a_download() {
        let data = tempfile::tempdir().unwrap();
        let status = initial_status(data.path(), ReleaseChannel::Nightly);

        assert_eq!(status.selected, ReleaseChannel::Nightly);
        assert!(status.nightly_ready);
        assert!(!status.stable_ready);
    }
}
