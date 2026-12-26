use vpn_presentation::session::{
    ProviderChangeKind, ProviderChangePreview, ProviderSubscriptionSummary, SubscriptionSummary,
};

use super::ViewFrame;
use super::settings::group;
use crate::view::view_model::ProviderSettingsDraft;
use crate::view::widgets::controls::roomy_input;
use crate::view::widgets::text_edit::TextActions;
use vpn_presentation::import;
use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::Intent;

impl<'a> ViewFrame<'a> {
    pub(super) fn provider_settings(&mut self, ui: &mut egui::Ui) {
        let Some(draft) = &self.view.provider_settings else {
            return;
        };
        let Some(source) = self.provider_source(&draft.subscription_uuid) else {
            ui.label(self.tr(Key::SubscriptionMissing));
            return;
        };
        let provider = self
            .snapshot
            .provider_subscriptions
            .iter()
            .find(|row| row.subscription_uuid == source.subscription_uuid);
        self.provider_form(ui, source, provider);
        if let Some(provider) = provider {
            self.provider_status(ui, provider);
        }
    }

    fn provider_source(&self, uuid: &str) -> Option<&'a SubscriptionSummary> {
        self.snapshot
            .subscriptions
            .iter()
            .find(|row| row.subscription_uuid == uuid)
    }

    fn provider_form(
        &mut self,
        ui: &mut egui::Ui,
        source: &SubscriptionSummary,
        provider: Option<&ProviderSubscriptionSummary>,
    ) {
        let address_blocked = self.subscription_change_blocked(&source.subscription_uuid);
        let Some(draft) = &mut self.view.provider_settings else {
            return;
        };
        update_pending(draft, self.snapshot);
        let enabled = !self.snapshot.busy && draft.pending.is_none();
        let editor = SubscriptionEditor {
            source,
            locale: self.view.locale,
            enabled,
            address_blocked,
        };
        ui.heading(&source.title);
        ui.add_space(8.0);
        let primary = editor.show(ui, draft);
        let fallback = fallback_form(ui, self.view.locale, draft, provider, enabled);
        if let Some(intent) = primary.or(fallback) {
            self.emit(intent);
        }
    }

    fn provider_status(&mut self, ui: &mut egui::Ui, provider: &ProviderSubscriptionSummary) {
        if provider.last_update_used_fallback {
            ui.weak(self.tr(Key::FallbackUsed));
        }
        if provider.raw_config_hidden {
            ui.weak(self.tr(Key::ProfileHidden));
        }
        for pending in &provider.pending {
            ui.push_id(&pending.nonce, |ui| {
                self.provider_decision(ui, provider, pending)
            });
        }
    }

    fn provider_decision(
        &mut self,
        ui: &mut egui::Ui,
        provider: &ProviderSubscriptionSummary,
        pending: &ProviderChangePreview,
    ) {
        let title = match pending.kind {
            ProviderChangeKind::Fallback => Key::ProviderProposedFallback,
            ProviderChangeKind::Migration => Key::ProviderProposedMigration,
        };
        ui.add_space(8.0);
        group(ui, Some(self.tr(title)), |ui| {
            ui.label(self.message(Key::ProviderOrigin, &[("origin", &pending.from_origin)]));
            ui.label(self.message(Key::ProviderTarget, &[("origin", &pending.target_origin)]));
            ui.weak(self.tr(Key::ProviderApprovalHelp));
            ui.add_space(6.0);
            ui.add_enabled_ui(!self.snapshot.busy, |ui| {
                ui.horizontal_wrapped(|ui| self.provider_buttons(ui, provider, pending));
            });
        });
    }
    fn provider_buttons(
        &mut self,
        ui: &mut egui::Ui,
        provider: &ProviderSubscriptionSummary,
        pending: &ProviderChangePreview,
    ) {
        if ui.button(self.tr(Key::AllowProviderChange)).clicked() {
            self.emit(Intent::ApproveProviderChange {
                subscription_uuid: provider.subscription_uuid.clone(),
                nonce: pending.nonce.clone(),
            });
        }
        if ui.button(self.tr(Key::RejectProviderChange)).clicked() {
            self.emit(Intent::RejectProviderChange {
                subscription_uuid: provider.subscription_uuid.clone(),
                nonce: pending.nonce.clone(),
            });
        }
    }
}

fn update_pending(
    draft: &mut ProviderSettingsDraft,
    snapshot: &vpn_presentation::session::ClientSnapshot,
) {
    if draft
        .pending
        .zip(snapshot.completed_request)
        .is_some_and(|(pending, done)| pending.0 <= done.0)
    {
        draft.pending = None;
        if snapshot.last_error.is_none() {
            draft.title = None;
            draft.url = None;
        }
    }
}

struct SubscriptionEditor<'a> {
    source: &'a SubscriptionSummary,
    locale: Locale,
    enabled: bool,
    address_blocked: Option<Key>,
}

