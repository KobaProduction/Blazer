use vpn_presentation::session::{
    ProfileLatency, ProfileSummary, ProfileUnavailableReason, UnavailableProfile,
};

use super::ViewFrame;
use crate::view::settings_state::PingDisplay;
use crate::view::theme;
use crate::view::widgets::connection_controls::CONNECTION_CONTROL_WIDTH;
use crate::view::widgets::controls::SELECTOR_HEIGHT;
use crate::view::widgets::flags::{paint_flag, server_name};
use crate::view::widgets::icons::paint_failure_badge;
use vpn_presentation::localization::Key;
use vpn_presentation::model::{self, Intent};

const SERVER_HEIGHT: f32 = 44.0;

impl ViewFrame<'_> {
    pub(super) fn profile_row(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        ping: PingDisplay,
    ) {
        let selected = self.snapshot.selected_profile_uuid.as_ref() == Some(&profile.profile_uuid);
        ui.push_id(("server", &profile.profile_uuid), |ui| {
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), SERVER_HEIGHT),
                egui::Sense::hover(),
            );
            let compact = rect.width() < 225.0;
            let action_width = if compact { 28.0 } else { 34.0 };
            let split = rect.right() - action_width;
            let choice = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom()));
            let mut select_rect = choice;
            select_rect.max.x =
                (choice.right() - if compact { 48.0 } else { 58.0 }).max(choice.left());
            let response = self.profile_choice(ui, select_rect, profile, selected);
            paint_row(ui, rect, selected, &response);
            server_identity(
                ui,
                select_rect,
                &profile.name,
                &profile.protocol,
                &profile.protocol,
                compact,
                0.0,
            );
            let test =
                egui::Rect::from_min_max(egui::pos2(select_rect.right(), rect.top()), choice.max);
            self.profile_ping(ui, test, profile, ping);
            self.profile_editor_button(
                ui,
                egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max),
                profile,
            );
        });
    }

    pub(super) fn unavailable_profile_row(
        &mut self,
        ui: &mut egui::Ui,
        profile: &UnavailableProfile,
    ) {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), SERVER_HEIGHT),
            egui::Sense::hover(),
        );
        let locale = self.view.locale;
        let name = model::unavailable_profile_name(locale, profile);
        let reason = model::unavailable_profile_reason(locale, profile.reason);
        let full_subtitle = profile
            .protocol
            .as_ref()
            .map(|protocol| format!("{reason} · {protocol}"));
        let full_subtitle = full_subtitle.as_deref().unwrap_or(reason);
        let subtitle = if profile.reason == ProfileUnavailableReason::UnsupportedXhttpUploadMethod {
            self.tr(Key::ProfileUnsupportedXhttpUploadMethodShort)
        } else {
            full_subtitle
        };
        server_identity(
            ui,
            rect,
            name,
            subtitle,
            full_subtitle,
            rect.width() < 225.0,
            6.0,
        );
    }

    fn profile_choice(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        profile: &ProfileSummary,
        selected: bool,
    ) -> egui::Response {
        let can_select = !self.snapshot.busy && !self.snapshot.cleanup_required;
        let enabled = can_select || selected;
        let response = ui
            .add_enabled_ui(enabled, |ui| {
                ui.interact(rect, ui.make_persistent_id("select"), egui::Sense::click())
            })
            .inner;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, &profile.name)
        });
        if response.clicked() && !selected {
            self.emit(Intent::SelectProfile(profile.profile_uuid.clone()));
        }
        let disabled_reason = if self.snapshot.busy {
            Key::Working
        } else {
            Key::ModeFinishFirst
        };
        response.on_disabled_hover_text(self.tr(disabled_reason))
    }

    fn profile_ping(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        profile: &ProfileSummary,
        display: PingDisplay,
    ) {
        if self.profile_probe_pending(profile) {
            self.profile_ping_at(ui, rect, profile, display);
            return;
        }
        let latency = self.profile_latency(profile);
        let blocked = self.profile_ping_unavailable(Some(profile));
        let button = self
            .row_test_button(ui, latency, display)
            .frame_when_inactive(false)
            .truncate();
        let response = ui
            .add_enabled_ui(blocked.is_none(), |ui| {
                ui.spacing_mut().button_padding.x = 1.0;
                ui.put(rect, button)
            })
            .inner;
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                blocked.is_none(),
                self.tr(Key::PingTest),
            )
        });
        if let Some(reason) = blocked {
            response.on_disabled_hover_text(self.tr(reason));
            return;
        }
        if response.clicked() {
            self.emit(Intent::ProbeProfile(profile.profile_uuid.clone()));
        }
        if let Some(value) = latency
            && (display == PingDisplay::Icon || !matches!(value, ProfileLatency::Reachable { .. }))
        {
            response.on_hover_text(self.ping_status(value));
        }
    }

    fn row_test_button(
        &self,
        ui: &egui::Ui,
        latency: Option<ProfileLatency>,
        display: PingDisplay,
    ) -> egui::Button<'static> {
        match latency {
            None => egui::Button::new(
                egui::RichText::new(self.tr(Key::TestServer)).color(ui.visuals().hyperlink_color),
            ),
            Some(value @ ProfileLatency::Reachable { milliseconds }) => {
                let color = theme::ping_color(ui.visuals(), milliseconds);
                if display == PingDisplay::Icon {
                    egui::Button::new(egui::Atom::paint(
                        egui::Vec2::splat(8.0),
                        move |ui, args| {
                            ui.painter().circle_filled(args.rect.center(), 4.0, color);
                        },
                    ))
                } else {
                    egui::Button::new(egui::RichText::new(self.ping_status(value)).color(color))
                }
            }
            Some(_) => egui::Button::new(egui::Atom::paint(egui::Vec2::splat(18.0), |ui, args| {
                paint_failure_badge(
                    ui.painter(),
                    args.rect.center(),
                    theme::ping_failure_color(ui.visuals()),
                    ui.visuals().extreme_bg_color,
                );
            })),
        }
    }

    fn profile_ping_at(
        &self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        profile: &ProfileSummary,
        display: PingDisplay,
    ) {
        if self.profile_probe_pending(profile) {
            egui::Spinner::new().paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(14.0)),
            );
            return;
        }
        if let Some(latency) = self.profile_latency(profile) {
            ui.put(rect, |ui: &mut egui::Ui| {
                self.ping_indicator(ui, latency, display)
            });
        }
    }

    pub(super) fn selected_profile_ping(
        &self,
        ui: &mut egui::Ui,
        profile: Option<&ProfileSummary>,
    ) {
        if let Some(profile) = profile
            && (self.profile_probe_pending(profile) || self.profile_latency(profile).is_some())
        {
            let provider = profile
                .subscription_uuid
                .as_deref()
                .and_then(|uuid| self.subscription_provider(uuid))
                .map(|provider| &provider.display);
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 20.0), egui::Sense::hover());
            self.profile_ping_at(ui, rect, profile, self.group_ping_display(provider));
        }
    }

    fn ping_indicator(
        &self,
        ui: &mut egui::Ui,
        latency: ProfileLatency,
        display: PingDisplay,
    ) -> egui::Response {
        let description = self.ping_status(latency);
        let value = match latency {
            ProfileLatency::Reachable { milliseconds } => {
                let color = theme::ping_color(ui.visuals(), milliseconds);
                if display == PingDisplay::Icon {
                    return ping_badge(ui, color, false).on_hover_text(description);
                }
                egui::RichText::new(description.as_str())
                    .small()
                    .color(color)
            }
            _ => {
                let color = theme::ping_failure_color(ui.visuals());
                let badge = ping_badge(ui, color, true);
                badge.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), &description)
                });
                return badge.on_hover_text(description);
            }
        };
        ui.add(
            egui::Label::new(value)
                .selectable(false)
                .truncate()
                .halign(egui::Align::Center),
        )
        .on_hover_text(description)
    }

    pub(in crate::view::widgets) fn profile_ping_button(
        &mut self,
        ui: &mut egui::Ui,
        profile: Option<&ProfileSummary>,
        prominent: bool,
    ) -> bool {
        let pending = profile.is_some_and(|profile| self.profile_probe_pending(profile));
        let label = self.tr(Key::PingTest);
        let mut button = egui::Button::new(label).truncate();
        if pending && !prominent {
            let spinner = egui::Atom::paint(egui::Vec2::splat(14.0), |ui, args| {
                egui::Spinner::new().paint_at(ui, args.rect);
            });
            button = egui::Button::new((label, spinner)).truncate();
        }
        if prominent {
            button = button.min_size(egui::vec2(
                ui.available_width().min(CONNECTION_CONTROL_WIDTH),
                SELECTOR_HEIGHT,
            ));
        }
        let blocked = self.profile_ping_unavailable(profile);
        let response = ui.add_enabled(blocked.is_none(), button);
        if let Some(reason) = blocked {
            response.on_disabled_hover_text(self.tr(reason));
            return false;
        }
        if let Some(profile) = profile {
            let clicked = response.clicked();
            if let Some(latency) = self.profile_latency(profile) {
                response.on_hover_text(self.ping_status(latency));
            }
            if clicked {
                self.emit(Intent::ProbeProfile(profile.profile_uuid.clone()));
                return true;
            }
        }
        false
    }

    fn profile_ping_unavailable(&self, profile: Option<&ProfileSummary>) -> Option<Key> {
        self.probe_blocked()
            .or_else(|| {
                profile
                    .filter(|profile| self.profile_probe_pending(profile))
                    .map(|_| Key::Working)
            })
            .or_else(|| {
                if self.snapshot.profiles.is_empty() {
                    Some(Key::NoAvailableServers)
                } else {
                    profile.is_none().then_some(Key::SelectProfile)
                }
            })
    }

    pub(in crate::view::widgets) fn probe_blocked(&self) -> Option<Key> {
        if self.snapshot.busy || self.view.subscription_refresh.is_some() {
            Some(Key::Working)
        } else if self.snapshot.cleanup_required {
            Some(Key::CleanupRequired)
        } else if !self.snapshot.profile_probe_available {
            Some(Key::PingProxyUnavailable)
        } else {
            None
        }
    }

    fn profile_latency(&self, profile: &ProfileSummary) -> Option<ProfileLatency> {
        self.snapshot
            .profile_latencies
            .get(&profile.profile_uuid)
            .copied()
    }

    fn profile_probe_pending(&self, profile: &ProfileSummary) -> bool {
        self.probe_pending(&profile.profile_uuid)
    }

    fn probe_pending(&self, id: &str) -> bool {
        self.snapshot.profile_probes.get(id).is_some_and(|status| {
            matches!(
                status.state,
                vpn_presentation::session::ProfileProbeState::Queued
                    | vpn_presentation::session::ProfileProbeState::Running
            )
        })
    }

    pub(in crate::view::widgets) fn ping_status(&self, latency: ProfileLatency) -> String {
        match latency {
            ProfileLatency::Reachable { milliseconds } => self.message(
                Key::PingMilliseconds,
                &[("time", &milliseconds.to_string())],
            ),
            ProfileLatency::TimedOut => self.tr(Key::PingTimedOut).to_owned(),
            ProfileLatency::Unreachable => self.tr(Key::PingUnreachable).to_owned(),
            ProfileLatency::CheckUnreachable => self.tr(Key::PingCheckUnreachable).to_owned(),
            ProfileLatency::Failed(error) => {
                let notice = model::ErrorNotice::Client(error);
                notice
                    .text_with_code(self.view.locale, notice.key())
                    .into_owned()
            }
        }
    }

    fn profile_editor_button(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        profile: &ProfileSummary,
    ) {
        let button = egui::Button::new("›").frame_when_inactive(false);
        let label = self.tr(Key::EditConfiguration);
        let response = ui.put(rect, button);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        if response.on_hover_text(label).clicked() {
            self.view.open_profile_editor(profile);
        }
    }
}

