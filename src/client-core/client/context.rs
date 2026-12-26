use super::*;

impl WorkerContext {
    pub(super) fn begin_command(&self) -> bool {
        let Ok(mut submission) = self.submission.lock() else {
            return false;
        };
        submission.queued = submission.queued.saturating_sub(1);
        !submission.closed
    }

    pub(super) fn publish(&self, update: impl FnOnce(&mut ClientSnapshot)) {
        self.publish_if(|snapshot| {
            update(snapshot);
            true
        });
    }

    pub(super) fn publish_if(&self, update: impl FnOnce(&mut ClientSnapshot) -> bool) {
        if let Ok(mut snapshot) = self.snapshot.write()
            && update(&mut snapshot)
        {
            snapshot.revision = snapshot.revision.saturating_add(1);
            drop(snapshot);
            self.notify();
        }
    }

    pub(super) fn notify(&self) {
        let notifier = self.notifier.lock().ok().and_then(|value| value.clone());
        if let Some(notifier) = notifier {
            notifier();
        }
    }

    pub(super) fn publish_refresh(&self, deadline: Option<u64>, completed: Option<RequestId>) {
        let Ok(mut status) = self.refresh_status.write() else {
            return;
        };
        let previous = match *status {
            RefreshStatus::Scheduled { completed, .. } => completed,
            _ => None,
        };
        let next = RefreshStatus::Scheduled {
            next_unix: deadline,
            completed: completed.or(previous),
        };
        if *status != next {
            *status = next;
            drop(status);
            self.notify();
        }
    }

    pub(super) fn begin_scheduled(&self) -> Option<Cancellation> {
        let mut submission = self.submission.lock().ok()?;
        if submission.closed || submission.queued != 0 {
            return None;
        }
        let request = submission.next_request;
        submission.next_request = request.checked_add(1)?;
        submission.scheduled_request = Some((request, self.cancellation.clone()));
        Some(Cancellation::new(self.cancellation.clone(), request))
    }

    pub(super) fn begin_periodic(
        &self,
        request: RequestId,
        signal: Arc<CancellationSignal>,
    ) -> Option<Cancellation> {
        let mut submission = self.submission.lock().ok()?;
        if submission.closed || submission.queued != 0 {
            return None;
        }
        submission.scheduled_request = Some((request.0, signal.clone()));
        Some(Cancellation::new(signal, request.0))
    }

    pub(super) fn end_scheduled(&self) {
        if let Ok(mut submission) = self.submission.lock() {
            submission.scheduled_request = None;
        }
    }

    pub(super) fn last_error(&self) -> Option<ClientError> {
        self.snapshot.read().ok()?.last_error
    }
}

impl WorkerContext {
    pub(super) fn new(component_versions: ComponentVersions) -> Self {
        let snapshot = Arc::new(RwLock::new(ClientSnapshot {
            component_versions,
            ..ClientSnapshot::default()
        }));
        let notifier = Arc::new(Mutex::new(None));
        let cancellation = Arc::new(CancellationSignal::default());
        let refresh_status = Arc::new(RwLock::new(RefreshStatus::default()));
        let submission = Arc::new(Mutex::new(Submission {
            next_request: 1,
            queued: 0,
            closed: false,
            scheduled_request: None,
        }));
        Self {
            snapshot,
            notifier,
            cancellation,
            submission,
            refresh_status,
        }
    }
}

impl Submission {
    fn check_capacity(&self, work: &Work) -> Result<(), SubmitError> {
        if self.closed {
            return Err(SubmitError::Stopped);
        }
        let disconnect = matches!(work, Work::Command(ClientCommand::Disconnect));
        if !disconnect && self.queued >= COMMAND_CAPACITY {
            return Err(SubmitError::Busy);
        }
        Ok(())
    }

    pub(super) fn enqueue(
        &mut self,
        sender: &SyncSender<Envelope>,
        work: Work,
    ) -> Result<RequestId, SubmitError> {
        self.check_capacity(&work)?;
        let request_id = RequestId(self.next_request);
        let next_request = self
            .next_request
            .checked_add(1)
            .ok_or(SubmitError::Stopped)?;
        sender
            .try_send(Envelope { request_id, work })
            .map_err(|error| match error {
                TrySendError::Full(_) => SubmitError::Busy,
                TrySendError::Disconnected(_) => SubmitError::Stopped,
            })?;
        self.next_request = next_request;
        self.queued += 1;
        Ok(request_id)
    }

    pub(super) fn interrupt_scheduled(&self) {
        if let Some((id, signal)) = &self.scheduled_request {
            signal.cancel(*id);
        }
    }
}
