use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::Intent;
use vpn_presentation::session::{
    RouteAction, RouteRule, RouteTarget, RoutingAssignment, RoutingProfile, RoutingSelection,
    RuntimeUpdateError,
};

use super::{
    GROUP_GAP, ROW_HEIGHT, ViewFrame, choice_row, divider, group, link_row, row_note, setting_row,
    text_row,
};
use crate::view::settings_state::{DnsType, RoutingDialog, RoutingProfileDraft};
use crate::view::view_model::{RoutingReconnectPath, Screen, SettingsPage};
use crate::view::widgets::controls::{roomy_input, select_value, selector};
use crate::view::widgets::text_edit::TextActions;

const ROUTING_DIALOG_WIDTH: f32 = 360.0;
const PROFILE_TITLE_LIMIT: usize = 127;
const DETAIL_BUTTON_WIDTH: f32 = 28.0;

fn reconnect_action(path: RoutingReconnectPath) -> Key {
    match path {
        RoutingReconnectPath::Direct => Key::RoutingApplyNow,
        RoutingReconnectPath::ThroughHost => Key::RoutingOpenConnection,
    }
}
const PREVIEW_GEOIP: &str =
    "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geoip.dat";
const PREVIEW_GEOSITE: &str =
    "https://github.com/Loyalsoldier/v2ray-rules-dat/releases/latest/download/geosite.dat";

impl<'a> ViewFrame<'a> {
    fn routing_writable(&self) -> bool {
        let routing = &self.snapshot.routing;
        (routing.local_proxy_available || routing.system_proxy_available || routing.tun_available)
            && !self.snapshot.busy
            && !self.view.preview
            && !self.view.routing_reconnect.awaiting_edit()
            && self.view.settings.routing.pending.is_none()
    }

    pub(in crate::view::widgets) fn routing_actions(
        &mut self,
        ui: &mut egui::Ui,
        page: SettingsPage,
    ) {
        ui.menu_button("…", |ui| match page {
            SettingsPage::Routing => self.routing_menu(ui, false),
            SettingsPage::SubscriptionRouting => self.routing_menu(ui, true),
            SettingsPage::RoutingProfile => self.routing_profile_menu(ui),
            _ => {}
        });
    }

