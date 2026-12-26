use super::*;

pub(super) fn removable_rows(ui: &mut egui::Ui, locale: Locale, values: &mut Vec<String>) {
    let mut remove = None;
    for (index, label) in values.iter().enumerate() {
        setting_row(ui, label, |ui| {
            if ui.button(localization::text(locale, Key::Remove)).clicked() {
                remove = Some(index);
            }
        });
        divider(ui);
    }
    if let Some(index) = remove {
        values.remove(index);
    }
}

pub(super) fn cidr_row(ui: &mut egui::Ui, locale: Locale, advanced: &mut AdvancedSettings) {
    let input_id = ui.make_persistent_id("cidr-input");
    let Some(input) = &mut advanced.cidr_input else {
        start_cidr(ui, locale, advanced, input_id);
        return;
    };
    let (response, keys) = cidr_input(ui, locale, input, input_id);
    let focused = response.has_focus() || response.lost_focus();
    if response.changed() {
        advanced.invalid_cidr = false;
    }
    let add = focused && keys.0;
    let saved = add && save_cidr(ui, advanced, input_id);
    let cancel = saved || (focused && keys.1);
    if cancel {
        advanced.cidr_input = None;
        advanced.invalid_cidr = false;
    }
    cidr_hint(ui, locale, advanced, cancel);
}

fn start_cidr(
    ui: &mut egui::Ui,
    locale: Locale,
    advanced: &mut AdvancedSettings,
    input_id: egui::Id,
) {
    let tr = |key| localization::text(locale, key);
    if link_row(ui, tr(Key::AddCidr)) {
        advanced.cidr_input = Some(String::new());
        ui.memory_mut(|memory| memory.request_focus(input_id));
    }
}

fn cidr_input(
    ui: &mut egui::Ui,
    locale: Locale,
    input: &mut String,
    input_id: egui::Id,
) -> (egui::Response, (bool, bool)) {
    let tr = |key| localization::text(locale, key);
    ui.add_space(4.0);
    let keys = ui.input(|state| {
        (
            state.key_pressed(egui::Key::Enter),
            state.key_pressed(egui::Key::Escape),
        )
    });
    let response = TextActions::Private
        .show(
            ui,
            locale,
            roomy_input(input, ui.available_width())
                .id(input_id)
                .hint_text(tr(Key::CidrInputHint)),
        )
        .response;
    ((*response).clone(), keys)
}

fn save_cidr(ui: &mut egui::Ui, advanced: &mut AdvancedSettings, input_id: egui::Id) -> bool {
    let value = advanced.cidr_input.as_deref().unwrap_or_default().trim();
    if valid_cidr(value) {
        if !advanced.excluded_routes.iter().any(|route| route == value) {
            advanced.excluded_routes.push(value.to_owned());
        }
        true
    } else {
        advanced.invalid_cidr = true;
        ui.memory_mut(|memory| memory.request_focus(input_id));
        false
    }
}

fn cidr_hint(ui: &mut egui::Ui, locale: Locale, advanced: &AdvancedSettings, cancel: bool) {
    let tr = |key| localization::text(locale, key);
    if advanced.invalid_cidr {
        ui.colored_label(ui.visuals().error_fg_color, tr(Key::InvalidInput));
    } else if !cancel {
        ui.weak(tr(Key::CidrKeysHelp));
    }
}

fn valid_cidr(value: &str) -> bool {
    let Some((address, prefix)) = value.split_once('/') else {
        return false;
    };
    match (address.parse::<IpAddr>(), prefix.parse::<u8>()) {
        (Ok(IpAddr::V4(_)), Ok(prefix)) => prefix <= 32,
        (Ok(IpAddr::V6(_)), Ok(prefix)) => prefix <= 128,
        _ => false,
    }
}
