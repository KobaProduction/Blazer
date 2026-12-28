//! Winit handles touch, keyboard text and the hardware safe area. UIKit
//! supplies keyboard occlusion and clipboard access on explicit user action.
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui::{self, OutputCommand, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use safer_ffi::prelude::*;
use std::ffi::c_void;
use std::sync::OnceLock;
use vpn_presentation::import::MAX_TEXT_BYTES;

use crate::import::{dispatch, repaint};

type Attach = extern "C" fn(*mut c_void);
static ATTACH: OnceLock<Attach> = OnceLock::new();
static LINK: Mutex<Option<String>> = Mutex::new(None);

#[ffi_export]
pub fn blazer_install_window(attach: Attach) {
    let _ = ATTACH.set(attach);
}

pub fn attach_window(creation: &eframe::CreationContext<'_>) -> std::io::Result<()> {
    let window = creation.window_handle().map_err(std::io::Error::other)?;
    let RawWindowHandle::UiKit(handle) = window.as_raw() else {
        return Err(std::io::Error::other("UIKit window unavailable"));
    };
    let attach = ATTACH
        .get()
        .ok_or_else(|| std::io::Error::other("UIKit bridge unavailable"))?;
    attach(handle.ui_view.as_ptr());
    Ok(())
}

#[ffi_export]
pub fn blazer_open_url(bytes: c_slice::Ref<'_, u8>) {
    if let Ok(url) = std::str::from_utf8(bytes.as_ref())
        && let Some(input) = vpn_presentation::import::import_link(url)
        && let Ok(mut link) = LINK.lock()
    {
        *link = Some(input.into_owned());
    }
    repaint();
}

pub fn prefill(view: &mut client_ui::BlazerView, ctx: &egui::Context) {
    if view.can_prefill_import(ctx)
        && let Ok(mut link) = LINK.lock()
        && let Some(input) = link.take()
    {
        view.prefill_import(input);
    }
}

static KEYBOARD: AtomicU32 = AtomicU32::new(0);
static PASTE: Mutex<Option<egui::Event>> = Mutex::new(None);

#[derive(Default)]
pub struct MobileInput {
    system: egui::SafeAreaInsets,
}

impl egui::Plugin for MobileInput {
    fn debug_name(&self) -> &'static str {
        "Blazer UIKit"
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let height = f32::from_bits(KEYBOARD.load(Ordering::Acquire)) / ctx.zoom_factor();
        if let Some(insets) = input.safe_area_insets {
            self.system = insets;
        }
        let mut insets = self.system;
        insets.0.bottom = insets.0.bottom.max(height);
        input.safe_area_insets = Some(insets);
        if let Ok(mut paste) = PASTE.lock()
            && let Some(event) = paste.take()
        {
            input.events.push(event);
        }
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        for viewport in output.viewport_output.values_mut() {
            viewport.commands.retain(|command| {
                if matches!(command, ViewportCommand::RequestPaste) {
                    dispatch(b'p', "");
                    return false;
                }
                true
            });
        }
        output.platform_output.commands.retain(|command| {
            if let OutputCommand::CopyText(text) = command {
                dispatch(b'w', text);
                return false;
            }
            true
        });
    }
}

#[ffi_export]
pub fn blazer_keyboard_height(height: f32) {
    KEYBOARD.store(height.to_bits(), Ordering::Release);
    repaint();
}

#[ffi_export]
pub fn blazer_paste_text(bytes: c_slice::Ref<'_, u8>) {
    if bytes.len() <= MAX_TEXT_BYTES
        && let Ok(text) = std::str::from_utf8(bytes.as_ref())
        && let Ok(mut paste) = PASTE.lock()
    {
        *paste = Some(egui::Event::Paste(text.to_owned()));
    }
    repaint();
}

#[ffi_export]
pub fn blazer_paste_image(bytes: c_slice::Ref<'_, u8>, width: usize, height: usize) {
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || width * height > 8_000_000
        || bytes.len() != width * height * 4
    {
        return;
    }
    let image = egui::ColorImage::from_rgba_premultiplied([width, height], bytes.as_ref());
    if let Ok(mut paste) = PASTE.lock() {
        *paste = Some(egui::Event::PasteImage(image.into()));
    }
    repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Plugin;

    #[test]
    fn keyboard_occlusion_preserves_notch_and_restores_home_indicator() {
        let context = egui::Context::default();
        let mut plugin = MobileInput::default();
        let mut insets = egui::SafeAreaInsets::default();
        insets.0.top = 59.0;
        insets.0.bottom = 34.0;
        let mut input = egui::RawInput {
            safe_area_insets: Some(insets),
            ..Default::default()
        };
        for height in [0.0, 0.0, 306.0, 0.0] {
            blazer_keyboard_height(height);
            plugin.input_hook(&context, &mut input);
            let area = input.safe_area_insets.take().unwrap();
            assert_eq!(area.0.top, 59.0);
            assert_eq!(area.0.bottom, height.max(34.0));
        }
    }
}
