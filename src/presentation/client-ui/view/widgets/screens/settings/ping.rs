use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::{ErrorNotice, Intent};
use vpn_presentation::session::{
    ConnectionMode, ProbeHttpMethod, ProbeMethod, ProbeSettings, ProbeStrategy,
};

use super::{ENTRY_WIDTH, ViewFrame, choice_row, divider, group, setting_row, toggle_row};
use crate::view::settings_state::{PingDisplay, ProbeSettingsDraft};
use crate::view::widgets::controls::{primary_action, roomy_input};
use crate::view::widgets::text_edit::TextActions;

impl ViewFrame<'_> {
    pub(super) fn ping_settings(&mut self, ui: &mut egui::Ui) {
        let locale = self.view.locale;
        let ping = &mut self.view.settings.ping;
        let draft = ping
            .draft
            .get_or_insert_with(|| ProbeSettingsDraft::new(&self.snapshot.probe_settings));
        draft.synchronize(self.snapshot);
        let enabled = !self.snapshot.busy && draft.pending.is_none();
        let tun = uses_tunnel(self.snapshot);
        let save = ui
            .add_enabled_ui(enabled, |ui| probe_form(ui, locale, draft, tun))
            .inner;
        let update = save.then(|| {
            draft.outcome = None;
            Intent::SetProbeSettings(draft.value.clone())
        });
        probe_feedback(ui, locale, draft);
        display_choice(ui, locale, &mut ping.display_override);
        if let Some(intent) = update {
            self.emit(intent);
        }
    }
}

fn uses_tunnel(snapshot: &vpn_presentation::session::ClientSnapshot) -> bool {
    snapshot.active_mode.unwrap_or(snapshot.selected_mode) == ConnectionMode::Tun
}

fn display_choice(ui: &mut egui::Ui, locale: Locale, display: &mut Option<PingDisplay>) {
    group(ui, None, |ui| {
        choice_row(
            ui,
            locale,
            Key::PingDisplay,
            display,
            &[
                (None, Key::Automatic),
                (Some(PingDisplay::Time), Key::PingTime),
                (Some(PingDisplay::Icon), Key::PingIcon),
            ],
        );
    });
}

fn probe_form(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProbeSettingsDraft,
    tun: bool,
) -> bool {
    let tr = |key| localization::text(locale, key);
    let previous = draft.value.clone();
    let method = method_row(ui, locale, &mut draft.value, tun);
    let help = match method {
        ProbeMethod::Automatic => Key::PingAutoHelp,
        ProbeMethod::Tcp => Key::PingTcpHelp,
        ProbeMethod::Icmp => Key::PingIcmpHelp,
        ProbeMethod::Proxy => Key::PingProxyHelp,
    };
    ui.weak(tr(help));
    ui.add_space(8.0);
    target_rows(ui, locale, draft, method);
    measurement_rows(ui, locale, draft, method);
    if draft.value != previous {
        draft.outcome = None;
    }
    save_probe_button(ui, locale, draft)
}

fn save_probe_button(ui: &mut egui::Ui, locale: Locale, draft: &ProbeSettingsDraft) -> bool {
    let tr = |key| localization::text(locale, key);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let save = ui
            .add_enabled(draft.is_dirty(), primary_action(ui, tr(Key::Save)))
            .clicked();
        if draft.pending.is_some() {
            ui.spinner();
        }
        save
    })
    .inner
}

fn method_row(
    ui: &mut egui::Ui,
    locale: Locale,
    settings: &mut ProbeSettings,
    tun: bool,
) -> ProbeMethod {
    let choices = [
        (ProbeMethod::Automatic, Key::Automatic),
        (ProbeMethod::Tcp, Key::PingTcp),
        (ProbeMethod::Proxy, Key::PingProxy),
        (ProbeMethod::Icmp, Key::PingIcmp),
    ];
    let (label, method, choices) = if tun {
        (Key::PingTunMethod, &mut settings.tun_method, &choices[..])
    } else {
        (Key::PingMethod, &mut settings.method, &choices[..])
    };
    group(ui, None, |ui| {
        choice_row(ui, locale, label, method, choices)
    });
    *method
}

