//! Native widgets render a borrowed snapshot and return one intent per frame.

mod chrome;
mod connection_controls;
mod controls;
mod dialogs;
mod flags;
mod icons;
mod layout;
mod screens;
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
        if screen == Screen::Settings(SettingsPage::RoutingProfile)
            && let Some(first) = snapshot.routing.catalog.profiles.first()
        {
            self.state
                .settings
                .routing
                .open_profile(Some(RoutingProfileDraft::from_profile(first)), false);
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
                method: vpn_presentation::session::ProbeMethod::Tcp,
                state: vpn_presentation::session::ProfileProbeState::Running,
                error: None,
            },
        );
        self.controller.preview(snapshot);
    }

    fn handle_intent(&mut self, ctx: &egui::Context, intent: Intent) {
        self.platform_error = None;
        if matches!(intent, Intent::Connect(ConnectionMode::Tun))
            && let Some(start) = &self.state.host.request_tunnel_start
        {
            if !start() {
                self.state.dismissed_error = None;
                self.platform_error = Some(ErrorNotice::Local(Key::EngineFailed));
                ctx.request_repaint();
            }
            return;
        }
        self.submit(intent);
    }

    fn submit(&mut self, intent: Intent) {
        self.state.dismissed_error = None;
        let removal = matches!(intent, Intent::ConfirmRemoval(_));
        let update_profile = matches!(
            intent,
            Intent::UpdateProfile { .. } | Intent::RenameProfile { .. }
        );
        let save_telemetry = matches!(intent, Intent::SetTelemetrySettings { .. });
        let save_probe = matches!(intent, Intent::SetProbeSettings(_));
        let save_provider_settings = matches!(
            intent,
            Intent::SaveSubscription {
                subscription_uuid: Some(_),
                ..
            }
        );
        let routing_edit = matches!(
            intent,
            Intent::SaveRoutingProfile { .. }
                | Intent::SetRoutingAssignment { .. }
                | Intent::SetDnsPolicy { .. }
        );
        let configuration = matches!(
            intent,
            Intent::SaveSubscription {
                subscription_uuid: None,
                ..
            } | Intent::ImportProfiles { .. }
        );
        let routing = match &intent {
            Intent::SaveRoutingProfile { .. } => Some(RoutingMutation::Save),
            Intent::RemoveRoutingProfile { .. } => Some(RoutingMutation::Remove),
            _ => None,
        };
        let refresh = match &intent {
            Intent::RefreshSubscription(uuid) => Some(uuid.clone()),
            _ => None,
        };
        let editor_probe = matches!(&intent, Intent::ProbeProfile(uuid) if self.state.profile_editor.as_ref().is_some_and(|draft| &draft.uuid == uuid));
        let request = self.controller.submit(intent);
        self.track_editor_probe(editor_probe, request);
        self.track_configuration_submission(configuration, update_profile, request);
        self.state
            .track_provider_edit(request.filter(|_| save_provider_settings));
        self.state.routing_reconnect.track_edit(
            request.filter(|_| routing_edit),
            self.controller
                .snapshot()
                .routing
                .pending_reconnect
                .as_ref(),
        );
        self.track_settings_submission(save_telemetry, save_probe, request);
        if request.is_some() && removal {
            self.state.removal = None;
        }
        if let Some(pending) = request.zip(routing) {
            self.state.settings.routing.pending = Some(pending);
        }
        if let Some(pending) = refresh.zip(request) {
            self.state.refreshed_subscription = None;
            self.state.subscription_refresh = Some(pending);
        }
    }

    fn track_editor_probe(&mut self, editor_probe: bool, request: Option<RequestId>) {
        if editor_probe && let Some(draft) = &mut self.state.profile_editor {
            draft.probe_request = request;
            draft.probe_feedback = self
                .controller
                .submission_error()
                .map(|error| (self.controller.snapshot().revision, error));
        }
    }

    fn track_settings_submission(
        &mut self,
        telemetry: bool,
        probe: bool,
        request: Option<RequestId>,
    ) {
        if telemetry && let Some(draft) = &mut self.state.telemetry_settings {
            draft.pending = request;
        }
        if probe && let Some(draft) = &mut self.state.settings.ping.draft {
            draft.pending = request;
        }
    }

    fn track_configuration_submission(
        &mut self,
        importing: bool,
        editing: bool,
        request: Option<RequestId>,
    ) {
        let feedback = self
            .controller
            .submission_error()
            .map(|error| (self.controller.snapshot().revision, error));
        if importing && let Some(draft) = &mut self.state.configuration {
            draft.pending = request;
            draft.feedback = feedback;
        }
        if editing && let Some(draft) = &mut self.state.profile_editor {
            draft.pending = request;
            draft.feedback = feedback;
        }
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
        self.controller.refresh();
        self.state.set_language(self.controller.snapshot().language);
        self.state
            .update_configuration_request(self.controller.snapshot());
        self.state
            .update_profile_request(self.controller.snapshot());
        let snapshot = self.controller.snapshot();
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
        if let Some(page) = self
            .state
            .settings
            .routing
            .acknowledge(self.controller.snapshot())
            && self.state.screen == Screen::Settings(SettingsPage::RoutingProfile)
        {
            self.state.open(Screen::Settings(page));
        }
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
        layout.scroll_frame().show(ui, |ui| {
            layout.scroll_header(ui, |ui| self.workspace_header(ui, screen));
            layout.vertical_scroll(ui, screen, |ui| self.screen(ui, screen));
        });
    }

    fn workspace_header(&mut self, ui: &mut egui::Ui, screen: Screen) {
        self.header(ui);
        self.error_banner(ui);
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
mod tests {
    use super::*;

    #[test]
    fn handoff_waits_in_the_pass_that_opens_a_diagnostic_modal() {
        let context = egui::Context::default();
        let snapshot = ClientSnapshot::default();
        let mut state = ViewState::default();
        state.navigate(Screen::Settings(SettingsPage::Logs));
        let modifiers = egui::Modifiers::CTRL;
        let input = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        };
        context.begin_pass(input);
        context.root_ui(|ui| {
            assert!(accepts_import(&state, &context, false));
            let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
            view.render(ui);
            assert!(context.memory(|memory| memory.top_modal_layer().is_none()));
            assert!(view.rendered_diagnostic_modal.get());
            assert!(!accepts_import(
                view.view,
                &context,
                view.rendered_diagnostic_modal.get()
            ));
        });
        let mut output = context.end_pass();
        output.textures_delta.clear();
    }

    #[test]
    fn tun_conflict_modal_is_exclusive_and_reopens_only_for_a_new_failure() {
        use vpn_presentation::session::{
            ClientError, ClientEvent, ClientEventKind, ConnectionStatus, TunAdapterKind,
            TunConflict,
        };

        for error in [
            ClientError::TunConflict(TunConflict::new(
                "Other VPN",
                "WireGuard Tunnel",
                TunAdapterKind::WireGuard,
            )),
            ClientError::TunPreflightUnavailable,
        ] {
            let context = egui::Context::default();
            let notice = ErrorNotice::Client(error);
            let mut snapshot = ClientSnapshot {
                connection: ConnectionStatus::Failed,
                last_error: Some(error),
                completed_request: Some(RequestId(1)),
                diagnostic_events: vec![ClientEvent {
                    sequence: 1,
                    kind: ClientEventKind::Failed(error),
                }],
                busy: false,
                ..Default::default()
            };
            let mut state = ViewState::default();
            let mut shapes = Vec::new();
            for _ in 0..6 {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(980.0, 700.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let mut view = ViewFrame::new(&mut state, &snapshot, false, Some(notice));
                        view.render(ui);
                        assert!(view.intent.is_none());
                    },
                );
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            let texts: Vec<_> = shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                texts
                    .iter()
                    .filter(|text| **text == notice.text(Locale::Russian))
                    .count(),
                1
            );
            assert!(!texts.contains(&localization::text(Locale::Russian, Key::Failed)));
            assert_eq!(state.tun_start_notice.current(), Some(notice));
            state.tun_start_notice.update(&snapshot, None);
            assert_eq!(state.tun_start_notice.current(), Some(notice));
            state.tun_start_notice.dismiss();
            state.tun_start_notice.update(&snapshot, None);
            assert!(state.tun_start_notice.connection_blocked());
            snapshot.revision += 1;
            snapshot.completed_request = Some(RequestId(2));
            state.tun_start_notice.update(&snapshot, Some(notice));
            assert_eq!(state.tun_start_notice.current(), None);
            snapshot.diagnostic_events.clear();
            state.tun_start_notice.update(&snapshot, Some(notice));
            assert_eq!(state.tun_start_notice.current(), None);
            snapshot.diagnostic_events.push(ClientEvent {
                sequence: 3,
                kind: ClientEventKind::Failed(error),
            });
            state.tun_start_notice.update(&snapshot, Some(notice));
            assert_eq!(state.tun_start_notice.current(), Some(notice));
            state.tun_start_notice.dismiss();
            snapshot.diagnostic_events.push(ClientEvent {
                sequence: 4,
                kind: ClientEventKind::ConnectionStarting,
            });
            snapshot.diagnostic_events.push(ClientEvent {
                sequence: 5,
                kind: ClientEventKind::Failed(ClientError::EngineStart),
            });
            state.tun_start_notice.update(&snapshot, None);
            assert!(!state.tun_start_notice.connection_blocked());
        }
    }

    #[test]
    fn settings_content_stays_below_the_top_header_at_each_width() {
        for width in [980.0, 760.0, 360.0] {
            let context = egui::Context::default();
            let snapshot = ClientSnapshot {
                busy: false,
                ..Default::default()
            };
            let mut state = ViewState::default();
            state.navigate(Screen::Settings(SettingsPage::Index));
            let mut view = ViewFrame::new(&mut state, &snapshot, false, None);
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 840.0),
                    )),
                    ..Default::default()
                },
                |ui| view.render(ui),
            );
            output.textures_delta.clear();
            let first_section = view.tr(Key::InterfaceSettings);
            assert!(
                output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text)
                        if text.galley.job.text == first_section
                            && text.visual_bounding_rect().top() < 140.0
                            && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                }),
                "first settings section is outside the top of the viewport at {width} points",
            );
        }
    }

    #[test]
    fn resizing_keeps_navigation_and_sidebar_preference() {
        let context = egui::Context::default();
        let snapshot = ClientSnapshot::default();
        let mut state = ViewState::default();
        let screen = Screen::Settings(SettingsPage::Subscription);
        state.navigate(screen);
        state.sidebar_expanded = true;
        state.search = "profile search".into();
        let mut view = ViewFrame::new(&mut state, &snapshot, false, None);

        for (width, layout) in [
            (980.0, ViewportLayout::Desktop),
            (360.0, ViewportLayout::Mobile),
            (760.0, ViewportLayout::Tablet),
            (980.0, ViewportLayout::Desktop),
        ] {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    ..Default::default()
                },
                |ui| view.render(ui),
            );
            output.textures_delta.clear();
            assert_eq!(view.layout, layout);
            assert_eq!(view.view.screen, screen);
            assert!(view.view.sidebar_expanded);
            assert_eq!(view.view.search, "profile search");
        }
    }
}
