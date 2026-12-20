use super::{DIALOG_WIDTH, FIELD_HEIGHT, FormAction, ViewFrame, dialog_frame};
use crate::view::theme;
use crate::view::view_model::ProfileEditor;
use crate::view::widgets::controls::{primary_action, roomy_input, secondary_action};
use crate::view::widgets::layout::modal_content_width;
use crate::view::widgets::text_edit::TextActions;
use vpn_presentation::import;
use vpn_presentation::localization::Key;
use vpn_presentation::model::{ErrorNotice, Intent, Removal, profile_details_hidden};
use vpn_presentation::session::{ProfileLatency, ProfileProbeState, ProfileSummary, Secret};

impl ViewFrame<'_> {
    pub(in crate::view::widgets) fn profile_editor_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.view.profile_editor.take() else {
            return;
        };
        let Some(profile) = self
            .snapshot
            .profiles
            .iter()
            .find(|row| row.profile_uuid == draft.uuid)
        else {
            return;
        };
        let pending = draft.pending.is_some();
        let modal = egui::Modal::new(egui::Id::unique("profile-editor"))
            .frame(dialog_frame(ui, 16))
            .show(ui.ctx(), |ui| {
                self.profile_editor_contents(ui, profile, &mut draft)
            });
        if !pending && (modal.inner == FormAction::Close || modal.should_close()) {
            self.view.dismissed_error = draft.feedback.or(draft.probe_feedback);
            return;
        }
        if modal.inner == FormAction::Submit
            && let Some(intent) = editor_save_intent(profile, &draft)
        {
            self.emit(intent);
        }
        self.view.profile_editor = Some(draft);
    }

    fn profile_editor_contents(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
    ) -> FormAction {
        let available = ui.ctx().content_rect().size();
        let width = if draft.expanded {
            available.x
        } else {
            DIALOG_WIDTH.max(480.0)
        };
        ui.set_width(modal_content_width(ui, width, 44.0));
        ui.horizontal(|ui| {
            let key = if draft.expanded {
                Key::EditorRestore
            } else {
                Key::EditorExpand
            };
            if ui.button(self.tr(key)).clicked() {
                draft.expanded = !draft.expanded;
            }
            ui.add(
                egui::Label::new(egui::RichText::new(self.tr(Key::EditConfiguration)).strong())
                    .truncate(),
            );
        });
        ui.add_space(6.0);
        let height =
            (available.y - 148.0)
                .max(1.0)
                .min(if draft.expanded { available.y } else { 560.0 });
        egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.profile_editor_fields(ui, profile, draft, height);
            });
        ui.add_space(8.0);
        self.profile_editor_footer(ui, profile, draft)
    }

    fn profile_editor_fields(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
        height: f32,
    ) {
        let writable =
            profile.subscription_uuid.is_none() && !profile_details_hidden(self.snapshot, profile);
        ui.weak(self.tr(Key::ConfigurationName));
        let changed = ui
            .add_enabled_ui(writable && draft.pending.is_none(), |ui| {
                TextActions::Searchable
                    .show(
                        ui,
                        self.view.locale,
                        roomy_input(&mut draft.title, ui.available_width())
                            .id_salt(("profile-title", &draft.uuid)),
                    )
                    .response
                    .changed()
            })
            .inner;
        if changed {
            draft.feedback = None;
        }
        if !writable {
            ui.add(egui::Label::new(self.tr(Key::ProfileSubscriptionReadOnly)).wrap());
        }
        ui.add_space(8.0);
        if profile_details_hidden(self.snapshot, profile) {
            draft.text.clear();
            ui.label(self.tr(Key::ProfileHidden));
        } else {
            let label = if profile.protocol == "AmneziaWG" {
                Key::AmneziaProfileParameters
            } else {
                Key::ProfileSource
            };
            ui.weak(self.tr(label));
            self.profile_source_field(ui, profile, draft, writable, (height - 155.0).max(72.0));
        }
        ui.add_space(8.0);
        self.profile_editor_ping(ui, profile, draft, writable);
        ui.horizontal_wrapped(|ui| {
            let idle = !self.snapshot.busy && draft.pending.is_none();
            let active = self.snapshot.active_profile_uuid.as_ref() == Some(&draft.uuid);
            if ui
                .add_enabled(idle && !active, secondary_action(ui, self.tr(Key::Remove)))
                .clicked()
            {
                self.view.removal = Some(Removal::Profile(draft.uuid.clone()));
                ui.close();
            }
            if idle && self.wireguard_actions(ui, profile, draft) {
                ui.close();
            }
        });
        if let Some((_, error)) = draft.feedback {
            ui.add(egui::Label::new(error.text_with_code(self.view.locale, error.key())).wrap());
        }
    }

    fn profile_source_field(
        &self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
        writable: bool,
        height: f32,
    ) {
        let editable = writable && draft.pending.is_none();
        if editable
            && matches!(profile.protocol.as_str(), "AmneziaWG" | "WireGuard")
            && crate::view::widgets::network_forms::wireguard(ui, &mut draft.text, false)
        {
            draft.feedback = None;
        }
        egui::ScrollArea::both()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let changed = if editable {
                    source_field(ui, &mut draft.text, &draft.uuid, self.view.locale)
                } else {
                    let mut source = draft.text.as_str();
                    source_field(ui, &mut source, &draft.uuid, self.view.locale)
                };
                if changed {
                    draft.feedback = None;
                }
            });
    }

    fn profile_editor_ping(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
        writable: bool,
    ) {
        let status = self.snapshot.profile_probes.get(&profile.profile_uuid);
        let pending = status.is_some_and(|status| {
            matches!(
                status.state,
                ProfileProbeState::Queued | ProfileProbeState::Running
            )
        });
        let dirty = writable && editor_source_changed(profile, draft);
        let blocked = if dirty {
            Some(Key::ProfileSaveBeforeProbe)
        } else if pending || draft.pending.is_some() {
            Some(Key::Working)
        } else {
            self.probe_blocked()
        };
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 70.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.horizontal(|ui| {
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
                    let (slot, _) = ui
                        .allocate_exact_size(egui::vec2(18.0, FIELD_HEIGHT), egui::Sense::hover());
                    if pending {
                        egui::Spinner::new().paint_at(ui, slot.shrink(2.0));
                    }
                    if let Some(status) = status {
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
                });
                let rejected = self.editor_probe_error(draft);
                let message = self.editor_ping_message(profile, dirty, pending, rejected);
                let failed = rejected.is_some()
                    || (!pending
                        && self
                            .snapshot
                            .profile_latencies
                            .get(&profile.profile_uuid)
                            .is_some_and(|latency| {
                                !matches!(latency, ProfileLatency::Reachable { .. })
                            }));
                let color = if failed {
                    theme::ping_failure_color(ui.visuals())
                } else {
                    ui.visuals().weak_text_color()
                };
                ui.add(egui::Label::new(egui::RichText::new(&message).color(color)).truncate())
                    .on_hover_text(message);
            },
        );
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

    fn editor_ping_message(
        &self,
        profile: &ProfileSummary,
        dirty: bool,
        pending: bool,
        rejected: Option<ErrorNotice>,
    ) -> String {
        if dirty {
            return self.tr(Key::ProfileSaveBeforeProbe).to_owned();
        }
        if pending {
            return self.tr(Key::ProfileProbeSettings).to_owned();
        }
        if let Some(notice) = rejected {
            return notice
                .text_with_code(self.view.locale, notice.key())
                .into_owned();
        }
        self.snapshot
            .profile_latencies
            .get(&profile.profile_uuid)
            .map_or_else(
                || self.tr(Key::ProfileProbeSettings).to_owned(),
                |latency| self.ping_status(*latency),
            )
    }

    fn wireguard_actions(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
    ) -> bool {
        if profile_details_hidden(self.snapshot, profile)
            || !matches!(profile.protocol.as_str(), "AmneziaWG" | "WireGuard")
            || draft.text.trim().is_empty()
        {
            return false;
        }
        if ui.button(self.tr(Key::CopyWithKeys)).clicked() {
            ui.ctx().copy_text(draft.text.clone());
        }
        if !ui.button(self.tr(Key::RoutingCopyProfile)).clicked() {
            return false;
        }
        let title = self
            .message(Key::RoutingCopyTitle, &[("title", &draft.title)])
            .to_string();
        self.view
            .open_configuration(super::ConfigurationKind::Configuration);
        if let Some(copy) = &mut self.view.configuration {
            copy.title = title;
            copy.input.clone_from(&draft.text);
        }
        true
    }

    fn profile_editor_footer(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
    ) -> FormAction {
        let writable =
            profile.subscription_uuid.is_none() && !profile_details_hidden(self.snapshot, profile);
        let idle = !self.snapshot.busy && draft.pending.is_none();
        let save = writable
            && idle
            && !draft.title.trim().is_empty()
            && (editor_source_changed(profile, draft) || draft.title.trim() != profile.name);
        ui.allocate_ui_with_layout(
            egui::vec2(
                ui.available_width(),
                crate::view::widgets::controls::SELECTOR_HEIGHT,
            ),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui
                    .add_enabled(save, primary_action(ui, self.tr(Key::Save)))
                    .clicked()
                {
                    return FormAction::Submit;
                }
                if ui
                    .add_enabled(
                        draft.pending.is_none(),
                        secondary_action(ui, self.tr(Key::Close)),
                    )
                    .clicked()
                {
                    return FormAction::Close;
                }
                FormAction::None
            },
        )
        .inner
    }
}

