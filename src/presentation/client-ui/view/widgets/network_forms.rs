//! Edits the same JSON v1 document shown in the advanced editor.
use serde_json::{Value, json};
use vpn_presentation::localization::{Key, Locale, text as label};

pub(super) fn wireguard(ui: &mut egui::Ui, text: &mut String, create: bool) -> bool {
    if create && text.trim().is_empty() {
        ui.horizontal_wrapped(|ui| {
            for name in ["WireGuard", "AmneziaWG"] {
                if ui.button(name).clicked() {
                    let mut protocol =
                        json!({"type":"wireguard","private_key":"","public_key":"","addresses":[]});
                    if name == "AmneziaWG" {
                        protocol["amnezia"] = json!({"version":"3.1"});
                    }
                    let doc =
                        json!({"version":1,"outbounds":{(name):{"server":"","protocol":protocol}}});
                    *text = format!("{doc:#}");
                }
            }
        });
    }
    if !text.contains("wireguard") || text.len() > 262144 {
        return false;
    }
    let Ok(mut doc) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(outbound) = doc
        .get_mut("outbounds")
        .and_then(Value::as_object_mut)
        .filter(|m| m.len() == 1)
        .and_then(|m| m.values_mut().next())
    else {
        return false;
    };
    if outbound["protocol"]["type"] != "wireguard" {
        return false;
    }
    let changed = ui
        .collapsing("WireGuard / AmneziaWG 3.1", |ui| {
            let mut changed = field(ui, outbound, "server", Kind::Text);
            let protocol = &mut outbound["protocol"];
            changed |= fields(
                ui,
                protocol,
                &["private_key", "pre_shared_key"],
                Kind::Secret,
            );
            changed |= field(ui, protocol, "public_key", Kind::Text);
            changed |= fields(ui, protocol, &["addresses", "allowed_ips"], Kind::List);
            changed |= fields(ui, protocol, &["persistent_keepalive", "mtu"], Kind::Number);
            changed | amnezia(ui, protocol)
        })
        .body_returned
        .unwrap_or(false);
    if changed {
        *text = format!("{doc:#}");
    }
    changed
}

use crate::anti_dpi::default_policy;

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
    let Ok(mut doc) = serde_json::from_str::<Value>(text) else {
        ui.weak(label(locale, Key::AntiDpiInvalid));
        return;
    };
    let Some(profiles) = doc["anti_dpi_profiles"].as_object() else {
        ui.weak(label(locale, Key::AntiDpiInvalid));
        return;
    };
    let names: Vec<_> = profiles.keys().cloned().collect();
    ui.spacing_mut().interact_size.y = super::controls::SELECTOR_HEIGHT;
    let mut changed = egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            binding_form(ui, locale, &mut doc, &names, inactive)
        })
        .inner;
    ui.add_space(12.0);
    ui.strong(egui::RichText::new(label(locale, Key::AntiDpiStrategies)).size(15.0));
    for name in &names {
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
    changed |= direct_bindings(ui, &mut doc, &names, rules, label(locale, Key::Automatic));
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
        changed = true;
    }
    if changed {
        *text = format!("{doc:#}");
    }
}

