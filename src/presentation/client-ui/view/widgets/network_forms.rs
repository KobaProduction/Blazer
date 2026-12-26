//! Edits the same JSON v1 document shown in the advanced editor.
use serde_json::{Value, json};
use vpn_presentation::localization::{Key, Locale, text as label};

mod bindings;
mod wireguard;
use bindings::direct_bindings;
pub(super) use wireguard::wireguard;

mod modes;
use crate::anti_dpi::default_policy;
use modes::binding_form;
#[cfg(test)]
use modes::set_automatic;

pub(super) fn valid_local_policy(text: &str) -> bool {
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    if doc["anti_dpi_profiles"]
        .as_object()
        .is_none_or(|p| p.is_empty())
    {
        return false;
    }
    doc.get("anti_dpi_auto").is_none_or(|auto| {
        auto["target"]
            .as_str()
            .and_then(|url| url.strip_prefix("https://"))
            .is_some_and(|host| !host.trim().is_empty())
            && auto["profiles"]
                .as_array()
                .is_some_and(|names| !names.is_empty())
    })
}

pub(super) fn anti_dpi(
    ui: &mut egui::Ui,
    locale: vpn_presentation::localization::Locale,
    text: &mut String,
    inactive: &mut Option<Value>,
    rules: &[vpn_presentation::session::RouteRule],
) {
    if text.trim().is_empty() {
        if ui.button(label(locale, Key::AntiDpiNew)).clicked() {
            *text = default_policy();
        }
        return;
    }
    let Some((mut doc, names)) = parse_policy(text) else {
        ui.weak(label(locale, Key::AntiDpiInvalid));
        return;
    };
    let mut changed = policy_form(ui, locale, &mut doc, &names, inactive);
    changed |= strategies(ui, locale, &mut doc, &names);
    changed |= direct_bindings(ui, &mut doc, &names, rules, label(locale, Key::Automatic));
    changed |= add_policy(ui, locale, &mut doc, &names);
    if changed {
        *text = format!("{doc:#}");
    }
}
fn parse_policy(text: &str) -> Option<(Value, Vec<String>)> {
    let doc = serde_json::from_str::<Value>(text).ok()?;
    let names = doc["anti_dpi_profiles"]
        .as_object()?
        .keys()
        .cloned()
        .collect();
    Some((doc, names))
}

fn policy_form(
    ui: &mut egui::Ui,
    locale: Locale,
    doc: &mut Value,
    names: &[String],
    inactive: &mut Option<Value>,
) -> bool {
    ui.spacing_mut().interact_size.y = super::controls::SELECTOR_HEIGHT;
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            binding_form(ui, locale, doc, names, inactive)
        })
        .inner
}
fn strategies(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let mut changed = false;
    ui.add_space(12.0);
    ui.strong(egui::RichText::new(label(locale, Key::AntiDpiStrategies)).size(15.0));
    for name in names {
        let current = doc["anti_dpi_profiles"][name]["strategy"]
            .as_str()
            .unwrap_or_default();
        let description = strategy_label(locale, current);
        changed |= egui::CollapsingHeader::new(format!("{name} · {description}"))
            .id_salt(("strategy", name))
            .show(ui, |ui| {
                strategy_form(ui, locale, &mut doc["anti_dpi_profiles"][name])
            })
            .body_returned
            .unwrap_or(false);
    }
    changed
}
fn add_policy(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    if ui
        .add(super::controls::secondary_action(
            ui,
            label(locale, Key::AntiDpiAddStrategy),
        ))
        .clicked()
    {
        let name = (1..)
            .map(|id| format!("profile-{id}"))
            .find(|key| !names.contains(key))
            .unwrap();
        doc["anti_dpi_profiles"][name] = json!({"strategy":"tls_record_split"});
        return true;
    }
    false
}
fn strategy_selector(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    current: &str,
    options: impl FnOnce(&mut egui::Ui),
) {
    use super::controls::{SELECTOR_HEIGHT, field_selector};
    let width = ui.available_width();
    if width < 260.0 || (width < 500.0 && matches!(id, "strategy" | "binding-rule")) {
        ui.add(egui::Label::new(title).wrap());
        field_selector(ui, id, width, current, options);
        return;
    }
    ui.allocate_ui_with_layout(
        egui::vec2(width, SELECTOR_HEIGHT + 4.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            field_selector(ui, id, (width * 0.56).min(300.0), current, options);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(title).wrap());
            });
        },
    );
}

fn picker(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    current: &str,
    options: &[&str],
) -> Option<String> {
    let mut selected = current;
    strategy_selector(ui, id, title, current, |ui| {
        for &option in options {
            super::controls::select_value(ui, &mut selected, option, option);
        }
    });
    (current != selected).then(|| selected.to_owned())
}
fn auto_candidates(doc: &Value, names: &[String], http3: bool) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            let kind = doc["anti_dpi_profiles"][name]["strategy"]
                .as_str()
                .unwrap_or_default();
            if http3 {
                matches!(kind, "quic_initial_repeat" | "quic_initial_reorder")
            } else {
                !udp_profile(doc, name) && kind != "http_host_case"
            }
        })
        .cloned()
        .collect()
}

fn udp_profile(doc: &Value, name: &str) -> bool {
    let kind = doc["anti_dpi_profiles"][name]["strategy"]
        .as_str()
        .unwrap_or_default();
    kind.ends_with("_repeat") || kind == "quic_initial_reorder"
}

