//! Import only client-owned routing fields. Never forward a provider's listeners.
use serde_json::{Value, json};
use vpn_domain::routing::{RouteAction, RouteRule, RouteTarget, RoutingInput};

use super::ClientError;
use super::json::{fields, parse_value, string};

const INVALID: ClientError = ClientError::InvalidSubscription;

pub(crate) fn predicate(input: &str) -> Result<Value, ClientError> {
    let value = parse_value(input)?;
    if value.as_object().is_none_or(serde_json::Map::is_empty) {
        return Err(INVALID);
    }
    Ok(value)
}

pub(crate) fn policy(text: &str) -> Result<Value, ClientError> {
    if text.len() > 65536 {
        return Err(ClientError::PayloadTooLarge);
    }
    let value = parse_value(text)?;
    fields(
        &value,
        &["anti_dpi_profiles", "anti_dpi", "anti_dpi_auto", "rules"],
    )?;
    check_policy_references(&value)?;
    Ok(value)
}

fn check_profiles(profiles: &serde_json::Map<String, Value>) -> Result<(), ClientError> {
    if profiles.is_empty()
        || profiles.iter().any(|(name, p)| {
            name.trim().is_empty()
                || name.len() > 128
                || name.chars().any(char::is_control)
                || p.as_object().is_none_or(serde_json::Map::is_empty)
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

fn check_policy_references(value: &Value) -> Result<(), ClientError> {
    let profiles = value["anti_dpi_profiles"].as_object().ok_or(INVALID)?;
    check_profiles(profiles)?;
    let mut references = std::collections::BTreeSet::new();
    if let Some(rules) = value.get("rules") {
        for rule in rules.as_array().ok_or(INVALID)? {
            fields(rule, &["match", "anti_dpi", "anti_dpi_auto"])?;
            target(&rule["match"])?;
            binding(rule, &mut references)?;
        }
    }
    if value.get("anti_dpi").is_some() || value.get("anti_dpi_auto").is_some() {
        binding(value, &mut references)?;
    }
    if references.is_empty() || references.iter().any(|name| !profiles.contains_key(*name)) {
        return Err(INVALID);
    }
    Ok(())
}

fn transport_names<'a>(
    binding: &'a Value,
    names: &mut std::collections::BTreeSet<&'a str>,
) -> Result<(), ClientError> {
    fields(binding, &["tcp", "udp"])?;
    let mut count = 0;
    for (transport, value) in binding.as_object().ok_or(INVALID)? {
        if let Some(name) = value.as_str() {
            names.insert(name);
            count += 1;
            continue;
        }
        let protocols: &[&str] = if transport == "tcp" {
            &["tls", "http", "unmatched"]
        } else {
            &["quic", "stun", "discord", "dtls", "wireguard", "unmatched"]
        };
        fields(value, protocols)?;
        count += protocol_names(value, names)?;
    }
    (count > 0).then_some(()).ok_or(INVALID)
}

fn protocol_names<'a>(
    value: &'a Value,
    names: &mut std::collections::BTreeSet<&'a str>,
) -> Result<usize, ClientError> {
    let mut count = 0;
    for (protocol, branch) in value.as_object().ok_or(INVALID)? {
        if protocol == "unmatched" {
            if !matches!(branch.as_str(), Some("pass" | "reject")) {
                return Err(INVALID);
            }
        } else if let Some(name) = branch.as_str() {
            names.insert(name);
            count += 1;
        } else if *branch != json!({"action":"reject"}) {
            return Err(INVALID);
        }
    }
    Ok(count)
}

fn binding<'a>(
    value: &'a Value,
    names: &mut std::collections::BTreeSet<&'a str>,
) -> Result<(), ClientError> {
    match (value.get("anti_dpi"), value.get("anti_dpi_auto")) {
        (Some(Value::String(name)), None) => {
            names.insert(name);
        }
        (Some(map @ Value::Object(_)), None) => transport_names(map, names)?,
        (None, Some(auto)) => automatic_binding(auto, names)?,
        _ => return Err(INVALID),
    }
    Ok(())
}

