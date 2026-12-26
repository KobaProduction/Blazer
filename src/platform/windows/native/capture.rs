use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use blazer::ui_host;
use client_ui::{
    BlazerView, ConfigurationKind, ConfigurationPreview, Screen, SettingsPage, selector_capture_id,
};
use eframe::egui;
use vpn_presentation::Controller;
use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::session::{
    ClientCommand, ClientError, ClientEvent, ClientEventKind, ClientSession, ClientSnapshot,
    ConnectionMode, ConnectionStatus, ModeCapabilities, ProfileLatency, ProfileSummary,
    ProviderChangeKind, ProviderChangePreview, ProviderDisplay, ProviderNotice,
    ProviderNoticeButton, ProviderNoticeColor, ProviderSubscriptionSummary, RequestId, RouteAction,
    RouteRule, RouteTarget, RoutingAssignment, RoutingInput, RoutingProfile, Secret, SubmitError,
    SubscriptionSummary,
};

use super::native_options;

pub fn capture(path: PathBuf, screen: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let (name, compact) = capture_name(screen);
    let screen = capture_screen(name)?;
    let options = capture_options(name, compact);
    let name = name.to_owned();
    let (sender, receiver) = mpsc::sync_channel(1);
    eframe::run_native(
        localization::text(Locale::Russian, Key::DemoAppName),
        options,
        Box::new(move |creation| {
            blazer::set_taskbar_icon(creation);
            let window = preview_window(&creation.egui_ctx, &name, screen, compact);
            let app = CaptureApp::new(window, (path, sender), selector(&name));
            Ok(Box::new(app))
        }),
    )?;
    receiver
        .try_recv()
        .map_err(|_| io::Error::other("no rendered frame was captured"))??;
    Ok(())
}

fn capture_name(screen: &OsStr) -> (&str, bool) {
    let name = screen.to_str().unwrap_or_default();
    match name.strip_suffix("-compact") {
        Some("home") => ("home-sample", true),
        Some(base) => (base, true),
        None => (name, false),
    }
}

fn capture_options(name: &str, compact: bool) -> eframe::NativeOptions {
    let size = match Some(name) {
        Some("home-mobile") => Some([390.0, 760.0]),
        Some("home-tablet" | "settings-tablet") => Some([768.0, 720.0]),
        _ if compact => Some([700.0, 520.0]),
        _ => None,
    };
    let mut options = native_options();
    options.viewport = options.viewport.with_active(false);
    if let Some(size) = size {
        options.viewport = options.viewport.with_inner_size(size);
    }
    options
}

fn selector(name: &str) -> Option<bool> {
    match name {
        "mode-picker" => Some(true),
        "mode-hover" => Some(false),
        _ => None,
    }
}

fn preview_window(
    context: &egui::Context,
    name: &str,
    screen: Screen,
    compact: bool,
) -> BlazerView {
    let mut snapshot = sample_snapshot(name);
    if matches!(name, "home-probe-idle" | "home-probe-pending") {
        snapshot.profile_latencies.remove("preview-1");
    }
    let refresh = subscription_refresh(&mut snapshot, name);
    let session = CaptureSession(snapshot.clone());
    let mut window = BlazerView::new(context, Controller::new(session, Arc::default()), ui_host());
    context.global_style_mut(|style| style.animation_time = 0.0);
    window.preview(screen, &snapshot, capture_form(OsStr::new(name)));
    window.preview_layout(
        name == "home-expanded" || compact,
        if compact { 200 } else { 100 },
    );
    if let Some((uuid, request)) = refresh {
        window.preview_subscription_refresh(&uuid, request);
    }
    prepare_interaction(&mut window, context, name);
    window
}

