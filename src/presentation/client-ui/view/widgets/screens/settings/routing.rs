use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::Intent;
use vpn_presentation::session::{
    RouteAction, RouteRule, RouteTarget, RoutingAssignment, RoutingProfile, RoutingSelection,
    RuntimeUpdateError,
};

use super::{
    GROUP_GAP, ROW_HEIGHT, ViewFrame, choice_row, divider, group, link_row, row_note, setting_row,
    text_row,
};
use crate::view::settings_state::{DnsType, RoutingDialog, RoutingProfileDraft};
use crate::view::view_model::{Screen, SettingsPage};
use crate::view::widgets::controls::{roomy_input, select_value, selector};
use crate::view::widgets::text_edit::TextActions;

const ROUTING_DIALOG_WIDTH: f32 = 360.0;
const PROFILE_TITLE_LIMIT: usize = 127;
const DETAIL_BUTTON_WIDTH: f32 = 28.0;
const PREVIEW_GEOIP: &str =
    "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geoip.dat";
const PREVIEW_GEOSITE: &str =
    "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geosite.dat";

mod dialogs;
mod policy;
mod runtime;
#[cfg(test)]
mod tests;

mod assignments;

impl<'a> ViewFrame<'a> {
    fn routing_writable(&self) -> bool {
        let routing = &self.snapshot.routing;
        (routing.local_proxy_available || routing.system_proxy_available || routing.tun_available)
            && !self.snapshot.busy
            && !self.view.preview
            && !self.view.routing_reconnect.awaiting_edit()
            && self.view.settings.routing.pending.is_none()
    }

    pub(in crate::view::widgets) fn routing_actions(
        &mut self,
        ui: &mut egui::Ui,
        page: SettingsPage,
    ) {
        ui.menu_button("…", |ui| match page {
            SettingsPage::Routing => self.routing_menu(ui, false),
            SettingsPage::SubscriptionRouting => self.routing_menu(ui, true),
            SettingsPage::RoutingProfile => self.routing_profile_menu(ui),
            _ => {}
        });
    }