fn binding_form(
    ui: &mut egui::Ui,
    locale: Locale,
    doc: &mut Value,
    names: &[String],
    inactive: &mut Option<Value>,
) -> bool {
    let was_auto = doc.get("anti_dpi_auto").is_some();
    let mut automatic = was_auto;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 38.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            super::screens::toggle(ui, locale, Key::AntiDpiAutomatic, &mut automatic);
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

fn set_automatic(doc: &mut Value, names: &[String], automatic: bool, inactive: &mut Option<Value>) {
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
        let tcp = auto_candidates(doc, names, false);
        let http3 = tcp.is_empty();
        let candidates = if http3 {
            auto_candidates(doc, names, true)
        } else {
            tcp
        };
        doc["anti_dpi_auto"] = json!({"profiles": candidates, "target":"https://", "transport": if http3 {"http3"} else {"https"}});
    } else {
        let (udp, tcp): (Vec<_>, Vec<_>) = names.iter().partition(|name| udp_profile(doc, name));
        doc["anti_dpi"] = match (tcp.first(), udp.first()) {
            (Some(web), Some(quic)) => json!({"tcp":web,"udp":quic}),
            _ => json!(names.first()),
        };
    }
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

fn auto_form(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let previous = doc["anti_dpi_auto"]["transport"] == "http3";
    let protocols = ["HTTPS / TCP", "HTTP/3 / QUIC"];
    let selected = picker(
        ui,
        "transport",
        label(locale, Key::AntiDpiTransport),
        protocols[usize::from(previous)],
        &protocols,
    );
    let http3 = selected
        .as_deref()
        .map_or(previous, |value| value == protocols[1]);
    let mut changed = http3 != previous;
    let candidates = auto_candidates(doc, names, http3);
    let auto = &mut doc["anti_dpi_auto"];
    if changed {
        auto["profiles"] = json!(candidates);
        auto["transport"] = json!(if http3 { "http3" } else { "https" });
        auto.as_object_mut().unwrap().remove("fallback_profile");
        auto.as_object_mut().unwrap().remove("quic_version");
    }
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
        changed = true;
    }
    changed |= named_field(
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
    if candidates.is_empty() {
        ui.weak(label(locale, Key::AntiDpiNoCandidates));
    }
    changed |= named_field(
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

fn udp_profile(doc: &Value, name: &str) -> bool {
    let kind = doc["anti_dpi_profiles"][name]["strategy"]
        .as_str()
        .unwrap_or_default();
    kind.ends_with("_repeat") || kind == "quic_initial_reorder"
}

fn manual_form(ui: &mut egui::Ui, locale: Locale, doc: &mut Value, names: &[String]) -> bool {
    let (udp, tcp): (Vec<_>, Vec<_>) = names
        .iter()
        .map(String::as_str)
        .partition(|name| udp_profile(doc, name));
    let pair = label(locale, Key::AntiDpiPair);
    let single = label(locale, Key::AntiDpiManual);
    let current = match &doc["anti_dpi"] {
        Value::Object(_) => pair,
        Value::String(_) => single,
        _ => label(locale, Key::AntiDpiRulesOnly),
    };
    let modes: &[&str] = if !tcp.is_empty() && !udp.is_empty() {
        &[pair, single]
    } else {
        &[single]
    };
    let mode = picker(
        ui,
        "binding",
        label(locale, Key::AntiDpiMode),
        current,
        modes,
    );
    if mode.as_deref() == Some(pair) {
        doc["anti_dpi"] = json!({"tcp":tcp[0], "udp":udp[0]});
    } else if mode.is_some() {
        doc["anti_dpi"] = json!(tcp.first().or(udp.first()));
    }
    let mut changed = mode.is_some();
    if doc["anti_dpi"].is_object() {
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
    } else if let Some(current) = doc["anti_dpi"].as_str() {
        let options: Vec<_> = names.iter().map(String::as_str).collect();
        if let Some(name) = picker(
            ui,
            "single",
            label(locale, Key::AntiDpiStrategy),
            current,
            &options,
        ) {
            doc["anti_dpi"] = json!(name);
            changed = true;
        }
    }
    changed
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
    let changed = selected != current;
    let strategy = selected.to_owned();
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

fn strategy_fields(ui: &mut egui::Ui, profile: &mut Value, strategy: &str) -> bool {
    let numeric: &[&str] = match strategy {
        "tls_record_split" => &["client_hello_chunk_bytes"],
        "quic_initial_reorder" => &["hold_ms", "max_initial_datagrams", "inter_send_delay_ms"],
        "tcp_write_split" => &["first_write_bytes", "inter_write_delay_ms"],
        "tcp_hostname_split" => &["inter_write_delay_ms"],
        "tcp_client_hello_chunk" => &["chunk_bytes", "inter_write_delay_ms"],
        "http_host_case" => &["host_padding_bytes"],
        _ => &[],
    };
    let mut changed = fields(ui, profile, numeric, Kind::Number);
    if strategy.ends_with("_repeat") {
        changed |= fields(
            ui,
            profile,
            &[
                "repeat_copies",
                "repeat_delay_ms",
                "repeat_window_ms",
                "max_repeat_payload_bytes",
                "repeat_hop_limit",
            ],
            Kind::Number,
        );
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

fn direct_bindings(
    ui: &mut egui::Ui,
    doc: &mut Value,
    names: &[String],
    rules: &[vpn_presentation::session::RouteRule],
    inherit: &str,
) -> bool {
    use vpn_presentation::session::{RouteAction, RouteTarget};
    let mut changed = false;
    for (index, rule) in rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.action == RouteAction::Direct)
    {
        let (title, predicate) = match &rule.target {
            RouteTarget::Cidr(value) => (value.clone(), json!({"ip_cidr":[value]})),
            RouteTarget::Domain(value) => (value.clone(), json!({"domain":[value]})),
            RouteTarget::DomainSuffix(value) => {
                (format!("*.{value}"), json!({"domain_suffix":[value]}))
            }
            RouteTarget::Predicate(value) => {
                let Ok(p) = serde_json::from_str(value) else {
                    continue;
                };
                (value.clone(), p)
            }
        };
        let current = doc["rules"]
            .as_array()
            .and_then(|items| items.iter().find(|r| r["match"] == predicate))
            .and_then(|r| r.get("anti_dpi"))
            .cloned();
        let mut selected = current.clone();
        let caption = match current.as_ref() {
            None => inherit.to_owned(),
            Some(Value::String(name)) => name.clone(),
            Some(value) => value.to_string(),
        };
        ui.push_id(("direct", index), |ui| {
            strategy_selector(ui, "binding-rule", &title, &caption, |ui| {
                super::controls::select_value(ui, &mut selected, None, inherit);
                for name in names {
                    super::controls::select_value(ui, &mut selected, Some(json!(name)), name);
                }
            });
        });
        if current != selected {
            if doc.get("rules").is_none() {
                doc["rules"] = json!([]);
            }
            if let Some(items) = doc["rules"].as_array_mut() {
                items.retain(|entry| entry["match"] != predicate);
                if let Some(name) = selected {
                    items.push(json!({"match":predicate, "anti_dpi":name}));
                }
                changed = true;
            }
        }
    }
    changed
}

fn amnezia(ui: &mut egui::Ui, protocol: &mut Value) -> bool {
    let mut enabled = protocol.get("amnezia").is_some();
    let mut changed = ui.checkbox(&mut enabled, "AmneziaWG 3.1").changed();
    if changed {
        if enabled {
            protocol["amnezia"] = json!({"version":"3.1"});
        } else if let Some(fields) = protocol.as_object_mut() {
            fields.remove("amnezia");
        }
    }
    if !enabled || !protocol["amnezia"].is_object() {
        return changed;
    }
    let settings = &mut protocol["amnezia"];
    changed |= fields(
        ui,
        settings,
        &["jc", "jmin", "jmax", "s1", "s2", "s3", "s4"],
        Kind::Number,
    );
    changed |= fields(
        ui,
        settings,
        &[
            "h1",
            "h2",
            "h3",
            "h4",
            "content_padding_addition",
            "rekey_after_time",
            "rekey_timeout",
            "reject_after_time",
            "keepalive_timeout",
            "persistent_keepalive_interval",
            "max_handshake_attempts",
        ],
        Kind::Number,
    );
    changed |= fields(ui, settings, &["i1", "i2", "i3", "i4", "i5"], Kind::Text);
    changed |= field(ui, settings, "header_protection_key", Kind::Secret);
    for key in ["random_trailers", "disable_cookies"] {
        let mut on = settings[key].as_bool().unwrap_or(false);
        if ui.checkbox(&mut on, key).changed() {
            settings[key] = Value::Bool(on);
            changed = true;
        }
    }
    changed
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
    let mut text = match &object[key] {
        Value::Array(values) => values
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        Value::String(value) => value.clone(),
        Value::Null => String::new(),
        value => value.to_string(),
    };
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
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_modes_keeps_both_strategy_definitions() {
        let mut policy: Value = serde_json::from_str(&default_policy()).unwrap();
        let initial = policy.clone();
        let names = ["quic".to_owned(), "web".to_owned()];
        let mut inactive = None;
        set_automatic(&mut policy, &names, true, &mut inactive);
        assert!(!valid_local_policy(&policy.to_string()));
        policy["anti_dpi_auto"]["target"] = json!("https://test.example");
        assert!(valid_local_policy(&policy.to_string()));
        assert!(policy.get("anti_dpi").is_none());
        assert_eq!(policy["anti_dpi_auto"]["profiles"], json!(["web"]));
        set_automatic(&mut policy, &names, false, &mut inactive);
        assert_eq!(policy, initial);
        set_automatic(&mut policy, &names, true, &mut inactive);
        assert_eq!(policy["anti_dpi_auto"]["target"], "https://test.example");
    }

    #[test]
    fn anti_dpi_transport_candidates_keep_quic_separate_from_tls_and_other_udp() {
        let mut policy: Value = serde_json::from_str(&default_policy()).unwrap();
        assert_eq!(policy["anti_dpi"], json!({"tcp":"web","udp":"quic"}));
        policy["anti_dpi_profiles"]["stun"] = json!({"strategy":"stun_binding_repeat"});
        policy["anti_dpi_profiles"]["order"] = json!({"strategy":"quic_initial_reorder"});
        let names = ["web", "quic", "stun", "order"].map(String::from);
        assert_eq!(auto_candidates(&policy, &names, false), ["web"]);
        assert_eq!(auto_candidates(&policy, &names, true), ["quic", "order"]);
    }
}