impl SubscriptionEditor<'_> {
    fn show(&self, ui: &mut egui::Ui, draft: &mut ProviderSettingsDraft) -> Option<Intent> {
        let original_title = self.original_title();
        let title = draft.title.get_or_insert_with(|| original_title.to_owned());
        let saved_url = self.source.url.expose();
        let mut input = draft.url.take().unwrap_or_else(|| saved_url.to_owned());
        let mut intent = None;
        group(ui, None, |ui| {
            self.title(ui, title);
            ui.add_space(8.0);
            subscription_url_field(
                ui,
                self.locale,
                &mut input,
                &mut draft.url_visible,
                self.enabled,
            );
            ui.add_space(6.0);
            intent = self.save(ui, title.trim(), original_title, import::payload(&input));
        });
        draft.url = (import::payload(&input) != saved_url).then_some(input);
        intent
    }

    fn original_title(&self) -> &str {
        if self.source.auto_title {
            ""
        } else {
            self.source.title.as_str()
        }
    }

    fn title(&self, ui: &mut egui::Ui, title: &mut String) {
        let locale = self.locale;
        let tr = |key| localization::text(locale, key);
        ui.weak(tr(Key::SubscriptionName));
        ui.add_enabled_ui(self.enabled, |ui| {
            TextActions::Searchable.show(
                ui,
                locale,
                roomy_input(title, ui.available_width())
                    .id_salt("subscription-title")
                    .hint_text(&self.source.title),
            );
        });
        ui.weak(tr(Key::SubscriptionAutomaticName));
    }

    fn save(
        &self,
        ui: &mut egui::Ui,
        title: &str,
        original_title: &str,
        url: &str,
    ) -> Option<Intent> {
        let tr = |key| localization::text(self.locale, key);
        let url_changed = url != self.source.url.expose();

        let changed = title != original_title || url_changed;
        let writable =
            self.enabled && !url.is_empty() && (!url_changed || self.address_blocked.is_none());
        if url_changed && self.address_blocked == Some(Key::SubscriptionDisconnectFirst) {
            ui.weak(tr(Key::SubscriptionDisconnectFirst));
        }
        let save = crate::view::widgets::controls::primary_action(ui, tr(Key::Save));
        ui.add_enabled(changed && writable, save)
            .clicked()
            .then(|| Intent::SaveSubscription {
                subscription_uuid: Some(self.source.subscription_uuid.clone()),
                title: title.to_owned(),
                url: if url_changed {
                    url.into()
                } else {
                    String::new()
                },
            })
    }
}

fn subscription_url_field(
    ui: &mut egui::Ui,
    locale: Locale,
    input: &mut String,
    visible: &mut bool,
    editable: bool,
) {
    let tr = |key| localization::text(locale, key);
    ui.weak(tr(Key::SubscriptionAddress));
    ui.add_enabled_ui(editable, |ui| {
        url_input(ui, locale, input, "subscription-primary-url", !*visible);
    });
    ui.horizontal_wrapped(|ui| url_actions(ui, locale, input, visible));
}

fn url_actions(ui: &mut egui::Ui, locale: Locale, input: &str, visible: &mut bool) {
    let tr = |key| localization::text(locale, key);
    let key = if *visible {
        Key::HideSubscriptionUrl
    } else {
        Key::ShowSubscriptionUrl
    };
    if ui.button(tr(key)).clicked() {
        *visible = !*visible;
    }
    let url = import::payload(input);
    if ui
        .add_enabled(
            !url.is_empty(),
            egui::Button::new(tr(Key::CopySubscriptionUrl)),
        )
        .clicked()
    {
        ui.ctx().copy_text(url.to_owned());
    }
}

fn url_input(ui: &mut egui::Ui, locale: Locale, url: &mut String, id_salt: &str, masked: bool) {
    let actions = if masked {
        TextActions::Masked
    } else {
        TextActions::Private
    };
    let hint = localization::text(locale, Key::SubscriptionUrlHint);
    let mut field = actions.show(
        ui,
        locale,
        roomy_input(url, ui.available_width())
            .id_salt(id_salt)
            .hint_text(hint),
    );
    field.state.clear_undoer();
    field.state.store(ui.ctx(), field.response.id);
}

fn fallback_form(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProviderSettingsDraft,
    provider: Option<&ProviderSubscriptionSummary>,
    enabled: bool,
) -> Option<Intent> {
    let tr = |key| localization::text(locale, key);
    let configured = provider.is_some_and(|provider| provider.has_committed_fallback);
    let mut intent = None;
    group(ui, Some(tr(Key::FallbackUrl)), |ui| {
        let state = FallbackState {
            configured,
            enabled,
        };
        fallback_input(ui, locale, draft, &state);
        ui.horizontal_wrapped(|ui| {
            intent = fallback_buttons(ui, locale, draft, state);
        });
    });
    intent
}

fn fallback_input(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProviderSettingsDraft,
    state: &FallbackState,
) {
    let tr = |key| localization::text(locale, key);
    let status = if state.configured {
        Key::FallbackConfigured
    } else {
        Key::FallbackNotSet
    };
    ui.weak(tr(status));
    ui.add_enabled_ui(state.enabled, |ui| {
        url_input(
            ui,
            locale,
            &mut draft.fallback_url,
            "subscription-fallback-url",
            true,
        );
    });
}

struct FallbackState {
    configured: bool,
    enabled: bool,
}

fn fallback_buttons(
    ui: &mut egui::Ui,
    locale: Locale,
    draft: &mut ProviderSettingsDraft,
    state: FallbackState,
) -> Option<Intent> {
    use crate::view::widgets::controls::{primary_action, secondary_action};
    let tr = |key| localization::text(locale, key);
    let valid = state.enabled && !draft.fallback_url.trim().is_empty();
    let save = ui
        .add_enabled(valid, primary_action(ui, tr(Key::Save)))
        .clicked();
    let remove = state.configured
        && ui
            .add_enabled(state.enabled, secondary_action(ui, tr(Key::RemoveFallback)))
            .clicked();
    let url = save.then(|| std::mem::take(&mut draft.fallback_url).trim().to_owned());
    (save || remove).then(|| Intent::SetFallback {
        subscription_uuid: draft.subscription_uuid.clone(),
        url: if remove { None } else { url },
    })
}