    fn routing_menu(&mut self, ui: &mut egui::Ui, from_subscription: bool) {
        let enabled = self.routing_writable();
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::RoutingAddProfile)))
            .clicked()
        {
            self.view.settings.routing.dialog = Some(self.new_profile_dialog(from_subscription));
            ui.close();
        }
        unavailable_menu_item(ui, self.view.locale, Key::RoutingImportClipboard);
        if from_subscription {
            self.copy_profile_menu(ui, enabled);
        } else {
            unavailable_menu_item(ui, self.view.locale, Key::RoutingImportQr);
        }
    }

    fn new_profile_dialog(&self, from_subscription: bool) -> RoutingDialog {
        if from_subscription {
            RoutingDialog::Title {
                subscription_uuid: self.view.subscription_routing_uuid.clone(),
                title: String::new(),
            }
        } else {
            RoutingDialog::ChooseGroup {
                subscription_uuid: None,
            }
        }
    }

    fn copy_profile_menu(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let can_copy = self.copyable_subscriptions().next().is_some();
        if ui
            .add_enabled(
                enabled && can_copy,
                egui::Button::new(self.tr(Key::RoutingCopyOther)),
            )
            .clicked()
        {
            self.view.settings.routing.dialog = Some(RoutingDialog::CopyFromSubscription(None));
            ui.close();
        }
        unavailable_menu_item(ui, self.view.locale, Key::RoutingExportClipboard);
    }

    fn routing_profile_menu(&mut self, ui: &mut egui::Ui) {
        unavailable_menu_item(ui, self.view.locale, Key::RoutingExportClipboard);
        let Some(profile) = self.selected_routing_profile() else {
            return;
        };
        let enabled = self.routing_writable();
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::RoutingCopyProfile)))
            .clicked()
        {
            self.open_routing_copy(profile, self.view.settings.routing.profile_parent());
            ui.close();
            return;
        }
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::Remove)))
            .clicked()
        {
            self.confirm_removal(profile);
            ui.close();
        }
    }

    fn confirm_removal(&mut self, profile: &RoutingProfile) {
        self.view.settings.routing.dialog = Some(RoutingDialog::Remove {
            profile_uuid: profile.uuid.clone(),
            title: profile.input.title.clone(),
        });
    }

    pub(super) fn routing_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(self.tr(Key::RoutingExplanation));
        self.runtime_actions(ui);
        self.routing_status(ui);
        self.default_routing_profile(ui);
        self.routing_profiles(ui);
        self.routing_subscriptions(ui);
    }

    fn default_routing_profile(&mut self, ui: &mut egui::Ui) {
        let current = &self.snapshot.routing.catalog.default_profile_uuid;
        let mut selected = current.clone();

        group(ui, Some(self.tr(Key::RoutingBundled)), |ui| {
            if link_row(ui, self.tr(Key::RoutingDefaultProfile)) {
                self.open_routing_editor(None, SettingsPage::Routing);
            }
            divider(ui);
            self.default_choice(ui, &mut selected);
        });
        if &selected != current {
            self.set_default_profile(selected);
        }
    }

    fn default_choice(&self, ui: &mut egui::Ui, selected: &mut Option<String>) {
        let profiles = &self.snapshot.routing.catalog.profiles;
        let locale = self.view.locale;
        ui.add_enabled_ui(self.routing_writable(), |ui| {
            assignment_choice(ui, locale, profiles, selected, Key::RoutingDefaultProfile);
        });
    }

    fn set_default_profile(&mut self, selected: Option<String>) {
        self.emit(Intent::SetRoutingAssignment {
            subscription_uuid: None,
            assignment: RoutingAssignment {
                enabled: selected.is_some(),
                profile_uuid: selected,
                ignore_provider: false,
                anti_dpi_source: None,
            },
        });
    }

    fn routing_profiles(&mut self, ui: &mut egui::Ui) {
        let mut open = None;
        group(ui, Some(self.tr(Key::RoutingManualGroup)), |ui| {
            open = self.manual_routing_rows(ui);
        });
        if let Some(profile) = open {
            self.open_routing_editor(
                Some(RoutingProfileDraft::from_profile(profile)),
                SettingsPage::Routing,
            );
        }
    }

    fn manual_routing_rows(&self, ui: &mut egui::Ui) -> Option<&'a RoutingProfile> {
        let mut open = None;
        let mut profiles = self.manual_profiles().peekable();
        if profiles.peek().is_none() {
            row_note(ui, self.tr(Key::RoutingNoRules));
        }
        for (index, profile) in profiles.enumerate() {
            if index != 0 {
                divider(ui);
            }
            if ui
                .push_id(&profile.uuid, |ui| link_row(ui, &profile.input.title))
                .inner
            {
                open = Some(profile);
            }
        }
        open
    }

    fn manual_profiles(&self) -> impl Iterator<Item = &'a RoutingProfile> {
        let catalog = &self.snapshot.routing.catalog;
        catalog.profiles.iter().filter(move |profile| {
            !catalog
                .assignments
                .values()
                .any(|assignment| assignment.profile_uuid.as_deref() == Some(&profile.uuid))
        })
    }

    fn routing_profile_by_uuid(&self, uuid: &str) -> Option<&'a RoutingProfile> {
        self.snapshot.routing.catalog.lookup(uuid)
    }

    fn selected_routing_profile(&self) -> Option<&'a RoutingProfile> {
        let uuid = self
            .view
            .settings
            .routing
            .draft
            .as_ref()?
            .profile_uuid
            .as_deref()?;
        self.routing_profile_by_uuid(uuid)
    }

    fn open_routing_editor(&mut self, draft: Option<RoutingProfileDraft>, parent: SettingsPage) {
        let settings = &mut self.view.settings.routing;
        if settings.pending.is_some() {
            return;
        }
        settings.open_profile(draft, parent);
        self.view
            .open(Screen::Settings(SettingsPage::RoutingProfile));
    }

    fn open_routing_copy(&mut self, profile: &RoutingProfile, parent: SettingsPage) {
        let mut draft = RoutingProfileDraft::from_input(&profile.input);
        draft.title = self
            .message(Key::RoutingCopyTitle, &[("title", &profile.input.title)])
            .chars()
            .take(PROFILE_TITLE_LIMIT)
            .collect();
        self.open_routing_editor(Some(draft), parent);
    }

    fn save_routing_draft(&mut self) {
        let settings = &mut self.view.settings.routing;
        let Some(draft) = settings.draft.as_ref() else {
            return;
        };
        let intent = routing_intent(draft);
        settings.invalid_dns_endpoint = intent.is_none();
        if let Some(intent) = intent {
            self.emit(intent);
        }
    }
    pub(super) fn routing_profile(&mut self, ui: &mut egui::Ui) {
        let enabled = self.routing_writable();
        let locale = self.view.locale;
        let settings = &mut self.view.settings.routing;
        let settings_parent = settings.profile_parent();
        let anti_dpi = settings_parent == SettingsPage::AntiDpi;
        let Some(draft) = settings.draft.as_mut() else {
            built_in_profile(ui, locale, self.view.preview);
            return;
        };
        let session = settings.editor_session;
        let save = ui
            .push_id(("routing-editor", session), |ui| {
                profile_editor(ui, locale, draft, enabled, settings_parent)
            })
            .inner;
        if save {
            self.save_routing_draft();
        }
        self.editor_feedback(ui, anti_dpi);
    }
    fn editor_feedback(&mut self, ui: &mut egui::Ui, anti_dpi: bool) {
        let locale = self.view.locale;
        if self.view.settings.routing.invalid_dns_endpoint {
            ui.weak(localization::text(locale, Key::RoutingDnsEndpointInvalid));
        }
        if anti_dpi {
            self.anti_dpi_profile_actions(ui);
        }
    }
}

