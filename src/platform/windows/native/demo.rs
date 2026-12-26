//! Local, in-memory session for checking the desktop screens.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;
use vpn_presentation::Controller;
use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::session::{
    ClientCommand, ClientError, ClientEvent, ClientEventKind, ClientSession, ClientSnapshot,
    ConnectionMode, ConnectionStatus, ProfileLatency, ProfileSummary, ProviderSubscriptionSummary,
    RequestId, Secret, SubmitError, SubscriptionSummary,
};

use super::{
    capture::{sample_catalog, sample_log_events},
    native_options,
};
use blazer::{NativeView, ui_host};
use client_ui::{AppBuildChannel, AppUpdateStatus, AppUpdates, BlazerView, UiHost, UpdateRelease};

pub fn run_demo(updates: bool) -> eframe::Result {
    let title = if updates {
        Key::DemoUpdateAppName
    } else {
        Key::DemoAppName
    };
    eframe::run_native(
        localization::text(Locale::Russian, title),
        native_options(),
        Box::new(move |creation| {
            blazer::set_taskbar_icon(creation);
            let window = demo_window(&creation.egui_ctx, updates);
            Ok(Box::new(NativeView::new(window, false)))
        }),
    )
}

fn demo_window(context: &egui::Context, updates: bool) -> BlazerView {
    let snapshot = demo_snapshot();
    let mut host = ui_host();
    if updates {
        host.app_updates = Some(update_controls(context));
    }
    let mut window = sample_window(context, snapshot, host);
    if updates {
        window.enable_update_demo();
    } else {
        window.enable_demo();
    }
    window
}

fn demo_snapshot() -> ClientSnapshot {
    let events = sample_log_events();
    ClientSnapshot {
        diagnostics: vpn_presentation::session::DiagnosticSummary {
            buffered: events.len(),
            dropped: 0,
        },
        diagnostic_events: events,
        ..sample_catalog()
    }
}

fn sample_window(context: &egui::Context, snapshot: ClientSnapshot, host: UiHost) -> BlazerView {
    let dirty = Arc::new(AtomicBool::new(false));
    let session = DemoSession {
        snapshot: Arc::new(Mutex::new(snapshot)),
        dirty: Arc::clone(&dirty),
        context: context.clone(),
    };
    BlazerView::new(context, Controller::new(session, dirty), host)
}

#[derive(Default)]
struct DemoUpdate {
    status: AppUpdateStatus,
    pending: Option<DemoUpdateTransition>,
}

struct DemoUpdateTransition {
    started: Instant,
    duration: Duration,
    next: AppUpdateStatus,
}

impl DemoUpdate {
    fn status(&mut self, context: &egui::Context) -> AppUpdateStatus {
        if let Some(transition) = &self.pending {
            let elapsed = transition.started.elapsed();
            if elapsed >= transition.duration {
                self.status = transition.next.clone();
                self.pending = None;
            } else if let AppUpdateStatus::Downloading { fraction, .. } = &mut self.status {
                *fraction = elapsed.as_secs_f32() / transition.duration.as_secs_f32();
                context.request_repaint_after(Duration::from_millis(16));
            } else {
                context.request_repaint_after(transition.duration - elapsed);
            }
        }
        self.status.clone()
    }
}

fn update_controls(context: &egui::Context) -> AppUpdates {
    let release = demo_release();
    let state = Arc::new(Mutex::new(DemoUpdate::default()));
    let action = |status, next, delay| demo_action(&state, context, status, next, delay);
    let available = AppUpdateStatus::Available {
        release: release.clone(),
    };
    let check = action(AppUpdateStatus::Checking, available, 650);
    let progress = download_status(&release);
    let ready = AppUpdateStatus::Ready { release };
    let download = action(progress, ready, 2400);
    let install = action(AppUpdateStatus::Installing, AppUpdateStatus::Current, 1100);
    let context = context.clone();
    AppUpdates {
        build_channel: AppBuildChannel::Nightly { revision: 100 },
        check,
        download: Some(download),
        install,
        status: Arc::new(move || state.lock().expect("demo update").status(&context)),
    }
}

