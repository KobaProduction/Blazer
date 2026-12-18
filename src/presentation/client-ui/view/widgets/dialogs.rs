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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(super::controls::action_button(
                        ui,
                        self.tr(Key::Close),
                        104.0,
                    ))
                    .clicked()
                })
                .inner
            });
        if modal.inner || modal.should_close() {
            self.view.tun_start_notice.dismiss();
            ui.ctx().request_repaint();
        }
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(secondary_action(ui, self.tr(Key::Close))).clicked()
                })
                .inner
            });
        if modal.inner || modal.should_close() {
            self.view.subscription_errors.dismiss();
            ui.ctx().request_repaint();
        }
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
        let layout = ImportDialogLayout::new(ui, draft.kind);
        let id = egui::Id::unique("configuration-dialog");
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .default_width(layout.size.x + 2.0 * f32::from(layout.padding)),
            )
            .frame(layout.frame(ui))
            .show(ui.ctx(), |ui| {
                self.configuration_contents(ui, &mut draft, &layout)
            });
        if !pending && (modal.inner == FormAction::Close || modal.should_close()) {
            if draft.feedback.is_some() {
                self.view.dismissed_error = draft.feedback;
            }
            return;
        }
        if (automatic || modal.inner == FormAction::Submit)
            && let Some(intent) = configuration_intent(&draft, self.view.locale)
        {
            self.emit(intent);
        }
        self.view.configuration = Some(draft);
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

    fn configuration_contents(
        &self,
        ui: &mut egui::Ui,
        draft: &mut ConfigurationDraft,
        layout: &ImportDialogLayout,
    ) -> FormAction {
        ui.set_width(layout.size.x);
        if layout.fill {
            ui.set_height(layout.size.y);
        } else {
            ui.set_max_height(layout.size.y);
        }
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let pending = draft.pending.is_some();
        if self.configuration_header(ui, draft.kind.key(), pending) {
            return FormAction::Close;
        }
        let gap = if layout.fill { 12.0 } else { 16.0 };
        let has_footer = draft.kind.import_kind().is_some();
        let footer_space = if has_footer {
            FOOTER_HEIGHT + gap + ui.spacing().item_spacing.y
        } else {
            0.0
        };
        ui.add_space(gap);
        egui::ScrollArea::vertical()
            .id_salt(draft.kind.key().id())
            .max_height((ui.available_height() - footer_space).max(1.0))
            .min_scrolled_height(0.0)
            .auto_shrink([false, !layout.fill])
            .show(ui, |ui| {
                ui.add_enabled_ui(!pending, |ui| self.configuration_fields(ui, draft));
                if let Some(message) = self.configuration_error(draft) {
                    ui.add_space(8.0);
                    feedback(ui, &message, None);
                }
            });
        if !has_footer {
            return FormAction::None;
        }
        ui.add_space(gap);
        self.configuration_footer(ui, draft)
    }

    fn configuration_header(&self, ui: &mut egui::Ui, title: Key, pending: bool) -> bool {
        ui.horizontal(|ui| {
            let close_size = 40.0;
            let title_width =
                (ui.available_width() - close_size - ui.spacing().item_spacing.x).max(0.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, close_size),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(title_width);
                    ui.add(
                        egui::Label::new(egui::RichText::new(self.tr(title)).size(22.0).strong())
                            .wrap(),
                    );
                },
            );
            ui.add_enabled(
                !pending,
                egui::Button::new(egui::RichText::new("×").size(23.0))
                    .frame(false)
                    .min_size(egui::Vec2::splat(close_size)),
            )
            .on_hover_text(self.tr(Key::Close))
            .clicked()
        })
        .inner
    }

    fn configuration_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        ui.spacing_mut().interact_size.y = FIELD_HEIGHT;
        match draft.kind {
            ConfigurationKind::Subscription => self.subscription_fields(ui, draft),
            ConfigurationKind::Configuration => {
                self.form_field(ui, Key::ConfigurationName, &mut draft.title, false);
                ui.add_space(8.0);
                super::network_forms::wireguard(ui, &mut draft.input, true);
                ui.label(self.tr(Key::ConfigurationText));
                TextActions::Private.show(
                    ui,
                    self.view.locale,
                    egui::TextEdit::multiline(&mut draft.input)
                        .desired_width(f32::INFINITY)
                        .desired_rows(8)
                        .char_limit(import::MAX_TEXT_BYTES),
                );
            }
            ConfigurationKind::Clipboard => self.clipboard_fields(ui, draft),
            ConfigurationKind::Qr => self.qr_fields(ui, draft),
        }
    }

    fn configuration_file_picker(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        let Some(pick) = &self.view.host.pick_configuration else {
            return;
        };
        let reading = draft.source.busy();
        let button = egui::Button::new(self.tr(Key::ConfigurationOpenFile))
            .frame(false)
            .min_size(egui::vec2(110.0, 34.0));
        let response = ui.add_enabled(!reading && draft.pending.is_none(), button);
        if reading {
            response.on_disabled_hover_text(self.tr(Key::ImportReading));
            ui.spinner();
        } else if response.clicked() {
            draft.source.pick_file(
                ui.ctx(),
                self.tr(Key::ConfigurationOpenFile),
                Key::ImportUnreadableConfiguration,
                pick.clone(),
            );
        }
    }

    fn clipboard_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        if draft.source.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(self.tr(Key::ImportReading));
            });
        } else if ui.button(self.tr(Key::Retry)).clicked() {
            draft.source.paste(ui.ctx());
        }
    }

    fn qr_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        if draft.source.busy() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(self.tr(Key::ImportReading));
            });
            return;
        }
        if let Some(path) = ui.input(|input| {
            input
                .raw
                .dropped_files
                .first()
                .map(|file| file.path().to_owned())
        }) {
            draft.source.open_file(ui.ctx(), path);
        }
        self.qr_import_actions(ui, draft);
        if draft.source.screenshot_help {
            ui.add_space(8.0);
            ui.weak(self.tr(Key::QrScreenshotHelp));
        }
        if !cfg!(target_os = "android")
            && (draft.source.screenshot_help || self.view.host.capture_qr_image.is_none())
            && qr_action(ui, self.tr(Key::PasteQrImage), false)
        {
            draft.source.paste(ui.ctx());
        }
        #[cfg(all(debug_assertions, feature = "demo"))]
        if self.view.preview && ui.button(self.tr(Key::QrDemoChoose)).clicked() {
            set_imported_input(
                draft,
                "socks5://203.0.113.4:1080".to_owned(),
                self.view.locale,
            );
            draft.title = self.tr(Key::QrDemoServer).to_owned();
        }
    }

    fn qr_import_actions(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        let host = &self.view.host;
        if let Some(scan) = &host.scan_qr_camera
            && qr_action(ui, self.tr(Key::QrCamera), true)
        {
            draft
                .source
                .start_native_qr(Key::QrCameraUnavailable, |send| {
                    scan(
                        self.tr(Key::QrCamera),
                        self.tr(Key::QrCameraHelp),
                        self.tr(Key::Cancel),
                        send,
                    )
                });
        }
        if let Some(pick) = &host.native_qr_picker
            && qr_action(ui, self.tr(Key::QrOpenFile), host.scan_qr_camera.is_none())
        {
            draft
                .source
                .start_native_qr(Key::QrUnreadableImage, |send| {
                    pick(self.tr(Key::QrOpenFile), send)
                });
        }
        if let Some(pick) = &host.pick_qr_image
            && qr_action(ui, self.tr(Key::QrOpenFile), host.scan_qr_camera.is_none())
        {
            draft.source.pick_file(
                ui.ctx(),
                self.tr(Key::QrOpenFile),
                Key::QrUnreadableImage,
                pick.clone(),
            );
        }
        if let Some(capture) = &host.capture_qr_image
            && qr_action(ui, self.tr(Key::QrScreenshot), false)
        {
            draft.source.screenshot_help = true;
            draft.source.capture_screen(ui.ctx(), capture.clone());
        }
    }

    fn subscription_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        self.form_field(ui, Key::SubscriptionName, &mut draft.title, false);
        ui.weak(self.tr(Key::SubscriptionAutomaticName));
        ui.add_space(8.0);
        self.form_field(ui, Key::SubscriptionUrl, &mut draft.input, true);
        ui.add_space(10.0);
        let rows = [
            (Key::HideServerSettings, Key::HideServerSettingsHelp, false),
            (
                Key::EncryptedSubscription,
                Key::EncryptedSubscriptionHelp,
                false,
            ),
            (
                Key::AllowUnsafeConnection,
                Key::AllowUnsafeConnectionHelp,
                false,
            ),
        ];
        for (label, help, value) in rows {
            let mut indicator = value;
            ui.separator();
            ui.horizontal(|ui| {
                let control = toggle_width(ui, self.view.locale, indicator);
                let text_width =
                    (ui.available_width() - control - ui.spacing().item_spacing.x).max(1.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(text_width, 43.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(self.tr(label)).strong()).wrap(),
                        );
                        ui.add(egui::Label::new(egui::RichText::new(self.tr(help)).weak()).wrap());
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(false, |ui| {
                        toggle(ui, self.view.locale, label, &mut indicator)
                            .on_disabled_hover_text(self.tr(Key::SettingUnavailable))
                    });
                });
            });
        }
    }

    fn form_field(&self, ui: &mut egui::Ui, key: Key, value: &mut String, password: bool) {
        ui.weak(self.tr(key));
        let actions = if password {
            TextActions::Masked
        } else {
            TextActions::Searchable
        };
        actions.show(
            ui,
            self.view.locale,
            roomy_input(value, ui.available_width()).id(form_field_id(key)),
        );
    }

    fn configuration_footer(
        &self,
        ui: &mut egui::Ui,
        draft: &mut ConfigurationDraft,
    ) -> FormAction {
        let key = Key::Add;
        let complete = !import::payload(&draft.input).is_empty();
        let can_submit =
            !self.snapshot.busy && draft.pending.is_none() && !draft.source.busy() && complete;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), FOOTER_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let mut button = primary_action(ui, self.tr(key));
                button.set_class(crate::view::theme::DISABLED_BUTTON, !can_submit);
                let response = ui.add_enabled(can_submit, button);
                let response = if draft.pending.is_some() {
                    let center = response.rect.left_center() + egui::vec2(15.0, 0.0);
                    paint_spinner(ui, center, 14.0);
                    response.on_disabled_hover_text(self.tr(Key::Working))
                } else {
                    response
                };
                if draft.kind == ConfigurationKind::Configuration {
                    self.configuration_file_picker(ui, draft);
                }
                if response.clicked() {
                    FormAction::Submit
                } else {
                    FormAction::None
                }
            },
        )
        .inner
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
            |ui| {
                let button_width = ((width - ui.spacing().item_spacing.x) / 2.0).min(ACTION_WIDTH);
                if ui
                    .add(
                        secondary_action(ui, self.tr(Key::Cancel))
                            .min_size(egui::vec2(button_width, SELECTOR_HEIGHT)),
                    )
                    .clicked()
                {
                    return FormAction::Close;
                }
                if ui
                    .add_enabled(
                        !self.snapshot.busy,
                        destructive_action(ui, self.tr(Key::ConfirmRemove))
                            .min_size(egui::vec2(button_width, SELECTOR_HEIGHT)),
                    )
                    .clicked()
                {
                    return FormAction::Submit;
                }
                FormAction::None
            },
        )
        .inner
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
mod tests {
    use super::*;
    use crate::view::view_model::ViewState;
    use vpn_presentation::session::ClientSnapshot;

