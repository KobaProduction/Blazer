use super::*;

impl ViewFrame<'_> {
    pub(super) fn configuration_contents(
        &self,
        ui: &mut egui::Ui,
        draft: &mut ConfigurationDraft,
        layout: &ImportDialogLayout,
    ) -> FormAction {
        configure_layout(ui, layout);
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
        self.form_content(ui, draft, layout, footer_space);
        if !has_footer {
            return FormAction::None;
        }
        ui.add_space(gap);
        self.configuration_footer(ui, draft)
    }

    fn form_content(
        &self,
        ui: &mut egui::Ui,
        draft: &mut ConfigurationDraft,
        layout: &ImportDialogLayout,
        footer_space: f32,
    ) {
        let pending = draft.pending.is_some();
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
    }

    fn configuration_header(&self, ui: &mut egui::Ui, title: Key, pending: bool) -> bool {
        ui.horizontal(|ui| {
            let close_size = 40.0;
            let title_width =
                (ui.available_width() - close_size - ui.spacing().item_spacing.x).max(0.0);
            self.header_title(ui, title, title_width, close_size);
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

    fn header_title(&self, ui: &mut egui::Ui, title: Key, title_width: f32, close_size: f32) {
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
    }

    fn configuration_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        ui.spacing_mut().interact_size.y = FIELD_HEIGHT;
        match draft.kind {
            ConfigurationKind::Subscription => self.subscription_fields(ui, draft),
            ConfigurationKind::Configuration => {
                self.form_field(ui, Key::ConfigurationName, &mut draft.title, false);
                ui.add_space(8.0);
                super::super::network_forms::wireguard(ui, &mut draft.input, true);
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
        open_dropped_file(ui, draft);
        self.qr_import_actions(ui, draft);
        self.qr_paste(ui, draft);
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

    fn qr_paste(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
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
    }

    fn qr_import_actions(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        let host = &self.view.host;
        self.qr_camera(ui, draft);
        self.native_picker(ui, draft);
        self.desktop_picker(ui, draft);
        if let Some(capture) = &host.capture_qr_image
            && qr_action(ui, self.tr(Key::QrScreenshot), false)
        {
            draft.source.screenshot_help = true;
            draft.source.capture_screen(ui.ctx(), capture.clone());
        }
    }

    fn qr_camera(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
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
    }

    fn native_picker(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        let host = &self.view.host;
        if let Some(pick) = &host.native_qr_picker
            && qr_action(ui, self.tr(Key::QrOpenFile), host.scan_qr_camera.is_none())
        {
            draft
                .source
                .start_native_qr(Key::QrUnreadableImage, |send| {
                    pick(self.tr(Key::QrOpenFile), send)
                });
        }
    }

    fn desktop_picker(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        let host = &self.view.host;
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
    }

    fn subscription_fields(&self, ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
        self.form_field(ui, Key::SubscriptionName, &mut draft.title, false);
        ui.weak(self.tr(Key::SubscriptionAutomaticName));
        ui.add_space(8.0);
        self.form_field(ui, Key::SubscriptionUrl, &mut draft.input, true);
        ui.add_space(10.0);
        for (label, help) in SUBSCRIPTION_OPTIONS {
            ui.separator();
            ui.horizontal(|ui| self.subscription_option(ui, label, help));
        }
    }

    fn subscription_option(&self, ui: &mut egui::Ui, label: Key, help: Key) {
        let mut indicator = false;
        let control = toggle_width(ui, self.view.locale, indicator);
        let text_width = (ui.available_width() - control - ui.spacing().item_spacing.x).max(1.0);
        self.option_label(ui, label, help, text_width);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(false, |ui| {
                toggle(ui, self.view.locale, label, &mut indicator)
                    .on_disabled_hover_text(self.tr(Key::SettingUnavailable))
            });
        });
    }

    fn option_label(&self, ui: &mut egui::Ui, label: Key, help: Key, text_width: f32) {
        ui.allocate_ui_with_layout(
            egui::vec2(text_width, 43.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.add(egui::Label::new(egui::RichText::new(self.tr(label)).strong()).wrap());
                ui.add(egui::Label::new(egui::RichText::new(self.tr(help)).weak()).wrap());
            },
        );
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
        let complete = !import::payload(&draft.input).is_empty();
        let can_submit =
            !self.snapshot.busy && draft.pending.is_none() && !draft.source.busy() && complete;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), FOOTER_HEIGHT),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let response = self.add_button(ui, draft, can_submit);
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
    fn add_button(
        &self,
        ui: &mut egui::Ui,
        draft: &ConfigurationDraft,
        can_submit: bool,
    ) -> egui::Response {
        let key = Key::Add;
        let mut button = primary_action(ui, self.tr(key));
        button.set_class(crate::view::theme::DISABLED_BUTTON, !can_submit);
        let response = ui.add_enabled(can_submit, button);
        if draft.pending.is_some() {
            let center = response.rect.left_center() + egui::vec2(15.0, 0.0);
            paint_spinner(ui, center, 14.0);
            response.on_disabled_hover_text(self.tr(Key::Working))
        } else {
            response
        }
    }
}

fn configure_layout(ui: &mut egui::Ui, layout: &ImportDialogLayout) {
    ui.set_width(layout.size.x);
    if layout.fill {
        ui.set_height(layout.size.y);
    } else {
        ui.set_max_height(layout.size.y);
    }
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
}

fn open_dropped_file(ui: &mut egui::Ui, draft: &mut ConfigurationDraft) {
    if let Some(path) = ui.input(|input| {
        input
            .raw
            .dropped_files
            .first()
            .map(|file| file.path().to_owned())
    }) {
        draft.source.open_file(ui.ctx(), path);
    }
}

const SUBSCRIPTION_OPTIONS: [(Key, Key); 3] = [
    (Key::HideServerSettings, Key::HideServerSettingsHelp),
    (Key::EncryptedSubscription, Key::EncryptedSubscriptionHelp),
    (Key::AllowUnsafeConnection, Key::AllowUnsafeConnectionHelp),
];
