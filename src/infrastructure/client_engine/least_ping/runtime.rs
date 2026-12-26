use super::{
    Cancellation, CancellationSignal, ClientError, Monitor, Prepared, ProxyProfile,
    SelectorControl, SelectorControlFuture,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use vpn_application::session::RuntimeUpdateError as Failure;

pub(crate) trait RuntimeControl: Send + Sync + 'static {
    fn ready(&self) -> bool;
    fn select(&self, group: &str, member: &str) -> bool;
    fn probe(&self, request: serde_json::Value) -> Option<serde_json::Value>;
}

struct Control {
    runtime: Arc<dyn RuntimeControl>,
    active: Arc<Mutex<bool>>,
}

impl SelectorControl for Control {
    fn ready(&self) -> SelectorControlFuture<'_> {
        let runtime = self.runtime.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || runtime.ready())
                .await
                .unwrap_or(false)
                .then_some(())
                .ok_or(ClientError::EngineReadiness)
        })
    }

    fn select<'a>(&'a self, group: &'a str, member: &'a str) -> SelectorControlFuture<'a> {
        let (group, member) = (group.to_owned(), member.to_owned());
        let runtime = self.runtime.clone();
        let active = self.active.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                // A queued selection from the old graph must never reach the new graph.
                let current = active.lock().map_err(|_| ClientError::EngineStopped)?;
                if *current && !runtime.select(&group, &member) {
                    return Err(ClientError::EngineReadiness);
                }
                Ok(())
            })
            .await
            .map_err(|_| ClientError::EngineStopped)?
        })
    }

    fn observe(&self, member: &str, url: &str) -> Option<Duration> {
        let request = serde_json::json!({"member":member, "url":url, "timeout_ms":5000});
        let reply = self.runtime.probe(request)?;
        if reply["status"] != "ok" {
            return None;
        }
        Some(Duration::from_millis(reply["micros"][0].as_u64()? / 1000))
    }
}

impl Prepared {
    pub(crate) fn for_runtime(profile: &ProxyProfile) -> Result<Option<Self>, ClientError> {
        Self::prepare(profile, super::ObserverMode::Named)
    }

    pub(crate) fn start_runtime(
        self,
        cancel: &Cancellation,
        runtime: Arc<dyn RuntimeControl>,
    ) -> Result<Monitor, ClientError> {
        let active = Arc::new(Mutex::new(true));
        let control = Control {
            runtime,
            active: active.clone(),
        };
        let mut monitor = self.start_with_control(cancel, Arc::new(control))?;
        monitor.active = Some(active);
        Ok(monitor)
    }
}

impl Monitor {
    pub(crate) fn update(
        current: &mut Option<Self>,
        old: &ProxyProfile,
        new: &ProxyProfile,
        control: impl FnOnce() -> Result<Arc<dyn RuntimeControl>, ClientError>,
        apply: impl FnOnce() -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        if old.protocol == new.protocol {
            return apply();
        }
        let (activate, pending) = tokio::sync::oneshot::channel();
        let staged = Self::stage(new, pending, control)?;
        let gate = current.as_ref().and_then(|monitor| monitor.active.clone());
        let mut guard = gate
            .as_ref()
            .map(|gate| gate.lock())
            .transpose()
            .map_err(|_| Failure::Rejected)?;
        apply()?;
        if let Some(active) = guard.as_mut() {
            **active = false;
        }
        drop(guard);
        *current = staged;
        let _ = activate.send(());
        Ok(())
    }
    fn stage(
        new: &ProxyProfile,
        pending: tokio::sync::oneshot::Receiver<()>,
        control: impl FnOnce() -> Result<Arc<dyn RuntimeControl>, ClientError>,
    ) -> Result<Option<Self>, Failure> {
        let Some(mut prepared) = Prepared::for_runtime(new).map_err(|_| Failure::Rejected)? else {
            return Ok(None);
        };
        prepared.activation = Some(pending);
        let cancel = Cancellation::new(Arc::new(CancellationSignal::default()), 1);
        let runtime = control().map_err(|_| Failure::Rejected)?;
        prepared
            .start_runtime(&cancel, runtime)
            .map(Some)
            .map_err(|_| Failure::Rejected)
    }
}
