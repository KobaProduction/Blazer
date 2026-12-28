use super::*;

enum Transition {
    Connect,
    Disconnect,
    Blocked,
    None,
}

struct CommandEffects {
    event: Option<ClientEventKind>,
    subscription: Option<String>,
    refresh: bool,
    configure_telemetry: bool,
}

impl CommandEffects {
    fn new(command: &ClientCommand) -> Self {
        Self {
            event: command_event(command),
            subscription: command_subscription(command).map(str::to_owned),
            refresh: matches!(command, ClientCommand::RefreshSubscription { .. }),
            configure_telemetry: matches!(command, ClientCommand::SetTelemetrySettings { .. }),
        }
    }
}

impl WorkerState {
    pub(super) fn handle(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
        command: ClientCommand,
        request_id: RequestId,
    ) -> Result<(), ClientError> {
        let transition = self.begin_transition(application, &command);
        self.publish(application, context, snapshot::Progress::Started, None);
        let effects = CommandEffects::new(&command);
        let cancel = Cancellation::new(context.cancellation.clone(), request_id.0);
        let started = Instant::now();
        let result = if matches!(transition, Transition::Blocked) {
            Err(ClientError::DisconnectFirst)
        } else {
            execute(application, command, &cancel)
        };
        let result = self.finish_transition(application, transition, result);
        self.apply_effects(application, effects, result, started);
        self.publish(
            application,
            context,
            snapshot::Progress::Finished(request_id),
            result.err(),
        );
        result
    }

    fn begin_transition(
        &mut self,
        application: &ClientApplication,
        command: &ClientCommand,
    ) -> Transition {
        match command {
            ClientCommand::Disconnect => {
                self.connection = ConnectionStatus::Disconnecting;
                Transition::Disconnect
            }
            ClientCommand::Connect { mode } if application.capabilities().supports(*mode) => {
                self.begin_connect()
            }
            _ => Transition::None,
        }
    }

    fn begin_connect(&mut self) -> Transition {
        if self.cleanup_required {
            return Transition::Blocked;
        }
        if self.connection == ConnectionStatus::Connected {
            return Transition::None;
        }
        self.connection = ConnectionStatus::Connecting;
        self.record(ClientEventKind::ConnectionStarting);
        Transition::Connect
    }

    fn finish_transition(
        &mut self,
        application: &mut ClientApplication,
        transition: Transition,
        result: Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        match transition {
            Transition::Connect => self.finish_connect(application, result),
            Transition::Disconnect => {
                self.finish_disconnect(result);
                result
            }
            Transition::None
                if self.connection == ConnectionStatus::Connected
                    && application.runtime_update_unknown() =>
            {
                self.engine_failure(application).map_or(result, Err)
            }
            Transition::None | Transition::Blocked => result,
        }
    }

    fn apply_effects(
        &mut self,
        application: &ClientApplication,
        effects: CommandEffects,
        result: Result<(), ClientError>,
        started: Instant,
    ) {
        let refreshing = effects.subscription.as_deref().filter(|_| effects.refresh);
        let event = final_command_event(application, effects.event, refreshing, result);
        if effects.configure_telemetry && result.is_ok() {
            self.telemetry
                .reconfigure(&application.catalog().settings.telemetry);
        }
        if let Some(uuid) = effects.subscription {
            self.record_subscription_result(application, uuid, result);
        }
        if let Some(event) = event {
            self.telemetry
                .record_with_duration(event, Some(started.elapsed()));
        }
    }

    pub(super) fn handle_probe(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
        command: ClientCommand,
        request_id: RequestId,
    ) -> Result<(), ClientError> {
        let (profile, subscription, bulk) = match command {
            ClientCommand::ProbeProfile { profile_uuid } => (Some(profile_uuid), None, false),
            ClientCommand::ProbeProfiles { subscription_uuid } => (None, subscription_uuid, true),
            _ => return Err(ClientError::InvalidInput),
        };
        let jobs = if self.cleanup_required {
            Err(ClientError::DisconnectFirst)
        } else {
            application.prepare_profile_probes(profile.as_deref(), subscription.as_deref())
        };
        match jobs {
            Ok(jobs) => self.probes.submit(jobs, request_id, subscription, bulk),
            Err(error) => self.probes.reject(request_id, error),
        }
        self.probes.poll(application, context);
        Ok(())
    }

    pub(super) fn handle_routing_reconnect(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
        pending: &RoutingReconnect,
        request_id: RequestId,
    ) -> Result<(), ClientError> {
        let started = Instant::now();
        let result = self.reconnect(application, context, pending, request_id);
        let result = if self.connection == ConnectionStatus::Connecting {
            self.finish_connect(application, result)
        } else {
            result
        };
        self.record_reconnect(application, result, started);
        self.publish(
            application,
            context,
            snapshot::Progress::Finished(request_id),
            result.err(),
        );
        result
    }

