use super::*;

fn interrupts_probes(command: &ClientCommand) -> bool {
    matches!(
        command,
        ClientCommand::Connect { .. }
            | ClientCommand::Disconnect
            | ClientCommand::ReconnectRouting { .. }
    )
}

struct Worker {
    application: ClientApplication,
    context: WorkerContext,
    state: WorkerState,
    refresh: RefreshDriver,
}

pub(super) fn run_worker(
    create_services: impl FnOnce() -> Result<WorkerServices, ClientError>,
    receiver: Receiver<Envelope>,
    context: WorkerContext,
    subscription_refresh: SubscriptionRefreshMode,
) -> Result<(), ClientError> {
    let (application, state) = create_services().and_then(load).inspect_err(|&error| {
        report_startup_error(&context, error);
    })?;
    let refresh = RefreshDriver::new(subscription_refresh, &application);
    let mut worker = Worker {
        application,
        context,
        state,
        refresh,
    };
    worker.drive(&receiver);
    worker.shutdown()
}

fn load(services: WorkerServices) -> Result<(ClientApplication, WorkerState), ClientError> {
    let application = ClientApplication::load(services.services)?;
    let state = WorkerState::new(
        &application.catalog().settings.telemetry,
        services.subscription_hwid,
    );
    Ok((application, state))
}

fn report_startup_error(context: &WorkerContext, error: ClientError) {
    if let Ok(mut submission) = context.submission.lock() {
        submission.closed = true;
    }
    if let Ok(mut status) = context.refresh_status.write() {
        *status = RefreshStatus::Failed;
    }
    context.publish(|snapshot| {
        snapshot.busy = false;
        snapshot.last_error = Some(error);
    });
}

fn receive_command(
    receiver: &Receiver<Envelope>,
    wait: Option<Duration>,
) -> Result<Envelope, mpsc::RecvTimeoutError> {
    match wait {
        Some(wait) => receiver.recv_timeout(wait),
        None => receiver
            .recv()
            .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
    }
}

impl Worker {
    fn shutdown(&mut self) -> Result<(), ClientError> {
        let Self {
            state,
            application,
            context,
            ..
        } = self;
        // The facade's existing shutdown deadline remains bounded. Keep ownership
        // of in-flight resources until their cancellable adapters actually exit.
        while state.probes.active() {
            let _ = state.probes.cancel_and_wait(application, context);
        }
        let result = application.disconnect();
        state.finish_disconnect(result);
        state.record(match result {
            Ok(()) => ClientEventKind::Disconnected,
            Err(error) => ClientEventKind::Failed(error),
        });
        state.publish(application, context, snapshot::Progress::Idle, result.err());
        result
    }

