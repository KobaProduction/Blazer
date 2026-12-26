//! Translates actions from widgets to the backend and retains the latest snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::localization::Key;
use crate::model::{ErrorNotice, Intent};
use crate::session::{
    ClientCommand, ClientError, ClientSession, ClientSnapshot, RequestId, SubmitError,
};

pub struct Controller {
    client: Box<dyn ClientSession>,
    snapshot: ClientSnapshot,
    submission_error: Option<ErrorNotice>,
    pending_mode: Option<RequestId>,
    dirty: Arc<AtomicBool>,
    #[cfg(debug_assertions)]
    preview: bool,
}

impl Controller {
    pub fn new(client: impl ClientSession + 'static, dirty: Arc<AtomicBool>) -> Self {
        Self {
            snapshot: client.snapshot(),
            client: Box::new(client),
            submission_error: None,
            pending_mode: None,
            dirty,
            #[cfg(debug_assertions)]
            preview: false,
        }
    }

    pub fn snapshot(&self) -> &ClientSnapshot {
        &self.snapshot
    }

    pub fn is_saving_mode(&self) -> bool {
        self.pending_mode.is_some()
    }

    pub fn error(&self) -> Option<ErrorNotice> {
        self.submission_error
            .or(self.snapshot.last_error.map(ErrorNotice::Client))
    }

    pub fn submission_error(&self) -> Option<ErrorNotice> {
        self.submission_error
    }

    #[cfg(debug_assertions)]
    pub fn preview(&mut self, snapshot: ClientSnapshot) {
        self.preview = true;
        self.snapshot = snapshot;
    }

    pub fn refresh(&mut self) {
        #[cfg(debug_assertions)]
        if self.preview {
            return;
        }
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let next = self.client.snapshot();
        if self
            .pending_mode
            .zip(next.completed_request)
            .is_some_and(|(pending, done)| done.0 >= pending.0)
        {
            self.pending_mode = None;
        }
        self.snapshot = next;
    }

    pub fn dispatch(&mut self, intent: Intent) -> bool {
        self.submit(intent).is_some()
    }

    pub fn submit(&mut self, intent: Intent) -> Option<RequestId> {
        let save_mode = matches!(&intent, Intent::ChangeMode(_));
        let command = ClientCommand::from(intent);
        self.submission_error = match self.client.send(command) {
            Ok(request) => {
                if save_mode {
                    self.pending_mode = Some(request);
                }
                self.submission_error = None;
                return Some(request);
            }
            Err(SubmitError::Busy) => Some(ErrorNotice::Local(Key::Busy)),
            Err(SubmitError::Stopped) => Some(ErrorNotice::Local(Key::BackendStopped)),
            Err(SubmitError::Rejected(error)) => Some(ErrorNotice::Client(error)),
        };
        None
    }

    pub fn shutdown(&mut self) -> Result<(), ClientError> {
        self.client.shutdown()
    }
}

#[cfg(test)]
mod probe_settings_tests {
    use super::*;
    use crate::session::{ProbeHttpMethod, ProbeMethod, ProbeSettings, ProbeStrategy};

    #[test]
    fn saving_probe_settings_sends_all_fields_to_the_shared_client_core() {
        let settings = ProbeSettings {
            method: ProbeMethod::Proxy,
            http_method: ProbeHttpMethod::Head,
            url: "https://probe.example/check".into(),
            timeout_ms: 700,
            attempts: 4,
            warmup: false,
            strategy: ProbeStrategy::Median,
            ..ProbeSettings::default()
        };
        let command = ClientCommand::from(Intent::SetProbeSettings(settings.clone()));
        assert!(
            matches!(command, ClientCommand::SetProbeSettings { settings: saved } if saved == settings)
        );
    }
}
