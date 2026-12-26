//! Native widgets render a borrowed snapshot and return one intent per frame.

mod chrome;
mod connection_controls;
mod controls;
mod dialogs;
mod flags;
mod icons;
mod layout;
mod network_forms;
mod screens;
mod submission;
pub(crate) mod text_edit;

use std::cell::Cell;
use std::time::Instant;

use super::host::UiHost;
#[cfg(all(debug_assertions, feature = "demo"))]
use super::settings_state::RoutingProfileDraft;
use super::settings_state::{DesktopTheme, RoutingMutation};
#[cfg(all(debug_assertions, feature = "demo"))]
use super::view_model::ConfigurationPreview;
use super::view_model::{Screen, SettingsPage, ViewState};
use layout::ViewportLayout;
use vpn_presentation::Controller;
use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::{self, ErrorNotice, Intent};
use vpn_presentation::session::{ClientSnapshot, ConnectionMode, RequestId};

#[cfg(all(debug_assertions, feature = "demo"))]
pub use controls::selector_capture_id;

pub struct BlazerView {
    controller: Controller,
    state: ViewState,
    title_locale: Option<Locale>,
    interface_zoom: f32,
    platform_error: Option<ErrorNotice>,
    rendered_diagnostic_modal: bool,
    #[cfg(all(debug_assertions, feature = "demo"))]
    demo_title: Option<Key>,
    #[cfg(all(debug_assertions, feature = "demo"))]
    preview_zoom: Option<f32>,
}

impl BlazerView {
    pub fn new(context: &egui::Context, controller: Controller, host: UiHost) -> Self {
        super::fonts::install_emoji_fallback(context);
        super::theme::apply(context);
        Self {
            controller,
            state: ViewState::with_host(host),
            title_locale: None,
            interface_zoom: 1.0,
            platform_error: None,
            rendered_diagnostic_modal: false,
            #[cfg(all(debug_assertions, feature = "demo"))]
            demo_title: None,
            #[cfg(all(debug_assertions, feature = "demo"))]
            preview_zoom: None,
        }
    }

    pub fn prefill_import(&mut self, input: String) {
        use super::view_model::ConfigurationKind;
        use vpn_presentation::import::{self, ImportKind};

        let kind = match import::detect(&input) {
            ImportKind::Subscription => ConfigurationKind::Subscription,
            ImportKind::Configuration => ConfigurationKind::Configuration,
        };
        self.state.open_configuration(kind);
        if let Some(draft) = &mut self.state.configuration {
            draft.input = input;
        }
    }

    pub fn can_prefill_import(&self, context: &egui::Context) -> bool {
        accepts_import(&self.state, context, self.rendered_diagnostic_modal)
    }

