use super::{Kind, Value, field, fields, json};

pub(in super::super) fn wireguard(ui: &mut egui::Ui, text: &mut String, create: bool) -> bool {
    if create && text.trim().is_empty() {
        new_tunnel(ui, text);
    }
    let Some(mut doc) = parse_tunnel(text) else {
        return false;
    };
    let Some(outbound) = tunnel_outbound(&mut doc) else {
        return false;
    };
    let changed = ui
        .collapsing("WireGuard / AmneziaWG 3.1", |ui| {
            tunnel_fields(ui, outbound)
        })
        .body_returned
        .unwrap_or(false);
    if changed {
        *text = format!("{doc:#}");
    }
    changed
}

fn parse_tunnel(text: &str) -> Option<Value> {
    if !text.contains("wireguard") || text.len() > 262144 {
        return None;
    }
    serde_json::from_str(text).ok()
}

fn new_tunnel(ui: &mut egui::Ui, text: &mut String) {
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

fn tunnel_outbound(doc: &mut Value) -> Option<&mut Value> {
    let outbound = doc
        .get_mut("outbounds")
        .and_then(Value::as_object_mut)
        .filter(|m| m.len() == 1)
        .and_then(|m| m.values_mut().next())?;
    (outbound["protocol"]["type"] == "wireguard").then_some(outbound)
}

fn tunnel_fields(ui: &mut egui::Ui, outbound: &mut Value) -> bool {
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
}

fn amnezia(ui: &mut egui::Ui, protocol: &mut Value) -> bool {
    let mut enabled = protocol.get("amnezia").is_some();
    let changed = ui.checkbox(&mut enabled, "AmneziaWG 3.1").changed();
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
    changed | amnezia_fields(ui, settings)
}

const AMNEZIA_TIMING: &[&str] = &[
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
];

fn amnezia_fields(ui: &mut egui::Ui, settings: &mut Value) -> bool {
    let mut changed = fields(ui, settings, AMNEZIA_HEADER, Kind::Number);
    changed |= fields(ui, settings, AMNEZIA_TIMING, Kind::Number);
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

const AMNEZIA_HEADER: &[&str] = &["jc", "jmin", "jmax", "s1", "s2", "s3", "s4"];
