//! Edits the same JSON v1 document shown in the advanced editor.
use serde_json::{Value, json};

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

pub(super) fn default_policy() -> String {
    format!(
        "{:#}",
        json!({"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"},"quic":{"strategy":"quic_initial_repeat"}},"anti_dpi":{"tcp":"web","udp":"quic"}})
    )
}

pub(super) fn anti_dpi(
    ui: &mut egui::Ui,
    locale: vpn_presentation::localization::Locale,
    text: &mut String,
    rules: &[vpn_presentation::session::RouteRule],
) {
    use vpn_presentation::localization::{Key, text as label};
    if text.trim().is_empty() {
        if ui.button(label(locale, Key::AntiDpiNew)).clicked() {
            *text = default_policy();
        }
        return;
    }
    let Ok(mut doc) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let Some(profiles) = doc["anti_dpi_profiles"].as_object() else {
        return;
    };
    let names: Vec<_> = profiles.keys().cloned().collect();
    let mut changed = false;
    ui.label(label(locale, Key::AntiDpiDirect));
    changed |= transport_binding(ui, &mut doc, &names);
    for name in &names {
        if ui
            .radio(doc["anti_dpi"].as_str() == Some(name), name)
            .clicked()
        {
            doc["anti_dpi"] = json!(name);
            doc.as_object_mut().unwrap().remove("anti_dpi_auto");
            changed = true;
        }
    }
    if ui
        .radio(
            doc.get("anti_dpi_auto").is_some(),
            label(locale, Key::AntiDpiAutomatic),
        )
        .clicked()
        && doc.get("anti_dpi_auto").is_none()
    {
        doc.as_object_mut().unwrap().remove("anti_dpi");
        let tcp = auto_candidates(&doc, &names, false);
        let http3 = tcp.is_empty();
        let candidates = if http3 {
            auto_candidates(&doc, &names, true)
        } else {
            tcp
        };
        doc["anti_dpi_auto"] = json!({"profiles":candidates,"target":"https://","transport":if http3 {"http3"} else {"https"}});
        changed = true;
    }
    changed |= auto_form(ui, &mut doc, &names);
    for name in &names {
        changed |= ui
            .collapsing(name, |ui| {
                strategy_form(ui, &mut doc["anti_dpi_profiles"][name])
            })
            .body_returned
            .unwrap_or(false);
    }
    changed |= direct_bindings(ui, &mut doc, &names, rules, label(locale, Key::Automatic));
    if ui.button(label(locale, Key::AntiDpiNew)).clicked() {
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
    if ui.button(label(locale, Key::SettingDisabled)).clicked() {
        text.clear();
    }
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

fn auto_form(ui: &mut egui::Ui, doc: &mut Value, names: &[String]) -> bool {
    if !doc["anti_dpi_auto"].is_object() {
        return false;
    }
    let previous = doc["anti_dpi_auto"]["transport"] == "http3";
    let mut http3 = previous;
    ui.horizontal_wrapped(|ui| {
        ui.radio_value(&mut http3, false, "HTTPS / TCP");
        ui.radio_value(&mut http3, true, "HTTP/3 / QUIC");
    });
    let mut changed = http3 != previous;
    if changed {
        let candidates = auto_candidates(doc, names, http3);
        let auto = &mut doc["anti_dpi_auto"];
        auto["profiles"] = json!(candidates);
        auto["transport"] = json!(if http3 { "http3" } else { "https" });
        auto.as_object_mut().unwrap().remove("fallback_profile");
        auto.as_object_mut().unwrap().remove("quic_version");
    }
    let auto = &mut doc["anti_dpi_auto"];
    if http3 {
        let mut v2 = auto["quic_version"] == "v2";
        ui.horizontal(|ui| {
            ui.radio_value(&mut v2, false, "QUIC v1");
            ui.radio_value(&mut v2, true, "QUIC v2");
        });
        if v2 != (auto["quic_version"] == "v2") {
            auto["quic_version"] = json!(if v2 { "v2" } else { "v1" });
            changed = true;
        }
    }
    changed |= field(ui, auto, "target", Kind::Text);
    changed |= field(ui, auto, "profiles", Kind::List);
    changed | field(ui, auto, "fallback_profile", Kind::Text)
}

fn udp_profile(doc: &Value, name: &str) -> bool {
    let kind = doc["anti_dpi_profiles"][name]["strategy"]
        .as_str()
        .unwrap_or_default();
    kind.ends_with("_repeat") || kind == "quic_initial_reorder"
}

fn transport_binding(ui: &mut egui::Ui, doc: &mut Value, names: &[String]) -> bool {
    let (udp, tcp): (Vec<_>, Vec<_>) = names.iter().partition(|name| udp_profile(doc, name));
    let current = &doc["anti_dpi"];
    let pair = current["tcp"].is_string() && current["udp"].is_string();
    let mut changed = false;
    if ui
        .add_enabled(
            !tcp.is_empty() && !udp.is_empty(),
            egui::RadioButton::new(pair, "TCP + UDP / QUIC"),
        )
        .clicked()
        && !pair
    {
        doc["anti_dpi"] = json!({"tcp":tcp[0], "udp":udp[0]});
        doc.as_object_mut().unwrap().remove("anti_dpi_auto");
        changed = true;
    }
    if pair || changed {
        for (key, options) in [("tcp", tcp), ("udp", udp)] {
            let selected = &mut doc["anti_dpi"][key];
            egui::ComboBox::from_label(key.to_uppercase())
                .selected_text(selected.as_str().unwrap_or_default())
                .show_ui(ui, |ui| {
                    for name in options {
                        changed |= ui.selectable_value(selected, json!(name), name).changed();
                    }
                });
        }
    }
    changed
}

const STRATEGIES: &[&str] = &[
    "tls_record_split",
    "tls_client_hello_coalesce",
    "tls_client_hello_record_version",
    "quic_initial_repeat",
    "quic_initial_reorder",
    "discord_discovery_repeat",
    "dtls_client_hello_repeat",
    "stun_binding_repeat",
    "udp_initial_repeat",
    "wireguard_initiation_repeat",
    "tcp_write_split",
    "tcp_hostname_split",
    "tcp_client_hello_chunk",
    "http_host_case",
    "tcp_pipeline",
];

fn strategy_form(ui: &mut egui::Ui, profile: &mut Value) -> bool {
    if !profile.is_object() {
        return false;
    }
    let current = profile["strategy"].as_str().unwrap_or_default();
    let mut selected = current;
    egui::ComboBox::from_id_salt("strategy")
        .selected_text(current)
        .show_ui(ui, |ui| {
            for &strategy in STRATEGIES {
                ui.selectable_value(&mut selected, strategy, strategy);
            }
        });
    let changed = selected != current;
    let strategy = selected.to_owned();
    if changed {
        *profile = json!({"strategy":strategy});
    }
    changed | strategy_fields(ui, profile, &strategy)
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
        let predicate = match &rule.target {
            RouteTarget::Cidr(value) => json!({"ip_cidr":[value]}),
            RouteTarget::Domain(value) => json!({"domain":[value]}),
            RouteTarget::DomainSuffix(value) => json!({"domain_suffix":[value]}),
            RouteTarget::Predicate(value) => {
                let Ok(p) = serde_json::from_str(value) else {
                    continue;
                };
                p
            }
        };
        let current = doc["rules"]
            .as_array()
            .and_then(|items| items.iter().find(|r| r["match"] == predicate))
            .and_then(|r| r.get("anti_dpi"))
            .cloned();
        let mut selected = current.clone();
        ui.label(predicate.to_string());
        egui::ComboBox::from_id_salt(("direct", index))
            .selected_text(current.as_ref().map_or_else(
                || inherit.to_owned(),
                |v| {
                    v.as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string())
                },
            ))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut selected, None, inherit);
                for name in names {
                    ui.selectable_value(&mut selected, Some(json!(name)), name);
                }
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
    ui.label(key);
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