    fn routing_menu(&mut self, ui: &mut egui::Ui, from_subscription: bool) {
        let enabled = self.routing_writable();
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::RoutingAddProfile)))
            .clicked()
        {
            self.view.settings.routing.dialog = Some(if from_subscription {
                RoutingDialog::Title {
                    subscription_uuid: self.view.subscription_routing_uuid.clone(),
                    title: String::new(),
                }
            } else {
                RoutingDialog::ChooseGroup {
                    subscription_uuid: None,
                }
            });
            ui.close();
        }
        unavailable_menu_item(ui, self.view.locale, Key::RoutingImportClipboard);
        if from_subscription {
            let can_copy = self.copyable_subscriptions().next().is_some();
            if ui
                .add_enabled(
                    enabled && can_copy,
                    egui::Button::new(self.tr(Key::RoutingCopyOther)),
                )
                .clicked()
            {
                self.view.settings.routing.dialog = Some(RoutingDialog::CopyFromSubscription(None));
                ui.close();
            }
            unavailable_menu_item(ui, self.view.locale, Key::RoutingExportClipboard);
        } else {
            unavailable_menu_item(ui, self.view.locale, Key::RoutingImportQr);
        }
    }

    fn routing_profile_menu(&mut self, ui: &mut egui::Ui) {
        unavailable_menu_item(ui, self.view.locale, Key::RoutingExportClipboard);
        let Some(profile) = self.selected_routing_profile() else {
            return;
        };
        let enabled = self.routing_writable();
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::RoutingCopyProfile)))
            .clicked()
        {
            self.open_routing_copy(profile, self.view.settings.routing.profile_parent());
            ui.close();
            return;
        }
        if ui
            .add_enabled(enabled, egui::Button::new(self.tr(Key::Remove)))
            .clicked()
        {
            self.view.settings.routing.dialog = Some(RoutingDialog::Remove {
                profile_uuid: profile.uuid.clone(),
                title: profile.input.title.clone(),
            });
            ui.close();
        }
    }

    pub(super) fn routing_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(self.tr(Key::RoutingExplanation));
        self.runtime_actions(ui);
        self.routing_status(ui);
        self.default_routing_profile(ui);
        self.routing_profiles(ui);
        self.routing_subscriptions(ui);
    }

    fn runtime_actions(&mut self, ui: &mut egui::Ui) {
        if !self.snapshot.routing.dirty {
            return;
        }
        ui.label(self.tr(Key::RuntimeDirty));
        ui.horizontal_wrapped(|ui| {
            let enabled = self.routing_writable();
            if ui
                .add_enabled(
                    enabled && self.snapshot.routing.pending_reconnect.is_none(),
                    egui::Button::new(self.tr(Key::RuntimeSave)),
                )
                .clicked()
            {
                self.emit(Intent::SaveRuntime);
            }
            if ui
                .add_enabled(
                    enabled && self.snapshot.routing.can_rollback,
                    egui::Button::new(self.tr(Key::RuntimeRollback)),
                )
                .clicked()
            {
                self.emit(Intent::RollbackRuntime);
            }
            if ui
                .add_enabled(enabled, egui::Button::new(self.tr(Key::RuntimeRevert)))
                .clicked()
            {
                self.emit(Intent::RevertRuntime);
            }
        });
    }

    pub(super) fn anti_dpi_settings(&mut self, ui: &mut egui::Ui) {
        let catalog = &self.snapshot.routing.catalog;
        let mut options = catalog.options.clone();
        let writable = self.routing_writable();
        self.runtime_actions(ui);
        ui.add_enabled_ui(writable, |ui| {
            group(ui, Some(self.tr(Key::AntiDpiSelection)), |ui| {
                for p in catalog
                    .profiles
                    .iter()
                    .filter(|p| !p.input.anti_dpi.is_empty())
                {
                    ui.radio_value(
                        &mut options.local_profile,
                        Some(p.uuid.clone()),
                        &p.input.title,
                    );
                }
                ui.add_enabled(
                    options.local_profile.is_some(),
                    egui::Checkbox::new(&mut options.enabled, self.tr(Key::AntiDpiEnabled)),
                );
                ui.weak(self.tr(Key::AntiDpiScope));
            });
            group(ui, Some("VPN"), |ui| {
                ui.add_enabled_ui(options.enabled, |ui| {
                    ui.checkbox(&mut options.priority, self.tr(Key::AntiDpiPriority));
                    ui.add_enabled(
                        options.priority,
                        egui::Checkbox::new(
                            &mut options.override_blocks,
                            self.tr(Key::AntiDpiBlocks),
                        ),
                    );
                    ui.checkbox(&mut options.replace_provider, self.tr(Key::AntiDpiReplace));
                });
                ui.weak(self.tr(Key::AntiDpiRequired));
                ui.checkbox(&mut options.drain_direct, self.tr(Key::DrainDirect));
                if options.drain_direct {
                    ui.weak(self.tr(Key::DrainWarning));
                }
            });
        });
        if options != catalog.options {
            self.emit(Intent::SetNetworkOptions(options));
        }
        self.anti_dpi_library(ui);
        self.routing_subscriptions(ui);
    }

    fn anti_dpi_library(&mut self, ui: &mut egui::Ui) {
        let mut open = None;
        group(ui, Some("Anti-DPI"), |ui| {
            for profile in &self.snapshot.routing.catalog.profiles {
                if !profile.input.anti_dpi.is_empty()
                    && ui
                        .push_id(("anti-dpi", &profile.uuid), |ui| {
                            link_row(ui, &profile.input.title)
                        })
                        .inner
                {
                    open = Some(RoutingProfileDraft::from_profile(profile));
                }
            }
            if ui
                .add_enabled(
                    self.routing_writable(),
                    egui::Button::new(self.tr(Key::AntiDpiNew)),
                )
                .clicked()
            {
                open = Some(RoutingProfileDraft {
                    title: "Anti-DPI".into(),
                    anti_dpi: crate::view::widgets::network_forms::default_policy(),
                    ..Default::default()
                });
            }
        });
        if let Some(draft) = open {
            self.open_routing_editor(Some(draft), SettingsPage::AntiDpi);
        }
    }

    fn routing_status(&mut self, ui: &mut egui::Ui) {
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
            setting_row(ui, self.tr(Key::RoutingSavedProfile), |ui| {
                ui.add(egui::Label::new(self.routing_revision_label(saved)).truncate());
            });
            divider(ui);
            setting_row(ui, self.tr(Key::RoutingActiveProfile), |ui| {
                let label = if active {
                    self.routing_revision_label(routing.active.as_ref())
                } else {
                    "—".to_owned()
                };
                ui.add(egui::Label::new(label).truncate());
            });
        });
        if let Some(pending) = &routing.pending_reconnect {
            self.runtime_notice(ui);
            let path = self.view.routing_reconnect_path();
            if path.can_offer(routing.update_error.as_ref()) {
                self.reconnect_offer(ui, path, pending);
            }
        }
    }

    fn reconnect_offer(
        &mut self,
        ui: &mut egui::Ui,
        path: RoutingReconnectPath,
        pending: &vpn_presentation::session::RoutingReconnect,
    ) {
        if path == RoutingReconnectPath::ThroughHost {
            ui.weak(self.tr(Key::RoutingHostReconnectHelp));
        }
        if ui
            .add_enabled(
                self.routing_writable(),
                egui::Button::new(self.tr(reconnect_action(path))),
            )
            .clicked()
        {
            match path {
                RoutingReconnectPath::Direct => {
                    self.view.routing_reconnect.confirmation = Some(pending.clone());
                }
                RoutingReconnectPath::ThroughHost => {
                    self.emit(Intent::ReconnectRouting(pending.clone()));
                }
            }
        }
    }

    fn runtime_notice(&self, ui: &mut egui::Ui) {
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
        let path = self.view.routing_reconnect_path();
        let modal = egui::Modal::new(egui::Id::unique("routing-reconnect")).show(ui.ctx(), |ui| {
            ui.set_width(routing_dialog_width(ui));
            ui.heading(self.tr(Key::RoutingConfirmReconnect));
            self.runtime_notice(ui);
            if path == RoutingReconnectPath::ThroughHost {
                ui.weak(self.tr(Key::RoutingHostReconnectHelp));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let apply = ui
                    .add_enabled(
                        self.routing_writable(),
                        egui::Button::new(self.tr(reconnect_action(path))),
                    )
                    .clicked();
                let defer = ui
                    .button(self.tr(Key::RoutingApplyNextConnection))
                    .clicked();
                (apply, defer)
            })
            .inner
        });
        let (apply, defer) = modal.inner;
        if apply {
            self.emit(Intent::ReconnectRouting(pending));
        } else if !defer && !modal.should_close() {
            self.view.routing_reconnect.confirmation = Some(pending);
        }
    }

    fn routing_revision_label(&self, selection: Option<&RoutingSelection>) -> String {
        let Some(selection) = selection else {
            return self.tr(Key::RoutingDefaultProfile).to_owned();
        };
        let title = self
            .routing_profile_by_uuid(&selection.profile_uuid)
            .or_else(|| {
                self.snapshot
                    .routing
                    .catalog
                    .providers
                    .values()
                    .find(|p| p.uuid == selection.profile_uuid)
            })
            .map_or(self.tr(Key::RoutingProfile), |profile| {
                profile.input.title.as_str()
            });
        let revision = selection.revision.to_string();
        self.message(
            Key::RoutingRevisionLabel,
            &[("title", title), ("revision", &revision)],
        )
    }

    fn default_routing_profile(&mut self, ui: &mut egui::Ui) {
        let profiles = &self.snapshot.routing.catalog.profiles;
        let current = &self.snapshot.routing.catalog.default_profile_uuid;
        let mut selected = current.clone();
        let locale = self.view.locale;
        group(ui, Some(self.tr(Key::RoutingBundled)), |ui| {
            if link_row(ui, self.tr(Key::RoutingDefaultProfile)) {
                self.open_routing_editor(None, SettingsPage::Routing);
            }
            divider(ui);
            ui.add_enabled_ui(self.routing_writable(), |ui| {
                assignment_choice(
                    ui,
                    locale,
                    profiles,
                    &mut selected,
                    Key::RoutingDefaultProfile,
                );
            });
        });
        if &selected != current {
            self.emit(Intent::SetRoutingAssignment {
                subscription_uuid: None,
                assignment: RoutingAssignment {
                    enabled: selected.is_some(),
                    profile_uuid: selected,
                    ignore_provider: false,
                    anti_dpi_source: None,
                },
            });
        }
    }

    fn routing_profiles(&mut self, ui: &mut egui::Ui) {
        let mut open = None;
        let catalog = &self.snapshot.routing.catalog;
        group(ui, Some(self.tr(Key::RoutingManualGroup)), |ui| {
            let profiles = catalog.profiles.iter().filter(|profile| {
                !catalog
                    .assignments
                    .values()
                    .any(|assignment| assignment.profile_uuid.as_deref() == Some(&profile.uuid))
            });
            let mut any = false;
            for (index, profile) in profiles.enumerate() {
                any = true;
                if index != 0 {
                    divider(ui);
                }
                if ui
                    .push_id(&profile.uuid, |ui| link_row(ui, &profile.input.title))
                    .inner
                {
                    open = Some(profile);
                }
            }
            if !any {
                row_note(ui, self.tr(Key::RoutingNoRules));
            }
        });
        if let Some(profile) = open {
            self.open_routing_editor(
                Some(RoutingProfileDraft::from_profile(profile)),
                SettingsPage::Routing,
            );
        }
    }

    fn routing_subscriptions(&mut self, ui: &mut egui::Ui) {
        for source in &self.snapshot.subscriptions {
            let uuid = &source.subscription_uuid;
            let catalog = &self.snapshot.routing.catalog;
            let profile = catalog
                .assignments
                .get(uuid)
                .and_then(|assignment| assignment.profile_uuid.as_deref())
                .and_then(|profile_uuid| catalog.lookup(profile_uuid));
            ui.push_id(uuid, |ui| {
                let (mut open_context, mut open_profile) = (false, false);
                group(ui, Some(&source.title), |ui| {
                    open_context = link_row(ui, self.tr(Key::Routing));
                    if let Some(profile) = profile {
                        divider(ui);
                        open_profile = link_row(ui, &profile.input.title);
                    }
                });
                if open_context || open_profile {
                    self.view.open_subscription_routing(uuid);
                }
                if open_profile && let Some(profile) = profile {
                    self.open_routing_editor(
                        Some(RoutingProfileDraft::from_profile(profile)),
                        SettingsPage::SubscriptionRouting,
                    );
                }
            });
        }
    }

    pub(super) fn subscription_routing(&mut self, ui: &mut egui::Ui) {
        let Some(source) = self.snapshot.subscriptions.iter().find(|source| {
            self.view.subscription_routing_uuid.as_deref() == Some(&source.subscription_uuid)
        }) else {
            ui.weak(self.tr(Key::SubscriptionMissing));
            return;
        };
        let uuid = &source.subscription_uuid;
        let catalog = &self.snapshot.routing.catalog;
        let current = catalog.assignments.get(uuid).cloned().unwrap_or_default();
        let mut assignment = current.clone();
        ui.label(&source.title);
        if !self
            .snapshot
            .provider_subscriptions
            .iter()
            .any(|p| p.subscription_uuid == *uuid && p.raw_config_hidden)
            && let Some(policy) = catalog.providers.get(uuid)
        {
            ui.collapsing(self.tr(Key::RoutingFromProvider), |ui| {
                ui.label(&policy.input.title);
                for rule in &policy.input.rules {
                    ui.monospace(format!("{:?} → {:?}", rule.target, rule.action));
                }
                if !policy.input.anti_dpi.is_empty() {
                    ui.monospace(&policy.input.anti_dpi);
                }
            });
        }
        ui.add_enabled_ui(self.routing_writable(), |ui| {
            ui.label("Anti-DPI");
            ui.selectable_value(
                &mut assignment.anti_dpi_source,
                None,
                self.tr(Key::Automatic),
            );
            if catalog
                .providers
                .get(uuid)
                .is_some_and(|p| !p.input.anti_dpi.is_empty())
            {
                let origin = if catalog.options.enabled && catalog.options.replace_provider {
                    catalog
                        .local()
                        .map(|p| p.input.title.as_str())
                        .unwrap_or_default()
                } else {
                    self.tr(Key::RoutingFromProvider)
                };
                ui.label(format!("Anti-DPI · {origin}"));
                ui.weak(self.tr(Key::AntiDpiRequired));
                return;
            }
            ui.selectable_value(
                &mut assignment.anti_dpi_source,
                Some("off".into()),
                self.tr(Key::SettingDisabled),
            );
            ui.selectable_value(
                &mut assignment.anti_dpi_source,
                Some("global".into()),
                self.tr(Key::RoutingUseGlobal),
            );
            for profile in &catalog.profiles {
                if !profile.input.anti_dpi.is_empty() {
                    ui.selectable_value(
                        &mut assignment.anti_dpi_source,
                        Some(profile.uuid.clone()),
                        &profile.input.title,
                    );
                }
            }
        });
        let mut open = None;
        group(ui, Some(self.tr(Key::RoutingRuleSelection)), |ui| {
            let writable = self.routing_writable();
            for (key, enabled, ignore) in [
                (Key::Automatic, false, false),
                (Key::RoutingUseGlobal, false, true),
                (Key::RoutingOff, true, true),
            ] {
                let selected = assignment.profile_uuid.is_none()
                    && (assignment.enabled, assignment.ignore_provider) == (enabled, ignore);
                if ui
                    .add_enabled(writable, egui::RadioButton::new(selected, self.tr(key)))
                    .clicked()
                {
                    assignment.profile_uuid = None;
                    assignment.enabled = enabled;
                    assignment.ignore_provider = ignore;
                }
            }
            for profile in &catalog.profiles {
                divider(ui);
                let label = profile.input.title.as_str();
                if subscription_rule(
                    ui,
                    label,
                    Some(&profile.uuid),
                    &mut assignment.profile_uuid,
                    writable,
                ) {
                    open = Some(Some(profile));
                }
            }
        });
        if assignment.profile_uuid.is_some() && assignment.profile_uuid != current.profile_uuid {
            assignment.enabled = true;
            assignment.ignore_provider = false;
        }
        if assignment != current {
            self.emit(Intent::SetRoutingAssignment {
                subscription_uuid: Some(uuid.clone()),
                assignment,
            });
        }
        if let Some(profile) = open {
            self.open_routing_editor(
                profile.map(RoutingProfileDraft::from_profile),
                SettingsPage::SubscriptionRouting,
            );
        }
    }

    fn routing_profile_by_uuid(&self, uuid: &str) -> Option<&'a RoutingProfile> {
        self.snapshot.routing.catalog.lookup(uuid)
    }

    fn selected_routing_profile(&self) -> Option<&'a RoutingProfile> {
        let uuid = self
            .view
            .settings
            .routing
            .draft
            .as_ref()?
            .profile_uuid
            .as_deref()?;
        self.routing_profile_by_uuid(uuid)
    }

    fn open_routing_editor(&mut self, draft: Option<RoutingProfileDraft>, parent: SettingsPage) {
        let settings = &mut self.view.settings.routing;
        if settings.pending.is_some() {
            return;
        }
        settings.open_profile(draft, parent);
        self.view
            .open(Screen::Settings(SettingsPage::RoutingProfile));
    }

    fn open_routing_copy(&mut self, profile: &RoutingProfile, parent: SettingsPage) {
        let mut draft = RoutingProfileDraft::from_input(&profile.input);
        draft.title = self
            .message(Key::RoutingCopyTitle, &[("title", &profile.input.title)])
            .chars()
            .take(PROFILE_TITLE_LIMIT)
            .collect();
        self.open_routing_editor(Some(draft), parent);
    }

    pub(super) fn routing_profile(&mut self, ui: &mut egui::Ui) {
        let enabled = self.routing_writable();
        let locale = self.view.locale;
        let settings = &mut self.view.settings.routing;
        let Some(draft) = settings.draft.as_mut() else {
            built_in_profile(ui, locale, self.view.preview);
            return;
        };
        let save = profile_editor(ui, locale, draft, enabled);
        if save {
            let intent = draft.input().map(|profile| Intent::SaveRoutingProfile {
                uuid: draft.profile_uuid.clone(),
                profile,
            });
            settings.invalid_dns_endpoint = intent.is_none();
            if let Some(intent) = intent {
                self.emit(intent);
                return;
            }
        }
        if settings.invalid_dns_endpoint {
            ui.weak(localization::text(locale, Key::RoutingDnsEndpointInvalid));
        }
    }

    pub(super) fn routing_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(dialog) = self.view.settings.routing.dialog.take() else {
            return;
        };
        self.view.settings.routing.dialog = match dialog {
            RoutingDialog::ChooseGroup { subscription_uuid } => {
                self.routing_destination_dialog(ui, subscription_uuid)
            }
            RoutingDialog::Title {
                subscription_uuid,
                title,
            } => self.routing_title_dialog(ui, subscription_uuid, title),
            RoutingDialog::CopyFromSubscription(source) => self.copy_routing_dialog(ui, source),
            RoutingDialog::Remove {
                profile_uuid,
                title,
            } => self.remove_routing_dialog(ui, profile_uuid, title),
        };
    }

    fn routing_destination_dialog(
        &self,
        ui: &mut egui::Ui,
        mut subscription_uuid: Option<String>,
    ) -> Option<RoutingDialog> {
        let modal =
            egui::Modal::new(ui.make_persistent_id("routing-destination")).show(ui.ctx(), |ui| {
                ui.set_width(routing_dialog_width(ui));
                ui.heading(self.tr(Key::RoutingEditGroup));
                let source = self.snapshot.subscriptions.iter().find(|source| {
                    Some(source.subscription_uuid.as_str()) == subscription_uuid.as_deref()
                });
                let label = source.map_or(self.tr(Key::RoutingManualGroup), |source| {
                    source.title.as_str()
                });
                selector(
                    ui,
                    "routing-destination-choice",
                    ui.available_width(),
                    label,
                    |ui| {
                        select_value(
                            ui,
                            &mut subscription_uuid,
                            None,
                            self.tr(Key::RoutingManualGroup),
                        );
                        for source in &self.snapshot.subscriptions {
                            select_value(
                                ui,
                                &mut subscription_uuid,
                                Some(source.subscription_uuid.clone()),
                                &source.title,
                            );
                        }
                    },
                );
                dialog_buttons(
                    ui,
                    self.view.locale,
                    Key::RoutingNext,
                    self.routing_writable(),
                )
            });
        if modal.inner.confirm {
            Some(RoutingDialog::Title {
                subscription_uuid,
                title: String::new(),
            })
        } else {
            (!modal.inner.cancel && !modal.should_close())
                .then_some(RoutingDialog::ChooseGroup { subscription_uuid })
        }
    }

    fn routing_title_dialog(
        &mut self,
        ui: &mut egui::Ui,
        subscription_uuid: Option<String>,
        mut title: String,
    ) -> Option<RoutingDialog> {
        let modal = egui::Modal::new(ui.make_persistent_id("routing-title")).show(ui.ctx(), |ui| {
            ui.set_width(routing_dialog_width(ui));
            ui.heading(self.tr(Key::RoutingProfileTitle));
            TextActions::Searchable.show(
                ui,
                self.view.locale,
                roomy_input(&mut title, ui.available_width())
                    .id_salt("new-routing-profile-title")
                    .char_limit(PROFILE_TITLE_LIMIT),
            );
            dialog_buttons(
                ui,
                self.view.locale,
                Key::RoutingCreate,
                self.routing_writable() && !title.trim().is_empty(),
            )
        });
        if modal.inner.confirm {
            let from_subscription = subscription_uuid.is_some();
            if let Some(uuid) = &subscription_uuid {
                self.view.open_subscription_routing(uuid);
            }
            self.open_routing_editor(
                Some(RoutingProfileDraft {
                    title,
                    ..Default::default()
                }),
                if from_subscription {
                    SettingsPage::SubscriptionRouting
                } else {
                    SettingsPage::Routing
                },
            );
            return None;
        }
        (!modal.inner.cancel && !modal.should_close()).then_some(RoutingDialog::Title {
            subscription_uuid,
            title,
        })
    }

    fn copyable_subscriptions(&self) -> impl Iterator<Item = (&str, &str, &RoutingProfile)> {
        self.snapshot
            .subscriptions
            .iter()
            .filter_map(|subscription| {
                let uuid = subscription.subscription_uuid.as_str();
                if self.view.subscription_routing_uuid.as_deref() == Some(uuid) {
                    return None;
                }
                let assignment = self.snapshot.routing.catalog.assignments.get(uuid)?;
                let profile = self.routing_profile_by_uuid(assignment.profile_uuid.as_deref()?)?;
                Some((uuid, subscription.title.as_str(), profile))
            })
    }

    fn copy_routing_dialog(
        &mut self,
        ui: &mut egui::Ui,
        mut source_uuid: Option<String>,
    ) -> Option<RoutingDialog> {
        let modal = egui::Modal::new(ui.make_persistent_id("routing-copy")).show(ui.ctx(), |ui| {
            ui.set_width(routing_dialog_width(ui));
            ui.heading(self.tr(Key::RoutingCopyOther));
            let selected = self
                .copyable_subscriptions()
                .find(|(uuid, _, _)| Some(*uuid) == source_uuid.as_deref());
            let label = selected.map_or(self.tr(Key::Select), |(_, title, _)| title);
            selector(
                ui,
                "routing-copy-source",
                ui.available_width(),
                label,
                |ui| {
                    for (uuid, title, _) in self.copyable_subscriptions() {
                        select_value(ui, &mut source_uuid, Some(uuid.to_owned()), title);
                    }
                },
            );
            dialog_buttons(
                ui,
                self.view.locale,
                Key::RoutingCopyOther,
                self.routing_writable() && source_uuid.is_some(),
            )
        });
        if modal.inner.confirm {
            let profile = self
                .copyable_subscriptions()
                .find(|(uuid, _, _)| Some(*uuid) == source_uuid.as_deref())
                .map(|(_, _, profile)| profile.clone());
            if let Some(profile) = profile {
                self.open_routing_copy(&profile, SettingsPage::SubscriptionRouting);
                return None;
            }
        }
        (!modal.inner.cancel && !modal.should_close())
            .then_some(RoutingDialog::CopyFromSubscription(source_uuid))
    }

    fn remove_routing_dialog(
        &mut self,
        ui: &mut egui::Ui,
        profile_uuid: String,
        title: String,
    ) -> Option<RoutingDialog> {
        let modal =
            egui::Modal::new(ui.make_persistent_id("routing-remove")).show(ui.ctx(), |ui| {
                ui.set_width(routing_dialog_width(ui));
                ui.heading(self.tr(Key::RoutingRemoveTitle));
                ui.label(&title);
                dialog_buttons(
                    ui,
                    self.view.locale,
                    Key::ConfirmRemove,
                    self.routing_writable(),
                )
            });
        if modal.inner.confirm {
            self.emit(Intent::RemoveRoutingProfile { profile_uuid });
            return None;
        }
        (!modal.inner.cancel && !modal.should_close()).then_some(RoutingDialog::Remove {
            profile_uuid,
            title,
        })
    }
}

