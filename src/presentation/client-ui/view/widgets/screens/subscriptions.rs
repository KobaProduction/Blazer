use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local};
use vpn_presentation::session::{
    ProfileLatency, ProfileSummary, ProviderDisplay, ProviderNotice, ProviderNoticeColor,
    ProviderSort, ProviderSubscriptionSummary, SubscriptionExpiry, SubscriptionSummary,
    SubscriptionUsage, UnavailableProfile,
};

use super::ViewFrame;
use crate::view::settings_state::{PingDisplay, ServerSort};
use crate::view::theme;
use crate::view::view_model::{ConfigurationKind, Screen};
use crate::view::widgets::controls::{SELECTOR_HEIGHT, more_button, paint_spinner, roomy_input};
use crate::view::widgets::icons::{Icon, paint_failure_badge};
use crate::view::widgets::text_edit::TextActions;
use vpn_presentation::localization::{Key, Locale};
use vpn_presentation::model::{self as viewmodel, Intent, Removal};

enum ServerRow<'a> {
    Available(&'a ProfileSummary),
    Unavailable(&'a UnavailableProfile),
}

impl ServerRow<'_> {
    fn name(&self, locale: Locale) -> &str {
        match self {
            Self::Available(profile) => &profile.name,
            Self::Unavailable(profile) => viewmodel::unavailable_profile_name(locale, profile),
        }
    }
}

type ServerGroups<'a> = HashMap<Option<&'a str>, Vec<ServerRow<'a>>>;
const TOOL_GAP: f32 = 4.0;
const TOOL_SIZE: f32 = 34.0;

const TOOL_SPINNER_SIZE: f32 = 15.0;

mod provider;

mod groups;

impl<'a> ViewFrame<'a> {
    pub(super) fn home_catalog(&mut self, ui: &mut egui::Ui) {
        let layout = self.layout;
        layout.scroll_frame().show(ui, |ui| {
            layout.scroll_header(ui, |ui| self.catalog_header(ui));
            layout.vertical_scroll(ui, "server-catalog", |ui| self.catalog_contents(ui));
        });
    }

