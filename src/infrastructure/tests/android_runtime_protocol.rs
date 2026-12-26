#[path = "../android/runtime_protocol.rs"]
mod runtime_protocol;

use runtime_protocol::{MAX_MESSAGE_BYTES, Revision};
use serde_json::{Value, json};
use vpn_application::session::RuntimeUpdateError as Failure;
use vpn_domain::routing::FlowPolicy;

fn changes() -> Vec<Value> {
    vec![json!({"op":"set","path":"/routing/client/rules","value":[]})]
}

fn live() -> Revision {
    Revision::ready(r#"{"status":"ready","generation":7,"dirty":false,"can_rollback":false}"#)
        .unwrap()
}

fn generation(body: &str) -> u64 {
    let patch: Value = serde_json::from_str(body).unwrap();
    assert_eq!(patch["op"], "patch");
    assert_eq!(patch["flow_policy"], "drain");
    patch["generation"].as_u64().unwrap()
}

#[test]
fn readiness_requires_one_positive_generation() {
    for reply in [
        r#"{"status":"starting"}"#,
        r#"{"status":"applied","generation":1}"#,
        r#"{"status":"ready","generation":0}"#,
        r#"{"status":"ready","generation":-1}"#,
        r#"{"status":"ready","generation":"1"}"#,
        r#"{"status":"ready","generation":1,"generation":2}"#,
    ] {
        assert!(Revision::ready(reply).is_none());
    }
    assert!(Revision::ready(r#"{"status":"ready","generation":1}"#).is_some());
}

#[test]
fn checked_mutation_advances_only_on_exact_applied_generation() {
    let mut revision = live();
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            Some(r#"{"status":"applied","generation":8,"dirty":true}"#.into())
        }),
        Ok(())
    );
    for _ in 0..2 {
        assert_eq!(
            revision.apply(FlowPolicy::Drain, changes(), |body| {
                assert_eq!(generation(body), 8);
                Some(r#"{"status":"unchanged","generation":8}"#.into())
            }),
            Ok(())
        );
    }
}

#[test]
fn uncertain_ack_never_resubmits() {
    let oversized = format!(
        r#"{{"status":"applied","generation":8,"extra":"{}"}}"#,
        "x".repeat(MAX_MESSAGE_BYTES)
    );
    for reply in [
        None,
        Some(r#"{"status":"unknown"}"#),
        Some(r#"{"status":"starting"}"#),
        Some(r#"{"status":"not_running"}"#),
        Some(r#"{"status":"applied"}"#),
        Some(r#"{"status":"valid","generation":7}"#),
        Some(r#"{"status":"applied","generation":7,"generation":8}"#),
        Some(r#"{"status":"unknown","status":"applied","generation":8}"#),
        Some(oversized.as_str()),
    ] {
        check_uncertain(reply, Failure::Unknown);
    }
}

#[test]
fn conflicted_ack_never_resubmits() {
    for reply in [
        Some(r#"{"status":"stale","generation":12}"#),
        Some(r#"{"status":"applied","generation":9}"#),
        Some(r#"{"status":"unchanged","generation":8}"#),
        Some(r#"{"status":"rejected","generation":8}"#),
    ] {
        check_uncertain(reply, Failure::Conflict);
    }
}
fn check_uncertain(reply: Option<&str>, failure: Failure) {
    let mut revision = live();
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            reply.map(String::from)
        }),
        Err(failure.clone()),
        "{reply:?}"
    );
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |_| panic!(
            "uncertain session must not submit another edit"
        )),
        Err(failure)
    );
}

#[test]
fn known_no_effect_results_leave_the_checked_revision_intact() {
    let mut revision = live();
    check_limits(&mut revision);
    check_rejected(&mut revision);
    check_restart(&mut revision);
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            Some(r#"{"status":"applied","generation":8}"#.into())
        }),
        Ok(())
    );
}
fn check_limits(revision: &mut Revision) {
    assert_eq!(
        revision.apply(FlowPolicy::Drain, vec![Value::Null; 257], |_| panic!(
            "oversized edit count reached Core"
        )),
        Err(Failure::Rejected)
    );
    assert_eq!(
        revision.apply(
            FlowPolicy::Drain,
            vec![json!("x".repeat(MAX_MESSAGE_BYTES))],
            |_| { panic!("oversized command reached Core") }
        ),
        Err(Failure::Rejected)
    );
}
fn check_rejected(revision: &mut Revision) {
    for reply in [
        r#"{"status":"busy"}"#,
        r#"{"status":"invalid"}"#,
        r#"{"status":"too_large"}"#,
        r#"{"status":"rejected","generation":7}"#,
    ] {
        assert_eq!(
            revision.apply(FlowPolicy::Drain, changes(), |body| {
                assert_eq!(generation(body), 7);
                Some(reply.into())
            }),
            Err(Failure::Rejected)
        );
    }
}
fn check_restart(revision: &mut Revision) {
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            Some(r#"{"status":"restart_required","generation":7,"fields":["/inbounds","plain","/\n"]}"#.into())
        }),
        Err(Failure::RestartRequired(vec!["/inbounds".into()]))
    );
}