fn subscription_rule(
    ui: &mut egui::Ui,
    title: &str,
    uuid: Option<&str>,
    selected: &mut Option<String>,
    writable: bool,
) -> bool {
    ui.push_id(uuid, |ui| {
        ui.horizontal(|ui| {
            let label_width =
                (ui.available_width() - DETAIL_BUTTON_WIDTH - ui.spacing().item_spacing.x).max(0.0);
            ui.allocate_ui_with_layout(
                egui::vec2(label_width, ROW_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    let radio = egui::RadioButton::new(selected.as_deref() == uuid, title);
                    if ui.add_enabled(writable, radio).clicked() {
                        *selected = uuid.map(str::to_owned);
                    }
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.button("›").on_hover_text(title).clicked()
            })
            .inner
        })
        .inner
    })
    .inner
}

fn assignment_choice(
    ui: &mut egui::Ui,
    locale: Locale,
    profiles: &[RoutingProfile],
    selected: &mut Option<String>,
    fallback_key: Key,
) {
    let fallback = localization::text(locale, fallback_key);
    let title = profiles
        .iter()
        .find(|profile| Some(profile.uuid.as_str()) == selected.as_deref())
        .map_or(fallback, |profile| profile.input.title.as_str());
    setting_row(ui, localization::text(locale, Key::RoutingProfile), |ui| {
        selector(
            ui,
            "routing-assignment",
            super::CONTROL_WIDTH,
            title,
            |ui| {
                select_value(ui, selected, None, fallback);
                for profile in profiles {
                    select_value(
                        ui,
                        selected,
                        Some(profile.uuid.clone()),
                        &profile.input.title,
                    );
                }
            },
        );
    });
}