    pub fn screen_capture_in_progress(context: &egui::Context) -> bool {
        super::import_source::screen_capture_in_progress(context)
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn preview(
        &mut self,
        screen: Screen,
        snapshot: &ClientSnapshot,
        form: Option<ConfigurationPreview>,
    ) {
        self.state.preview = true;
        self.state.open(screen);
        self.preview_form(form, snapshot);
        self.preview_settings(screen, snapshot);
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    fn preview_settings(&mut self, screen: Screen, snapshot: &ClientSnapshot) {
        if screen == Screen::Settings(SettingsPage::Subscription)
            && let Some(first) = snapshot.subscriptions.first()
        {
            self.state.open_provider_settings(&first.subscription_uuid);
        }
        if screen == Screen::Settings(SettingsPage::SubscriptionRouting)
            && let Some(first) = snapshot.subscriptions.first()
        {
            self.state
                .open_subscription_routing(&first.subscription_uuid);
        }
        self.preview_routing(screen, snapshot);
    }
    #[cfg(all(debug_assertions, feature = "demo"))]
    fn preview_routing(&mut self, screen: Screen, snapshot: &ClientSnapshot) {
        if screen == Screen::Settings(SettingsPage::RoutingProfile)
            && let Some(first) = snapshot.routing.catalog.profiles.first()
        {
            self.state.settings.routing.open_profile(
                Some(RoutingProfileDraft::from_profile(first)),
                if snapshot.routing.catalog.options.local_profile.as_ref() == Some(&first.uuid) {
                    SettingsPage::AntiDpi
                } else {
                    SettingsPage::Routing
                },
            );
        }
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    fn preview_form(&mut self, form: Option<ConfigurationPreview>, snapshot: &ClientSnapshot) {
        match form {
            Some(ConfigurationPreview::Add(kind)) => self.state.open_configuration(kind),
            Some(ConfigurationPreview::EditSubscription) => {
                if let Some(existing) = snapshot.subscriptions.first() {
                    self.state
                        .open_provider_settings(&existing.subscription_uuid);
                }
            }
            Some(ConfigurationPreview::EditProfile) => {
                if let Some(profile) = snapshot.profiles.first() {
                    self.state.open_profile_editor(profile);
                }
            }
            None => {}
        }
    }

    fn update_interface(&mut self, context: &egui::Context) {
        let interface = &self.state.settings.interface;
        let preference = match interface.theme {
            DesktopTheme::System if self.state.preview => egui::ThemePreference::Dark,
            DesktopTheme::System => egui::ThemePreference::System,
            DesktopTheme::Dark => egui::ThemePreference::Dark,
            DesktopTheme::Light => egui::ThemePreference::Light,
        };
        context.set_theme(preference);
        let scale_reference = if cfg!(target_os = "android") {
            1.0
        } else {
            context.native_pixels_per_point().unwrap_or(1.0)
        };
        let zoom = interface.zoom_factor(scale_reference);
        #[cfg(all(debug_assertions, feature = "demo"))]
        let zoom = self.preview_zoom.unwrap_or(zoom);
        if self.interface_zoom != zoom {
            self.interface_zoom = zoom;
            context.set_zoom_factor(zoom);
        }
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn enable_demo(&mut self) {
        self.state.preview = true;
        self.demo_title = Some(Key::DemoAppName);
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn enable_update_demo(&mut self) {
        self.enable_demo();
        self.demo_title = Some(Key::DemoUpdateAppName);
        self.state.open(Screen::Settings(SettingsPage::About));
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn preview_layout(&mut self, expanded: bool, scale_percent: u16) {
        self.state.sidebar_expanded = expanded;
        self.preview_zoom = (scale_percent != 100).then_some(f32::from(scale_percent) / 100.0);
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn preview_cidr(&mut self) {
        self.state.settings.advanced.cidr_input = Some(String::new());
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn preview_subscription_refresh(&mut self, uuid: &str, request: RequestId) {
        self.state.subscription_refresh = Some((uuid.to_owned(), request));
    }

    #[cfg(all(debug_assertions, feature = "demo"))]
    pub fn preview_profile_probe(&mut self, uuid: &str, request: RequestId) {
        let mut snapshot = self.controller.snapshot().clone();
        snapshot.profile_probes.insert(
            uuid.to_owned(),
            vpn_presentation::session::ProfileProbeStatus {
                request_id: request,
                method: vpn_presentation::session::ProbeMethod::Proxy,
                state: vpn_presentation::session::ProfileProbeState::Running,
                error: None,
            },
        );
        self.controller.preview(snapshot);
    }

    fn update_title(&mut self, context: &egui::Context) {
        let locale = self.state.locale;
        if self.title_locale == Some(locale) {
            return;
        }
        let title_key = Key::AppName;
        #[cfg(all(debug_assertions, feature = "demo"))]
        let title_key = self.demo_title.unwrap_or(title_key);
        let title = localization::text(locale, title_key).to_owned();
        context.send_viewport_cmd(egui::ViewportCommand::Title(title));
        self.title_locale = Some(locale);
    }
}

impl BlazerView {
    pub fn close(&mut self) {
        if let Err(error) = self.controller.shutdown() {
            eprintln!(
                "{}",
                localization::text(self.state.locale, model::error_key(error))
            );
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.refresh_state();
        self.acknowledge_routing();
        self.update_title(ui.ctx());
        self.update_interface(ui.ctx());
        let mut view = ViewFrame::new(
            &mut self.state,
            self.controller.snapshot(),
            self.controller.is_saving_mode(),
            self.platform_error.or(self.controller.error()),
        );
        view.render(ui);
        self.rendered_diagnostic_modal = view.rendered_diagnostic_modal.get();
        if let Some(intent) = view.intent {
            self.handle_intent(ui.ctx(), intent);
        }
    }
    fn refresh_state(&mut self) {
        self.controller.refresh();
        let snapshot = self.controller.snapshot();
        self.state.set_language(snapshot.language);
        self.state.update_configuration_request(snapshot);
        self.state.update_profile_request(snapshot);
        self.state.routing_reconnect.update(snapshot);
        let refresh_error = self.state.update_catalog_request(snapshot, Instant::now());
        if let Some(error) = refresh_error {
            self.state.dismissed_error = Some((snapshot.revision, ErrorNotice::Client(error)));
        }
        self.state.subscription_errors.update(
            &snapshot.diagnostic_events,
            self.state.settings.subscriptions.notify_on_update,
            refresh_error,
        );
    }

    fn acknowledge_routing(&mut self) {
        if let Some(page) = self
            .state
            .settings
            .routing
            .acknowledge(self.controller.snapshot())
            && self.state.screen == Screen::Settings(SettingsPage::RoutingProfile)
        {
            self.state.open(Screen::Settings(page));
        }
    }
}

fn accepts_import(
    state: &ViewState,
    context: &egui::Context,
    rendered_diagnostic_modal: bool,
) -> bool {
    !rendered_diagnostic_modal
        && state.accepts_import()
        && !super::import_source::screen_capture_in_progress(context)
        && context.memory(|memory| memory.top_modal_layer().is_none())
}

struct ViewFrame<'a> {
    view: &'a mut ViewState,
    snapshot: &'a ClientSnapshot,
    saving_mode: bool,
    error: Option<ErrorNotice>,
    intent: Option<Intent>,
    rendered_diagnostic_modal: Cell<bool>,
    layout: ViewportLayout,
}

impl<'a> ViewFrame<'a> {
    fn new(
        view: &'a mut ViewState,
        snapshot: &'a ClientSnapshot,
        saving_mode: bool,
        error: Option<ErrorNotice>,
    ) -> Self {
        view.tun_start_notice.update(snapshot, error);
        Self {
            view,
            snapshot,
            saving_mode,
            error,
            intent: None,
            rendered_diagnostic_modal: Cell::new(false),
            layout: ViewportLayout::Desktop,
        }
    }

    fn render(&mut self, ui: &mut egui::Ui) {
        self.layout = ViewportLayout::from_width(ui.available_width());
        let blocked = self.view.tun_start_notice.current().is_some();
        ui.add_enabled_ui(!blocked, |ui| {
            self.navigation(ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(ui.visuals().panel_fill))
                .show(ui, |ui| self.workspace(ui));
        });
        if blocked {
            self.tun_start_error_dialog(ui);
            return;
        }
        self.configuration_dialog(ui);
        self.profile_editor_dialog(ui);
        self.remove_confirmation(ui);
        self.subscription_error_dialog(ui);
        self.routing_reconnect_dialog(ui);
    }

    fn workspace(&mut self, ui: &mut egui::Ui) {
        let screen = self.view.screen;
        if screen == Screen::Home {
            self.screen(ui, screen);
            return;
        }
        let layout = self.layout;
        if screen == Screen::Settings(SettingsPage::Logs) {
            egui::Frame::new()
                .inner_margin(layout.content_inset())
                .show(ui, |ui| {
                    self.workspace_header(ui, screen);
                    self.screen(ui, screen);
                });
            return;
        }
        layout
            .scroll_frame()
            .show(ui, |ui| self.scrolled_workspace(ui, screen));
    }
    fn scrolled_workspace(&mut self, ui: &mut egui::Ui, screen: Screen) {
        let layout = self.layout;
        if screen == Screen::Settings(SettingsPage::RoutingProfile) {
            let session = self.view.settings.routing.editor_session;
            let compact_edit = self.layout == ViewportLayout::Mobile
                && ui.available_height() < 340.0
                && ui.memory(|memory| memory.focused().is_some());
            if !compact_edit {
                layout.scroll_header(ui, |ui| self.workspace_header(ui, screen));
            }
            layout.vertical_scroll(ui, (screen, session), |ui| self.screen(ui, screen));
        } else {
            layout.scroll_header(ui, |ui| self.workspace_header(ui, screen));
            layout.vertical_scroll(ui, screen, |ui| self.screen(ui, screen));
        }
    }

    fn workspace_header(&mut self, ui: &mut egui::Ui, screen: Screen) {
        if screen == Screen::Settings(SettingsPage::RoutingProfile)
            && self.view.settings.routing.profile_parent() == SettingsPage::AntiDpi
            && self.view.settings.routing.draft.is_some()
        {
            self.anti_dpi_editor_header(ui);
            self.error_banner(ui);
            return;
        }
        self.header(ui);
        self.error_banner(ui);
        self.routing_header(ui, screen);
    }
    fn routing_header(&mut self, ui: &mut egui::Ui, screen: Screen) {
        if let Screen::Settings(
            page @ (SettingsPage::Routing
            | SettingsPage::SubscriptionRouting
            | SettingsPage::RoutingProfile),
        ) = screen
        {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 22.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| self.routing_actions(ui, page),
            );
        }
    }

    fn tr(&self, key: Key) -> &'static str {
        localization::text(self.view.locale, key)
    }

    fn message(&self, key: Key, args: &[(&str, &str)]) -> String {
        localization::format(self.view.locale, key, args)
            .unwrap_or_else(|_| self.tr(key).to_owned())
    }

    fn emit(&mut self, intent: Intent) {
        self.intent.get_or_insert(intent);
    }
}

#[cfg(test)]
mod tests;