fn source_field(
    ui: &mut egui::Ui,
    source: &mut dyn egui::TextBuffer,
    uuid: &str,
    locale: vpn_presentation::localization::Locale,
) -> bool {
    let actions = if source.is_mutable() {
        TextActions::Private
    } else {
        TextActions::ReadOnly
    };
    actions
        .show(
            ui,
            locale,
            egui::TextEdit::multiline(source)
                .id_salt(("profile-source", uuid))
                .code_editor()
                .desired_rows(8)
                .desired_width(ui.available_width())
                .char_limit(import::MAX_TEXT_BYTES),
        )
        .response
        .changed()
}

fn editor_source_changed(profile: &ProfileSummary, draft: &ProfileEditor) -> bool {
    profile
        .source
        .as_ref()
        .map_or(!import::payload(&draft.text).is_empty(), |source| {
            import::payload(source.expose()) != import::payload(&draft.text)
        })
}

fn editor_save_intent(profile: &ProfileSummary, draft: &ProfileEditor) -> Option<Intent> {
    if editor_source_changed(profile, draft) {
        Some(Intent::UpdateProfile {
            profile_uuid: draft.uuid.clone(),
            text: Secret::new(import::payload(&draft.text)),
            title: Some(draft.title.trim().to_owned()),
        })
    } else if draft.title.trim() != profile.name {
        Some(Intent::RenameProfile {
            profile_uuid: draft.uuid.clone(),
            title: draft.title.trim().to_owned(),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::view_model::ViewState;
    use vpn_presentation::session::ClientSnapshot;

    #[test]
    fn resized_editor_keeps_actions_in_view_and_edits_intact() {
        let profile = ProfileSummary {
            profile_uuid: "editor".into(),
            name: "Server".into(),
            protocol: "SOCKS5".into(),
            server: "127.0.0.1:1080".into(),
            subscription_uuid: None,
            source: Some(Secret::new("x".repeat(4096))),
        };
        let snapshot = ClientSnapshot {
            busy: false,
            profiles: vec![profile],
            ..Default::default()
        };
        let mut state = ViewState::default();
        state.open_profile_editor(&snapshot.profiles[0]);
        let edited = "unsaved".repeat(700);
        state
            .profile_editor
            .as_mut()
            .unwrap()
            .text
            .clone_from(&edited);
        let context = egui::Context::default();
        for (width, height, expanded) in [
            (640., 530., false),
            (970., 640., true),
            (320., 260., true),
            (360., 510., false),
        ] {
            state.profile_editor.as_mut().unwrap().expanded = expanded;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
            let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
            let mut render = || {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| view.profile_editor_dialog(ui),
                )
            };
            render().textures_delta.clear();
            let mut output = render();
            output.textures_delta.clear();
            for key in [
                Key::Save,
                Key::Close,
                if expanded {
                    Key::EditorRestore
                } else {
                    Key::EditorExpand
                },
            ] {
                let label = view.tr(key);
                let bounds = output
                    .shapes
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.job.text == label => {
                            Some(t.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {label} at {screen:?}"));
                assert!(
                    screen.contains_rect(bounds),
                    "{label} {bounds:?} outside {screen:?}"
                );
            }
            assert_eq!(state.profile_editor.as_ref().unwrap().text, edited);
        }
    }
}