    pub(super) fn catalog_header(&mut self, ui: &mut egui::Ui) {
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), TOOL_SIZE),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                self.catalog_toolbar(ui);
            },
        );
        ui.add_space(3.0);
        if self.snapshot.profiles.is_empty() {
            self.catalog_search(ui);
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = TOOL_GAP;
                let width = self.search_width(ui);
                ui.allocate_ui(egui::vec2(width, TOOL_SIZE), |ui| self.catalog_search(ui));
                self.ping_button(ui, Key::PingAll, None);
            });
        }
        ui.add_space(3.0);
        self.error_banner(ui);
    }
    fn search_width(&self, ui: &egui::Ui) -> f32 {
        let label = ui.painter().layout_no_wrap(
            self.tr(Key::PingAll).to_owned(),
            egui::TextStyle::Button.resolve(ui.style()),
            ui.visuals().text_color(),
        );
        let button_width = (label.size().x + 2.0 * ui.spacing().button_padding.x)
            .ceil()
            .max(76.0);
        (ui.available_width() - button_width - TOOL_GAP).max(0.0)
    }
    fn catalog_toolbar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = TOOL_GAP;
        self.catalog_add(ui);
        if let Some(closed) = self.catalog_groups_closed() {
            catalog_menu_button(ui, self.tr(Key::ConfigurationCatalogActions), |ui| {
                self.catalog_menu(ui, closed)
            });
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            self.catalog_title(ui)
        });
    }

    fn catalog_title(&self, ui: &mut egui::Ui) {
        let size = if ui.available_width() < 200.0 {
            20.0
        } else {
            26.0
        };
        ui.add(
            egui::Label::new(
                egui::RichText::new(self.tr(Screen::Home.key()))
                    .size(size)
                    .strong(),
            )
            .truncate(),
        );
    }

    fn catalog_add(&mut self, ui: &mut egui::Ui) {
        let enabled = !self.snapshot.busy && !self.saving_mode;
        let button = catalog_icon_button(ui, self.tr(Key::Add), enabled)
            .on_disabled_hover_text(self.tr(Key::Working));
        Icon::Add.paint(
            ui.painter(),
            button.rect.center(),
            ui.style().interact(&button).fg_stroke.color,
        );
        egui::Popup::menu(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .show(|ui| self.add_menu(ui));
    }

    pub(super) fn catalog_contents(&mut self, ui: &mut egui::Ui) {
        self.policy_warning(ui);
        let query = self.view.search.trim().to_lowercase();
        let groups = self.server_groups(&query);
        self.catalog_groups(ui, &groups, !query.is_empty());
    }

    fn policy_warning(&mut self, ui: &mut egui::Ui) {
        let failures = self.snapshot.anti_dpi_failures;
        if failures == 0 {
            self.view.dismissed_anti_dpi = 0;
        }
        if failures > self.view.dismissed_anti_dpi {
            ui.group(|ui| {
                ui.label(self.tr(Key::AntiDpiFailure));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(self.tr(Key::AntiDpi)).clicked() {
                        self.view.open(Screen::Settings(
                            crate::view::view_model::SettingsPage::AntiDpi,
                        ));
                    }
                    if ui.button(self.tr(Key::Close)).clicked() {
                        self.view.dismissed_anti_dpi = failures;
                    }
                });
            });
        }
    }

    fn catalog_search(&mut self, ui: &mut egui::Ui) {
        let hint = self.tr(Key::SearchConfigurations);
        TextActions::Searchable.show(
            ui,
            self.view.locale,
            roomy_input(&mut self.view.search, ui.available_width())
                .id_salt("servers-search")
                .hint_text(hint)
                .suffix(egui::Atom::paint(egui::Vec2::splat(16.0), |ui, args| {
                    let stroke = egui::Stroke::new(1.25, ui.visuals().weak_text_color());
                    let center = args.rect.center() - egui::Vec2::splat(1.0);
                    ui.painter().circle_stroke(center, 5.0, stroke);
                    ui.painter().line_segment(
                        [
                            center + egui::Vec2::splat(3.5),
                            center + egui::Vec2::splat(7.0),
                        ],
                        stroke,
                    );
                })),
        );
    }

    fn catalog_menu(&mut self, ui: &mut egui::Ui, all_closed: bool) {
        let key = if all_closed {
            Key::ShowGroups
        } else {
            Key::HideGroups
        };
        if ui.button(self.tr(key)).clicked() {
            self.set_groups_collapsed(!all_closed);
            ui.close();
        }
    }

    fn catalog_groups_closed(&self) -> Option<bool> {
        let has_manual_profiles = self
            .snapshot
            .profiles
            .iter()
            .any(|profile| profile.subscription_uuid.is_none());
        let mut collapsible = self
            .snapshot
            .subscriptions
            .iter()
            .map(|subscription| subscription.subscription_uuid.as_str())
            .filter(|uuid| !self.keep_subscription_expanded(uuid))
            .peekable();
        if !has_manual_profiles && collapsible.peek().is_none() {
            return None;
        }
        let manual_closed = !has_manual_profiles || self.view.manual_group_collapsed;
        Some(
            manual_closed
                && collapsible.all(|uuid| self.view.collapsed_subscriptions.contains(uuid)),
        )
    }

    fn set_groups_collapsed(&mut self, collapsed: bool) {
        self.view.manual_group_collapsed = collapsed;
        self.view.collapsed_subscriptions.clear();
        if collapsed {
            for subscription in &self.snapshot.subscriptions {
                let uuid = &subscription.subscription_uuid;
                if !self.keep_subscription_expanded(uuid) {
                    self.view.collapsed_subscriptions.insert(uuid.clone());
                }
            }
        }
    }

    pub(super) fn subscription_provider(
        &self,
        uuid: &str,
    ) -> Option<&'a ProviderSubscriptionSummary> {
        self.snapshot
            .provider_subscriptions
            .iter()
            .find(|provider| provider.subscription_uuid == uuid)
    }

    fn keep_subscription_expanded(&self, uuid: &str) -> bool {
        self.subscription_provider(uuid)
            .is_some_and(|provider| provider.display.keep_expanded)
    }

    fn subscription_pinned(&self, uuid: &str) -> bool {
        self.view
            .pinned_subscriptions
            .get(uuid)
            .copied()
            .or_else(|| self.subscription_provider(uuid)?.display.pin)
            .unwrap_or(false)
    }

    fn server_groups(&self, query: &str) -> ServerGroups<'a> {
        let locale = self.view.locale;

        let mut groups = ServerGroups::new();
        for (group, row) in self.server_rows() {
            if query.is_empty() || row.name(locale).to_lowercase().contains(query) {
                groups.entry(group).or_default().push(row);
            }
        }
        for (uuid, group) in &mut groups {
            match self.group_sort(*uuid) {
                ServerSort::Original => {}
                ServerSort::Alphabetical => {
                    group.sort_by_cached_key(|row| row.name(locale).to_lowercase());
                }
                ServerSort::Ping => group.sort_by_key(|row| self.server_ping_order(row)),
            }
        }
        groups
    }

    fn server_rows(&self) -> impl Iterator<Item = (Option<&'a str>, ServerRow<'a>)> {
        let available = self.snapshot.profiles.iter().map(|profile| {
            (
                profile.subscription_uuid.as_deref(),
                ServerRow::Available(profile),
            )
        });
        let unavailable = self
            .snapshot
            .unavailable_profiles
            .iter()
            .flat_map(|(uuid, profiles)| {
                profiles
                    .iter()
                    .map(move |profile| (Some(uuid.as_str()), ServerRow::Unavailable(profile)))
            });
        available.chain(unavailable)
    }

    fn group_sort(&self, uuid: Option<&str>) -> ServerSort {
        if let Some(sort) = self.view.settings.subscriptions.server_sort_override {
            return sort;
        }
        match uuid.and_then(|uuid| self.subscription_provider(uuid)?.display.sort) {
            Some(ProviderSort::Original) => ServerSort::Original,
            Some(ProviderSort::Latency) => ServerSort::Ping,
            Some(ProviderSort::Alphabetical) => ServerSort::Alphabetical,
            None => ServerSort::default(),
        }
    }

    pub(super) fn group_ping_display(&self, provider: Option<&ProviderDisplay>) -> PingDisplay {
        if let Some(display) = self.view.settings.ping.display_override {
            return display;
        }
        match provider.and_then(|display| display.ping_icon) {
            Some(true) => PingDisplay::Icon,
            Some(false) => PingDisplay::Time,
            None => PingDisplay::default(),
        }
    }

    fn server_ping_order(&self, row: &ServerRow<'_>) -> (u8, u64) {
        let profile_uuid = match row {
            ServerRow::Available(profile) => Some(profile.profile_uuid.as_str()),
            ServerRow::Unavailable(_) => None,
        };
        let Some(profile_uuid) = profile_uuid else {
            return (3, 0);
        };
        match self.snapshot.profile_latencies.get(profile_uuid) {
            Some(ProfileLatency::Reachable { milliseconds }) => (0, *milliseconds),
            Some(_) => (1, 0),
            None => (2, 0),
        }
    }

    fn catalog_groups(&mut self, ui: &mut egui::Ui, groups: &ServerGroups<'_>, searching: bool) {
        if searching && groups.is_empty() {
            ui.weak(self.tr(Key::NoMatchingConfigurations));
            return;
        }
        let manual = groups.get(&None).map(Vec::as_slice).unwrap_or_default();
        if groups.is_empty() && self.snapshot.subscriptions.is_empty() {
            self.empty_catalog(ui);
        } else if !manual.is_empty() {
            self.manual_group(ui, manual);
        }
        self.subscription_groups(ui, groups, searching);
    }

    fn subscription_groups(
        &mut self,
        ui: &mut egui::Ui,
        groups: &ServerGroups<'_>,
        searching: bool,
    ) {
        let snapshot = self.snapshot;
        for pinned in [true, false] {
            for subscription in &snapshot.subscriptions {
                if self.subscription_pinned(&subscription.subscription_uuid) != pinned {
                    continue;
                }
                let profiles = groups
                    .get(&Some(subscription.subscription_uuid.as_str()))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if !searching || !profiles.is_empty() {
                    self.subscription_group(ui, subscription, profiles);
                }
            }
        }
    }

    fn empty_catalog(&mut self, ui: &mut egui::Ui) {
        catalog_group_frame(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(self.tr(Key::NoProfiles));
            let kind = ConfigurationKind::Configuration;
            if ui
                .add_enabled(!self.snapshot.busy, egui::Button::new(self.tr(kind.key())))
                .clicked()
            {
                self.view.open_configuration(kind);
            }
        });
    }

    fn manual_group(&mut self, ui: &mut egui::Ui, profiles: &[ServerRow<'_>]) {
        ui.push_id("manual-servers", |ui| {
            catalog_group_frame(ui).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let closed = self.view.manual_group_collapsed;
                ui.horizontal(|ui| {
                    if self.group_toggle(ui, closed) {
                        self.view.manual_group_collapsed = !closed;
                    }
                    self.manual_heading(ui);
                });
                if !closed {
                    self.catalog_rows(ui, profiles, self.group_ping_display(None));
                }
            });
        });
    }
    fn manual_heading(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            self.ping_button(
                ui,
                Key::PingManual,
                Some(vpn_presentation::session::MANUAL_GROUP),
            );
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(self.tr(Key::ServerList)).strong())
                        .truncate(),
                );
            });
        });
    }
}

mod icons;
use icons::{paint_chevron, paint_pin, paint_refresh_icon};

fn subscription_updated_at(provider: Option<&ProviderSubscriptionSummary>) -> Option<String> {
    provider
        .and_then(|provider| provider.last_success_unix)
        .and_then(|unix| DateTime::from_timestamp(i64::try_from(unix).ok()?, 0))
        .map(|date| {
            date.with_timezone(&Local)
                .format("%d.%m.%Y %H:%M")
                .to_string()
        })
}

mod traffic;
use traffic::{format_bytes, traffic_bar, traffic_fraction};

fn catalog_group_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(6)
        .inner_margin(4)
        .outer_margin(egui::Margin {
            bottom: 4,
            ..egui::Margin::ZERO
        })
}

fn catalog_menu_button(ui: &mut egui::Ui, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    let (response, _) =
        egui::containers::menu::MenuButton::from_button(more_button(TOOL_SIZE)).ui(ui, contents);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response.on_hover_text(label);
}

fn catalog_icon_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    let button = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .frame_when_inactive(false)
            .min_size(egui::Vec2::splat(TOOL_SIZE)),
    );
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    button.on_hover_text(label)
}

#[cfg(test)]
mod tests;
