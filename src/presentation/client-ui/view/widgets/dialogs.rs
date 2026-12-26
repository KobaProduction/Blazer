mod profile_editor;

use std::borrow::Cow;

use egui::class::HasClasses;

use super::ViewFrame;
use super::controls::{
    ACTION_WIDTH, SELECTOR_HEIGHT, action_button, destructive_action, feedback, paint_spinner,
    primary_action, roomy_input, secondary_action,
};
use super::layout::{ViewportLayout, modal_content_width};
use super::screens::{toggle, toggle_width};
use super::text_edit::TextActions;
use crate::view::view_model::{ConfigurationDraft, ConfigurationKind};
use vpn_presentation::import::{self, ImportKind};
use vpn_presentation::localization::{Key, Locale};
use vpn_presentation::model::{ErrorNotice, Intent, Removal};

const DIALOG_WIDTH: f32 = 728.0;
const DIALOG_PADDING: i8 = 28;
const FIELD_HEIGHT: f32 = 32.0;
const FOOTER_HEIGHT: f32 = 36.0;

struct ImportDialogLayout {
    size: egui::Vec2,
    padding: i8,
    fill: bool,
}

impl ImportDialogLayout {
    fn new(ui: &egui::Ui, kind: ConfigurationKind) -> Self {
        let viewport = ui.ctx().content_rect().size();
        let fill = ViewportLayout::from_width(viewport.x) == ViewportLayout::Mobile;
        let padding = if fill || viewport.y < 420.0 {
            14
        } else {
            DIALOG_PADDING
        };
        let margin = if fill { 0.0 } else { 24.0 };
        let max_width = match kind {
            ConfigurationKind::Qr | ConfigurationKind::Clipboard if !fill => 480.0,
            _ => DIALOG_WIDTH,
        };
        let reserved = 2.0 * f32::from(padding) + margin;
        let size = (viewport - egui::Vec2::splat(reserved))
            .clamp(egui::Vec2::splat(1.0), egui::vec2(max_width, f32::INFINITY));
        Self {
            size,
            padding,
            fill,
        }
    }

    fn frame(&self, ui: &egui::Ui) -> egui::Frame {
        let frame = dialog_frame(ui, self.padding);
        if self.fill {
            frame
                .corner_radius(0)
                .stroke(egui::Stroke::NONE)
                .shadow(egui::Shadow::NONE)
        } else {
            frame
        }
    }
}

mod configuration;

