use super::*;

#[derive(Default)]
pub(in super::super) struct RoutingReconnectPrompt {
    edit: Option<(RequestId, Option<RoutingReconnect>)>,
    pub confirmation: Option<RoutingReconnect>,
}

impl RoutingReconnectPrompt {
    pub fn awaiting_edit(&self) -> bool {
        self.edit.is_some()
    }

    pub fn track_edit(&mut self, request: Option<RequestId>, before: Option<&RoutingReconnect>) {
        if let Some(request) = request {
            self.edit = Some((request, before.cloned()));
        }
    }

    pub fn update(&mut self, snapshot: &ClientSnapshot) {
        let current = snapshot.routing.pending_reconnect.as_ref();
        if self.confirmation.as_ref() != current {
            self.confirmation = None;
        }
        let Some(((request, before), completed)) =
            self.edit.as_ref().zip(snapshot.completed_request)
        else {
            return;
        };
        if completed.0 < request.0 {
            return;
        }
        if completed == *request && snapshot.last_error.is_none() && current != before.as_ref() {
            self.confirmation = current.cloned();
        }
        self.edit = None;
    }
}

const SUBSCRIPTION_NOTICE_LIMIT: usize = 4;
pub(super) const REFRESH_SUCCESS_DURATION: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(in super::super) struct SubscriptionErrors {
    last_sequence: u64,
    pending: VecDeque<ClientError>,
}

impl SubscriptionErrors {
    pub fn update(
        &mut self,
        events: &[ClientEvent],
        background_enabled: bool,
        manual_error: Option<ClientError>,
    ) {
        let mut duplicate = manual_error;
        let last_sequence = self.last_sequence;
        for event in events.iter().filter(|event| event.sequence > last_sequence) {
            self.last_sequence = self.last_sequence.max(event.sequence);
            if let ClientEventKind::SubscriptionFailed(error) = event.kind {
                if duplicate == Some(error) {
                    duplicate = None;
                } else if background_enabled {
                    self.push(error);
                }
            }
        }
        if let Some(error) = manual_error {
            self.push(error);
        }
    }

    fn push(&mut self, error: ClientError) {
        if self.pending.len() == SUBSCRIPTION_NOTICE_LIMIT {
            self.pending.pop_back();
        }
        self.pending.push_back(error);
    }

    pub fn current(&self) -> Option<ClientError> {
        self.pending.front().copied()
    }

    pub fn dismiss(&mut self) {
        self.pending.pop_front();
    }
}

pub(in super::super) struct ProfileEditor {
    pub expanded: bool,
    pub uuid: String,
    pub title: String,
    pub text: String,
    pub pending: Option<RequestId>,
    pub probe_request: Option<RequestId>,
    pub probe_feedback: Option<(u64, ErrorNotice)>,
    pub feedback: Option<(u64, ErrorNotice)>,
}

#[derive(Default)]
pub(in super::super) struct TunStartNotice {
    connection_blocked: bool,
    seen: Option<(Option<u64>, ErrorNotice)>,
    current: Option<ErrorNotice>,
}

impl TunStartNotice {
    pub fn update(&mut self, snapshot: &ClientSnapshot, error: Option<ErrorNotice>) {
        self.update_connection_state(snapshot, error);
        let Some(error) = error.filter(|error| error.is_tun_start_blocked()) else {
            return;
        };
        let sequence = Self::error_sequence(snapshot, error);
        let is_new = match self.seen {
            None => true,
            Some((seen, previous)) => {
                previous != error || sequence.is_some_and(|sequence| Some(sequence) != seen)
            }
        };
        if is_new {
            self.seen = Some((sequence, error));
            self.current = Some(error);
        }
    }

    fn error_sequence(snapshot: &ClientSnapshot, error: ErrorNotice) -> Option<u64> {
        snapshot
            .diagnostic_events
            .iter()
            .rev()
            .find_map(|event| match event.kind {
                ClientEventKind::Failed(failure) if ErrorNotice::Client(failure) == error => {
                    Some(event.sequence)
                }
                _ => None,
            })
    }

    fn update_connection_state(&mut self, snapshot: &ClientSnapshot, error: Option<ErrorNotice>) {
        if snapshot.connection != ConnectionStatus::Failed {
            self.connection_blocked = false;
            return;
        }
        self.connection_blocked = Self::last_outcome(snapshot).unwrap_or_else(|| {
            error.map_or(self.connection_blocked, ErrorNotice::is_tun_start_blocked)
        });
    }

    fn last_outcome(snapshot: &ClientSnapshot) -> Option<bool> {
        snapshot
            .diagnostic_events
            .iter()
            .rev()
            .find_map(|event| match event.kind {
                ClientEventKind::ConnectionStarting
                | ClientEventKind::Connected(_)
                | ClientEventKind::Disconnected => Some(false),
                ClientEventKind::Failed(error)
                    if ErrorNotice::Client(error).is_tun_start_blocked() =>
                {
                    Some(true)
                }
                _ => None,
            })
    }

    pub fn current(&self) -> Option<ErrorNotice> {
        self.current
    }

    pub fn connection_blocked(&self) -> bool {
        self.connection_blocked
    }

    pub fn dismiss(&mut self) {
        self.current = None;
    }
}
