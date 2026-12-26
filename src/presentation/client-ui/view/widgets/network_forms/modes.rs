use super::*;
pub(super) fn binding_form(
    ui: &mut egui::Ui,
    locale: Locale,
    doc: &mut Value,
    names: &[String],
    inactive: &mut Option<Value>,
) -> bool {
    let was_auto = doc.get("anti_dpi_auto").is_some();
    let mut automatic = was_auto;
    mode_toggle(ui, locale, &mut automatic);
    let changed = automatic != was_auto;
    if changed {
        set_automatic(doc, names, automatic, inactive);
    }
    if automatic {
        ui.weak(label(locale, Key::AntiDpiAutoHint));
        changed | auto_form(ui, locale, doc, names)
    } else {
        changed | manual_form(ui, locale, doc, names)
    }
}
fn mode_toggle(ui: &mut egui::Ui, locale: Locale, automatic: &mut bool) {
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 38.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            super::super::screens::toggle(ui, locale, Key::AntiDpiAutomatic, automatic);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(label(locale, Key::AntiDpiAutomatic)).strong(),
                    )
                    .wrap(),
                );
            });
        },
    );
    ui.add(egui::Separator::default().spacing(2.0));
}
pub(super) fn set_automatic(
    doc: &mut Value,
    names: &[String],
    automatic: bool,
    inactive: &mut Option<Value>,
) {
    let (old, new) = if automatic {
        ("anti_dpi", "anti_dpi_auto")
    } else {
        ("anti_dpi_auto", "anti_dpi")
    };
    let previous = doc.as_object_mut().unwrap().remove(old);
    if let Some(saved) = std::mem::replace(inactive, previous) {
        doc[new] = saved;
        return;
    }
    if automatic {
        set_auto_defaults(doc, names);
    } else {
        let (udp, tcp): (Vec<_>, Vec<_>) = names.iter().partition(|name| udp_profile(doc, name));
        doc["anti_dpi"] = match (tcp.first(), udp.first()) {
            (Some(web), Some(quic)) => json!({"tcp":web,"udp":quic}),
            _ => json!(names.first()),
        };
    }
}
fn set_auto_defaults(doc: &mut Value, names: &[String]) {
    let tcp = auto_candidates(doc, names, false);
    let http3 = tcp.is_empty();
    let candidates = if http3 {
        auto_candidates(doc, names, true)
    } else {
        tcp
    };
    doc["anti_dpi_auto"] = json!({"profiles": candidates, "target":"https://", "transport": if http3 {"http3"} else {"https"}});
}
fn auto_form(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let previous = doc["anti_dpi_auto"]["transport"] == "http3";
    let http3 = transport(ui, locale, previous);
    let mut changed = http3 != previous;
    let candidates = auto_candidates(doc, names, http3);
    let auto = &mut doc["anti_dpi_auto"];
    if changed {
        auto["profiles"] = json!(candidates);
        auto["transport"] = json!(if http3 { "http3" } else { "https" });
        auto.as_object_mut().unwrap().remove("fallback_profile");
        auto.as_object_mut().unwrap().remove("quic_version");
    }
    changed |= quic_version(ui, auto, http3);
    changed |= target(ui, locale, auto);
    if candidates.is_empty() {
        ui.weak(label(locale, Key::AntiDpiNoCandidates));
    }
    changed | candidate_fields(ui, locale, auto)
}
fn candidate_fields(ui: &mut egui::Ui, locale: Locale, auto: &mut Value) -> bool {
    let changed = named_field(
        ui,
        auto,
        "profiles",
        Kind::List,
        label(locale, Key::AntiDpiCandidates),
    );
    changed
        | named_field(
            ui,
            auto,
            "fallback_profile",
            Kind::Text,
            label(locale, Key::AntiDpiFallback),
        )
}
fn transport(ui: &mut egui::Ui, locale: Locale, previous: bool) -> bool {
    let protocols = ["HTTPS / TCP", "HTTP/3 / QUIC"];
    let selected = picker(
        ui,
        "transport",
        label(locale, Key::AntiDpiTransport),
        protocols[usize::from(previous)],
        &protocols,
    );
    selected
        .as_deref()
        .map_or(previous, |value| value == protocols[1])
}
fn quic_version(ui: &mut egui::Ui, auto: &mut Value, http3: bool) -> bool {
    if http3
        && let Some(version) = picker(
            ui,
            "version",
            "QUIC",
            auto["quic_version"].as_str().unwrap_or("v1"),
            &["v1", "v2"],
        )
    {
        auto["quic_version"] = json!(version);
        return true;
    }
    false
}
fn target(ui: &mut egui::Ui, locale: Locale, auto: &mut Value) -> bool {
    let changed = named_field(
        ui,
        auto,
        "target",
        Kind::Text,
        label(locale, Key::AntiDpiTarget),
    );
    if auto["target"]
        .as_str()
        .is_none_or(|url| url.trim().len() <= "https://".len())
    {
        ui.weak(label(locale, Key::AntiDpiTargetHint));
    }
    changed
}
fn manual_form(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let (udp, tcp): (Vec<_>, Vec<_>) = names
        .iter()
        .map(String::as_str)
        .partition(|name| udp_profile(doc, name));
    let mode = manual_mode(ui, locale, doc, !tcp.is_empty() && !udp.is_empty());
    let pair = label(locale, Key::AntiDpiPair);
    if mode.as_deref() == Some(pair) {
        doc["anti_dpi"] = json!({"tcp":tcp[0], "udp":udp[0]});
    } else if mode.is_some() {
        doc["anti_dpi"] = json!(tcp.first().or(udp.first()));
    }
    let mut changed = mode.is_some();
    if doc["anti_dpi"].is_object() {
        changed |= pair_selector(ui, doc, tcp, udp);
    } else {
        changed |= single_selector(ui, locale, doc, names);
    }
    changed
}
fn single_selector(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let mut changed = false;
    if let Some(current) = doc["anti_dpi"].as_str() {
        let options: Vec<_> = names.iter().map(String::as_str).collect();
        let title = label(locale, Key::AntiDpiStrategy);
        if let Some(name) = picker(ui, "single", title, current, &options) {
            doc["anti_dpi"] = json!(name);
            changed = true;
        }
    }
    changed
}
fn pair_selector(ui: &mut egui::Ui, doc: &mut Value, tcp: Vec<&str>, udp: Vec<&str>) -> bool {
    let mut changed = false;
    for (key, title, options) in [("tcp", "TCP", tcp), ("udp", "UDP / QUIC", udp)] {
        if let Some(name) = picker(
            ui,
            key,
            title,
            doc["anti_dpi"][key].as_str().unwrap_or("—"),
            &options,
        ) {
            doc["anti_dpi"][key] = json!(name);
            changed = true;
        }
    }
    changed
}
fn manual_mode(ui: &mut egui::Ui, locale: Locale, doc: &Value, both: bool) -> Option<String> {
    let pair = label(locale, Key::AntiDpiPair);
    let single = label(locale, Key::AntiDpiManual);
    let current = match &doc["anti_dpi"] {
        Value::Object(_) => pair,
        Value::String(_) => single,
        _ => label(locale, Key::AntiDpiRulesOnly),
    };
    let modes: &[&str] = if both { &[pair, single] } else { &[single] };
    picker(
        ui,
        "binding",
        label(locale, Key::AntiDpiMode),
        current,
        modes,
    )
}