fn built_in_profile(ui: &mut egui::Ui, locale: Locale, preview: bool) {
    let tr = |key| localization::text(locale, key);
    ui.label(tr(Key::RoutingBuiltInFallback));
    ui.add_space(GROUP_GAP);
    group(ui, None, |ui| {
        value_label(
            ui,
            tr(Key::RoutingProfileTitle),
            tr(Key::RoutingDefaultProfile),
        );
    });
    geo_card(ui, locale, "geoip", preview.then_some(PREVIEW_GEOIP));
    geo_card(ui, locale, "geosite", preview.then_some(PREVIEW_GEOSITE));
    group(ui, Some(tr(Key::RoutingDnsSettings)), |ui| {
        for (index, (key, example)) in [
            (Key::RoutingDnsType, "DoH"),
            (
                Key::RoutingDnsDomain,
                "https://cloudflare-dns.com/dns-query",
            ),
            (Key::RoutingDnsIp, "1.1.1.1"),
        ]
        .into_iter()
        .enumerate()
        {
            if index != 0 {
                divider(ui);
            }
            value_label(ui, tr(key), if preview { example } else { "—" });
        }
    });
}

fn value_label(ui: &mut egui::Ui, title: &str, value: &str) {
    setting_row(ui, title, |ui| {
        ui.add(egui::Label::new(value).truncate())
            .on_hover_text(value);
    });
}

