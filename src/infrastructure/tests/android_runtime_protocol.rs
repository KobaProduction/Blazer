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
fn conflicted_or_uncertain_ack_never_resubmits() {
    let oversized = format!(
        r#"{{"status":"applied","generation":8,"extra":"{}"}}"#,
        "x".repeat(MAX_MESSAGE_BYTES)
    );
    for (reply, failure) in [
        (None, Failure::Unknown),
        (Some(r#"{"status":"unknown"}"#), Failure::Unknown),
        (Some(r#"{"status":"starting"}"#), Failure::Unknown),
        (Some(r#"{"status":"not_running"}"#), Failure::Unknown),
        (Some(r#"{"status":"applied"}"#), Failure::Unknown),
        (
            Some(r#"{"status":"valid","generation":7}"#),
            Failure::Unknown,
        ),
        (
            Some(r#"{"status":"applied","generation":7,"generation":8}"#),
            Failure::Unknown,
        ),
        (
            Some(r#"{"status":"unknown","status":"applied","generation":8}"#),
            Failure::Unknown,
        ),
        (Some(oversized.as_str()), Failure::Unknown),
        (
            Some(r#"{"status":"stale","generation":12}"#),
            Failure::Conflict,
        ),
        (
            Some(r#"{"status":"applied","generation":9}"#),
            Failure::Conflict,
        ),
        (
            Some(r#"{"status":"unchanged","generation":8}"#),
            Failure::Conflict,
        ),
        (
            Some(r#"{"status":"rejected","generation":8}"#),
            Failure::Conflict,
        ),
    ] {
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
}

#[test]
fn known_no_effect_results_leave_the_checked_revision_intact() {
    let mut revision = live();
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
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            Some(r#"{"status":"restart_required","generation":7,"fields":["/inbounds","plain","/\n"]}"#.into())
        }),
        Err(Failure::RestartRequired(vec!["/inbounds".into()]))
    );
    assert_eq!(
        revision.apply(FlowPolicy::Drain, changes(), |body| {
            assert_eq!(generation(body), 7);
            Some(r#"{"status":"applied","generation":8}"#.into())
        }),
        Ok(())
    );
}
