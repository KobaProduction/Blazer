use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DraftTarget {
    Import,
    Profile,
    Telemetry,
    Probe,
    Provider,
    Other,
}

impl DraftTarget {
    fn of(intent: &Intent) -> Self {
        match intent {
            Intent::SaveSubscription {
                subscription_uuid: None,
                ..
            }
            | Intent::ImportProfiles { .. } => Self::Import,
            Intent::UpdateProfile { .. } | Intent::RenameProfile { .. } => Self::Profile,
            Intent::SetTelemetrySettings { .. } => Self::Telemetry,
            Intent::SetProbeSettings(_) => Self::Probe,
            Intent::SaveSubscription {
                subscription_uuid: Some(_),
                ..
            } => Self::Provider,
            _ => Self::Other,
        }
    }
}

fn affects_routing(intent: &Intent) -> bool {
    matches!(
        intent,
        Intent::UpdateProfile { .. }
            | Intent::RefreshSubscription(_)
            | Intent::RollbackRuntime
            | Intent::RevertRuntime
            | Intent::SaveSubscription {
                subscription_uuid: Some(_),
                ..
            }
            | Intent::SaveRoutingProfile { .. }
            | Intent::SetNetworkOptions(_)
            | Intent::SetRoutingAssignment { .. }
            | Intent::SetDnsPolicy { .. }
    )
}

impl BlazerView {
    pub(super) fn handle_intent(&mut self, ctx: &egui::Context, intent: Intent) {
        self.platform_error = None;
        if matches!(intent, Intent::Connect(ConnectionMode::Tun))
            && let Some(start) = &self.state.host.request_tunnel_start
        {
            if !start() {
                self.state.dismissed_error = None;
                self.platform_error = Some(ErrorNotice::Local(Key::EngineFailed));
                ctx.request_repaint();
            }
            return;
        }
        self.submit(intent);
    }

    pub(super) fn submit(&mut self, intent: Intent) {
        self.state.dismissed_error = None;
        let removal = matches!(intent, Intent::ConfirmRemoval(_));
        let target = DraftTarget::of(&intent);
        let routing_edit = affects_routing(&intent);
        let routing = Self::routing_mutation(&intent);

        let refresh = match &intent {
            Intent::RefreshSubscription(uuid) => Some(uuid.clone()),
            _ => None,
        };
        let editor_probe = matches!(&intent, Intent::ProbeProfile(uuid) if self.state.profile_editor.as_ref().is_some_and(|draft| &draft.uuid == uuid));
        let request = self.controller.submit(intent);
        self.track_editor_probe(editor_probe, request);
        self.track_draft(target, request);
        self.track_changes(request, routing, refresh);
        self.track_reconnect(request.filter(|_| routing_edit));
        if request.is_some() && removal {
            self.state.removal = None;
        }
    }

    fn track_reconnect(&mut self, request: Option<RequestId>) {
        self.state.routing_reconnect.track_edit(
            request,
            self.controller
                .snapshot()
                .routing
                .pending_reconnect
                .as_ref(),
        );
    }

    fn routing_mutation(intent: &Intent) -> Option<RoutingMutation> {
        match intent {
            Intent::SaveRoutingProfile { .. } => Some(RoutingMutation::Save),
            Intent::RemoveRoutingProfile { .. } => Some(RoutingMutation::Remove),
            _ => None,
        }
    }

    fn track_changes(
        &mut self,
        request: Option<RequestId>,
        routing: Option<RoutingMutation>,
        refresh: Option<String>,
    ) {
        if let Some(pending) = request.zip(routing) {
            self.state.settings.routing.pending = Some(pending);
        }
        if let Some(pending) = refresh.zip(request) {
            self.state.refreshed_subscription = None;
            self.state.subscription_refresh = Some(pending);
        }
    }

    pub(super) fn track_editor_probe(&mut self, editor_probe: bool, request: Option<RequestId>) {
        if editor_probe && let Some(draft) = &mut self.state.profile_editor {
            draft.probe_request = request;
            draft.probe_feedback = self
                .controller
                .submission_error()
                .map(|error| (self.controller.snapshot().revision, error));
        }
    }

    fn track_draft(&mut self, target: DraftTarget, request: Option<RequestId>) {
        self.state
            .track_provider_edit(request.filter(|_| target == DraftTarget::Provider));
        if target == DraftTarget::Telemetry
            && let Some(draft) = &mut self.state.telemetry_settings
        {
            draft.pending = request;
        }
        if target == DraftTarget::Probe
            && let Some(draft) = &mut self.state.settings.ping.draft
        {
            draft.pending = request;
        }
        self.track_configuration_submission(target, request);
    }

    fn track_configuration_submission(&mut self, target: DraftTarget, request: Option<RequestId>) {
        let feedback = self
            .controller
            .submission_error()
            .map(|error| (self.controller.snapshot().revision, error));
        if target == DraftTarget::Import
            && let Some(draft) = &mut self.state.configuration
        {
            draft.pending = request;
            draft.feedback = feedback;
        }
        if target == DraftTarget::Profile
            && let Some(draft) = &mut self.state.profile_editor
        {
            draft.pending = request;
            draft.feedback = feedback;
        }
    }
}