fn geo_card(ui: &mut egui::Ui, locale: Locale, name: &str, source: Option<&str>) {
    let tr = |key| localization::text(locale, key);
    ui.push_id(name, |ui| {
        group(ui, Some(name), |ui| {
            value_label(ui, tr(Key::RoutingSource), source.unwrap_or("—"));
            divider(ui);
            setting_row(ui, tr(Key::RoutingLastUpdated), |ui| {
                unavailable_menu_item(ui, locale, Key::Refresh);
                ui.weak("—");
            });
        });
    });
}

fn profile_editor(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut RoutingProfileDraft,
    enabled: bool,
) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        group(ui, None, |ui| {
            setting_row(
                ui,
                localization::text(locale, Key::RoutingProfileTitle),
                |ui| {
                    TextActions::Searchable.show(
                        ui,
                        locale,
                        roomy_input(
                            &mut draft.title,
                            super::ENTRY_WIDTH.min(ui.available_width()),
                        )
                        .id_salt(Key::RoutingProfileTitle.id())
                        .char_limit(PROFILE_TITLE_LIMIT),
                    );
                },
            );
        });
        geo_card(ui, locale, "geoip", None);
        geo_card(ui, locale, "geosite", None);
        dns_editor(ui, locale, draft);
        group(ui, None, |ui| {
            value_label(
                ui,
                localization::text(locale, Key::RoutingDomainStrategy),
                "—",
            );
        });
        rule_editor(ui, locale, &mut draft.rules);
        egui::CollapsingHeader::new("Anti-DPI")
            .default_open(!draft.anti_dpi.is_empty())
            .show(ui, |ui| {
                crate::view::widgets::network_forms::anti_dpi(
                    ui,
                    locale,
                    &mut draft.anti_dpi,
                    &draft.rules,
                );
                ui.label("JSON");
                ui.add(
                    egui::TextEdit::multiline(&mut draft.anti_dpi)
                        .code_editor()
                        .desired_rows(7)
                        .desired_width(f32::INFINITY)
                        .char_limit(65536),
                );
            });
        ui.add_enabled(
            !draft.title.trim().is_empty(),
            egui::Button::new(localization::text(locale, Key::Save)),
        )
        .clicked()
    })
    .inner
}