fn routing_intent(draft: &RoutingProfileDraft) -> Option<Intent> {
    draft.input().map(|profile| Intent::SaveRoutingProfile {
        uuid: draft.profile_uuid.clone(),
        profile,
    })
}

fn subscription_rule(
    ui: &mut egui::Ui,
    title: &str,
    uuid: Option<&str>,
    selected: &mut Option<String>,
    writable: bool,
) -> bool {
    ui.push_id(uuid, |ui| {
        ui.horizontal(|ui| {
            subscription_radio(ui, title, uuid, selected, writable);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.button("›").on_hover_text(title).clicked()
            })
            .inner
        })
        .inner
    })
    .inner
}

fn subscription_radio(
    ui: &mut egui::Ui,
    title: &str,
    uuid: Option<&str>,
    selected: &mut Option<String>,
    writable: bool,
) {
    let label_width =
        (ui.available_width() - DETAIL_BUTTON_WIDTH - ui.spacing().item_spacing.x).max(0.0);
    ui.allocate_ui_with_layout(
        egui::vec2(label_width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let radio = egui::RadioButton::new(selected.as_deref() == uuid, title);
            if ui.add_enabled(writable, radio).clicked() {
                *selected = uuid.map(str::to_owned);
            }
        },
    );
}

fn assignment_choice(
    ui: &mut egui::Ui,
    locale: Locale,
    profiles: &[RoutingProfile],
    selected: &mut Option<String>,
    fallback_key: Key,
) {
    let fallback = localization::text(locale, fallback_key);
    let title = profiles
        .iter()
        .find(|profile| Some(profile.uuid.as_str()) == selected.as_deref())
        .map_or(fallback, |profile| profile.input.title.as_str());
    setting_row(ui, localization::text(locale, Key::RoutingProfile), |ui| {
        selector(
            ui,
            "routing-assignment",
            super::CONTROL_WIDTH,
            title,
            |ui| {
                assignment_options(ui, profiles, selected, fallback);
            },
        );
    });
}

fn assignment_options(
    ui: &mut egui::Ui,
    profiles: &[RoutingProfile],
    selected: &mut Option<String>,
    fallback: &str,
) {
    select_value(ui, selected, None, fallback);
    for profile in profiles {
        select_value(
            ui,
            selected,
            Some(profile.uuid.clone()),
            &profile.input.title,
        );
    }
}

fn built_in_profile(ui: &mut egui::Ui, locale: Locale, preview: bool) {
    let tr = |key| localization::text(locale, key);
    ui.label(tr(Key::RoutingBuiltInFallback));
    ui.add_space(GROUP_GAP);
    group(ui, None, |ui| {
        value_label(
            ui,
            tr(Key::RoutingProfileTitle),
            tr(Key::RoutingDefaultProfile),
        );
    });
    geo_card(ui, locale, "geoip", preview.then_some(PREVIEW_GEOIP));
    geo_card(ui, locale, "geosite", preview.then_some(PREVIEW_GEOSITE));
    built_in_dns(ui, locale, preview);
}

fn built_in_dns(ui: &mut egui::Ui, locale: Locale, preview: bool) {
    let tr = |key| localization::text(locale, key);
    group(ui, Some(tr(Key::RoutingDnsSettings)), |ui| {
        let dns = [
            (Key::RoutingDnsType, "DoH"),
            (
                Key::RoutingDnsDomain,
                "https://cloudflare-dns.com/dns-query",
            ),
            (Key::RoutingDnsIp, "1.1.1.1"),
        ];
        for (index, (key, example)) in dns.into_iter().enumerate() {
            if index != 0 {
                divider(ui);
            }
            value_label(ui, tr(key), if preview { example } else { "—" });
        }
    });
}

fn value_label(ui: &mut egui::Ui, title: &str, value: &str) {
    setting_row(ui, title, |ui| {
        ui.add(egui::Label::new(value).truncate())
            .on_hover_text(value);
    });
}

fn geo_card(ui: &mut egui::Ui, locale: Locale, name: &str, source: Option<&str>) {
    let tr = |key| localization::text(locale, key);
    ui.push_id(name, |ui| {
        group(ui, Some(name), |ui| {
            value_label(ui, tr(Key::RoutingSource), source.unwrap_or("—"));
            divider(ui);
            setting_row(ui, tr(Key::RoutingLastUpdated), |ui| {
                unavailable_menu_item(ui, locale, Key::Refresh);
                ui.weak("—");
            });
        });
    });
}

mod editor;
use editor::{dialog_buttons, profile_editor, routing_dialog_width, unavailable_menu_item};
