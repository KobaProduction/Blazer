//! Composition root for the eframe renderer and the client core.

use std::ffi::OsString;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

mod core_selection;
mod import_handoff;
mod runtime_pipe;
mod updates;

use client_core::{ClientCoreOptions, ClientHandle, SubscriptionRefreshMode};
use client_ui::BlazerView;
use eframe::egui;
pub(super) use import_handoff::ImportHandoff;
use import_handoff::WindowRequest;

use crate::{NativeView, native_options, ui_host};
use vpn_presentation::Controller;
use vpn_presentation::localization::{self, Key, Locale};
use vpn_presentation::model::error_key;

pub fn run_window(
    uri: Option<&str>,
    recover_proxy: impl FnOnce() -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let request = match uri {
        Some(uri) => WindowRequest::from_uri(uri).ok_or("invalid Windows import link")?,
        None => WindowRequest::Activate,
    };
    let mut options = ClientCoreOptions {
        subscription_refresh: SubscriptionRefreshMode::Automatic,
        ..ClientCoreOptions::default()
    };
    if let Some(path) = std::env::var_os("BLAZER_DATA_DIR") {
        options.data_dir = path.into();
    }
    if let Some(imports) = ImportHandoff::start(&options.data_dir, request)? {
        recover_proxy()?;
        open_window(options, imports, uri.is_some())?;
    }
    Ok(())
}

pub fn run_cli(arguments: impl Iterator<Item = OsString>) -> ExitCode {
    let mut arguments = arguments.peekable();
    if arguments.peek().is_some_and(|arg| arg == "runtime") {
        arguments.next();
        let data_dir = std::env::var_os("BLAZER_DATA_DIR")
            .map(Into::into)
            .unwrap_or_else(|| ClientCoreOptions::default().data_dir);
        return runtime_pipe::command(&data_dir, arguments);
    }
    let mut runtime = None;
    client_cli::launch(arguments, |notify| {
        let options = cli_options();
        let engine_present = options.engine_path.is_file();
        let directory = options.data_dir.clone();
        let client = ClientHandle::spawn(options)?;
        runtime = runtime_pipe::Server::start(&directory, client.runtime_control()).ok();
        client.set_notifier(notify);
        Ok((client, engine_present))
    })
}

fn cli_options() -> ClientCoreOptions {
    let mut options = ClientCoreOptions::default();
    if let Some(path) = std::env::var_os("BLAZER_DATA_DIR") {
        options.data_dir = path.into();
    }
    if let Some(path) = std::env::var_os("BLAZER_BLAZECORE_PATH") {
        options.engine_path = path.into();
    }
    options
}

fn open_window(
    client_options: ClientCoreOptions,
    imports: ImportHandoff,
    launched_with_import: bool,
) -> eframe::Result {
    let data_dir = client_options.data_dir.clone();
    let client = ClientHandle::spawn(client_options).map_err(|error| {
        let detail = localization::text(Locale::Russian, error_key(error));
        startup_error(detail, launched_with_import)
    })?;
    let _runtime = runtime_pipe::Server::start(&data_dir, client.runtime_control()).ok();
    eframe::run_native(
        localization::text(Locale::Russian, Key::AppName),
        window_options(&data_dir),
        Box::new(move |creation| {
            crate::set_taskbar_icon(creation);
            imports.attach(&creation.egui_ctx);
            let window = create_window(creation, client, data_dir);
            Ok(Box::new(
                NativeView::new(window, true)
                    .with_window_placement(creation)
                    .with_imports(imports),
            ))
        }),
    )
}

fn startup_error(detail: &str, launched_with_import: bool) -> eframe::Error {
    if launched_with_import {
        rfd::MessageDialog::new()
            .set_title(localization::text(Locale::Russian, Key::AppName))
            .set_description(detail)
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
    eframe::Error::AppCreation(std::io::Error::other(detail.to_owned()).into())
}

fn window_options(data_dir: &std::path::Path) -> eframe::NativeOptions {
    eframe::NativeOptions {
        persistence_path: Some(data_dir.join("window.ron")),
        persist_window: false,
        window_builder: Some(Box::new(crate::window_state::restore_viewport)),
        ..native_options()
    }
}

pub(super) fn restore_import_window(context: &egui::Context, screen_capture: bool) {
    let minimized = context.input(|input| {
        input.viewport().minimized == Some(true) && !input.viewport().close_requested()
    });
    if minimized && !screen_capture {
        context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    }
}

pub(super) fn apply_import(window: &mut BlazerView, ui: &egui::Ui, imports: &ImportHandoff) {
    if !imports.has_pending() || ui.input(|input| input.viewport().close_requested()) {
        return;
    }
    if !window.can_prefill_import(ui.ctx()) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(150));
        return;
    }
    let Some(request) = imports.take() else {
        return;
    };
    if let WindowRequest::Import(uri) = request {
        let Some(input) = vpn_presentation::import::import_link(&uri) else {
            return;
        };
        window.prefill_import(input.into_owned());
    }
    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
    ui.ctx().request_repaint();
}

fn create_window(
    creation: &eframe::CreationContext<'_>,
    client: ClientHandle,
    data_dir: std::path::PathBuf,
) -> BlazerView {
    let core_selection = core_selection::controls(&creation.egui_ctx, data_dir);
    let context = creation.egui_ctx.clone();
    let dirty = Arc::new(AtomicBool::new(true));
    let dirty_signal = Arc::clone(&dirty);
    client.set_notifier(Arc::new(move || {
        dirty_signal.store(true, Ordering::Release);
        context.request_repaint();
    }));
    let mut host = ui_host();
    host.app_updates = Some(updates::controls(&creation.egui_ctx));
    host.proxy_core = core_selection;
    BlazerView::new(&creation.egui_ctx, Controller::new(client, dirty), host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_logic_restores_only_an_ordinary_minimized_viewport() {
        for (minimized, capture, closing, restore) in [
            (true, false, false, true),
            (true, true, false, false),
            (true, false, true, false),
            (false, false, false, false),
        ] {
            let mut input = egui::RawInput::default();
            let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
            viewport.minimized = Some(minimized);
            if closing {
                viewport.events.push(egui::ViewportEvent::Close);
            }
            let restores_window = restores_import_window(input, capture);
            assert_eq!(
                restores_window, restore,
                "minimized={minimized}, capture={capture}, closing={closing}"
            );
        }
    }
    fn restores_import_window(input: egui::RawInput, capture: bool) -> bool {
        let context = egui::Context::default();
        let output = context.run_logic(&input, |context| restore_import_window(context, capture));
        output
            .viewport_commands
            .values()
            .flatten()
            .any(|command| matches!(command, egui::ViewportCommand::Minimized(false)))
    }
}
