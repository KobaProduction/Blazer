use super::*;

pub(in crate::view::widgets::screens) fn group(
    ui: &mut egui::Ui,
    title: Option<&str>,
    rows: impl FnOnce(&mut egui::Ui),
) {
    if let Some(title) = title {
        ui.strong(title);
        ui.add_space(4.0);
    }
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(5)
        .inner_margin(egui::Margin::symmetric(GROUP_MARGIN, 3))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            rows(ui);
        });
    ui.add_space(GROUP_GAP);
}

pub(in crate::view::widgets::screens) fn divider(ui: &mut egui::Ui) {
    ui.add(egui::Separator::default().spacing(0.0));
}

pub(super) fn row_note(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(ROW_INSET, 4))
        .show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(text).weak()).wrap());
        });
}

const HIGHLIGHT_INSET: i8 = 2;

pub(super) fn link_row(ui: &mut egui::Ui, label: &str) -> bool {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(0, HIGHLIGHT_INSET))
        .show(ui, |ui| {
            ui.spacing_mut().button_padding = egui::vec2(f32::from(ROW_INSET), 4.0);
            let visuals = ui.visuals_mut();
            for state in [&mut visuals.widgets.hovered, &mut visuals.widgets.active] {
                state.expansion = 0.0;
            }
            link_button(ui, label)
        })
        .inner
}

fn link_button(ui: &mut egui::Ui, label: &str) -> bool {
    let title = egui::RichText::new(label).color(ui.visuals().strong_text_color());
    let chevron = chevron();
    ui.add_sized(
        [
            ui.available_width(),
            ROW_HEIGHT - f32::from(2 * HIGHLIGHT_INSET),
        ],
        egui::Button::new(title)
            .right_text(chevron)
            .gap(ROW_CONTENT_GAP)
            .corner_radius(5)
            .frame_when_inactive(false)
            .truncate(),
    )
    .on_hover_text(label)
    .clicked()
}

fn chevron() -> egui::Atom<'static> {
    egui::Atom::paint(egui::vec2(8.0, 12.0), |ui, args| {
        let center = args.rect.center();
        ui.painter().add(egui::Shape::line(
            vec![
                center + egui::vec2(-2.0, -4.0),
                center + egui::vec2(2.0, 0.0),
                center + egui::vec2(-2.0, 4.0),
            ],
            egui::Stroke::new(1.5, args.fallback_text_color),
        ));
    })
}

pub(in crate::view::widgets::screens) fn setting_row(
    ui: &mut egui::Ui,
    label: &str,
    value: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(ROW_INSET, 0))
        .show(ui, |ui| {
            let width = ui.available_width();
            let label = egui::RichText::new(label).color(ui.visuals().strong_text_color());
            let value_layout = egui::Layout::right_to_left(egui::Align::Center);
            if width < COMPACT_ROW_WIDTH {
                compact_row(ui, label, value_layout, value);
            } else {
                wide_row(ui, label, value_layout, value);
            }
        });
}

fn compact_row(
    ui: &mut egui::Ui,
    label: egui::RichText,
    value_layout: egui::Layout,
    value: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    ui.set_min_width(width);
    ui.add_space(4.0);
    ui.add(egui::Label::new(label).wrap());
    ui.add_space(4.0);
    ui.allocate_ui_with_layout(
        egui::vec2(width, SELECTOR_HEIGHT),
        value_layout.with_main_wrap(true),
        value,
    );
    ui.add_space(4.0);
}

fn wide_row(
    ui: &mut egui::Ui,
    label: egui::RichText,
    value_layout: egui::Layout,
    value: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    let label_width = (width - ENTRY_WIDTH - ROW_CONTENT_GAP).min(width * 0.63);
    ui.allocate_ui_with_layout(
        egui::vec2(width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = ROW_CONTENT_GAP;
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, ROW_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| ui.add(egui::Label::new(label).wrap()),
            );
            ui.with_layout(value_layout, value);
        },
    );
}

pub(super) fn toggle_row(ui: &mut egui::Ui, locale: Locale, key: Key, value: &mut bool) {
    setting_row(ui, localization::text(locale, key), |ui| {
        toggle(ui, locale, key, value);
    });
}

pub(in crate::view::widgets) fn toggle(
    ui: &mut egui::Ui,
    locale: Locale,
    key: Key,
    value: &mut bool,
) -> egui::Response {
    let (rect, mut response) =
        ui.allocate_exact_size(egui::vec2(TOGGLE_WIDTH, 19.0), egui::Sense::click());
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Switch,
            ui.is_enabled(),
            *value,
            localization::text(locale, key),
        )
    });
    paint_toggle(ui, rect, &response, *value);
    ui.label(toggle_state(locale, *value));
    response
}

fn paint_toggle(ui: &egui::Ui, rect: egui::Rect, response: &egui::Response, value: bool) {
    let visuals = ui.visuals();
    let (fill, thumb) = if value {
        (visuals.hyperlink_color, visuals.extreme_bg_color)
    } else {
        (visuals.widgets.inactive.bg_fill, visuals.text_color())
    };
    let thumb_x = if value {
        rect.right() - 9.5
    } else {
        rect.left() + 9.5
    };
    let stroke = ui.style().interact(response).bg_stroke;
    ui.painter()
        .rect(rect, 10, fill, stroke, egui::StrokeKind::Inside);
    ui.painter()
        .circle_filled(egui::pos2(thumb_x, rect.center().y), 6.5, thumb);
}

pub(in crate::view::widgets) fn toggle_width(ui: &egui::Ui, locale: Locale, value: bool) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            toggle_state(locale, value).to_owned(),
            font,
            egui::Color32::WHITE,
        )
    });
    TOGGLE_WIDTH + ui.spacing().item_spacing.x + text.size().x.ceil()
}

pub(super) fn toggle_state(locale: Locale, value: bool) -> &'static str {
    let state = if value {
        Key::SettingEnabled
    } else {
        Key::SettingDisabled
    };
    localization::text(locale, state)
}

pub(super) fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    let label = options
        .iter()
        .find(|(option, _)| *option == *value)
        .map_or("", |(_, label)| *label);
    selector(ui, id, CONTROL_WIDTH, label, |ui| {
        for &(option, label) in options {
            select_value(ui, value, option, label);
        }
    });
}

pub(super) fn choice_row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    locale: Locale,
    key: Key,
    value: &mut T,
    options: &[(T, Key)],
) {
    let label = options
        .iter()
        .find(|(option, _)| *option == *value)
        .map_or("", |(_, key)| localization::text(locale, *key));
    setting_row(ui, localization::text(locale, key), |ui| {
        selector(ui, key.id(), CONTROL_WIDTH, label, |ui| {
            for &(option, key) in options {
                select_value(ui, value, option, localization::text(locale, key));
            }
        });
    });
}

pub(super) fn text_row(ui: &mut egui::Ui, locale: Locale, key: Key, value: &mut String) {
    let label = localization::text(locale, key);
    setting_row(ui, label, |ui| {
        TextActions::Private.show(
            ui,
            locale,
            roomy_input(value, ENTRY_WIDTH.min(ui.available_width()))
                .id_salt(key.id())
                .hint_text(label),
        );
    });
}