fn automatic_binding<'a>(
    auto: &'a Value,
    names: &mut std::collections::BTreeSet<&'a str>,
) -> Result<(), ClientError> {
    const FIELDS: &[&str] = &[
        "target",
        "profiles",
        "fallback_profile",
        "transport",
        "quic_version",
        "ca_pem",
    ];
    fields(auto, FIELDS)?;
    if let Some(fallback) = auto.get("fallback_profile") {
        names.insert(fallback.as_str().ok_or(INVALID)?);
    }
    let profiles = auto["profiles"].as_array().ok_or(INVALID)?;
    if profiles.is_empty() || !string(auto, "target")?.starts_with("https://") {
        return Err(INVALID);
    }
    for profile in profiles {
        names.insert(profile.as_str().ok_or(INVALID)?);
    }
    Ok(())
}

fn target(predicate: &Value) -> Result<RouteTarget, ClientError> {
    let map = predicate.as_object().ok_or(INVALID)?;
    let (kind, values) = map.iter().next().ok_or(INVALID)?;
    if !matches!(kind.as_str(), "domain" | "domain_suffix" | "ip_cidr")
        || map.len() != 1
        || values.as_array().is_none_or(|a| a.len() != 1)
    {
        return Ok(RouteTarget::Predicate(predicate.to_string()));
    }
    let value = values[0].as_str().ok_or(INVALID)?.to_owned();
    match kind.as_str() {
        "domain" => Ok(RouteTarget::Domain(value)),
        "domain_suffix" => Ok(RouteTarget::DomainSuffix(value)),
        "ip_cidr" => Ok(RouteTarget::Cidr(value)),
        _ => Err(ClientError::UnsupportedFeature),
    }
}

fn action(value: &Value, proxy: &str) -> Result<RouteAction, ClientError> {
    fields(value, &["type", "target"])?;
    match (string(value, "type")?, value.get("target")) {
        ("reject", None) => Ok(RouteAction::Block),
        ("route", Some(Value::String(name))) if name == "direct" => Ok(RouteAction::Direct),
        ("route", Some(Value::String(name))) if name == proxy => Ok(RouteAction::Proxy),
        _ => Err(ClientError::UnsupportedFeature),
    }
}

fn import_rule(
    rule: &Value,
    proxy: &str,
    bindings: &mut Vec<Value>,
) -> Result<RouteRule, ClientError> {
    fields(rule, &["match", "action", "anti_dpi", "anti_dpi_auto"])?;
    let action = action(&rule["action"], proxy)?;
    let target = target(&rule["match"])?;
    if rule.get("anti_dpi").is_some() || rule.get("anti_dpi_auto").is_some() {
        if action != RouteAction::Direct {
            return Err(INVALID);
        }
        let mut item = rule.clone();
        item.as_object_mut().ok_or(INVALID)?.remove("action");
        bindings.push(item);
    }
    Ok(RouteRule { target, action })
}

/// Direct exits belong to the policy and must never appear as selectable peers.
type DirectExits = std::collections::BTreeMap<String, Option<Value>>;

fn take_direct(exits: &mut serde_json::Map<String, Value>) -> Result<DirectExits, ClientError> {
    let mut direct = std::collections::BTreeMap::new();
    for (name, exit) in exits.iter() {
        if exit["protocol"]["type"] == "direct" {
            fields(exit, &["protocol", "anti_dpi"])?;
            fields(&exit["protocol"], &["type"])?;
            let binding = exit.get("anti_dpi").cloned();
            direct.insert(name.clone(), binding);
        } else if name == "direct" {
            return Err(INVALID);
        }
    }
    exits.retain(|name, _| !direct.contains_key(name));
    Ok(direct)
}

fn resolve_direct_exits(document: &mut Value, policy_name: &str) -> Result<(), ClientError> {
    let Some(exits) = document.get_mut("outbounds").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    let direct = take_direct(exits)?;
    let policy = &mut document["routing"][policy_name];
    if policy["default"]["target"]
        .as_str()
        .is_some_and(|id| direct.contains_key(id))
    {
        return Err(ClientError::UnsupportedFeature);
    }
    for rule in policy["rules"].as_array_mut().ok_or(INVALID)? {
        resolve_direct_rule(rule, &direct)?;
    }
    Ok(())
}

