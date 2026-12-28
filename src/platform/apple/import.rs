//! The native picker owns the system sheet. A single reply belongs to the draft
//! that requested it, even when the user has since closed the import dialog.
use std::sync::{Arc, Mutex, OnceLock, mpsc};

use client_ui::UiHost;
use eframe::egui;
use safer_ffi::prelude::*;
use vpn_presentation::import::{MAX_TEXT_BYTES, payload};
use vpn_presentation::localization::Key;

type Reply = Result<Option<String>, Key>;
type Dispatch = extern "C" fn(u8, *const u8, usize);

static DISPATCH: OnceLock<Dispatch> = OnceLock::new();
static PENDING: Mutex<Option<mpsc::Sender<Reply>>> = Mutex::new(None);
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub fn host(context: &egui::Context, os: &str) -> UiHost {
    let _ = CONTEXT.set(context.clone());
    #[cfg(target_os = "ios")]
    context.add_plugin(crate::input::MobileInput::default());
    UiHost {
        device_info: Some(format!("{os} ({})", std::env::consts::ARCH)),
        pick_configuration: Some(Arc::new(configuration)),
        native_qr_picker: Some(Arc::new(|title, reply| request(b'q', title, reply))),
        #[cfg(target_os = "ios")]
        scan_qr_camera: Some(Arc::new(|title, _, _, reply| request(b'c', title, reply))),
        ..UiHost::default()
    }
}

fn configuration(title: &str) -> Reply {
    let (send, receive) = mpsc::channel();
    if !request(b'f', title, send) {
        return Err(Key::ImportUnreadableConfiguration);
    }
    receive
        .recv()
        .unwrap_or(Err(Key::ImportUnreadableConfiguration))
}

fn request(kind: u8, title: &str, reply: mpsc::Sender<Reply>) -> bool {
    let Ok(mut pending) = PENDING.lock() else {
        return false;
    };
    if pending.is_some() || DISPATCH.get().is_none() {
        return false;
    }
    *pending = Some(reply);
    drop(pending);
    dispatch(kind, title);
    true
}

pub fn dispatch(kind: u8, text: &str) {
    if let Some(send) = DISPATCH.get() {
        send(kind, text.as_ptr(), text.len());
    }
}

#[ffi_export]
pub fn blazer_install_import(send: Dispatch) {
    let _ = DISPATCH.set(send);
}

#[ffi_export]
pub fn blazer_import_reply(status: u8, bytes: c_slice::Ref<'_, u8>) {
    if let Ok(mut pending) = PENDING.lock()
        && let Some(reply) = pending.take()
    {
        let _ = reply.send(decode(status, bytes.as_ref()));
    }
    repaint();
}

pub fn repaint() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

fn decode(status: u8, bytes: &[u8]) -> Reply {
    match status {
        b'-' => Ok(None),
        b'+' if bytes.len() <= MAX_TEXT_BYTES => {
            let text =
                std::str::from_utf8(bytes).map_err(|_| Key::ImportUnreadableConfiguration)?;
            if payload(text).is_empty() {
                return Err(Key::ImportUnreadableConfiguration);
            }
            Ok(Some(text.to_owned()))
        }
        b'+' => Err(Key::ImportFileTooLarge),
        b'c' => Err(Key::QrCameraUnavailable),
        b'm' => Err(Key::QrMultiple),
        b'n' => Err(Key::QrMissing),
        b'q' => Err(Key::QrUnreadableImage),
        _ => Err(Key::ImportUnreadableConfiguration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_rejects_malformed_and_oversized_input_and_preserves_cancellation() {
        assert_eq!(decode(b'-', b""), Ok(None));
        assert_eq!(decode(b'+', b"test"), Ok(Some("test".into())));
        assert_eq!(decode(b'+', b" "), Err(Key::ImportUnreadableConfiguration));
        assert_eq!(
            decode(b'+', &[0xff]),
            Err(Key::ImportUnreadableConfiguration)
        );
        assert_eq!(
            decode(b'+', &vec![0; MAX_TEXT_BYTES + 1]),
            Err(Key::ImportFileTooLarge)
        );
        assert_eq!(decode(b'm', b""), Err(Key::QrMultiple));
    }
}
