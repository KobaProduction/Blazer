use super::render_rule;
use serde_json::{Value, json};
use vpn_domain::{
    client::ClientError,
    routing::{Overlay, RouteAction, RoutingInput},
};

fn select<'a>(policy: &'a Value, rule: &Value) -> &'a Value {
    policy["rules"]
        .as_array()
        .and_then(|items| items.iter().find(|r| r["match"] == rule["match"]))
        .unwrap_or(policy)
}

fn mapped(
    name: &Value,
    policy: &Value,
    namespace: &str,
    profiles: &mut Value,
) -> Result<Value, ClientError> {
    let name = name.as_str().ok_or(ClientError::EngineInvalid)?;
    let value = policy["anti_dpi_profiles"]
        .get(name)
        .ok_or(ClientError::EngineInvalid)?;

    let existing = profiles
        .as_object()
        .and_then(|all| all.iter().find(|(_, v)| *v == value));
    if let Some((id, _)) = existing {
        return Ok(json!(id));
    }
    let mut index = profiles.as_object().map_or(0, |p| p.len());
    let id = loop {
        let candidate = format!("{namespace}-{index}");
        if profiles.get(&candidate).is_none() {
            break candidate;
        }
        index += 1;
    };
    profiles[&id] = value.clone();
    Ok(json!(id))
}

fn mapped_binding(
    value: &Value,
    policy: &Value,
    namespace: &str,
    profiles: &mut Value,
) -> Result<Value, ClientError> {
    if value.is_string() {
        return mapped(value, policy, namespace, profiles);
    }
    let mut binding = value.clone();
    for (key, branch) in binding.as_object_mut().ok_or(ClientError::EngineInvalid)? {
        if key != "unmatched" && key != "action" {
            *branch = mapped_binding(branch, policy, namespace, profiles)?;
        }
    }
    Ok(binding)
}

fn bind(
    rule: &mut Value,
    policy: &Value,
    namespace: &str,
    profiles: &mut Value,
    required: bool,
) -> Result<(), ClientError> {
    let selection = select(policy, rule);
    if let Some(name) = selection.get("anti_dpi") {
        rule["anti_dpi"] = mapped_binding(name, policy, namespace, profiles)?;
        rule["require_anti_dpi"] = json!(true);
    } else if let Some(auto) = selection.get("anti_dpi_auto") {
        let mut auto = auto.clone();
        let names = auto["profiles"]
            .as_array_mut()
            .ok_or(ClientError::EngineInvalid)?;
        for name in names {
            *name = mapped(name, policy, namespace, profiles)?;
        }
        if let Some(name) = auto.get_mut("fallback_profile") {
            *name = mapped(name, policy, namespace, profiles)?;
        }
        rule["anti_dpi_auto"] = auto;
    } else if required {
        return Err(ClientError::EngineInvalid);
    }
    Ok(())
}

fn policy(input: Option<&RoutingInput>) -> Result<Value, ClientError> {
    input
        .filter(|input| !input.anti_dpi.is_empty())
        .map(|input| crate::client_normalize::policy::policy(&input.anti_dpi))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(super) fn apply(document: &mut Value, overlay: &Overlay) -> Result<(), ClientError> {
    let mut profiles = document["settings"]["anti_dpi_profiles"].clone();
    let local = policy(overlay.local.as_ref())?;
    let remote = policy(overlay.provider.as_ref())?;
    let mut order = RuleOrder::default();
    order.add_provider(overlay, &local, &remote, &mut profiles)?;
    order.add_local(overlay, &local, &mut profiles)?;
    let mut priority = order.into_rules(overlay.override_blocks);
    let rules = document["routing"][super::super::config::MAIN_INGRESS]["rules"]
        .as_array_mut()
        .ok_or(ClientError::EngineInvalid)?;
    priority.append(rules);
    *rules = priority;
    if !profiles.is_null() {
        document["settings"]["anti_dpi_profiles"] = profiles;
    }
    Ok(())
}

#[derive(Default)]
struct RuleOrder {
    priority: Vec<Value>,
    blocks: Vec<Value>,
    mandatory: Vec<Value>,
}

impl RuleOrder {
    fn add_provider(
        &mut self,
        overlay: &Overlay,
        local: &Value,
        remote: &Value,
        profiles: &mut Value,
    ) -> Result<(), ClientError> {
        let Some(provider) = &overlay.provider else {
            return Ok(());
        };
        let selected = if overlay.replace_provider {
            local
        } else {
            remote
        };
        for rule in &provider.rules {
            let mut value = render_rule(rule)?;
            if rule.action == RouteAction::Block {
                self.blocks.push(value);
            } else if rule.action == RouteAction::Direct && has_binding(select(remote, &value)) {
                bind(&mut value, selected, "provider", profiles, true)?;
                self.mandatory.push(value);
            }
        }
        Ok(())
    }

    fn add_local(
        &mut self,
        overlay: &Overlay,
        local: &Value,
        profiles: &mut Value,
    ) -> Result<(), ClientError> {
        let Some(input) = overlay.local.as_ref().filter(|_| overlay.priority) else {
            return Ok(());
        };
        for rule in input
            .rules
            .iter()
            .filter(|r| r.action == RouteAction::Direct)
        {
            let mut value = render_rule(rule)?;
            bind(&mut value, local, "local", profiles, true)?;
            self.priority.push(value);
        }
        Ok(())
    }

    fn into_rules(mut self, override_blocks: bool) -> Vec<Value> {
        if !override_blocks {
            std::mem::swap(&mut self.blocks, &mut self.priority);
        }
        self.priority.append(&mut self.blocks);
        self.priority.append(&mut self.mandatory);
        self.priority
    }
}

fn has_binding(rule: &Value) -> bool {
    rule.get("anti_dpi").is_some() || rule.get("anti_dpi_auto").is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vpn_domain::routing::{RouteRule, RouteTarget};

    fn input(domain: &str, strategy: &str) -> RoutingInput {
        RoutingInput {
            title: "test".into(),
            rules: vec![RouteRule {
                target: RouteTarget::Domain(domain.into()),
                action: RouteAction::Direct,
            }],
            anti_dpi: json!({"anti_dpi_profiles":{"web":{"strategy":strategy}},"anti_dpi":"web"})
                .to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn block_override_and_provider_substitution_are_independent() {
        let local = input("local.test", "tcp_write_split");
        let mut remote = input("provider.test", "tls_record_split");
        remote.rules.push(RouteRule {
            target: local.rules[0].target.clone(),
            action: RouteAction::Block,
        });
        for replace_provider in [false, true] {
            for override_blocks in [false, true] {
                let overlay = Overlay {
                    provider: Some(remote.clone()),
                    local: Some(local.clone()),
                    priority: true,
                    override_blocks,
                    replace_provider,
                };
                check_order(&overlay);
            }
        }
    }

    fn check_order(overlay: &Overlay) {
        let mut doc = json!({"routing":{"blazer-ingress":{"rules":[]}}});
        apply(&mut doc, overlay).unwrap();
        let rules = &doc["routing"]["blazer-ingress"]["rules"];
        assert_eq!(
            rules[0]["action"]["type"] == "reject",
            !overlay.override_blocks
        );
        assert_eq!(rules[2]["require_anti_dpi"], true);
        assert_eq!(rules[2]["match"]["domain"][0], "provider.test");
        let key = rules[2]["anti_dpi"].as_str().unwrap();
        assert_eq!(
            doc["settings"]["anti_dpi_profiles"][key]["strategy"] == "tcp_write_split",
            overlay.replace_provider
        );
    }
}