fn dns_editor(ui: &mut egui::Ui, locale: Locale, draft: &mut RoutingProfileDraft) {
    group(
        ui,
        Some(localization::text(locale, Key::RoutingDnsSettings)),
        |ui| {
            choice_row(
                ui,
                locale,
                Key::RoutingDnsType,
                &mut draft.dns_type,
                &[
                    (DnsType::Automatic, Key::Automatic),
                    (DnsType::System, Key::RoutingDnsSystem),
                    (DnsType::Tcp, Key::RoutingDnsTcp),
                    (DnsType::Tls, Key::RoutingDnsTls),
                    (DnsType::Https, Key::RoutingDnsHttps),
                ],
            );
            if matches!(draft.dns_type, DnsType::Tcp | DnsType::Tls | DnsType::Https) {
                divider(ui);
                text_row(ui, locale, Key::RoutingDnsEndpoint, &mut draft.dns_endpoint);
            }
            if matches!(draft.dns_type, DnsType::Tls | DnsType::Https) {
                divider(ui);
                text_row(
                    ui,
                    locale,
                    Key::RoutingDnsDomain,
                    &mut draft.dns_server_name,
                );
            }
            if draft.dns_type == DnsType::Https {
                divider(ui);
                text_row(ui, locale, Key::RoutingDnsPath, &mut draft.dns_path);
            }
        },
    );
}