const STRATEGIES: &[(&str, Key)] = &[
    ("tls_record_split", Key::StrategyTlsSplit),
    ("tls_client_hello_coalesce", Key::StrategyTlsJoin),
    ("tls_client_hello_record_version", Key::StrategyTlsVersion),
    ("quic_initial_repeat", Key::StrategyQuicRepeat),
    ("quic_initial_reorder", Key::StrategyQuicOrder),
    ("discord_discovery_repeat", Key::StrategyDiscordRepeat),
    ("dtls_client_hello_repeat", Key::StrategyDtlsRepeat),
    ("stun_binding_repeat", Key::StrategyStunRepeat),
    ("udp_initial_repeat", Key::StrategyUdpRepeat),
    ("wireguard_initiation_repeat", Key::StrategyWireguardRepeat),
    ("tcp_write_split", Key::StrategyTcpSplit),
    ("tcp_hostname_split", Key::StrategyTcpHost),
    ("tcp_client_hello_chunk", Key::StrategyTcpHello),
    ("http_host_case", Key::StrategyHttpCase),
    ("tcp_pipeline", Key::StrategyTcpPipeline),
];

fn strategy_label(locale: Locale, id: &str) -> &str {
    STRATEGIES
        .iter()
        .find(|(value, _)| *value == id)
        .map_or(id, |(_, key)| label(locale, *key))
}

fn strategy_form(ui: &mut egui::Ui, locale: Locale, profile: &mut Value) -> bool {
    if !profile.is_object() {
        return false;
    }
    let current = profile["strategy"].as_str().unwrap_or_default();
    let strategy = select_strategy(ui, locale, current);
    let changed = strategy != current;
    if changed {
        *profile = json!({"strategy":strategy});
    }
    changed
        | ui.collapsing(label(locale, Key::AntiDpiAdvanced), |ui| {
            strategy_fields(ui, profile, &strategy)
        })
        .body_returned
        .unwrap_or(false)
}
fn select_strategy(ui: &mut egui::Ui, locale: Locale, current: &str) -> String {
    let mut selected = current;
    strategy_selector(
        ui,
        "strategy",
        label(locale, Key::AntiDpiStrategy),
        strategy_label(locale, current),
        |ui| {
            for &(id, key) in STRATEGIES {
                super::controls::select_value(ui, &mut selected, id, label(locale, key));
            }
        },
    );
    selected.to_owned()
}

fn strategy_fields(ui: &mut egui::Ui, profile: &mut Value, strategy: &str) -> bool {
    let numeric = numeric_keys(strategy);
    let mut changed = fields(ui, profile, numeric, Kind::Number);
    if strategy.ends_with("_repeat") {
        changed |= fields(ui, profile, REPEAT_KEYS, Kind::Number);
    }
    if matches!(
        strategy,
        "quic_initial_repeat" | "udp_initial_repeat" | "dtls_client_hello_repeat"
    ) {
        changed |= field(ui, profile, "max_initial_datagrams", Kind::Number);
    }
    match strategy {
        "tls_client_hello_record_version" | "tls_record_split" => {
            changed |= field(ui, profile, "record_version", Kind::Text)
        }
        "tcp_hostname_split" => changed |= field(ui, profile, "points", Kind::List),
        "http_host_case" => changed |= field(ui, profile, "host_spelling", Kind::Text),
        _ => {}
    }
    changed
}

const REPEAT_KEYS: &[&str] = &[
    "repeat_copies",
    "repeat_delay_ms",
    "repeat_window_ms",
    "max_repeat_payload_bytes",
    "repeat_hop_limit",
];

fn numeric_keys(strategy: &str) -> &'static [&'static str] {
    match strategy {
        "tls_record_split" => &["client_hello_chunk_bytes"],
        "quic_initial_reorder" => &["hold_ms", "max_initial_datagrams", "inter_send_delay_ms"],
        "tcp_write_split" => &["first_write_bytes", "inter_write_delay_ms"],
        "tcp_hostname_split" => &["inter_write_delay_ms"],
        "tcp_client_hello_chunk" => &["chunk_bytes", "inter_write_delay_ms"],
        "http_host_case" => &["host_padding_bytes"],
        _ => &[],
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Secret,
    Number,
    List,
}

fn fields(ui: &mut egui::Ui, object: &mut Value, keys: &[&str], kind: Kind) -> bool {
    let mut changed = false;
    for key in keys {
        changed |= field(ui, object, key, kind);
    }
    changed
}

fn field(ui: &mut egui::Ui, object: &mut Value, key: &str, kind: Kind) -> bool {
    named_field(ui, object, key, kind, key)
}

fn named_field(ui: &mut egui::Ui, object: &mut Value, key: &str, kind: Kind, title: &str) -> bool {
    let mut text = field_text(&object[key]);
    ui.label(title);
    if !ui
        .add(
            egui::TextEdit::singleline(&mut text)
                .password(matches!(kind, Kind::Secret))
                .desired_width(f32::INFINITY)
                .char_limit(8192),
        )
        .changed()
    {
        return false;
    }
    save_field(object, key, kind, text);
    true
}

fn field_text(value: &Value) -> String {
    match value {
        Value::Array(values) => values
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        Value::String(value) => value.clone(),
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

fn save_field(object: &mut Value, key: &str, kind: Kind, text: String) {
    if text.is_empty() {
        if let Some(map) = object.as_object_mut() {
            map.remove(key);
        }
    } else {
        object[key] = match kind {
            Kind::Text | Kind::Secret => Value::String(text),
            Kind::List => Value::Array(text.split(',').map(|s| json!(s.trim())).collect()),
            Kind::Number => text
                .parse::<u64>()
                .map_or_else(|_| Value::String(text), Value::from),
        };
    }
}

#[cfg(test)]
mod tests;
