use super::*;
use vpn_presentation::session::NetworkOptions;
fn next_profile_title(base: &str, profiles: &[&RoutingProfile]) -> String {
    let mut name = base.to_owned();
    for index in 2.. {
        if profiles.iter().all(|p| p.input.title != name) {
            break;
        }
        name = format!("{base} {index}");
    }
    name
}

fn select_local_profile(ui: &mut egui::Ui, profiles: &[&RoutingProfile], selected: &mut String) {
    let titles = profile_titles(profiles);
    let index = profiles
        .iter()
        .position(|p| p.uuid == *selected)
        .unwrap_or_default();
    ui.add_space(5.0);
    crate::view::widgets::controls::field_selector(
        ui,
        "anti-dpi-local",
        ui.available_width().min(360.0),
        &titles[index],
        |ui| {
            for (profile, title) in profiles.iter().zip(&titles) {
                select_value(ui, selected, profile.uuid.clone(), title);
            }
        },
    );
    ui.add_space(5.0);
}
fn profile_titles(profiles: &[&RoutingProfile]) -> Vec<String> {
    profiles
        .iter()
        .enumerate()
        .map(|(index, profile)| {
            let name = &profile.input.title;
            if profiles.iter().filter(|p| p.input.title == *name).count() > 1 {
                format!("{name} · {}", index + 1)
            } else {
                name.clone()
            }
        })
        .collect()
}
pub(super) fn switch_row(ui: &mut egui::Ui, locale: Locale, key: Key, value: &mut bool) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            super::super::toggle(ui, locale, key, value);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(localization::text(locale, key)).wrap());
            });
        },
    );
}
impl<'a> ViewFrame<'a> {
    pub(in super::super) fn anti_dpi_settings(&mut self, ui: &mut egui::Ui) {
        let catalog = &self.snapshot.routing.catalog;
        let mut options = catalog.options.clone();
        self.runtime_actions(ui);
        ui.add_enabled_ui(self.routing_writable(), |ui| {
            self.anti_dpi_library(ui, &mut options);
            if options.enabled {
                self.vpn_rules(ui, &mut options);
            }
            self.switching_options(ui, &mut options);
        });
        if options != catalog.options {
            self.emit(Intent::SetNetworkOptions(options));
        }
        self.routing_subscriptions(ui);
    }
    fn vpn_rules(&self, ui: &mut egui::Ui, options: &mut NetworkOptions) {
        let locale = self.view.locale;
        group(ui, Some(self.tr(Key::AntiDpiWithVpn)), |ui| {
            switch_row(ui, locale, Key::AntiDpiPriority, &mut options.priority);
            if options.priority {
                divider(ui);
                switch_row(ui, locale, Key::AntiDpiBlocks, &mut options.override_blocks);
            }
            divider(ui);
            switch_row(
                ui,
                locale,
                Key::AntiDpiReplace,
                &mut options.replace_provider,
            );
            row_note(ui, self.tr(Key::AntiDpiRequired));
        });
    }
    fn switching_options(&self, ui: &mut egui::Ui, options: &mut NetworkOptions) {
        let locale = self.view.locale;
        group(ui, Some(self.tr(Key::AntiDpiSwitching)), |ui| {
            switch_row(ui, locale, Key::CloseOnSwitch, &mut options.close_on_switch);
            divider(ui);
            switch_row(ui, locale, Key::DrainDirect, &mut options.drain_direct);
            if options.drain_direct {
                row_note(ui, self.tr(Key::DrainWarning));
            }
        });
    }
    fn anti_dpi_library(
        &mut self,
        ui: &mut egui::Ui,
        options: &mut vpn_presentation::session::NetworkOptions,
    ) {
        let profiles: Vec<_> = self
            .snapshot
            .routing
            .catalog
            .profiles
            .iter()
            .filter(|profile| !profile.input.anti_dpi.is_empty())
            .collect();
        let open = self.policy_group(ui, &profiles, options);
        if let Some(draft) = open {
            self.open_routing_editor(Some(draft), SettingsPage::AntiDpi);
        }
    }
    fn policy_group(
        &self,
        ui: &mut egui::Ui,
        profiles: &[&RoutingProfile],
        options: &mut NetworkOptions,
    ) -> Option<RoutingProfileDraft> {
        let mut open = None;
        let wide = !profiles.is_empty() && ui.available_width() >= 500.0;
        let label = self.tr(Key::AntiDpiSelection);
        group(ui, (!wide).then_some(label), |ui| {
            if !profiles.is_empty() {
                open = self.select_local_strategy(ui, profiles, options, wide);
                divider(ui);
            } else {
                row_note(ui, self.tr(Key::AntiDpiPresetHint));
            }
            if self.create_policy_link(ui, profiles.is_empty()) {
                let title = next_profile_title(self.tr(Key::AntiDpiBasic), profiles);
                let preset = crate::anti_dpi::basic_anti_dpi_profile(title);
                open = Some(RoutingProfileDraft::from_input(&preset));
            }
        });
        open
    }
    fn create_policy_link(&self, ui: &mut egui::Ui, empty: bool) -> bool {
        let key = if empty {
            Key::AntiDpiPreset
        } else {
            Key::AntiDpiNew
        };
        link_row(ui, self.tr(key))
    }
    fn select_local_strategy(
        &self,
        ui: &mut egui::Ui,
        profiles: &[&RoutingProfile],
        options: &mut NetworkOptions,
        wide: bool,
    ) -> Option<RoutingProfileDraft> {
        let first = profiles[0];
        let current = options.local_profile.as_ref().unwrap_or(&first.uuid);
        let mut selected = current.clone();
        self.policy_selector(ui, profiles, &mut selected, wide);
        let open = self.edit_link(ui, profiles, &selected);
        divider(ui);
        switch_row(
            ui,
            self.view.locale,
            Key::AntiDpiEnabled,
            &mut options.enabled,
        );
        if selected != *current || options.enabled {
            options.local_profile = Some(selected);
        }
        open
    }
    fn edit_link(
        &self,
        ui: &mut egui::Ui,
        profiles: &[&RoutingProfile],
        selected: &str,
    ) -> Option<RoutingProfileDraft> {
        let active = profiles
            .iter()
            .find(|p| p.uuid == selected)
            .unwrap_or(&profiles[0]);
        divider(ui);
        link_row(ui, self.tr(Key::AntiDpiEdit)).then(|| RoutingProfileDraft::from_profile(active))
    }
    fn policy_selector(
        &self,
        ui: &mut egui::Ui,
        profiles: &[&RoutingProfile],
        selected: &mut String,
        wide: bool,
    ) {
        let label = self.tr(Key::AntiDpiSelection);
        if wide {
            setting_row(ui, label, |ui| select_local_profile(ui, profiles, selected));
        } else {
            select_local_profile(ui, profiles, selected);
        }
    }
    pub(in crate::view::widgets) fn anti_dpi_editor_header(&mut self, ui: &mut egui::Ui) {
        let can_save = self.can_save_policy();
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), ROW_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let save =
                    crate::view::widgets::controls::action_button(ui, self.tr(Key::Save), 100.0);
                if ui.add_enabled(can_save, save).clicked() {
                    self.save_routing_draft();
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.policy_back(ui)
                });
            },
        );
    }
    fn can_save_policy(&self) -> bool {
        self.routing_writable()
            && self
                .view
                .settings
                .routing
                .draft
                .as_ref()
                .is_some_and(|draft| {
                    !draft.title.trim().is_empty()
                        && crate::view::widgets::network_forms::valid_local_policy(&draft.anti_dpi)
                })
    }
    fn policy_back(&mut self, ui: &mut egui::Ui) {
        let back = egui::RichText::new(format!("‹ {}", self.tr(Key::AntiDpi))).size(16.0);
        if ui
            .add(
                egui::Button::new(back)
                    .frame(false)
                    .min_size(egui::vec2(88.0, ROW_HEIGHT)),
            )
            .clicked()
        {
            self.view.open(Screen::Settings(SettingsPage::AntiDpi));
        }
    }
    pub(super) fn anti_dpi_profile_actions(&mut self, ui: &mut egui::Ui) {
        use crate::view::widgets::controls::{destructive_action, secondary_action};
        let Some(profile) = self.selected_routing_profile() else {
            return;
        };
        ui.add_enabled_ui(self.routing_writable(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(secondary_action(ui, self.tr(Key::RoutingCopyProfile)))
                    .clicked()
                {
                    self.open_routing_copy(profile, SettingsPage::AntiDpi);
                }
                if ui
                    .add(destructive_action(ui, self.tr(Key::AntiDpiDelete)))
                    .clicked()
                {
                    self.confirm_removal(profile);
                }
            });
        });
    }
}