fn rule_editor(ui: &mut egui::Ui, locale: Locale, rules: &mut Vec<RouteRule>) {
    let tr = |key| localization::text(locale, key);
    group(ui, Some(tr(Key::RoutingRules)), |ui| {
        ui.weak(tr(Key::RoutingFirstMatch));
        let mut edit = None;
        let count = rules.len();
        for (index, rule) in rules.iter_mut().enumerate() {
            divider(ui);
            let action = ui
                .push_id(index, |ui| rule_row(ui, locale, rule, index, count))
                .inner;
            edit = action.or(edit);
        }
        apply_rule_edit(rules, edit);
        if ui.button(tr(Key::RoutingAddRule)).clicked() {
            rules.push(RouteRule {
                target: RouteTarget::Domain(String::new()),
                action: RouteAction::Proxy,
            });
        }
    });
}

enum RuleEdit {
    Swap(usize, usize),
    Remove(usize),
}

fn apply_rule_edit(rules: &mut Vec<RouteRule>, action: Option<RuleEdit>) {
    match action {
        Some(RuleEdit::Swap(left, right)) => rules.swap(left, right),
        Some(RuleEdit::Remove(index)) => {
            rules.remove(index);
        }
        None => {}
    }
}

fn rule_row(
    ui: &mut egui::Ui,
    locale: Locale,
    rule: &mut RouteRule,
    index: usize,
    count: usize,
) -> Option<RuleEdit> {
    let tr = |key| localization::text(locale, key);
    choice_row(
        ui,
        locale,
        Key::RoutingRuleAction,
        &mut rule.action,
        &[
            (RouteAction::Proxy, Key::RoutingProxy),
            (RouteAction::Direct, Key::RoutingDirect),
            (RouteAction::Block, Key::RoutingBlock),
        ],
    );
    target_editor(ui, locale, &mut rule.target);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(index > 0, egui::Button::new(tr(Key::RoutingMoveUp)))
            .clicked()
        {
            return Some(RuleEdit::Swap(index, index - 1));
        }
        if ui
            .add_enabled(
                index + 1 < count,
                egui::Button::new(tr(Key::RoutingMoveDown)),
            )
            .clicked()
        {
            return Some(RuleEdit::Swap(index, index + 1));
        }
        ui.button(tr(Key::Remove))
            .clicked()
            .then_some(RuleEdit::Remove(index))
    })
    .inner
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetKind {
    Domain,
    Suffix,
    Cidr,
    Predicate,
}