fn resolve_direct_rule(rule: &mut Value, direct: &DirectExits) -> Result<(), ClientError> {
    let Some(binding) = rule["action"]["target"]
        .as_str()
        .and_then(|id| direct.get(id))
    else {
        return Ok(());
    };
    rule["action"]["target"] = json!("direct");
    if let Some(name) = binding {
        if rule.get("anti_dpi").is_some() || rule.get("anti_dpi_auto").is_some() {
            return Err(INVALID);
        }
        rule["anti_dpi"] = json!(name);
    }
    Ok(())
}

pub(super) fn take_provider(document: &mut Value) -> Result<Option<RoutingInput>, ClientError> {
    let Some(policies) = document.get("routing").and_then(Value::as_object) else {
        return Ok(None);
    };
    if policies.len() != 1
        || !policies
            .values()
            .any(|p| p["rules"].as_array().is_some_and(|r| !r.is_empty()))
    {
        return Ok(None);
    }
    let name = policies.keys().next().ok_or(INVALID)?.clone();
    resolve_direct_exits(document, &name)?;
    let (input, proxy) = provider_input(document, &name)?;
    remove_provider_policy(document, &name, &proxy)?;
    Ok(Some(input))
}

fn provider_input(document: &Value, name: &str) -> Result<(RoutingInput, String), ClientError> {
    let policy_doc = &document["routing"][name];
    let proxy = string(&policy_doc["default"], "target")?.to_owned();
    if proxy == "direct" || action(&policy_doc["default"], &proxy)? != RouteAction::Proxy {
        return Err(ClientError::UnsupportedFeature);
    }
    let mut bindings = Vec::new();
    let rules = policy_doc["rules"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .map(|r| import_rule(r, &proxy, &mut bindings))
        .collect::<Result<Vec<_>, _>>()?;
    let mut input = RoutingInput {
        title: name.to_owned(),
        rules,
        ..Default::default()
    };
    attach_bindings(&mut input, document.get("settings"), bindings)?;
    input.validate()?;
    Ok((input, proxy))
}

fn attach_bindings(
    input: &mut RoutingInput,
    settings: Option<&Value>,
    bindings: Vec<Value>,
) -> Result<(), ClientError> {
    if let Some(settings) = settings {
        fields(settings, &["anti_dpi_profiles"])?;
        input.anti_dpi =
            json!({"anti_dpi_profiles": settings["anti_dpi_profiles"], "rules": bindings})
                .to_string();
        policy(&input.anti_dpi)?;
    } else if !bindings.is_empty() {
        return Err(INVALID);
    }
    Ok(())
}

fn remove_provider_policy(
    document: &mut Value,
    name: &str,
    proxy: &str,
) -> Result<(), ClientError> {
    document.as_object_mut().ok_or(INVALID)?.remove("settings");
    if document.get("inbounds").is_none() {
        fields(&document["routing"][name], &["rules", "default"])?;
        if document["outbounds"].get(proxy).is_none() {
            return Err(INVALID);
        }
        document.as_object_mut().ok_or(INVALID)?.remove("routing");
    } else {
        document["routing"][name]["rules"] = json!([]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_normalize::SubscriptionNormalizer;
    use vpn_application::client::ClientNormalizerPort;

    fn document() -> Value {
        json!({
            "version":1, "settings":{"anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}}},
            "outbounds":{"vpn":{"protocol":{"type":"socks"},"server":"127.0.0.1:1080"}},
            "routing":{"route":{"rules":[
                {"match":{"domain":["test.example","second.example"]},"action":{"type":"route","target":"direct"},
                    "anti_dpi_auto":{"target":"https://test.example/health","profiles":["web"]}}
            ],"default":{"type":"route","target":"vpn"}}}
        })
    }

    #[test]
    fn anti_dpi_subscription_preserves_native_match_and_auto_selection() {
        let doc = document();
        let data = SubscriptionNormalizer
            .normalize_subscription(doc.to_string().as_bytes())
            .unwrap();
        let input = data.routing.unwrap();
        let saved = policy(&input.anti_dpi).unwrap();
        assert_eq!(
            saved["rules"][0]["anti_dpi_auto"],
            doc["routing"]["route"]["rules"][0]["anti_dpi_auto"]
        );
        assert_eq!(data.profiles.len(), 1);
        assert!(matches!(input.rules[0].target, RouteTarget::Predicate(_)));
    }

    #[test]
    fn anti_dpi_named_direct_is_a_rule_not_a_server() {
        let mut doc = document();
        doc["outbounds"]["local"] = json!({"protocol":{"type":"direct"},"anti_dpi":"web"});
        let rule = &mut doc["routing"]["route"]["rules"][0];
        rule["action"]["target"] = json!("local");
        rule.as_object_mut().unwrap().remove("anti_dpi_auto");
        let parsed = SubscriptionNormalizer
            .normalize_subscription(doc.to_string().as_bytes())
            .unwrap();
        assert_eq!(parsed.profiles.len(), 1);
        let input = parsed.routing.unwrap();
        assert_eq!(input.rules[0].action, RouteAction::Direct);
        assert_eq!(
            policy(&input.anti_dpi).unwrap()["rules"][0]["anti_dpi"],
            "web"
        );
        reject_reserved_direct(doc);
    }

    fn reject_reserved_direct(mut doc: Value) {
        doc["outbounds"]["direct"] = doc["outbounds"]["vpn"].clone();
        assert!(
            SubscriptionNormalizer
                .normalize_subscription(doc.to_string().as_bytes())
                .is_err()
        );
    }

    #[test]
    fn anti_dpi_subscription_validates_tcp_and_quic_references() {
        let mut doc = document();
        doc["settings"]["anti_dpi_profiles"]["h3"] = json!({"strategy":"quic_initial_repeat"});
        let rule = &mut doc["routing"]["route"]["rules"][0];
        rule.as_object_mut().unwrap().remove("anti_dpi_auto");
        rule["anti_dpi"] = json!({"tcp":"web","udp":{"quic":"h3","unmatched":"reject"}});
        let policy_text = take_provider(&mut doc).unwrap().unwrap().anti_dpi;
        let mut saved = policy(&policy_text).unwrap();
        assert_eq!(saved["rules"][0]["anti_dpi"]["udp"]["quic"], "h3");
        saved["rules"][0]["anti_dpi"]["udp"]["quic"] = json!("missing");
        assert!(policy(&saved.to_string()).is_err());
    }

    #[test]
    fn anti_dpi_fallback_must_belong_to_same_policy() {
        let mut policy_doc = json!({
            "anti_dpi_profiles":{"web":{"strategy":"tls_record_split"}},
            "anti_dpi_auto":{"profiles":["web"], "target":"https://test.example/", "fallback_profile":"missing"}
        });
        assert!(policy(&policy_doc.to_string()).is_err());
        policy_doc["anti_dpi_auto"]["fallback_profile"] = json!("web");
        assert!(policy(&policy_doc.to_string()).is_ok());
    }

    #[test]
    fn anti_dpi_subscription_rejects_unbound_profiles_and_privileged_fields() {
        for pointer in [
            "/routing/route/rules/0/anti_dpi_auto/profiles/0",
            "/routing/route/rules/0/action/target",
        ] {
            let mut doc = document();
            *doc.pointer_mut(pointer).unwrap() = json!("vpn");
            assert!(
                SubscriptionNormalizer
                    .normalize_subscription(doc.to_string().as_bytes())
                    .is_err()
            );
        }
        let mut doc = document();
        doc["management"] = json!({"listeners":{}});
        assert!(
            SubscriptionNormalizer
                .normalize_subscription(doc.to_string().as_bytes())
                .is_err()
        );
    }
}