fn demo_release() -> UpdateRelease {
    UpdateRelease {
        version: "Nightly 0.2.101".to_owned(),
        release_url: "https://github.com/KobaProduction/Blazer/releases/tag/nightly".to_owned(),
        notes: Arc::from(
            "## Обновления приложения\n\n\
            Пример описания выпуска для интерактивного демо.\n\n\
            - Прогресс загрузки виден в процентах.\n\
            - Описание выпуска доступно во время загрузки и перед установкой.\n\n\
            ## Интерфейс\n\n\
            - Кнопки скачивания и установки занимают всю ширину блока.\n\
            - Разметка подстраивается под ширину окна.",
        ),
    }
}

fn download_status(release: &UpdateRelease) -> AppUpdateStatus {
    AppUpdateStatus::Downloading {
        release: release.clone(),
        fraction: 0.0,
    }
}

fn demo_action(
    state: &Arc<Mutex<DemoUpdate>>,
    context: &egui::Context,
    status: AppUpdateStatus,
    next: AppUpdateStatus,
    delay_ms: u64,
) -> Arc<dyn Fn() + Send + Sync> {
    let state = Arc::clone(state);
    let context = context.clone();
    Arc::new(move || {
        let mut state = state.lock().expect("demo update");
        if state.pending.is_none() {
            state.status = status.clone();
            state.pending = Some(DemoUpdateTransition {
                started: Instant::now(),
                duration: Duration::from_millis(delay_ms),
                next: next.clone(),
            });
        }
        context.request_repaint();
    })
}

struct DemoSession {
    snapshot: Arc<Mutex<ClientSnapshot>>,
    dirty: Arc<AtomicBool>,
    context: egui::Context,
}

impl ClientSession for DemoSession {
    fn snapshot(&self) -> ClientSnapshot {
        self.snapshot.lock().expect("demo snapshot").clone()
    }

    fn send(&self, command: ClientCommand) -> Result<RequestId, SubmitError> {
        let mut snapshot = self.snapshot.lock().map_err(|_| SubmitError::Stopped)?;
        if snapshot.busy {
            return Err(SubmitError::Busy);
        }
        let request = RequestId(snapshot.revision + 1);
        if matches!(command, ClientCommand::RefreshSubscription { .. }) {
            self.schedule_refresh(request, command)?;
            snapshot.busy = true;
            snapshot.last_error = None;
        } else {
            complete(&mut snapshot, request, command);
        }
        snapshot.revision = request.0;
        drop(snapshot);
        self.dirty.store(true, Ordering::Release);
        self.context.request_repaint();
        Ok(request)
    }

    fn shutdown(&mut self) -> Result<(), ClientError> {
        Ok(())
    }
}

impl DemoSession {
    fn schedule_refresh(
        &self,
        request: RequestId,
        command: ClientCommand,
    ) -> Result<(), SubmitError> {
        let state = Arc::clone(&self.snapshot);
        let dirty = Arc::clone(&self.dirty);
        let context = self.context.clone();
        std::thread::Builder::new()
            .name("desktop-demo-action".to_owned())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(850));
                if let Ok(mut state) = state.lock() {
                    complete(&mut state, request, command);
                    state.busy = false;
                }
                dirty.store(true, Ordering::Release);
                context.request_repaint();
            })
            .map_err(|_| SubmitError::Stopped)?;
        Ok(())
    }
}

fn complete(snapshot: &mut ClientSnapshot, request: RequestId, command: ClientCommand) {
    let event = commands::completion_event(&command);
    let error = apply(snapshot, request, command).err();
    snapshot.last_error = error;
    snapshot.completed_request = Some(request);
    if let Some(kind) = error.map(ClientEventKind::Failed).or(event) {
        let sequence = snapshot
            .diagnostic_events
            .last()
            .map_or(1, |event| event.sequence + 1);
        snapshot
            .diagnostic_events
            .push(ClientEvent { sequence, kind });
        snapshot.diagnostics.buffered = snapshot.diagnostic_events.len();
    }
}

#[path = "demo/commands.rs"]
mod commands;
use commands::apply;

#[path = "demo/profiles.rs"]
mod profiles;
use profiles::*;
#[cfg(test)]
#[path = "demo/tests.rs"]
mod tests;