    fn record_reconnect(
        &mut self,
        application: &ClientApplication,
        result: Result<(), ClientError>,
        started: Instant,
    ) {
        let event = match result {
            Ok(()) => application.active_mode().map(ClientEventKind::Connected),
            Err(error) => Some(ClientEventKind::Failed(error)),
        };
        if let Some(event) = event {
            self.telemetry
                .record_with_duration(event, Some(started.elapsed()));
        }
    }

    fn reconnect(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
        pending: &RoutingReconnect,
        request_id: RequestId,
    ) -> Result<(), ClientError> {
        let cancel = Cancellation::new(context.cancellation.clone(), request_id.0);
        if self.cleanup_required {
            Err(ClientError::DisconnectFirst)
        } else if self.connection != ConnectionStatus::Connected {
            Err(ClientError::InvalidInput)
        } else {
            application.reconnect_routing(pending, &cancel, |application| {
                self.connection = ConnectionStatus::Connecting;
                self.local_proxy = None;
                self.record(ClientEventKind::ConnectionStarting);
                self.publish(application, context, snapshot::Progress::Started, None);
            })
        }
    }

    pub(super) fn record_subscription_result(
        &mut self,
        application: &ClientApplication,
        uuid: String,
        result: Result<(), ClientError>,
    ) {
        match result {
            Ok(()) => {
                self.subscription_errors.remove(&uuid);
            }
            Err(error)
                if application
                    .catalog()
                    .subscriptions
                    .iter()
                    .any(|item| item.subscription_uuid == uuid) =>
            {
                self.subscription_errors.insert(uuid, error);
            }
            Err(_) => {}
        }
    }

    pub(super) fn finish_connect(
        &mut self,
        application: &mut ClientApplication,
        result: Result<(), ClientError>,
    ) -> Result<(), ClientError> {
        match (result, application.poll_engine()) {
            (Ok(()), Ok(EngineRuntime::Running(connection))) => {
                self.connected(connection.proxy_address());
                Ok(())
            }
            (Err(ClientError::Cancelled), Ok(EngineRuntime::Stopped)) => {
                self.finish_disconnect(Ok(()));
                result
            }
            (_, Ok(EngineRuntime::Stopped)) => {
                self.connection = ConnectionStatus::Failed;
                result.and(Err(ClientError::EngineStopped))
            }
            (_, Err(error)) | (Err(error), Ok(EngineRuntime::Running(_))) => {
                self.finish_disconnect(Err(error));
                Err(error)
            }
        }
    }

    fn connected(&mut self, proxy: Option<std::net::SocketAddr>) {
        self.anti_dpi_failures = 0;
        self.last_anti_dpi_check = None;
        self.connection = ConnectionStatus::Connected;
        self.local_proxy = proxy.map(|address| address.to_string());
    }

    pub(super) fn finish_disconnect(&mut self, result: Result<(), ClientError>) {
        self.cleanup_required = result.is_err();
        self.connection = if result.is_ok() {
            ConnectionStatus::Disconnected
        } else {
            ConnectionStatus::Failed
        };
        self.local_proxy = None;
    }

    pub(super) fn check_engine(
        &mut self,
        application: &mut ClientApplication,
        context: &WorkerContext,
    ) {
        let Some(error) = self.engine_failure(application) else {
            self.poll_anti_dpi(application, context);
            return;
        };
        self.record(ClientEventKind::Failed(error));
        self.publish(application, context, snapshot::Progress::Idle, Some(error));
    }

    fn engine_failure(&mut self, application: &mut ClientApplication) -> Option<ClientError> {
        let error = match application.poll_engine() {
            Ok(EngineRuntime::Running(_)) => return None,
            Ok(EngineRuntime::Stopped) => ClientError::EngineStopped,
            Err(error) => {
                self.cleanup_required = true;
                error
            }
        };
        self.connection = ConnectionStatus::Failed;
        self.local_proxy = None;
        Some(error)
    }

    fn poll_anti_dpi(&mut self, application: &ClientApplication, context: &WorkerContext) {
        if self
            .last_anti_dpi_check
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(3))
        {
            self.last_anti_dpi_check = Some(Instant::now());
            if let Some(count) = application.anti_dpi_failures()
                && self.anti_dpi_failures != count
            {
                self.anti_dpi_failures = count;
                context.publish(|snapshot| snapshot.anti_dpi_failures = count);
            }
        }
    }
}
