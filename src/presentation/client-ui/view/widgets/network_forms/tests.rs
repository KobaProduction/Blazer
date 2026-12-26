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