    fn drive(&mut self, receiver: &Receiver<Envelope>) {
        self.state.record(ClientEventKind::Started);
        let error = self.resume_tunnel().err();
        self.publish_idle(error);
        loop {
            let wait = self.next_wait();
            match receive_command(receiver, wait) {
                Ok(message) => {
                    if !self.handle_work(message) {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.check_connected_engine();
                    if self.refresh.local {
                        self.refresh_when_due();
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn resume_tunnel(&mut self) -> Result<(), ClientError> {
        match self.application.resume_tunnel() {
            Ok(false) => Ok(()),
            Ok(true) => self.state.finish_connect(&mut self.application, Ok(())),
            Err(error) => {
                self.state.finish_disconnect(Err(error));
                self.state.record(ClientEventKind::Failed(error));
                Err(error)
            }
        }
    }

    fn next_wait(&mut self) -> Option<Duration> {
        let Self {
            state,
            application,
            context,
            refresh,
        } = self;
        state.probes.poll(application, context);
        refresh.publish_deadline(application, context);
        let engine_wait =
            (state.connection == ConnectionStatus::Connected).then_some(ENGINE_CHECK_INTERVAL);
        let expiry_wait = state.expiry_wait(application, context);
        refresh
            .wait(application)
            .into_iter()
            .chain(engine_wait)
            .chain(expiry_wait)
            .chain(state.probes.active().then_some(Duration::from_millis(20)))
            .min()
    }

    fn publish_idle(&mut self, error: Option<ClientError>) {
        self.state.publish(
            &self.application,
            &self.context,
            snapshot::Progress::Idle,
            error,
        );
    }

    fn handle_work(&mut self, message: Envelope) -> bool {
        if !self.context.begin_command() {
            return false;
        }
        self.check_connected_engine();
        let id = message.request_id;
        match message.work {
            Work::Shutdown => return false,
            #[cfg(any(windows, target_os = "linux"))]
            Work::Runtime(command, revision, reply) => {
                let _ = reply.send(self.runtime(command, revision, id));
            }
            Work::Command(command) => self.handle_queued(command, id),
            work => self.handle_platform(work, id),
        }
        true
    }

    fn handle_platform(&mut self, work: Work, id: RequestId) {
        if self.refresh.mode != SubscriptionRefreshMode::Platform {
            return;
        }
        match work {
            Work::Foreground(visible) => {
                self.refresh.local = visible;
                if visible {
                    self.refresh
                        .schedule
                        .start_launch(&self.application.catalog().subscriptions);
                }
            }
            Work::PeriodicRefresh(signal) => self.run_periodic(id, signal),
            _ => {}
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn runtime(
        &mut self,
        command: ClientCommand,
        revision: u64,
        id: RequestId,
    ) -> Result<String, ClientError> {
        if !self
            .context
            .snapshot
            .read()
            .is_ok_and(|s| s.revision == revision)
        {
            return Err(ClientError::EngineReadiness);
        }
        self.handle_queued(command, id);
        let snapshot = self
            .context
            .snapshot
            .read()
            .map_err(|_| ClientError::EngineStopped)?;
        snapshot
            .last_error
            .map_or_else(|| Ok(runtime_control::status(&snapshot)), Err)
    }

    fn handle_queued(&mut self, command: ClientCommand, id: RequestId) {
        let handled = refresh_or_removal(&command).map(str::to_owned);
        if self.dispatch(command, id).is_ok()
            && let Some(uuid) = handled
        {
            self.refresh.schedule.forget(&uuid);
        }
    }

    fn dispatch(&mut self, command: ClientCommand, id: RequestId) -> Result<(), ClientError> {
        let Self {
            state,
            application,
            context,
            ..
        } = self;
        if interrupts_probes(&command)
            && let Err(error) = state.probes.cancel_and_wait(application, context)
        {
            state.publish(
                application,
                context,
                snapshot::Progress::Finished(id),
                Some(error),
            );
            return Err(error);
        }
        state.process_command(application, context, command, id)
    }

    fn check_connected_engine(&mut self) {
        if self.state.connection == ConnectionStatus::Connected {
            self.state
                .check_engine(&mut self.application, &self.context);
        }
    }

    fn due(&self, include_launch: bool) -> Option<String> {
        let (uuid, wait) = next_refresh(&self.refresh.schedule, &self.application, include_launch)?;
        wait.is_zero().then(|| uuid.to_owned())
    }

    fn refresh_when_due(&mut self) {
        let Some(uuid) = self.due(true) else {
            return;
        };
        let Some(cancel) = self.context.begin_scheduled() else {
            return;
        };
        self.refresh_scheduled(&uuid, &cancel);
        self.context.end_scheduled();
    }

    fn run_periodic(&mut self, id: RequestId, signal: Arc<CancellationSignal>) {
        if let Some(cancel) = self.context.begin_periodic(id, signal) {
            while cancel.check().is_ok() {
                let Some(uuid) = self.due(false) else {
                    break;
                };
                if !self.refresh_scheduled(&uuid, &cancel) {
                    break;
                }
            }
            self.context.end_scheduled();
        }
        self.context.publish_refresh(
            self.refresh
                .schedule
                .periodic_deadline(&self.application.catalog().subscriptions),
            Some(id),
        );
    }

    fn refresh_scheduled(&mut self, uuid: &str, cancel: &Cancellation) -> bool {
        let started = Instant::now();
        let result = self.application.refresh_subscription(uuid, cancel);
        if result == Err(ClientError::Cancelled) {
            return false;
        }
        let now = Instant::now();
        let unix = unix_seconds();
        if result.is_err() && !self.save_failure(uuid, unix, cancel) {
            return false;
        }
        self.refresh
            .schedule
            .attempted(uuid, now, unix.unwrap_or_default(), result.is_err());
        self.record_refresh(uuid, result, started);
        true
    }

    fn record_refresh(&mut self, uuid: &str, result: Result<(), ClientError>, started: Instant) {
        self.state
            .record_subscription_result(&self.application, uuid.to_owned(), result);
        self.state.telemetry.record_with_duration(
            refresh_event(&self.application, uuid, result),
            Some(started.elapsed()),
        );
        self.publish_idle(self.context.last_error());
    }

    fn save_failure(&mut self, uuid: &str, unix: Option<u64>, cancel: &Cancellation) -> bool {
        if let Some(unix) = unix
            && let Err(error) = self
                .application
                .record_automatic_refresh_failure(uuid, unix, cancel)
        {
            if error == ClientError::Cancelled {
                return false;
            }
            self.state.record(ClientEventKind::Failed(error));
        }
        true
    }
}

impl WorkerState {
    fn process_command(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
        command: ClientCommand,
        id: RequestId,
    ) -> Result<(), ClientError> {
        match command {
            ClientCommand::ReconnectRouting { pending } => {
                self.handle_routing_reconnect(application, context, &pending, id)
            }
            ClientCommand::ProbeProfile { .. } | ClientCommand::ProbeProfiles { .. } => {
                self.handle_probe(application, context, command, id)
            }
            _ => self.handle(application, context, command, id),
        }
    }
}

struct RefreshDriver {
    mode: SubscriptionRefreshMode,
    local: bool,
    schedule: AutomaticRefresh,
}

impl RefreshDriver {
    fn new(mode: SubscriptionRefreshMode, application: &ClientApplication) -> Self {
        let mut schedule = AutomaticRefresh::default();
        let local = mode == SubscriptionRefreshMode::Automatic;
        if local {
            schedule.start_launch(&application.catalog().subscriptions);
        }
        Self {
            mode,
            local,
            schedule,
        }
    }

    fn wait(&self, application: &ClientApplication) -> Option<Duration> {
        self.local
            .then(|| next_refresh(&self.schedule, application, true))
            .flatten()
            .map(|(_, wait)| wait)
    }

    fn publish_deadline(&self, application: &ClientApplication, context: &WorkerContext) {
        if self.mode == SubscriptionRefreshMode::Platform {
            context.publish_refresh(
                self.schedule
                    .periodic_deadline(&application.catalog().subscriptions),
                None,
            );
        }
    }
}

pub(super) fn unix_seconds() -> Option<u64> {
    Some(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn next_refresh<'a>(
    schedule: &AutomaticRefresh,
    application: &'a ClientApplication,
    include_launch: bool,
) -> Option<(&'a str, Duration)> {
    let unix = unix_seconds()?;
    schedule.next(
        &application.catalog().subscriptions,
        application.active_subscription_uuid(),
        (Instant::now(), unix),
        include_launch,
    )
}
