//! Checked embedded edits are bound to one service handle by the JNI caller.
//! Unlike desktop epochs, each committed embedded edit increments exactly once.
use serde::Deserialize;
use serde_json::{Value, json};
use vpn_application::session::RuntimeUpdateError as Failure;
use vpn_domain::routing::FlowPolicy;
use zeroize::Zeroizing;

pub(super) const MAX_MESSAGE_BYTES: usize = 65_536;
const MAX_EDITS: usize = 256;

#[derive(Deserialize)]
struct Reply {
    status: String,
    generation: Option<u64>,
    fields: Option<Vec<String>>,
}

impl Reply {
    fn decode(body: &str) -> Option<Self> {
        if body.len() > MAX_MESSAGE_BYTES {
            return None;
        }
        // Typed decoding rejects duplicate status or generation fields.
        serde_json::from_str(body).ok()
    }

    fn generation(&self, expected: Option<u64>) -> Result<u64, Failure> {
        let reported = self.generation.ok_or(Failure::Unknown)?;
        (Some(reported) == expected)
            .then_some(reported)
            .ok_or(Failure::Conflict)
    }

    fn patch_result(self, current: u64) -> Result<u64, Failure> {
        match self.status.as_str() {
            "applied" => self.generation(current.checked_add(1)),
            "unchanged" => self.generation(Some(current)),
            "stale" => Err(Failure::Conflict),
            "rejected" | "restart_required" => self.denial(current),
            "busy" | "invalid" | "too_large" if self.generation.is_none() => Err(Failure::Rejected),
            _ => Err(Failure::Unknown),
        }
    }

    fn denial(self, current: u64) -> Result<u64, Failure> {
        self.generation(Some(current))?;
        if self.status == "restart_required" {
            let paths = self.fields.ok_or(Failure::Unknown)?;
            return Err(Failure::RestartRequired(
                paths
                    .into_iter()
                    .filter(|path| path.starts_with('/') && !path.contains(char::is_control))
                    .collect(),
            ));
        }
        Err(Failure::Rejected)
    }
}

pub(super) struct Revision(Result<u64, Failure>);

impl Revision {
    pub(super) fn ready(body: &str) -> Option<Self> {
        let reply = Reply::decode(body)?;
        let generation = reply.generation.filter(|value| *value > 0)?;
        (reply.status == "ready").then_some(Self(Ok(generation)))
    }

    pub(super) fn apply(
        &mut self,
        policy: FlowPolicy,
        changes: Vec<Value>,
        submit: impl FnOnce(&str) -> Option<String>,
    ) -> Result<(), Failure> {
        let current = self.0.clone()?;
        let body = patch(current, policy, changes)?;
        // Core validates and prepares the candidate before applying this patch.
        let result = submit(&body)
            .as_deref()
            .and_then(Reply::decode)
            .ok_or(Failure::Unknown)
            .and_then(|reply| reply.patch_result(current));
        match &result {
            Ok(_) | Err(Failure::Conflict | Failure::Unknown) => self.0 = result.clone(),
            Err(_) => {}
        }
        result.map(|_| ())
    }
}

fn patch(
    generation: u64,
    policy: FlowPolicy,
    changes: Vec<Value>,
) -> Result<Zeroizing<String>, Failure> {
    if !(1..=MAX_EDITS).contains(&changes.len()) {
        return Err(Failure::Rejected);
    }
    let body = Zeroizing::new(
        json!({"op":"patch","flow_policy":policy.name(),"generation":generation,"changes":changes})
            .to_string(),
    );
    (body.len() <= MAX_MESSAGE_BYTES)
        .then_some(body)
        .ok_or(Failure::Rejected)
}
