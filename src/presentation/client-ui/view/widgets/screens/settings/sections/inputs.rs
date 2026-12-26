use super::*;
use crate::view::widgets::controls::primary_action;

pub(super) fn subscription_user_agent(
    ui: &mut egui::Ui,
    locale: Locale,
    saved: Option<&Secret>,
    enabled: bool,
    draft: &mut Option<String>,
) -> Option<Intent> {
    let tr = |key| localization::text(locale, key);
    let saved = saved.map_or("", Secret::expose);
    let mut input = draft.clone().unwrap_or_else(|| saved.to_owned());
    let enter = user_agent_row(ui, locale, saved, (&mut input, draft), enabled);
    ui.weak(tr(Key::SubscriptionUserAgentHelp));
    let valid = valid_user_agent(ui, locale, &input);
    let can_save = enabled && valid && input != saved;
    let clicked = save_button(ui, locale, can_save);
    (can_save && (clicked || enter))
        .then(|| Intent::SetSubscriptionUserAgent((!input.is_empty()).then(|| Secret::new(input))))
}

fn user_agent_row(
    ui: &mut egui::Ui,
    locale: Locale,
    saved: &str,
    edit: (&mut String, &mut Option<String>),
    enabled: bool,
) -> bool {
    let (input, draft) = edit;
    let tr = |key| localization::text(locale, key);
    let mut enter = false;
    setting_row(ui, tr(Key::SubscriptionUserAgent), |ui| {
        let response = ui
            .add_enabled_ui(enabled, |ui| user_agent_input(ui, locale, input))
            .inner;
        if response.changed() {
            *draft = Some(input.clone());
        }
        if !response.has_focus() && input.as_str() == saved {
            *draft = None;
        }
        enter = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    });
    enter
}

fn user_agent_input(ui: &mut egui::Ui, locale: Locale, input: &mut String) -> egui::Response {
    let field = TextActions::Private.show(
        ui,
        locale,
        roomy_input(input, 240.0)
            .id_salt(Key::SubscriptionUserAgent.id())
            .hint_text(DEFAULT_SUBSCRIPTION_USER_AGENT)
            .char_limit(MAX_SUBSCRIPTION_USER_AGENT_BYTES),
    );
    (*field.response).clone()
}

fn valid_user_agent(ui: &mut egui::Ui, locale: Locale, input: &str) -> bool {
    let tr = |key| localization::text(locale, key);
    let valid = input.is_empty() || validate_subscription_user_agent(input).is_ok();
    if !valid {
        ui.colored_label(
            ui.visuals().error_fg_color,
            tr(Key::SubscriptionUserAgentInvalid),
        );
    }
    valid
}

fn save_button(ui: &mut egui::Ui, locale: Locale, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        primary_action(ui, localization::text(locale, Key::Save)),
    )
    .clicked()
}

pub(super) fn inbound_port(
    ui: &mut egui::Ui,
    locale: Locale,
    saved: u16,
    enabled: bool,
    draft: &mut Option<String>,
) -> Option<u16> {
    let tr = |key| localization::text(locale, key);
    let mut input = draft.clone().unwrap_or_else(|| saved.to_string());
    let (submit, focused) = port_row(ui, locale, &mut input, draft, enabled);
    let port = input.parse::<u16>().ok();
    if port == Some(saved) && !focused {
        *draft = None;
    }
    if port.is_none() {
        ui.colored_label(ui.visuals().error_fg_color, tr(Key::InboundPortInvalid));
    }
    let can_save = enabled && port.is_some_and(|value| value != saved);
    let clicked = save_button(ui, locale, can_save);
    port.filter(|_| can_save && (submit || clicked))
}

fn port_row(
    ui: &mut egui::Ui,
    locale: Locale,
    input: &mut String,
    draft: &mut Option<String>,
    enabled: bool,
) -> (bool, bool) {
    let tr = |key| localization::text(locale, key);
    let mut submit = false;
    let mut focused = false;
    setting_row(ui, tr(Key::InboundPort), |ui| {
        let response = ui
            .add_enabled_ui(enabled, |ui| port_input(ui, locale, input))
            .inner;
        if !enabled {
            response
                .clone()
                .on_disabled_hover_text(tr(Key::SettingUnavailable));
        }
        if response.changed() {
            *draft = Some(input.clone());
        }
        focused = response.has_focus();
        submit = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    });
    (submit, focused)
}

fn port_input(ui: &mut egui::Ui, locale: Locale, input: &mut String) -> egui::Response {
    let tr = |key| localization::text(locale, key);
    let field = TextActions::Private.show(
        ui,
        locale,
        roomy_input(input, 96.0)
            .id_salt(Key::InboundPort.id())
            .hint_text(tr(Key::Automatic))
            .char_limit(5),
    );
    (*field.response).clone()
}
