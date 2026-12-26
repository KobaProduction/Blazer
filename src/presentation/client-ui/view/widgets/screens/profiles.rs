const SERVER_HEIGHT: f32 = 44.0;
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

mod ping;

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
            let row = ProfileRow::new(rect);
            let response = self.profile_choice(ui, row.select, profile, selected);
            paint_row(ui, rect, selected, &response);
            let labels = Identity::new(&profile.name, &profile.protocol, &profile.protocol);
            server_identity(ui, row.select, labels, row.compact, 0.0);
            self.profile_ping(ui, &row, profile, ping);
            self.profile_editor_button(ui, row.edit, profile);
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
        let labels = Identity::new(name, subtitle, full_subtitle);
        server_identity(ui, rect, labels, rect.width() < 225.0, 6.0);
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

struct ProfileRow {
    select: egui::Rect,
    edit: egui::Rect,
    choice: egui::Rect,
    compact: bool,
}

impl ProfileRow {
    fn new(rect: egui::Rect) -> Self {
        let compact = rect.width() < 225.0;
        let action_width = if compact { 28.0 } else { 34.0 };
        let split = rect.right() - action_width;
        let choice = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom()));
        let mut select_rect = choice;
        select_rect.max.x = (choice.right() - if compact { 48.0 } else { 58.0 }).max(choice.left());
        let edit = egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max);
        Self {
            select: select_rect,
            choice,
            compact,
            edit,
        }
    }

    fn ping_area(&self) -> egui::Rect {
        egui::Rect::from_min_max(
            egui::pos2(self.select.right(), self.choice.top()),
            self.choice.max,
        )
    }
}

struct Identity<'a> {
    name: &'a str,
    subtitle: &'a str,
    subtitle_tooltip: &'a str,
}

impl<'a> Identity<'a> {
    fn new(name: &'a str, subtitle: &'a str, subtitle_tooltip: &'a str) -> Self {
        Self {
            name,
            subtitle,
            subtitle_tooltip,
        }
    }
}

fn server_identity(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    mut labels: Identity<'_>,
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
        labels.name,
    );
    labels.name = server_name(labels.name);
    let left = rect.left() + left_padding;
    let right = (rect.right() - trailing_width).max(left);
    if compact {
        compact_profile_text(ui, rect, left, right, labels);
        return;
    }
    profile_text(ui, rect, (left, right), labels);
}

fn profile_text(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    (left, right): (f32, f32),
    labels: Identity<'_>,
) {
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
    identity_labels(&mut ui, labels);
}

fn identity_labels(
    ui: &mut egui::Ui,
    Identity {
        name,
        subtitle,
        subtitle_tooltip,
    }: Identity<'_>,
) {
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
    labels: Identity<'_>,
) {
    let top = egui::Rect::from_min_max(
        egui::pos2(left, row.top() + 3.0),
        egui::pos2((row.right() - 3.0).max(left), row.center().y),
    );
    let bottom = egui::Rect::from_min_max(
        egui::pos2(left, row.center().y),
        egui::pos2(right, row.bottom() - 2.0),
    );
    compact_labels(ui, top, bottom, labels);
}

fn compact_labels(
    ui: &mut egui::Ui,
    top: egui::Rect,
    bottom: egui::Rect,
    Identity {
        name,
        subtitle,
        subtitle_tooltip,
    }: Identity<'_>,
) {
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
