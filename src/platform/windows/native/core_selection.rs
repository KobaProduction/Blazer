use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use client_ui::{CoreSelectionStatus, ProxyCoreSelection};
use vpn_application::updates::ReleaseChannel;
use vpn_infrastructure::core_channels;

struct Selector {
    data: PathBuf,
    status: Mutex<CoreSelectionStatus>,
    context: eframe::egui::Context,
}

pub(super) fn controls(
    context: &eframe::egui::Context,
    data: PathBuf,
) -> Option<ProxyCoreSelection> {
    option_env!("BLAZER_WINDOWS_CORE_VERSION")?;
    let selector = Arc::new(Selector {
        status: Mutex::new(CoreSelectionStatus {
            selected: core_channels::preference(&data),
            ..CoreSelectionStatus::default()
        }),
        data,
        context: context.clone(),
    });
    let status = Arc::clone(&selector);
    Some(ProxyCoreSelection {
        stable: core_channels::approved_version(ReleaseChannel::Stable),
        nightly: core_channels::approved_version(ReleaseChannel::Nightly),
        select: Arc::new(move |channel| selector.select(channel)),
        status: Arc::new(move || {
            status
                .status
                .lock()
                .map_or_else(|_| CoreSelectionStatus::default(), |state| state.clone())
        }),
    })
}

impl Selector {
    fn select(self: &Arc<Self>, channel: Option<ReleaseChannel>) {
        let Ok(mut status) = self.status.lock() else {
            return;
        };
        if status.busy {
            return;
        }
        status.busy = true;
        status.error = None;
        drop(status);
        self.context.request_repaint();

        let selector = Arc::clone(self);
        let job = std::thread::Builder::new()
            .name("blazer-core-selection".into())
            .spawn(move || {
                let result = core_channels::select(&selector.data, channel);
                selector.complete(channel, result);
            });
        if let Err(error) = job {
            self.complete(channel, Err(error.to_string()));
        }
    }

    fn complete(&self, channel: Option<ReleaseChannel>, result: Result<(), String>) {
        if let Ok(mut status) = self.status.lock() {
            status.busy = false;
            match result {
                Ok(()) => status.selected = channel,
                Err(error) => status.error = Some(error),
            }
        }
        self.context.request_repaint();
    }
}