fn target_rows(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProbeSettingsDraft,
    method: ProbeMethod,
) {
    let tr = |key| localization::text(locale, key);
    group(ui, None, |ui| {
        if method.uses_http_settings() {
            http_method_row(ui, locale, &mut draft.value.http_method);
            divider(ui);
        }
        let (key, address) = if method == ProbeMethod::Icmp {
            (Key::PingIcmpTarget, &mut draft.value.icmp_target)
        } else {
            (Key::PingUrl, &mut draft.value.url)
        };
        setting_row(ui, tr(key), |ui| {
            TextActions::Private.show(
                ui,
                locale,
                roomy_input(address, ENTRY_WIDTH.min(ui.available_width())).id_salt(key.id()),
            );
        });
    });
}

fn http_method_row(ui: &mut egui::Ui, locale: Locale, method: &mut ProbeHttpMethod) {
    choice_row(
        ui,
        locale,
        Key::PingHttpMethod,
        method,
        &[
            (ProbeHttpMethod::Get, Key::PingGet),
            (ProbeHttpMethod::Head, Key::PingHead),
        ],
    );
}

fn strategy_row(ui: &mut egui::Ui, locale: Locale, strategy: &mut ProbeStrategy) {
    choice_row(
        ui,
        locale,
        Key::PingStrategy,
        strategy,
        &[
            (ProbeStrategy::Last, Key::PingLast),
            (ProbeStrategy::Minimum, Key::PingMinimum),
            (ProbeStrategy::Average, Key::PingAverage),
            (ProbeStrategy::Median, Key::PingMedian),
        ],
    );
}

fn measurement_rows(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProbeSettingsDraft,
    method: ProbeMethod,
) {
    let tr = |key| localization::text(locale, key);
    group(ui, None, |ui| {
        setting_row(ui, tr(Key::PingTimeout), |ui| {
            ui.add(egui::DragValue::new(&mut draft.value.timeout_ms).range(250..=10_000));
        });
        divider(ui);
        setting_row(ui, tr(Key::PingAttempts), |ui| {
            ui.add(egui::DragValue::new(&mut draft.value.attempts).range(1..=5));
        });
        divider(ui);
        warmup_row(ui, locale, &mut draft.value, method);
        divider(ui);
        strategy_row(ui, locale, &mut draft.value.strategy);
    });
    warmup_help(ui, locale, method, &draft.value);
}

fn warmup_help(ui: &mut egui::Ui, locale: Locale, method: ProbeMethod, value: &ProbeSettings) {
    let tr = |key| localization::text(locale, key);
    if method.uses_http_settings() {
        let help = match warmup_state(value, method) {
            (_, false) => Key::PingWarmupMandatory,
            _ => Key::PingWarmupHelp,
        };
        ui.weak(tr(help));
    }
    ui.add_space(8.0);
}

fn warmup_state(settings: &ProbeSettings, method: ProbeMethod) -> (bool, bool) {
    match method {
        ProbeMethod::Icmp => (false, false),
        ProbeMethod::Tcp => (settings.warmup, true),
        _ if settings.url.starts_with("https://") => (true, false),
        _ => (settings.warmup, true),
    }
}

fn warmup_row(
    ui: &mut egui::Ui,
    locale: Locale,
    settings: &mut ProbeSettings,
    method: ProbeMethod,
) {
    let (mut effective, editable) = warmup_state(settings, method);
    ui.add_enabled_ui(editable, |ui| {
        toggle_row(ui, locale, Key::PingWarmup, &mut effective);
    });
    if editable {
        settings.warmup = effective;
    }
}

fn probe_feedback(ui: &mut egui::Ui, locale: Locale, draft: &ProbeSettingsDraft) {
    if let Some(outcome) = draft.outcome {
        match outcome {
            Ok(()) => {
                ui.label(localization::text(locale, Key::PingSettingsSaved));
            }
            Err(error) => {
                let notice = ErrorNotice::Client(error);
                ui.label(notice.text_with_code(locale, notice.key()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_warmup_is_checked_and_locked_without_changing_the_saved_draft() {
        let settings = ProbeSettings {
            warmup: false,
            ..ProbeSettings::default()
        };
        assert_eq!(warmup_state(&settings, settings.method), (true, false));
        assert!(!settings.warmup);
        assert!(!ProbeSettingsDraft::new(&settings).is_dirty());
    }

    #[test]
    fn http_warmup_remains_optional() {
        let mut settings = ProbeSettings {
            url: "http://probe.example/check".into(),
            warmup: false,
            ..ProbeSettings::default()
        };
        assert_eq!(warmup_state(&settings, settings.method), (false, true));
        settings.warmup = true;
        assert_eq!(warmup_state(&settings, settings.method), (true, true));
    }
}
