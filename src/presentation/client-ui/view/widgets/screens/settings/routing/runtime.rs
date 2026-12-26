use super::*;

impl<'a> ViewFrame<'a> {
    pub(super) fn runtime_actions(&mut self, ui: &mut egui::Ui) {
        if !self.snapshot.routing.dirty {
            return;
        }
        ui.label(self.tr(Key::RuntimeDirty));
        ui.horizontal_wrapped(|ui| {
            let enabled = self.routing_writable();
            let save = enabled && self.snapshot.routing.pending_reconnect.is_none();
            let rollback = enabled && self.snapshot.routing.can_rollback;
            self.runtime_button(ui, Key::RuntimeSave, save, Intent::SaveRuntime);
            self.runtime_button(ui, Key::RuntimeRollback, rollback, Intent::RollbackRuntime);
            self.runtime_button(ui, Key::RuntimeRevert, enabled, Intent::RevertRuntime);
        });
    }

    fn runtime_button(&mut self, ui: &mut egui::Ui, key: Key, enabled: bool, intent: Intent) {
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(key)))
            .clicked()
        {
            self.emit(intent);
        }
    }

    pub(super) fn routing_status(&mut self, ui: &mut egui::Ui) {
        self.routing_summary(ui);
        let routing = &self.snapshot.routing;
        if let Some(pending) = &routing.pending_reconnect {
            self.runtime_notice(ui);
            if ui
                .add_enabled(
                    self.routing_writable(),
                    egui::Button::new(self.tr(Key::RoutingApplyNow)),
                )
                .clicked()
            {
                self.view.routing_reconnect.confirmation = Some(pending.clone());
            }
        }
    }

    fn routing_summary(&self, ui: &mut egui::Ui) {
        let routing = &self.snapshot.routing;
        let active = routing.active_mode_available;
        let saved = if active {
            routing.saved_for_active.as_ref()
        } else {
            routing.saved.as_ref()
        };
        if routing.system_proxy_available {
            ui.weak(self.tr(Key::RoutingSystemProxyScope));
        }
        group(ui, None, |ui| {
            let saved_label = self.routing_revision_label(saved);
            self.revision_row(ui, Key::RoutingSavedProfile, saved_label);
            divider(ui);
            let label = self.active_revision();
            self.revision_row(ui, Key::RoutingActiveProfile, label);
        });
    }

    fn active_revision(&self) -> String {
        let routing = &self.snapshot.routing;
        if routing.active_mode_available {
            self.routing_revision_label(routing.active.as_ref())
        } else {
            "—".to_owned()
        }
    }

    fn revision_row(&self, ui: &mut egui::Ui, key: Key, label: String) {
        setting_row(ui, self.tr(key), |ui| {
            ui.add(egui::Label::new(label).truncate());
        });
    }

    pub(super) fn runtime_notice(&self, ui: &mut egui::Ui) {
        let message = match self.snapshot.routing.update_error.as_ref() {
            Some(RuntimeUpdateError::RestartRequired(fields)) => {
                ui.label(self.tr(Key::RuntimeIncompatible));
                for path in fields {
                    ui.monospace(path);
                }
                return;
            }
            Some(RuntimeUpdateError::Rejected) => Key::RuntimeRejected,
            Some(RuntimeUpdateError::Conflict) => Key::RuntimeConflict,
            Some(RuntimeUpdateError::Unknown) => Key::RuntimeUnknown,
            _ => Key::RoutingPendingReconnect,
        };
        ui.weak(self.tr(message));
    }

    pub(in crate::view::widgets) fn routing_reconnect_dialog(&mut self, ui: &egui::Ui) {
        let Some(pending) = self.view.routing_reconnect.confirmation.take() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::unique("routing-reconnect"))
            .show(ui.ctx(), |ui| self.reconnect_prompt(ui));
        let (apply, defer) = modal.inner;
        if apply {
            self.emit(Intent::ReconnectRouting(pending));
        } else if !defer && !modal.should_close() {
            self.view.routing_reconnect.confirmation = Some(pending);
        }
    }

    fn reconnect_prompt(&self, ui: &mut egui::Ui) -> (bool, bool) {
        ui.set_width(routing_dialog_width(ui));
        ui.heading(self.tr(Key::RoutingConfirmReconnect));
        self.runtime_notice(ui);
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            let apply = ui
                .add_enabled(
                    self.routing_writable(),
                    egui::Button::new(self.tr(Key::RoutingApplyNow)),
                )
                .clicked();
            let defer = ui
                .button(self.tr(Key::RoutingApplyNextConnection))
                .clicked();
            (apply, defer)
        })
        .inner
    }

    pub(super) fn routing_revision_label(&self, selection: Option<&RoutingSelection>) -> String {
        let Some(selection) = selection else {
            return self.tr(Key::RoutingDefaultProfile).to_owned();
        };
        let title = self
            .routing_profile_by_uuid(&selection.profile_uuid)
            .or_else(|| self.provider_profile(&selection.profile_uuid))
            .map_or(self.tr(Key::RoutingProfile), |profile| {
                profile.input.title.as_str()
            });
        let revision = selection.revision.to_string();
        self.message(
            Key::RoutingRevisionLabel,
            &[("title", title), ("revision", &revision)],
        )
    }
    fn provider_profile(&self, uuid: &str) -> Option<&RoutingProfile> {
        self.snapshot
            .routing
            .catalog
            .providers
            .values()
            .find(|p| p.uuid == uuid)
    }
}