fn target_editor(ui: &mut egui::Ui, locale: Locale, target: &mut RouteTarget) {
    let (original, value) = match target {
        RouteTarget::Domain(value) => (TargetKind::Domain, value),
        RouteTarget::DomainSuffix(value) => (TargetKind::Suffix, value),
        RouteTarget::Cidr(value) => (TargetKind::Cidr, value),
        RouteTarget::Predicate(value) => (TargetKind::Predicate, value),
    };
    let mut kind = original;
    choice_row(
        ui,
        locale,
        Key::RoutingRuleTarget,
        &mut kind,
        &[
            (TargetKind::Domain, Key::RoutingExactDomain),
            (TargetKind::Suffix, Key::RoutingDomainSuffix),
            (TargetKind::Cidr, Key::RoutingCidr),
            (TargetKind::Predicate, Key::RoutingPredicate),
        ],
    );
    text_row(ui, locale, Key::RoutingRuleValue, value);
    if kind != original {
        let value = std::mem::take(value);
        *target = match kind {
            TargetKind::Domain => RouteTarget::Domain(value),
            TargetKind::Suffix => RouteTarget::DomainSuffix(value),
            TargetKind::Cidr => RouteTarget::Cidr(value),
            TargetKind::Predicate => RouteTarget::Predicate(value),
        };
    }
}

fn unavailable_menu_item(ui: &mut egui::Ui, locale: Locale, key: Key) {
    ui.add_enabled(false, egui::Button::new(localization::text(locale, key)))
        .on_disabled_hover_text(localization::text(locale, Key::SettingUnavailable));
}

struct DialogButtons {
    confirm: bool,
    cancel: bool,
}

fn routing_dialog_width(ui: &egui::Ui) -> f32 {
    ROUTING_DIALOG_WIDTH.min((ui.ctx().content_rect().width() - 24.0).max(0.0))
}

fn dialog_buttons(ui: &mut egui::Ui, locale: Locale, confirm: Key, enabled: bool) -> DialogButtons {
    ui.with_layout(
        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
        |ui| {
            let confirm = ui
                .add_enabled(
                    enabled,
                    crate::view::widgets::controls::primary_action(
                        ui,
                        localization::text(locale, confirm),
                    ),
                )
                .clicked();
            let cancel = ui
                .add(crate::view::widgets::controls::secondary_action(
                    ui,
                    localization::text(locale, Key::Cancel),
                ))
                .clicked();
            DialogButtons { confirm, cancel }
        },
    )
    .inner
}
