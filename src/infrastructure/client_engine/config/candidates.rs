use super::*;
use vpn_domain::routing::RoutingInput;

/// Different configurations of one peer are alternatives, not simultaneous sessions.
/// Batch distinct endpoints so a subscription normally needs one check.
pub(crate) fn network_candidates(
    profiles: &[ProxyProfile],
    input: Option<&RoutingInput>,
) -> Result<Vec<zeroize::Zeroizing<String>>, ClientError> {
    let mut batches = vec![Vec::new()];
    let mut occurrences = std::collections::BTreeMap::new();
    for profile in profiles.iter().filter(|p| p.protocol.is_wireguard()) {
        let index = occurrences
            .entry((&profile.host, profile.port))
            .or_insert(0usize);
        if *index == batches.len() {
            batches.push(Vec::new());
        }
        batches[*index].push(profile);
        *index += 1;
    }
    let mut documents = Vec::new();
    for (index, batch) in batches.iter().enumerate() {
        let policy = if index == 0 { input } else { None };
        if let Some(json) = network_candidate(batch, policy)? {
            documents.push(zeroize::Zeroizing::new(json));
        }
    }
    Ok(documents)
}

fn network_candidate(
    profiles: &[&ProxyProfile],
    input: Option<&RoutingInput>,
) -> Result<Option<String>, ClientError> {
    let mut document = json!({"version":1,"outbounds":{}});
    let mut rules = Vec::new();
    for (index, profile) in profiles.iter().enumerate() {
        let name = format!("wg{index}");
        document["outbounds"][&name] = json_outbound(client_chain(profile)?);
        rules.push(json!({"match":{"domain":[format!("wg{index}.invalid")]},"action":routing::route(&name)}));
    }
    if let Some(input) = input {
        append_predicates(&mut rules, input)?;
        append_policy(&mut document, &mut rules, input)?;
    }
    Ok(finish_candidate(document, rules))
}

fn finish_candidate(mut document: Value, rules: Vec<Value>) -> Option<String> {
    if rules.is_empty() {
        return None;
    }
    let listener = json!({"listen":"127.0.0.1:1080","protocol":{"type":"mixed"}});
    add_ingress(
        &mut document,
        MAIN_INGRESS,
        listener,
        rules,
        routing::reject(),
    );
    Some(document.to_string())
}

fn append_predicates(rules: &mut Vec<Value>, input: &RoutingInput) -> Result<(), ClientError> {
    for rule in &input.rules {
        if let vpn_domain::routing::RouteTarget::Predicate(source) = &rule.target {
            let predicate = crate::client_normalize::policy::predicate(source)?;
            rules.push(json!({"match":predicate, "action":routing::reject()}));
        }
    }
    Ok(())
}

fn append_policy(
    document: &mut Value,
    rules: &mut Vec<Value>,
    input: &RoutingInput,
) -> Result<(), ClientError> {
    if input.anti_dpi.is_empty() {
        return Ok(());
    }
    let policy = crate::client_normalize::policy::policy(&input.anti_dpi)?;
    document["settings"]["anti_dpi_profiles"] = policy["anti_dpi_profiles"].clone();
    for binding in policy["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&policy))
    {
        if let Some(rule) = policy_rule(binding) {
            rules.push(rule);
        }
    }
    Ok(())
}

fn policy_rule(binding: &Value) -> Option<Value> {
    if binding.get("anti_dpi").is_none() && binding.get("anti_dpi_auto").is_none() {
        return None;
    }
    let mut rule = json!({"match":{"domain":["policy.invalid"]},"action":routing::route("direct")});
    for key in ["match", "anti_dpi", "anti_dpi_auto"] {
        if let Some(value) = binding.get(key) {
            rule[key] = value.clone();
        }
    }
    Some(rule)
}