    #[test]
    fn clipboard_action_routes_a_subscription_and_a_base64_configuration() {
        let subscription = paste_import("https://provider.example/subscription");
        assert!(matches!(subscription, Intent::SaveSubscription {
            subscription_uuid: None, title, url
        } if title.is_empty() && url == "https://provider.example/subscription"));

        let encoded = "c29ja3M1Oi8vZXhhbXBsZS50ZXN0OjEwODA=";
        assert!(
            matches!(paste_import(encoded), Intent::ImportProfiles { text, .. } if text == encoded)
        );
    }

    #[test]
    fn subscription_form_keeps_a_manually_entered_title() {
        let draft = ConfigurationDraft {
            kind: ConfigurationKind::Subscription,
            title: "My subscription".to_owned(),
            input: "https://provider.example/subscription".to_owned(),
            ..Default::default()
        };
        assert!(matches!(
            configuration_intent(&draft, Locale::English),
            Some(Intent::SaveSubscription { subscription_uuid: None, title, .. })
                if title == "My subscription"
        ));
    }

    #[test]
    fn configuration_footer_keeps_file_open_beside_add_at_desktop_and_narrow_widths() {
        for (width, height) in [(360.0, 640.0), (288.0, 260.0), (1100.0, 640.0)] {
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            let mut state = ViewState::default();
            state.locale = Locale::English;
            state.host.pick_configuration = Some(std::sync::Arc::new(|_| Ok(None)));
            state.open_configuration(ConfigurationKind::Configuration);
            let snapshot = ClientSnapshot {
                busy: false,
                ..ClientSnapshot::default()
            };
            let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
            let mut shapes = Vec::new();
            for _ in 0..6 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, height),
                        )),
                        ..Default::default()
                    },
                    |ui| view.configuration_dialog(ui),
                );
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let labels = shapes.iter().map(|item| &item.shape);
            let open = labels
                .clone()
                .find_map(|shape| label_rect(shape, "Open file"))
                .unwrap();
            let add = labels
                .clone()
                .find_map(|shape| label_rect(shape, "Add"))
                .unwrap();
            let field = labels
                .clone()
                .find_map(|shape| label_rect(shape, "Configuration text or share links"))
                .unwrap();
            assert!((open.center().y - add.center().y).abs() < 1.0);
            assert!(open.right() < add.left());
            assert!(open.top() > field.bottom());
            assert!(open.left() >= 0.0 && add.right() <= width);
            assert!(add.bottom() <= height);
            let close = labels
                .clone()
                .find_map(|shape| label_rect(shape, "×"))
                .unwrap();
            assert!(close.top() >= 0.0 && close.left() >= add.left());
        }
    }

    #[test]
    fn removal_dialog_blocks_background_clicks_and_stays_centered() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut state = ViewState::default();
        state.locale = Locale::English;
        state.removal = Some(Removal::Profile("fixture".into()));
        let snapshot = ClientSnapshot {
            busy: false,
            ..ClientSnapshot::default()
        };
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        let mut clicked_background = false;
        let background = egui::pos2(20.0, 20.0);
        let mut draw = |events| {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(720.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let rect = egui::Rect::from_center_size(background, egui::vec2(32.0, 28.0));
                    clicked_background |= ui.put(rect, egui::Button::new("X")).clicked();
                    view.remove_confirmation(ui);
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        for _ in 0..6 {
            draw(Vec::new());
        }
        let shapes = draw(Vec::new());
        assert!(
            shapes
                .iter()
                .any(|item| label_rect(&item.shape, "Yes, remove").is_some())
        );
        let question = shapes
            .iter()
            .find_map(|item| label_rect(&item.shape, "Remove this configuration?"))
            .unwrap();
        assert!((question.center().x - 360.0).abs() < 10.0);
        for pressed in [true, false] {
            draw(vec![
                egui::Event::PointerMoved(background),
                egui::Event::PointerButton {
                    pos: background,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(!clicked_background);
        assert!(view.intent.is_none());
    }

    fn label_rect(shape: &egui::Shape, label: &str) -> Option<egui::Rect> {
        match shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| label_rect(shape, label)),
            _ => None,
        }
    }

    fn paste_import(payload: &str) -> Intent {
        paste_into_import(payload)
            .0
            .expect("clipboard import intent")
    }

    #[test]
    fn blazer_clipboard_link_waits_for_confirmation() {
        let payload = "blazer://add/https://provider.example/subscription";
        let (intent, state) = paste_into_import(payload);
        assert!(intent.is_none());
        let draft = state.configuration.expect("import form populated");
        assert!(matches!(
            configuration_intent(&draft, Locale::English),
            Some(Intent::SaveSubscription { title, url, .. })
                if title.is_empty() && url == "https://provider.example/subscription"
        ));
    }

    fn paste_into_import(payload: &str) -> (Option<Intent>, ViewState) {
        let context = egui::Context::default();
        let mut state = ViewState::default();
        state.open_configuration(ConfigurationKind::Clipboard);
        let snapshot = ClientSnapshot {
            busy: false,
            ..ClientSnapshot::default()
        };
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        let mut output = context.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Paste(payload.to_owned())],
                ..Default::default()
            },
            |ui| view.configuration_dialog(ui),
        );
        output.textures_delta.clear();
        (view.intent, state)
    }

    #[test]
    fn subscription_url_receives_paste_with_the_same_field_layout_as_name() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut state = ViewState::default();
        state.open_configuration(ConfigurationKind::Subscription);
        let snapshot = ClientSnapshot {
            busy: false,
            ..ClientSnapshot::default()
        };
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
        let mut render = |events| {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1014.0, 880.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| view.configuration_dialog(ui),
            );
            output.textures_delta.clear();
            output.shapes
        };
        for _ in 0..6 {
            render(Vec::new());
        }
        let url_id = form_field_id(Key::SubscriptionUrl);
        let name_id = form_field_id(Key::SubscriptionName);
        let url = context.read_response(url_id).unwrap().rect;
        let name = context.read_response(name_id).unwrap().rect;
        assert_eq!(url.size(), name.size());
        assert_eq!(url.left(), name.left());
        let pos = url.center();
        render(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            render(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        let response = context.read_response(url_id).unwrap();
        assert!(
            response.has_focus(),
            "URL field at {pos:?} did not receive focus: {response:?}"
        );
        let sample = "https://provider.example/subscription";
        let shapes = render(vec![egui::Event::Paste(sample.to_owned())]);
        let draft = view.view.configuration.as_ref().unwrap();
        assert_eq!(draft.input, sample);
        assert!(draft.title.is_empty());
        assert!(
            shapes
                .iter()
                .all(|shape| hides_sample(&shape.shape, sample))
        );
    }

    fn hides_sample(shape: &egui::Shape, sample: &str) -> bool {
        match shape {
            egui::Shape::Text(text) => !text.galley.job.text.contains(sample),
            egui::Shape::Vec(shapes) => shapes.iter().all(|shape| hides_sample(shape, sample)),
            _ => true,
        }
    }
}
