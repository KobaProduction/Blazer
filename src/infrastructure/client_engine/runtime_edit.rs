//! Compare two renders of the same ingress. Session-only credentials,
//! probe listeners and OS-owned descriptors never enter the patch.
use super::config;
use serde_json::{Value, json};
#[cfg(any(windows, target_os = "linux", test))]
use vpn_application::session::RuntimeUpdateError as Failure;

/// A transport success alone does not prove which revision became active.
/// HTTP binds to an epoch and can skip numbers after a failed candidate.
/// JNI binds to a service handle and increments once per committed edit.
#[cfg(any(windows, target_os = "linux", test))]
pub(crate) fn acknowledged_generation(
    response: &Value,
    current: u64,
    epoch: Option<&str>,
) -> Result<u64, Failure> {
    if let Some(expected) = epoch
        && response["epoch"].as_str() != Some(expected)
    {
        return Err(Failure::Conflict);
    }
    let next = response["generation"].as_u64().ok_or(Failure::Unknown)?;
    let valid = match response.get("status") {
        Some(status) if status == "unchanged" => next == current,
        Some(status) if status == "applied" && epoch.is_none() => {
            current.checked_add(1) == Some(next)
        }
        None if epoch.is_some() => next > current,
        _ => return Err(Failure::Unknown),
    };
    valid.then_some(next).ok_or(Failure::Conflict)
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn rejection(response: &Value) -> Failure {
    match response["status"].as_str() {
        Some("restart_required") => {
            let paths = response["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|path| path.starts_with('/') && !path.contains(char::is_control))
                .map(str::to_owned)
                .collect();
            Failure::RestartRequired(paths)
        }
        Some("stale") => Failure::Conflict,
        Some("unknown" | "not_running") => Failure::Unknown,
        _ => Failure::Rejected,
    }
}

fn difference(old: &Value, new: &Value, path: &str, edits: &mut Vec<Value>) {
    if old == new {
        return;
    }
    if new.is_null() {
        edits.push(json!({"op":"remove","path":path}));
    } else {
        edits.push(json!({"op":"set","path":path,"value":new}));
    }
}

fn changed_fields(old: &Value, new: &Value, path: &str, edits: &mut Vec<Value>) {
    let keys: std::collections::BTreeSet<_> = [old, new]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|map| map.keys())
        .collect();
    for key in keys {
        let escaped = key.replace('~', "~0").replace('/', "~1");
        difference(&old[key], &new[key], &format!("{path}/{escaped}"), edits);
    }
}

/// Remove only fields included in the patch. Any other difference requires reconnect.
fn take_profiles(document: &mut Value) -> Option<Value> {
    let root = document.as_object_mut()?;
    let Some(settings) = root.get_mut("settings") else {
        return Some(Value::Null);
    };
    let settings = settings.as_object_mut()?;
    let profiles = settings.remove("anti_dpi_profiles").unwrap_or(Value::Null);
    if settings.is_empty() {
        root.remove("settings");
    }
    Some(profiles)
}

fn outbound_edits(before: &mut Value, after: &mut Value, edits: &mut Vec<Value>) {
    if before["outbounds"] == after["outbounds"] {
        return;
    }
    let key = super::routing::PROXY_OUTBOUND;
    let a = &before["outbounds"][key];
    let b = &after["outbounds"][key];
    if a["protocol"]["type"] == "wireguard" && b["protocol"]["type"] == "wireguard" {
        let start = edits.len();
        let mut old = a.clone();
        let mut new = b.clone();
        changed_fields(
            &old["protocol"].take(),
            &new["protocol"].take(),
            &format!("/outbounds/{key}/protocol"),
            edits,
        );
        difference(
            &old["server"].take(),
            &new["server"].take(),
            &format!("/outbounds/{key}/server"),
            edits,
        );
        if old == new {
            before["outbounds"][key] = b.clone();
        } else {
            edits.truncate(start);
        }
    }
    changed_fields(
        &before["outbounds"].take(),
        &after["outbounds"].take(),
        "/outbounds",
        edits,
    );
}

pub(crate) fn profile_edits(
    old: &vpn_domain::client::ProxyProfile,
    new: &vpn_domain::client::ProxyProfile,
    before: Value,
    after: Value,
    probe_listener: bool,
) -> Option<Vec<Value>> {
    if before == after && (super::graph::needs_observer(old) || super::graph::needs_observer(new)) {
        // The URL, interval and sampling order live entirely in the observer.
        return Some(Vec::new());
    }
    let mut edits = document_edits(before, after)?;
    if probe_listener {
        let previous = config::entry_chain(old).ok()?;
        let target = config::entry_chain(new).ok()?;
        if previous != target {
            let rule = super::routing::route(target.as_str()?);
            edits.push(
                json!({"op":"set","path":"/routing/blazer-profile-probe/default","value":rule}),
            );
        }
    }
    (edits.len() <= 256).then_some(edits)
}

pub(crate) fn document_edits(mut before: Value, mut after: Value) -> Option<Vec<Value>> {
    let mut edits = Vec::new();
    outbound_edits(&mut before, &mut after, &mut edits);
    changed_fields(
        &take_profiles(&mut before)?,
        &take_profiles(&mut after)?,
        "/settings/anti_dpi_profiles",
        &mut edits,
    );
    let name = config::MAIN_INGRESS;
    difference(
        &before["inbounds"][name]["dns"].take(),
        &after["inbounds"][name]["dns"].take(),
        &format!("/inbounds/{name}/dns"),
        &mut edits,
    );
    difference(
        &before["groups"].take(),
        &after["groups"].take(),
        "/groups",
        &mut edits,
    );
    difference(
        &before["routing"][name]["default"].take(),
        &after["routing"][name]["default"].take(),
        &format!("/routing/{name}/default"),
        &mut edits,
    );
    let left = before["routing"][name]["rules"].take();
    let right = after["routing"][name]["rules"].take();
    if left != right {
        routing_edits(left, right, &mut edits)?;
    }
    (before == after && (1..=256).contains(&edits.len())).then_some(edits)
}

fn routing_edits(mut left: Value, mut right: Value, edits: &mut Vec<Value>) -> Option<()> {
    let name = config::MAIN_INGRESS;
    let original = right.clone();
    let start = edits.len();
    let a = left.as_array_mut()?;
    let b = right.as_array_mut()?;
    for (index, (left, right)) in a.iter_mut().zip(b).enumerate() {
        for key in ["anti_dpi", "anti_dpi_auto"] {
            difference(
                &left[key].take(),
                &right[key].take(),
                &format!("/routing/{name}/rules/{index}/{key}"),
                edits,
            );
        }
    }
    if left != right {
        edits.truncate(start);
        edits.push(json!({"op":"set","path":format!("/routing/{name}/rules"),"value":original}));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_edits_require_an_exact_acknowledgement() {
        let ack = |status: &str, generation: u64| {
            acknowledged_generation(&json!({"status":status,"generation":generation}), 7, None)
        };
        assert_eq!(ack("applied", 8), Ok(8));
        assert_eq!(ack("unchanged", 7), Ok(7));
        assert_eq!(ack("applied", 7), Err(Failure::Conflict));
        assert_eq!(ack("applied", 9), Err(Failure::Conflict));
        assert_eq!(ack("unchanged", 8), Err(Failure::Conflict));
        assert_eq!(ack("ready", 8), Err(Failure::Unknown));
    }

    #[test]
    fn desktop_edits_allow_skipped_generations_only_for_the_same_epoch() {
        let ack = |response| acknowledged_generation(&response, 7, Some("a"));
        assert_eq!(ack(json!({"epoch":"a","generation":9})), Ok(9));
        assert_eq!(
            ack(json!({"epoch":"b","generation":9})),
            Err(Failure::Conflict)
        );
        assert_eq!(
            ack(json!({"epoch":"a","generation":8,"status":"unchanged"})),
            Err(Failure::Conflict)
        );
        assert_eq!(
            ack(json!({"epoch":"a","generation":7,"status":"unchanged"})),
            Ok(7)
        );
        assert_eq!(ack(json!({"epoch":"a"})), Err(Failure::Unknown));
    }

    #[test]
    fn live_outbound_switch_replaces_only_changed_entries() {
        let old =
            json!({"outbounds":{"x/y":{"server":"old"},"same":{"protocol":{"type":"direct"}}}});
        let mut new = old.clone();
        new["outbounds"]["x/y"]["server"] = json!("new");
        let patch = document_edits(old, new).unwrap();
        assert_eq!(
            patch,
            vec![json!({"op":"set","path":"/outbounds/x~1y","value":{"server":"new"}})]
        );
    }

    fn android_fixture() -> vpn_domain::client::ProxyProfile {
        use crate::client_normalize::SubscriptionNormalizer;
        use vpn_application::client::ClientNormalizerPort;

        SubscriptionNormalizer
            .normalize(b"socks5://127.0.0.1:1080#Android")
            .unwrap()
            .remove(0)
    }

    #[test]
    fn android_core_change_preserves_tun_and_listener() {
        let mut profile = android_fixture();
        let before = config::render_android_routed(&profile, 42, 14000, None).unwrap();
        profile.port = 1081;
        let after = config::render_android_routed(&profile, 42, 14000, None).unwrap();
        let tun = |document: &Value| document["inbounds"][config::MAIN_INGRESS]["tun"].clone();
        assert_eq!(
            tun(&before),
            json!({"device_fd": 42, "mtu": 1500, "dns_hijack": true})
        );
        assert_eq!(tun(&before), tun(&after));
        let patch = document_edits(before, after).unwrap();
        assert!(patch.iter().all(|edit| {
            let path = edit["path"].as_str().unwrap();
            path.starts_with("/outbounds/")
                || path == format!("/inbounds/{}/dns", config::MAIN_INGRESS)
        }));
    }

    #[test]
    fn android_tun_changes_cannot_enter_the_live_patch() {
        let profile = android_fixture();
        let before = config::render_android_routed(&profile, 42, 14000, None).unwrap();
        for (descriptor, port) in [(43, 14000), (42, 14001)] {
            let replaced = config::render_android_routed(&profile, descriptor, port, None).unwrap();
            assert!(document_edits(before.clone(), replaced).is_none());
        }
        let mut another_mtu = before.clone();
        another_mtu["inbounds"][config::MAIN_INGRESS]["tun"]["mtu"] = json!(1400);
        assert!(document_edits(before, another_mtu).is_none());
    }

    #[test]
    fn anti_dpi_patch_requires_all_other_settings_to_match() {
        let baseline = json!({"routing":{(config::MAIN_INGRESS):{"rules":[]}}});
        let mut next = baseline.clone();
        next["settings"]["anti_dpi_profiles"]["a/b~c"] = json!({"strategy":"tls_record_split"});
        let patch = document_edits(baseline.clone(), next.clone()).unwrap();
        assert_eq!(patch.len(), 1);
        assert_eq!(patch[0]["path"], "/settings/anti_dpi_profiles/a~1b~0c");
        let removed = document_edits(next.clone(), baseline.clone()).unwrap();
        assert_eq!(removed[0]["op"], "remove");
        next["settings"]["other"] = json!(true);
        assert!(document_edits(baseline, next).is_none());
    }
}