fn prepare_interaction(window: &mut BlazerView, context: &egui::Context, name: &str) {
    if name == "home-probe-pending" {
        window.preview_profile_probe("preview-1", RequestId(1));
    }
    if name == "excluded-routes-edit" {
        window.preview_cidr();
    }
    if selector(name).is_some() {
        context.data_mut(|data| data.insert_temp(selector_capture_id(), "connection-mode"));
    }
}

fn subscription_refresh(snapshot: &mut ClientSnapshot, name: &str) -> Option<(String, RequestId)> {
    let refresh = match Some(name) {
        Some("subscription-refreshing") => Some((true, None)),
        Some("subscription-refresh-success") => Some((false, None)),
        Some("subscription-refresh-error" | "subscription-notification") => {
            Some((false, Some(ClientError::Network)))
        }
        _ => None,
    };
    refresh.map(|(busy, error)| {
        let request = RequestId(1);
        snapshot.busy = busy;
        snapshot.completed_request = (!busy).then_some(request);
        snapshot.last_error = error;
        snapshot.subscriptions[0].last_error = error;
        (snapshot.subscriptions[0].subscription_uuid.clone(), request)
    })
}

const CATALOG_SCREENS: &[&str] = &[
    "home-sample",
    "home-expanded",
    "home-probe-idle",
    "home-probe-pending",
    "home-probe-result",
    "home-mobile",
    "home-tablet",
    "edit-subscription",
    "add",
    "add-config",
    "add-json",
    "add-qr",
    "server-editor",
    "mode-picker",
    "mode-hover",
    "import-picker",
    "subscription-notification",
    "subscription-refreshing",
    "subscription-refresh-success",
    "subscription-refresh-error",
];

fn sample_snapshot(name: &str) -> ClientSnapshot {
    match name {
        name if CATALOG_SCREENS.contains(&name) => sample_catalog(),
        "home-connected" => sample_connection(ConnectionStatus::Connected),
        "home-connecting" => sample_connection(ConnectionStatus::Connecting),
        "inbounds" => sample_catalog(),
        "subscription-sample" => sample_provider_settings(),
        "logs-sample" => sample_logs(),
        "anti-dpi" | "anti-dpi-editor" => sample_anti_dpi(),
        "routing" | "routing-editor" | "subscription-routing" => sample_routing(),
        _ => ClientSnapshot {
            busy: false,
            ..Default::default()
        },
    }
}

struct CaptureSession(ClientSnapshot);

impl ClientSession for CaptureSession {
    fn snapshot(&self) -> ClientSnapshot {
        self.0.clone()
    }

    fn send(&self, _command: ClientCommand) -> Result<RequestId, SubmitError> {
        Err(SubmitError::Stopped)
    }

    fn shutdown(&mut self) -> Result<(), ClientError> {
        Ok(())
    }
}

fn capture_screen(name: &str) -> io::Result<Screen> {
    match name {
        name if CATALOG_SCREENS.contains(&name) => Ok(Screen::Home),
        "home" | "subscriptions" | "profiles" | "home-connected" | "home-connecting" => {
            Ok(Screen::Home)
        }
        "statistics" => Ok(Screen::Statistics),
        _ => settings_screen(name).map(Screen::Settings).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "unknown screenshot screen")
        }),
    }
}

fn settings_screen(name: &str) -> Option<SettingsPage> {
    use SettingsPage::*;
    Some(match name {
        "routing" => Routing,
        "anti-dpi" => AntiDpi,
        "routing-profile" | "routing-editor" | "anti-dpi-editor" => RoutingProfile,
        "subscription-routing" => SubscriptionRouting,
        "logs" | "logs-sample" => Logs,
        "settings" | "settings-tablet" | "general" | "interface" => Index,
        "advanced" | "vpn" | "network" => Advanced,
        "inbounds" => Inbounds,
        "excluded-routes" | "excluded-routes-edit" => ExcludedRoutes,
        _ => return preferences_screen(name),
    })
}

