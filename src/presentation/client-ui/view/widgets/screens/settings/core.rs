use vpn_presentation::{ReleaseChannel, localization::Key};

use super::{ViewFrame, divider, group, setting_row};
use crate::CoreSelectionStatus;
use crate::view::widgets::controls::{ACTION_WIDTH, SELECTOR_HEIGHT, secondary_action};

struct CoreOption<'a> {
    channel: ReleaseChannel,
    name: &'static str,
    version: Option<&'a str>,
    ready: bool,
}

impl CoreOption<'_> {
    fn label(&self) -> String {
        let name = self.name;
        self.version
            .map_or_else(|| name.to_owned(), |version| format!("{name} {version}"))
    }
}

impl ViewFrame<'_> {
    pub(super) fn proxy_core_selection(&self, ui: &mut egui::Ui) {
        let Some(core) = &self.view.host.proxy_core else {
            return;
        };
        let status = (core.status)();
        let options = core_options(core, &status);
        group(ui, Some(self.tr(Key::ProxyCore)), |ui| {
            for (index, option) in options.iter().enumerate() {
                if index > 0 {
                    divider(ui);
                }
                setting_row(ui, &option.label(), |ui| {
                    if self.core_action(ui, &status, option) {
                        (core.select)(option.channel);
                    }
                });
            }
            self.core_help(ui, &status);
        });
    }

    fn core_help(&self, ui: &mut egui::Ui, status: &CoreSelectionStatus) {
        divider(ui);
        ui.add_space(6.0);
        if let Some(error) = &status.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
            ui.add_space(4.0);
        }
        ui.weak(self.tr(Key::ProxyCoreSelectionHelp));
        ui.add_space(4.0);
    }

    fn core_action(
        &self,
        ui: &mut egui::Ui,
        status: &CoreSelectionStatus,
        option: &CoreOption<'_>,
    ) -> bool {
        let pending = status.pending_channel == Some(option.channel);
        let caption = if pending {
            Key::ProxyCoreChecking
        } else if option.channel == status.selected {
            Key::ProxyCoreSelected
        } else if option.version.is_none() {
            Key::ProxyCoreUnavailable
        } else {
            return self.select_core(ui, status, option);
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
    fn select_core(
        &self,
        ui: &mut egui::Ui,
        status: &CoreSelectionStatus,
        option: &CoreOption<'_>,
    ) -> bool {
        let action = if option.ready {
            Key::Select
        } else {
            Key::ProxyCoreDownload
        };
        ui.add_enabled(
            status.pending_channel.is_none(),
            secondary_action(ui, self.tr(action)),
        )
        .clicked()
    }
}

fn core_options<'a>(
    core: &'a crate::ProxyCoreSelection,
    status: &CoreSelectionStatus,
) -> [CoreOption<'a>; 2] {
    [
        CoreOption {
            channel: ReleaseChannel::Stable,
            name: "Stable",
            version: core.stable.as_deref(),
            ready: status.stable_ready,
        },
        CoreOption {
            channel: ReleaseChannel::Nightly,
            name: "Nightly",
            version: core.nightly.as_deref(),
            ready: status.nightly_ready,
        },
    ]
}
