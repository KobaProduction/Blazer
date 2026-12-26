use serde_json::{Value, json};
use vpn_presentation::session::{RouteAction, RouteTarget};

pub(super) fn direct_bindings(
    ui: &mut egui::Ui,
    doc: &mut Value,
    names: &[String],
    rules: &[vpn_presentation::session::RouteRule],
    inherit: &str,
) -> bool {
    let mut changed = false;
    for (index, rule) in rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.action == RouteAction::Direct)
    {
        let Some((title, predicate)) = rule_predicate(&rule.target) else {
            continue;
        };
        let current = binding(doc, &predicate);
        let selected = ui
            .push_id(("direct", index), |ui| {
                choose_binding(ui, &title, names, inherit, &current)
            })
            .inner;
        if selected != current {
            changed |= save_binding(doc, predicate, selected);
        }
    }
    changed
}

fn rule_predicate(target: &RouteTarget) -> Option<(String, Value)> {
    Some(match target {
        RouteTarget::Cidr(value) => (value.clone(), json!({"ip_cidr":[value]})),
        RouteTarget::Domain(value) => (value.clone(), json!({"domain":[value]})),
        RouteTarget::DomainSuffix(value) => {
            (format!("*.{value}"), json!({"domain_suffix":[value]}))
        }
        RouteTarget::Predicate(value) => (value.clone(), serde_json::from_str(value).ok()?),
    })
}

fn binding(doc: &Value, predicate: &Value) -> Option<Value> {
    doc["rules"]
        .as_array()
        .and_then(|items| items.iter().find(|r| r["match"] == *predicate))
        .and_then(|r| r.get("anti_dpi"))
        .cloned()
}

fn choose_binding(
    ui: &mut egui::Ui,
    label: &str,
    names: &[String],
    inherit: &str,
    current: &Option<Value>,
) -> Option<Value> {
    let mut selected = current.clone();
    let title = current
        .as_ref()
        .map_or_else(|| inherit.to_owned(), binding_text);
    super::strategy_selector(ui, "binding-rule", label, &title, |ui| {
        super::super::controls::select_value(ui, &mut selected, None, inherit);
        for name in names {
            super::super::controls::select_value(ui, &mut selected, Some(json!(name)), name);
        }
    });
    selected
}

fn binding_text(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn save_binding(doc: &mut Value, predicate: Value, selected: Option<Value>) -> bool {
    if doc.get("rules").is_none() {
        doc["rules"] = json!([]);
    }
    if let Some(items) = doc["rules"].as_array_mut() {
        items.retain(|entry| entry["match"] != predicate);
        if let Some(name) = selected {
            items.push(json!({"match":predicate, "anti_dpi":name}));
        }
        return true;
    }
    false
}
