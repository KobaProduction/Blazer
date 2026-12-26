use super::{DIALOG_WIDTH, FormAction, ViewFrame, dialog_frame};
mod ping;
use crate::view::view_model::ProfileEditor;
use crate::view::widgets::controls::{primary_action, roomy_input, secondary_action};
use crate::view::widgets::layout::modal_content_width;
use crate::view::widgets::text_edit::TextActions;
use vpn_presentation::import;
use vpn_presentation::localization::Key;
use vpn_presentation::model::{ErrorNotice, Intent, Removal, profile_details_hidden};
use vpn_presentation::session::{ProfileSummary, Secret};

impl<'a> ViewFrame<'a> {
    pub(in crate::view::widgets) fn profile_editor_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.view.profile_editor.take() else {
            return;
        };
        let Some(profile) = self.edited_profile(&draft) else {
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
        self.finish_edit(profile, draft, modal.inner);
    }

    fn finish_edit(&mut self, profile: &ProfileSummary, draft: ProfileEditor, action: FormAction) {
        if action == FormAction::Submit
            && let Some(intent) = editor_save_intent(profile, &draft)
        {
            self.emit(intent);
        }
        self.view.profile_editor = Some(draft);
    }

    fn edited_profile(&self, draft: &ProfileEditor) -> Option<&'a ProfileSummary> {
        self.snapshot
            .profiles
            .iter()
            .find(|row| row.profile_uuid == draft.uuid)
    }

    fn profile_editor_contents(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
    ) -> FormAction {
        let available = ui.ctx().content_rect().size();
        self.editor_heading(ui, draft, available.x);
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

    fn editor_heading(&self, ui: &mut egui::Ui, draft: &mut ProfileEditor, available_width: f32) {
        let width = if draft.expanded {
            available_width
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
        self.profile_title(ui, draft, writable);
        if !writable {
            ui.add(egui::Label::new(self.tr(Key::ProfileSubscriptionReadOnly)).wrap());
        }
        ui.add_space(8.0);
        self.editor_source(ui, profile, draft, height);
        ui.add_space(8.0);
        self.profile_editor_ping(ui, profile, draft, writable);
        self.editor_actions(ui, profile, draft);
        if let Some((_, error)) = draft.feedback {
            ui.add(egui::Label::new(error.text_with_code(self.view.locale, error.key())).wrap());
        }
    }

    fn profile_title(&self, ui: &mut egui::Ui, draft: &mut ProfileEditor, writable: bool) {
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
    }

    fn editor_source(
        &self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
        height: f32,
    ) {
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
            self.profile_source_field(ui, profile, draft, (height - 155.0).max(72.0));
        }
    }

    fn editor_actions(
        &mut self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &ProfileEditor,
    ) {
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
    }

    fn profile_source_field(
        &self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,

        height: f32,
    ) {
        let editable = profile.subscription_uuid.is_none() && draft.pending.is_none();
        self.tunnel_form(ui, profile, draft, editable);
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

    fn tunnel_form(
        &self,
        ui: &mut egui::Ui,
        profile: &ProfileSummary,
        draft: &mut ProfileEditor,
        editable: bool,
    ) {
        if editable
            && matches!(profile.protocol.as_str(), "AmneziaWG" | "WireGuard")
            && crate::view::widgets::network_forms::wireguard(ui, &mut draft.text, false)
        {
            draft.feedback = None;
        }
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
        self.copy_profile(draft);
        true
    }

    fn copy_profile(&mut self, draft: &ProfileEditor) {
        let title = self
            .message(Key::RoutingCopyTitle, &[("title", &draft.title)])
            .to_string();
        self.view
            .open_configuration(super::ConfigurationKind::Configuration);
        if let Some(copy) = &mut self.view.configuration {
            copy.title = title;
            copy.input.clone_from(&draft.text);
        }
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
        let size = egui::vec2(
            ui.available_width(),
            crate::view::widgets::controls::SELECTOR_HEIGHT,
        );
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| self.editor_buttons(ui, save, draft),
        )
        .inner
    }

    fn editor_buttons(&self, ui: &mut egui::Ui, save: bool, draft: &ProfileEditor) -> FormAction {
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
mod tests;