fn ping_badge(ui: &mut egui::Ui, color: egui::Color32, cross: bool) -> egui::Response {
    let diameter: f32 = if cross { 18.0 } else { 8.0 };
    let size = egui::vec2(
        ui.available_width(),
        diameter.max(ui.text_style_height(&egui::TextStyle::Small)),
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    if cross {
        paint_failure_badge(
            ui.painter(),
            rect.center(),
            color,
            ui.visuals().extreme_bg_color,
        );
    } else {
        ui.painter()
            .circle_filled(rect.center(), diameter * 0.5, color);
    }
    response
}

fn server_identity(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    name: &str,
    subtitle: &str,
    subtitle_tooltip: &str,
    compact: bool,
    trailing_width: f32,
) {
    let (badge_x, badge_size, left_padding) = if compact {
        (16.0, 18.0, 33.0)
    } else {
        (20.0, 22.0, 38.0)
    };
    paint_server_flag(
        ui,
        egui::pos2(rect.left() + badge_x, rect.center().y),
        badge_size,
        name,
    );
    let name = server_name(name);
    let left = rect.left() + left_padding;
    let right = (rect.right() - trailing_width).max(left);
    if compact {
        compact_profile_text(ui, rect, left, right, name, subtitle, subtitle_tooltip);
        return;
    }
    let identity = egui::Rect::from_min_max(
        egui::pos2(left, rect.top() + 5.0),
        egui::pos2(right, rect.bottom() - 4.0),
    );
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("identity")
            .max_rect(identity)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    ui.spacing_mut().item_spacing.y = 1.0;
    ui.add(
        egui::Label::new(egui::RichText::new(name).strong())
            .selectable(false)
            .truncate(),
    )
    .on_hover_text(name);
    ui.add(
        egui::Label::new(egui::RichText::new(subtitle).size(11.0).weak())
            .selectable(false)
            .truncate(),
    )
    .on_hover_text(subtitle_tooltip);
}

fn compact_profile_text(
    ui: &mut egui::Ui,
    row: egui::Rect,
    left: f32,
    right: f32,
    name: &str,
    subtitle: &str,
    subtitle_tooltip: &str,
) {
    let top = egui::Rect::from_min_max(
        egui::pos2(left, row.top() + 3.0),
        egui::pos2((row.right() - 3.0).max(left), row.center().y),
    );
    let bottom = egui::Rect::from_min_max(
        egui::pos2(left, row.center().y),
        egui::pos2(right, row.bottom() - 2.0),
    );
    let labels = [
        ("name", top, egui::RichText::new(name).strong(), name),
        (
            "protocol",
            bottom,
            egui::RichText::new(subtitle).weak(),
            subtitle_tooltip,
        ),
    ];
    for (key, rect, text, tooltip) in labels {
        let mut line = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(key)
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        line.add(egui::Label::new(text).selectable(false).truncate())
            .on_hover_text(tooltip);
    }
}

fn paint_row(ui: &egui::Ui, rect: egui::Rect, selected: bool, response: &egui::Response) {
    let visuals = ui.visuals();
    let highlight = rect.shrink2(egui::vec2(0.0, 2.0));
    if selected || response.hovered() || response.has_focus() {
        let fill = if selected {
            visuals.selection.bg_fill
        } else {
            visuals.widgets.hovered.bg_fill
        };
        ui.painter().rect_filled(highlight, 4, fill);
    }
    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(highlight.min, egui::vec2(3.0, highlight.height())),
            2,
            ui.visuals().hyperlink_color,
        );
    }
}

pub(super) fn paint_server_flag(ui: &egui::Ui, center: egui::Pos2, size: f32, name: &str) {
    let rect = egui::Rect::from_center_size(center, egui::vec2(size, size * 0.72));
    if paint_flag(ui, rect, name) {
        return;
    }
    let visuals = ui.visuals();
    let painter = ui.painter();
    painter.rect_filled(rect, 4, visuals.widgets.inactive.bg_fill);
    let points = [(-0.21, 0.23), (-0.21, -0.23), (0.22, -0.16), (-0.21, 0.02)];
    let points = points
        .into_iter()
        .map(|(x, y)| center + egui::vec2(x, y) * size)
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.25, visuals.weak_text_color()),
    ));
}
