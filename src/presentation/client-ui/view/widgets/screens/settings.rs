mod core;
mod ping;
mod routing;
mod sections;
mod telemetry;
mod url_schemes;

use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::{self, Intent};
use vpn_presentation::session::{ConnectionMode, Language};

use super::ViewFrame;
use crate::view::settings_state::{DesktopTheme, PreferredIp, ViewSettings};
use crate::view::view_model::{Screen, SettingsPage};
use crate::view::widgets::controls::{SELECTOR_HEIGHT, roomy_input, select_value, selector};
use crate::view::widgets::layout::modal_content_width;
use crate::view::widgets::text_edit::TextActions;

pub(super) const ROW_HEIGHT: f32 = 44.0;
const GROUP_GAP: f32 = 14.0;
const CONTROL_WIDTH: f32 = 205.0;
const TOGGLE_WIDTH: f32 = 34.0;
const ENTRY_WIDTH: f32 = 220.0;
const GROUP_MARGIN: i8 = 12;
const COMPACT_ROW_WIDTH: f32 = 335.0;
const ROW_INSET: i8 = 10;
const ROW_CONTENT_GAP: f32 = 12.0;

impl ViewFrame<'_> {
    pub(super) fn settings(&mut self, ui: &mut egui::Ui, page: SettingsPage) {
        match page {
            SettingsPage::Index => self.settings_index(ui),
            SettingsPage::Advanced => self.advanced_settings(ui),
            SettingsPage::ExcludedRoutes => self.excluded_routes(ui),
            SettingsPage::AntiDpi => self.anti_dpi_settings(ui),
            SettingsPage::Routing => self.routing_settings(ui),
            SettingsPage::RoutingProfile => self.routing_profile(ui),
            SettingsPage::SubscriptionRouting => self.subscription_routing(ui),
            other => self.preference_page(ui, other),
        }
        if matches!(
            page,
            SettingsPage::Routing
                | SettingsPage::SubscriptionRouting
                | SettingsPage::RoutingProfile
        ) {
            self.routing_dialog(ui);
        }
    }

    fn preference_page(&mut self, ui: &mut egui::Ui, page: SettingsPage) {
        match page {
            SettingsPage::Subscriptions => self.subscription_settings(ui),
            SettingsPage::Subscription => self.provider_settings(ui),
            SettingsPage::Ping => self.ping_settings(ui),
            SettingsPage::Inbounds => self.inbounds(ui),
            SettingsPage::PerAppProxy => self.per_app_proxy(ui),
            SettingsPage::UrlSchemes => self.url_schemes(ui),
            SettingsPage::Logs => self.logs(ui),
            SettingsPage::Telemetry => self.telemetry_settings(ui),
            SettingsPage::About => self.about(ui),
            SettingsPage::Index
            | SettingsPage::Advanced
            | SettingsPage::ExcludedRoutes
            | SettingsPage::AntiDpi
            | SettingsPage::Routing
            | SettingsPage::RoutingProfile
            | SettingsPage::SubscriptionRouting => unreachable!("handled by settings"),
        }
    }

    fn settings_index(&mut self, ui: &mut egui::Ui) {
        self.interface_settings(ui);
        self.switch_settings(ui);
        self.tunnel_settings(ui);
        self.proxy_core_selection(ui);
        self.advanced_links(ui);
        self.other_settings(ui);
    }

    fn interface_settings(&mut self, ui: &mut egui::Ui) {
        let locale = self.view.locale;
        group(ui, Some(self.tr(Key::InterfaceSettings)), |ui| {
            setting_row(ui, self.tr(Key::Language), |ui| self.language_picker(ui));
            divider(ui);
            choice_row(
                ui,
                locale,
                Key::Theme,
                &mut self.view.settings.interface.theme,
                &[
                    (DesktopTheme::System, Key::ThemeSystem),
                    (DesktopTheme::Dark, Key::ThemeDark),
                    (DesktopTheme::Light, Key::ThemeLight),
                ],
            );
            divider(ui);
            self.interface_rows(ui);
        });
    }

    fn switch_settings(&mut self, ui: &mut egui::Ui) {
        group(ui, None, |ui| {
            self.page_link(ui, Key::AntiDpi, SettingsPage::AntiDpi);
        });
    }

    fn tunnel_settings(&mut self, ui: &mut egui::Ui) {
        let locale = self.view.locale;
        group(ui, Some(self.tr(Key::TunnelSettings)), |ui| {
            self.page_link(ui, Key::RoutingRules, SettingsPage::Routing);
            divider(ui);
            if self.view.preview && self.tun_selected() {
                self.page_link(ui, Key::PerAppProxy, SettingsPage::PerAppProxy);
                divider(ui);
            }
            let settings = &mut self.view.settings.tunnel;

            toggle_row(ui, locale, Key::Multiplex, &mut settings.multiplex);
            divider(ui);
            self.preferred_ip(ui, locale);
            divider(ui);
            self.page_link(ui, Key::Inbounds, SettingsPage::Inbounds);
        });
        ui.weak(self.tr(Key::SettingsPreviewOnly));
        ui.add_space(GROUP_GAP);
    }

    fn preferred_ip(&mut self, ui: &mut egui::Ui, locale: Locale) {
        setting_row(ui, self.tr(Key::PreferredIp), |ui| {
            choice(
                ui,
                Key::PreferredIp.id(),
                &mut self.view.settings.tunnel.preferred_ip,
                &[
                    (
                        PreferredIp::Automatic,
                        localization::text(locale, Key::Automatic),
                    ),
                    (PreferredIp::V4, "IPv4"),
                    (PreferredIp::V6, "IPv6"),
                ],
            );
        });
    }

    fn advanced_links(&mut self, ui: &mut egui::Ui) {
        let locale = self.view.locale;
        group(ui, None, |ui| {
            self.page_link(ui, Key::AdvancedSettings, SettingsPage::Advanced);
            divider(ui);
            self.page_link(ui, Key::Subscriptions, SettingsPage::Subscriptions);
            divider(ui);
            self.page_link(ui, Key::Ping, SettingsPage::Ping);
            divider(ui);
            toggle_row(
                ui,
                locale,
                Key::AllowLan,
                &mut self.view.settings.tunnel.allow_lan,
            );
        });
    }

    fn other_settings(&mut self, ui: &mut egui::Ui) {
        group(ui, Some(self.tr(Key::OtherSettings)), |ui| {
            self.page_link(ui, Key::Logs, SettingsPage::Logs);
            divider(ui);
            self.page_link(ui, Key::OpenTelemetry, SettingsPage::Telemetry);
            divider(ui);
            if link_row(ui, self.tr(Key::ResetSettings)) {
                self.view.settings.confirm_reset = true;
            }
        });
        self.about_links(ui);
        self.reset_settings_dialog(ui);
    }

    fn about_links(&mut self, ui: &mut egui::Ui) {
        group(ui, None, |ui| {
            self.page_link(ui, Key::About, SettingsPage::About);
            divider(ui);
            if link_row(ui, self.tr(Key::Faq)) {
                let url = match self.view.locale {
                    Locale::Russian => "https://www.happ.su/main/ru/faq",
                    Locale::English => "https://www.happ.su/main/faq",
                };
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
            divider(ui);
            self.page_link(ui, Key::UrlSchemes, SettingsPage::UrlSchemes);
        });
    }

    fn reset_settings_dialog(&mut self, ui: &mut egui::Ui) {
        if !self.view.settings.confirm_reset {
            return;
        }
        let modal = egui::Modal::new(ui.make_persistent_id("reset-settings"))
            .show(ui.ctx(), |ui| self.reset_actions(ui));
        let (cancel, reset) = modal.inner;
        if reset {
            self.view.settings = ViewSettings::default();
            self.view.subscription_routing_uuid = None;
        } else if cancel || modal.should_close() {
            self.view.settings.confirm_reset = false;
        }
    }

    fn reset_actions(&self, ui: &mut egui::Ui) -> (bool, bool) {
        use crate::view::widgets::controls::{primary_action, secondary_action};
        ui.set_width(modal_content_width(ui, 380.0, 32.0));
        ui.heading(self.tr(Key::ResetSettings));
        ui.label(self.tr(Key::ResetSettingsConfirm));
        ui.horizontal_wrapped(|ui| {
            let cancel = ui.add(secondary_action(ui, self.tr(Key::Cancel))).clicked();
            let reset = ui
                .add(primary_action(ui, self.tr(Key::ResetSettings)))
                .clicked();
            (cancel, reset)
        })
        .inner
    }

    fn language_picker(&mut self, ui: &mut egui::Ui) {
        let mut language = self.snapshot.language;
        choice(
            ui,
            Key::Language.id(),
            &mut language,
            &[
                (Language::Russian, self.tr(Key::Russian)),
                (Language::English, self.tr(Key::English)),
            ],
        );
        if language != self.snapshot.language {
            self.emit(Intent::ChangeLanguage(language));
        }
    }

    fn page_link(&mut self, ui: &mut egui::Ui, key: Key, page: SettingsPage) {
        if link_row(ui, self.tr(key)) {
            self.view.open(Screen::Settings(page));
        }
    }

    fn tun_selected(&self) -> bool {
        self.snapshot.selected_mode == ConnectionMode::Tun && self.snapshot.mode_capabilities.tun
    }

    fn mode_toggle(&mut self, ui: &mut egui::Ui, key: Key, mode: ConnectionMode) {
        let is_selected = self.snapshot.selected_mode == mode;
        let (enabled, reason) = self.mode_availability(mode);
        let mut next = is_selected;
        let locale = self.view.locale;
        setting_row(ui, self.tr(key), |ui| {
            ui.add_enabled_ui(enabled, |ui| toggle(ui, locale, key, &mut next))
                .inner
                .on_disabled_hover_text(self.tr(reason));
        });
        if next != is_selected {
            self.emit(Intent::ChangeMode(if next {
                mode
            } else {
                ConnectionMode::LocalProxy
            }));
        }
    }
    fn mode_availability(&self, mode: ConnectionMode) -> (bool, Key) {
        let is_selected = self.snapshot.selected_mode == mode;
        let available = model::mode_available(mode, self.snapshot.mode_capabilities);
        let idle = !(self.snapshot.busy || self.saving_mode || self.snapshot.cleanup_required)
            && self.snapshot.active_mode.is_none();
        let other_mode =
            model::mode_available(ConnectionMode::LocalProxy, self.snapshot.mode_capabilities);
        let selectable = available && (!is_selected || other_mode);
        let enabled = idle && selectable;
        let reason = if !selectable {
            Key::ModeUnavailable
        } else if self.snapshot.busy || self.saving_mode {
            Key::Working
        } else {
            Key::ModeFinishFirst
        };
        (enabled, reason)
    }
}

mod rows;
use rows::{choice, choice_row, link_row, row_note, text_row, toggle_row};
pub(super) use rows::{divider, group, setting_row};
pub(in crate::view::widgets) use rows::{toggle, toggle_width};

#[cfg(test)]
mod layout_tests;
