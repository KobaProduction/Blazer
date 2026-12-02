use vpn_presentation::{ReleaseChannel, localization::Key};

use super::{ViewFrame, divider, group, setting_row};
use crate::CoreSelectionStatus;
use crate::view::widgets::controls::{ACTION_WIDTH, SELECTOR_HEIGHT, secondary_action};

impl ViewFrame<'_> {
    pub(super) fn proxy_core_selection(&self, ui: &mut egui::Ui) {
        let Some(core) = &self.view.host.proxy_core else {
            return;
        };
        let status = (core.status)();
        let options = [
            (
                None,
                self.tr(Key::ProxyCoreBundled),
                Some(core.bundled_version),
                true,
            ),
            (
                Some(ReleaseChannel::Stable),
                "Stable",
                core.stable.as_deref(),
                status.stable_downloaded,
            ),
            (
                Some(ReleaseChannel::Nightly),
                "Nightly",
                core.nightly.as_deref(),
                status.nightly_downloaded,
            ),
        ];
        group(ui, Some(self.tr(Key::ProxyCore)), |ui| {
            for (index, (channel, name, version, downloaded)) in options.into_iter().enumerate() {
                if index > 0 {
                    divider(ui);
                }
                let label =
                    version.map_or_else(|| name.into(), |version| format!("{name} {version}"));
                setting_row(ui, &label, |ui| {
                    if self.core_action(ui, &status, channel, version.is_some(), downloaded) {
                        (core.select)(channel);
                    }
                });
            }
            divider(ui);
            ui.add_space(6.0);
            if let Some(error) = &status.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
                ui.add_space(4.0);
            }
            ui.weak(self.tr(Key::ProxyCoreSelectionHelp));
            ui.add_space(4.0);
        });
    }

    fn core_action(
        &self,
        ui: &mut egui::Ui,
        status: &CoreSelectionStatus,
        channel: Option<ReleaseChannel>,
        available: bool,
        downloaded: bool,
    ) -> bool {
        let pending = status.busy && status.pending_channel == channel;
        let caption = if pending {
            Key::ProxyCoreChecking
        } else if channel == status.selected {
            Key::ProxyCoreSelected
        } else if !available {
            Key::ProxyCoreUnavailable
        } else {
            let action = if downloaded {
                Key::Select
            } else {
                Key::ProxyCoreDownload
            };
            return ui
                .add_enabled(!status.busy, secondary_action(ui, self.tr(action)))
                .clicked();
        };
        ui.add_sized(
            [ACTION_WIDTH.min(ui.available_width()), SELECTOR_HEIGHT],
            egui::Label::new(self.tr(caption)),
        );
        if pending {
            ui.spinner();
        }
        false
    }
}