impl ViewFrame<'_> {
    pub(super) fn tun_start_error_dialog(&mut self, ui: &egui::Ui) {
        let Some(notice) = self.view.tun_start_notice.current() else {
            return;
        };
        let modal = egui::Modal::new(egui::Id::unique("tun-start-error"))
            .frame(dialog_frame(ui, 20))
            .show(ui.ctx(), |ui| {
                ui.set_width(modal_content_width(ui, 420.0, 64.0));
                ui.heading(self.tr(Key::CatalogBlazeCoreTun));
                ui.add_space(8.0);
                ui.add(egui::Label::new(notice.text(self.view.locale)).wrap());
                ui.add_space(12.0);
                self.close_notice(ui)
            });
        if modal.inner || modal.should_close() {
            self.view.tun_start_notice.dismiss();
            ui.ctx().request_repaint();
        }
    }

    fn close_notice(&self, ui: &mut egui::Ui) -> bool {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(super::controls::action_button(
                ui,
                self.tr(Key::Close),
                104.0,
            ))
            .clicked()
        })
        .inner
    }

    pub(super) fn subscription_error_dialog(&mut self, ui: &egui::Ui) {
        let Some(error) = self.view.subscription_errors.current() else {
            return;
        };
        let notice = ErrorNotice::Client(error);
        let modal = egui::Modal::new(egui::Id::unique("subscription-refresh-error"))
            .frame(dialog_frame(ui, 20))
            .show(ui.ctx(), |ui| {
                ui.set_width(modal_content_width(ui, 400.0, 64.0));
                ui.heading(self.tr(Key::SubscriptionRefreshErrorTitle));
                ui.add(
                    egui::Label::new(notice.text_with_code(self.view.locale, notice.key())).wrap(),
                );
                ui.add_space(8.0);
                self.close_subscription_error(ui)
            });
        if modal.inner || modal.should_close() {
            self.view.subscription_errors.dismiss();
            ui.ctx().request_repaint();
        }
    }

    fn close_subscription_error(&self, ui: &mut egui::Ui) -> bool {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add(secondary_action(ui, self.tr(Key::Close))).clicked()
        })
        .inner
    }

    pub(super) fn add_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(modal_content_width(ui, 196.0, 24.0));
        ui.set_max_width(modal_content_width(ui, 320.0, 24.0));
        ui.add_enabled_ui(!self.snapshot.busy, |ui| {
            for kind in [
                ConfigurationKind::Subscription,
                ConfigurationKind::Configuration,
                ConfigurationKind::Clipboard,
                ConfigurationKind::Qr,
            ] {
                if ui.button(self.tr(kind.key())).clicked() {
                    self.view.open_configuration(kind);
                    if kind == ConfigurationKind::Clipboard
                        && let Some(draft) = &mut self.view.configuration
                    {
                        draft.source.paste(ui.ctx());
                    }
                    ui.close();
                }
            }
        });
    }

    pub(super) fn configuration_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut draft) = self.view.configuration.take() else {
            return;
        };
        let automatic = self.read_import_source(ui, &mut draft);
        let pending = draft.pending.is_some();
        let (action, close) = self.show_configuration(ui, &mut draft);
        if !pending && (action == FormAction::Close || close) {
            if draft.feedback.is_some() {
                self.view.dismissed_error = draft.feedback;
            }
            return;
        }
        if (automatic || action == FormAction::Submit)
            && let Some(intent) = configuration_intent(&draft, self.view.locale)
        {
            self.emit(intent);
        }
        self.view.configuration = Some(draft);
    }

    fn show_configuration(
        &self,
        ui: &mut egui::Ui,
        draft: &mut ConfigurationDraft,
    ) -> (FormAction, bool) {
        let layout = ImportDialogLayout::new(ui, draft.kind);
        let id = egui::Id::unique("configuration-dialog");
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .default_width(layout.size.x + 2.0 * f32::from(layout.padding)),
            )
            .frame(layout.frame(ui))
            .show(ui.ctx(), |ui| {
                self.configuration_contents(ui, draft, &layout)
            });
        let close = modal.should_close();
        (modal.inner, close)
    }

    fn configuration_error(&self, draft: &ConfigurationDraft) -> Option<Cow<'static, str>> {
        if let Some(key) = draft.source.error {
            return Some(Cow::Borrowed(self.tr(key)));
        }
        let (_, notice) = draft.feedback?;
        let key = notice.key();
        let key = draft
            .kind
            .import_kind()
            .map_or(key, |kind| kind.error_message(key, &draft.input));
        Some(notice.text_with_code(self.view.locale, key))
    }

    fn read_import_source(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) -> bool {
        if draft.kind == ConfigurationKind::Configuration {
            if draft.source.busy()
                && let Some(input) = draft.source.poll(ui.ctx(), false)
            {
                draft.input = input;
                draft.feedback = None;
            }
            return false;
        }
        if draft.kind.import_kind().is_some() {
            return false;
        }
        let image_only = draft.kind == ConfigurationKind::Qr;
        let confirm_image = draft.source.confirm_image;
        let Some(input) = draft.source.poll(ui.ctx(), image_only) else {
            return false;
        };
        let confirm_link = import::import_link(&input).is_some();
        set_imported_input(draft, input, self.view.locale);
        !self.snapshot.busy && !confirm_link && !confirm_image
    }

    pub(super) fn remove_confirmation(&mut self, ui: &mut egui::Ui) {
        let Some(removal) = self.view.removal.clone() else {
            return;
        };
        let key = match removal {
            Removal::Subscription(_) => Key::RemoveSubscriptionConfirm,
            Removal::Profile(_) => Key::ProfileRemoved,
        };
        let id = egui::Id::unique("remove-confirmation");
        let width = modal_content_width(ui, 340.0, 48.0);
        let dialog = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_width(width))
            .frame(dialog_frame(ui, 20))
            .show(ui.ctx(), |ui| self.remove_confirmation_contents(ui, key));
        if dialog.inner == FormAction::Submit {
            self.emit(Intent::ConfirmRemoval(removal));
        }
        if dialog.inner == FormAction::Close || dialog.should_close() {
            self.view.removal = None;
        }
    }

    fn remove_confirmation_contents(&self, ui: &mut egui::Ui, question: Key) -> FormAction {
        let width = modal_content_width(ui, 340.0, 48.0);
        ui.set_min_width(width);
        ui.set_max_width(width);
        ui.vertical_centered(|ui| ui.add(egui::Label::new(self.tr(question)).wrap()));
        ui.add_space(12.0);
        ui.with_layout(
            egui::Layout::left_to_right(egui::Align::Center).with_main_align(egui::Align::Center),
            |ui| self.removal_buttons(ui, width),
        )
        .inner
    }
    fn removal_buttons(&self, ui: &mut egui::Ui, width: f32) -> FormAction {
        let button_width = ((width - ui.spacing().item_spacing.x) / 2.0).min(ACTION_WIDTH);
        let size = egui::vec2(button_width, SELECTOR_HEIGHT);
        let cancel = secondary_action(ui, self.tr(Key::Cancel)).min_size(size);
        if ui.add(cancel).clicked() {
            return FormAction::Close;
        }
        let remove = destructive_action(ui, self.tr(Key::ConfirmRemove)).min_size(size);
        if ui.add_enabled(!self.snapshot.busy, remove).clicked() {
            return FormAction::Submit;
        }
        FormAction::None
    }
}

#[derive(PartialEq, Eq)]
enum FormAction {
    None,
    Close,
    Submit,
}

fn set_imported_input(draft: &mut ConfigurationDraft, input: String, locale: Locale) {
    let kind = import::detect(&input);
    draft.kind = match kind {
        ImportKind::Subscription => ConfigurationKind::Subscription,
        ImportKind::Configuration => ConfigurationKind::Configuration,
    };
    if kind == ImportKind::Configuration && draft.title.is_empty() {
        draft.title = kind.default_title(locale).to_owned();
    }
    draft.input = input;
    draft.source = Default::default();
}

fn dialog_frame(ui: &egui::Ui, padding: i8) -> egui::Frame {
    let visuals = ui.visuals();
    egui::Frame::popup(ui.style())
        .fill(
            visuals
                .panel_fill
                .lerp_to_gamma(visuals.faint_bg_color, 0.46),
        )
        .inner_margin(padding)
}

fn qr_action(ui: &mut egui::Ui, label: &str, primary: bool) -> bool {
    let mut button = action_button(ui, label, ui.available_width())
        .min_size(egui::vec2(ui.available_width(), 44.0));
    button.set_class(crate::view::theme::SECONDARY_BUTTON, !primary);
    ui.add(button).clicked()
}

fn form_field_id(key: Key) -> egui::Id {
    egui::Id::unique(("configuration-dialog-field", key.id()))
}

fn configuration_intent(draft: &ConfigurationDraft, locale: Locale) -> Option<Intent> {
    Some(
        draft
            .kind
            .import_kind()?
            .intent(locale, &draft.title, &draft.input),
    )
}

#[cfg(test)]
mod tests;
