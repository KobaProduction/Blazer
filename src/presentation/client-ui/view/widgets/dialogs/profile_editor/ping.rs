use super::*;
use crate::view::theme;
use crate::view::widgets::dialogs::FIELD_HEIGHT;
use vpn_presentation::session::{ProfileLatency, ProfileProbeState, ProfileProbeStatus};

struct EditorProbe {
    dirty: bool,
    pending: bool,
    rejected: Option<ErrorNotice>,
}

impl ViewFrame<'_> {
    pub(super) fn profile_editor_ping(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
        writable: bool,
    ) {
        let status = self
            .snapshot
            .profile_probes
            .get(&profile.profile_uuid)
            .copied();
        let probe = self.probe_state(profile, draft, writable, status);
        self.show_probe(ui, profile, draft, (probe, status));
    }

    fn probe_state(
        &self,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
        writable: bool,
        status: Option<ProfileProbeStatus>,
    ) -> EditorProbe {
        EditorProbe {
            dirty: writable && editor_source_changed(profile, draft),
            pending: status.is_some_and(|s| {
                matches!(
                    s.state,
                    ProfileProbeState::Queued | ProfileProbeState::Running
                )
            }),
            rejected: self.editor_probe_error(draft),
        }
    }

    fn show_probe(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
        (probe, status): (EditorProbe, Option<ProfileProbeStatus>),
    ) {
        let blocked = self.blocked_reason(&probe, draft);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 70.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.horizontal(|ui| {
                    self.probe_button(ui, profile, blocked, probe.pending);
                    if let Some(status) = status {
                        self.probe_labels(ui, status);
                    }
                });
                self.probe_message(ui, profile, &probe);
            },
        );
    }

    fn blocked_reason(&self, probe: &EditorProbe, draft: &ProfileEditor) -> Option<Key> {
        if probe.dirty {
            Some(Key::ProfileSaveBeforeProbe)
        } else if probe.pending || draft.pending.is_some() {
            Some(Key::Working)
        } else {
            self.probe_blocked()
        }
    }

    fn probe_button(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        blocked: Option<Key>,
        pending: bool,
    ) {
        let response = ui.add_enabled(
            blocked.is_none(),
            primary_action(ui, self.tr(Key::PingTest)),
        );
        let response = if let Some(reason) = blocked {
            response.on_disabled_hover_text(self.tr(reason))
        } else {
            response
        };
        if response.clicked() {
            self.emit(Intent::ProbeProfile(profile.profile_uuid.clone()));
        }
        let (slot, _) =
            ui.allocate_exact_size(egui::vec2(18.0, FIELD_HEIGHT), egui::Sense::hover());
        if pending {
            egui::Spinner::new().paint_at(ui, slot.shrink(2.0));
        }
    }

    fn probe_labels(&self, ui: &mut egui::Ui, status: ProfileProbeStatus) {
        let key = match status.state {
            ProfileProbeState::Queued => Key::PingQueued,
            ProfileProbeState::Running => Key::PingRunning,
            ProfileProbeState::Finished => Key::PingFinished,
        };
        ui.weak(self.tr(key));
        use vpn_presentation::session::ProbeMethod;
        let method = match status.method {
            ProbeMethod::Automatic => Key::Automatic,
            ProbeMethod::Tcp => Key::PingTcp,
            ProbeMethod::Icmp => Key::PingIcmp,
            ProbeMethod::Proxy => Key::PingProxy,
        };
        ui.weak(self.tr(method));
    }

    fn probe_message(&self, ui: &mut egui::Ui, profile: &ProfileSummary, probe: &EditorProbe) {
        let message = self.editor_ping_message(profile, probe);
        let failed = probe.rejected.is_some() || (!probe.pending && self.probe_failed(profile));
        let color = if failed {
            theme::ping_failure_color(ui.visuals())
        } else {
            ui.visuals().weak_text_color()
        };
        ui.add(egui::Label::new(egui::RichText::new(&message).color(color)).truncate())
            .on_hover_text(message);
    }

    fn probe_failed(&self, profile: &ProfileSummary) -> bool {
        self.snapshot
            .profile_latencies
            .get(&profile.profile_uuid)
            .is_some_and(|latency| !matches!(latency, ProfileLatency::Reachable { .. }))
    }

    fn editor_probe_error(&self, draft: &ProfileEditor) -> Option<ErrorNotice> {
        if let Some((_, error)) = draft.probe_feedback {
            return Some(error);
        }
        let request = draft.probe_request?;
        self.snapshot
            .probe_completions
            .iter()
            .find(|completion| completion.request_id == request)?
            .error
            .map(ErrorNotice::Client)
    }

    fn editor_ping_message(&self, profile: &ProfileSummary, probe: &EditorProbe) -> String {
        if probe.dirty {
            return self.tr(Key::ProfileSaveBeforeProbe).to_owned();
        }
        if probe.pending {
            return self.tr(Key::ProfileProbeSettings).to_owned();
        }
        if let Some(notice) = probe.rejected {
            return notice
                .text_with_code(self.view.locale, notice.key())
                .into_owned();
        }
        self.latency_message(profile)
    }
    fn latency_message(&self, profile: &ProfileSummary) -> String {
        self.snapshot
            .profile_latencies
            .get(&profile.profile_uuid)
            .map_or_else(
                || self.tr(Key::ProfileProbeSettings).to_owned(),
                |latency| self.ping_status(*latency),
            )
    }
}