fn preferences_screen(name: &str) -> Option<SettingsPage> {
    use SettingsPage::*;
    Some(match name {
        "url-schemes" => UrlSchemes,
        "per-app-proxy" => PerAppProxy,
        "subscription-settings" => Subscriptions,
        "subscription-sample" => Subscription,
        "ping" => Ping,
        "telemetry" => Telemetry,
        "about" => About,
        _ => return None,
    })
}

fn capture_form(screen: &OsStr) -> Option<ConfigurationPreview> {
    let kind = match screen.to_str()? {
        "add" | "import-picker" => ConfigurationKind::Subscription,
        "add-config" | "add-json" => ConfigurationKind::Configuration,
        "add-qr" => ConfigurationKind::Qr,
        "edit-subscription" => return Some(ConfigurationPreview::EditSubscription),
        "server-editor" => return Some(ConfigurationPreview::EditProfile),
        _ => return None,
    };
    Some(ConfigurationPreview::Add(kind))
}

fn sample_anti_dpi() -> ClientSnapshot {
    let mut snapshot = sample_routing();
    let catalog = &mut snapshot.routing.catalog;
    let profile = &mut catalog.profiles[0];
    profile.input = client_ui::basic_anti_dpi_profile("Базовый".into());
    catalog.options.local_profile = Some(profile.uuid.clone());
    catalog.options.enabled = true;
    snapshot
}

#[path = "capture/samples.rs"]
mod samples;
use samples::*;
pub(super) use samples::{sample_catalog, sample_log_events};

type CaptureRequest = (PathBuf, SyncSender<image::ImageResult<()>>);

impl CaptureApp {
    fn new(window: BlazerView, request: CaptureRequest, selector: Option<bool>) -> Self {
        Self {
            window,
            request: Some(request),
            deadline: Instant::now() + Duration::from_secs(8),
            warmup_frames: if selector.is_some() { 8 } else { 2 },
            selector_click: selector.map(|_| 0),
            open_selector: selector.unwrap_or(false),
        }
    }

    fn request_capture(&mut self, ui: &egui::Ui) {
        if let Some((path, sender)) = self.request.take() {
            let context = ui.ctx().clone();
            context.request_repaint_after(self.deadline.saturating_duration_since(Instant::now()));
            ui.ctx().request_screenshot(move |image| {
                let _ = sender.send(write_png(&path, &image));
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            });
        }
    }
}

fn selector_position(context: &egui::Context) -> Option<egui::Pos2> {
    context.data(|data| data.get_temp(selector_capture_id().with("position")))
}

struct CaptureApp {
    window: BlazerView,
    request: Option<CaptureRequest>,
    deadline: Instant,
    warmup_frames: usize,
    selector_click: Option<u8>,
    open_selector: bool,
}

impl eframe::App for CaptureApp {
    fn raw_input_hook(&mut self, context: &egui::Context, input: &mut egui::RawInput) {
        if self.warmup_frames > 4 {
            return;
        }
        let Some(phase) = self.selector_click else {
            return;
        };
        let Some(pos) = selector_position(context) else {
            return;
        };
        input.events.push(egui::Event::PointerMoved(pos));
        if phase != 0 {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: phase == 1,
                modifiers: egui::Modifiers::NONE,
            });
        }
        self.selector_click = (self.open_selector && phase < 2).then_some(phase + 1);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.window.ui(ui);
        if Instant::now() >= self.deadline {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.warmup_frames > 0 {
            self.warmup_frames -= 1;
            ui.ctx().request_repaint();
            return;
        }
        if self.open_selector && !egui::Popup::is_any_open(ui.ctx()) {
            ui.ctx().request_repaint_after(Duration::from_millis(25));
            return;
        }
        self.request_capture(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.window.close();
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

fn write_png(path: &Path, pixels: &egui::ColorImage) -> image::ImageResult<()> {
    image::save_buffer_with_format(
        path,
        pixels.as_raw(),
        pixels.width() as u32,
        pixels.height() as u32,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
}
