//! Desktop image picker and clipboard input. Payloads are kept in memory.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};

use vpn_image_import::{Error, MAX_IMAGE_BYTES};
use vpn_presentation::import::payload;
use vpn_presentation::localization::Key;

use super::host::{CaptureQrImage, ImportResult, PickImportFile};

const SCREEN_CAPTURE_ID: &str = "qr-screen-capture";

pub(super) fn screen_capture_in_progress(context: &egui::Context) -> bool {
    context
        .data(|data| data.get_temp::<Weak<()>>(egui::Id::unique(SCREEN_CAPTURE_ID)))
        .and_then(|capture| capture.upgrade())
        .is_some()
}

#[derive(Default)]
pub(super) struct ImportSource {
    clipboard: Option<Instant>,
    image: Option<mpsc::Receiver<ImportResult>>,
    worker_error: Option<Key>,
    pub confirm_image: bool,
    pub screenshot_help: bool,
    pub error: Option<Key>,
}

impl ImportSource {
    pub fn busy(&self) -> bool {
        self.clipboard.is_some() || self.image.is_some()
    }

    pub fn paste(&mut self, ctx: &egui::Context) {
        self.error = None;
        self.clipboard = Some(Instant::now() + Duration::from_millis(800));
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    pub fn pick_file(
        &mut self,
        ctx: &egui::Context,
        title: &'static str,
        error: Key,
        pick: PickImportFile,
    ) {
        self.read_async(ctx, error, move || pick(title));
    }

    pub fn start_native_qr(
        &mut self,
        error: Key,
        start: impl FnOnce(mpsc::Sender<ImportResult>) -> bool,
    ) {
        let (send, receive) = mpsc::channel();
        if start(send) {
            self.error = None;
            self.image = Some(receive);
            self.worker_error = Some(error);
            self.confirm_image = true;
        } else {
            self.error = Some(error);
        }
    }

    pub fn open_file(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.read_image(ctx, move || read_file(path).map(Some));
    }

    pub fn capture_screen(&mut self, ctx: &egui::Context, capture: CaptureQrImage) {
        let in_progress = Arc::new(());
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::unique(SCREEN_CAPTURE_ID),
                Arc::downgrade(&in_progress),
            );
        });
        let window = ctx.clone();
        self.read_image(ctx, move || {
            let _in_progress = in_progress;
            std::thread::sleep(Duration::from_millis(300));
            let shot = capture();
            window.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            window.request_repaint();
            shot
        });
        if self.image.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
    }

    pub fn poll(&mut self, ctx: &egui::Context, image_only: bool) -> Option<String> {
        let result = if self.image.is_some() {
            self.poll_image()
        } else {
            self.poll_clipboard(ctx, image_only)
        };
        match result {
            Some(Ok(text)) => text,
            Some(Err(error)) => {
                self.error = Some(error);
                None
            }
            None => None,
        }
    }

    fn poll_image(&mut self) -> Option<ImportResult> {
        use mpsc::TryRecvError;
        let result = match self.image.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err(self.worker_error.unwrap_or(Key::QrUnreadableImage))
            }
        };
        self.image = None;
        Some(result)
    }

    fn poll_clipboard(&mut self, ctx: &egui::Context, image_only: bool) -> Option<ImportResult> {
        let paste = ctx.input_mut(|input| {
            let index = input.events.iter().position(|event| {
                matches!(event, egui::Event::Paste(_) | egui::Event::PasteImage(_))
            })?;
            Some(input.events.remove(index))
        });
        if let Some(event) = paste {
            self.clipboard = None;
            return self.handle_paste(ctx, image_only, event);
        }
        if Instant::now() >= self.clipboard? {
            self.clipboard = None;
            return Some(Err(if image_only {
                Key::QrNeedImage
            } else {
                Key::ClipboardEmpty
            }));
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        None
    }

    fn handle_paste(
        &mut self,
        ctx: &egui::Context,
        image_only: bool,
        event: egui::Event,
    ) -> Option<ImportResult> {
        match event {
            egui::Event::PasteImage(image) => {
                self.read_image(ctx, move || read_screenshot(&image).map(Some));
                None
            }
            egui::Event::Paste(_) if image_only => Some(Err(Key::QrNeedImage)),
            egui::Event::Paste(input) => Some(clipboard_text(input).map(Some)),
            _ => None,
        }
    }

    fn read_image(
        &mut self,
        ctx: &egui::Context,
        operation: impl FnOnce() -> ImportResult + Send + 'static,
    ) {
        self.read_async(ctx, Key::QrUnreadableImage, operation);
    }

    fn read_async(
        &mut self,
        ctx: &egui::Context,
        error: Key,
        operation: impl FnOnce() -> ImportResult + Send + 'static,
    ) {
        self.error = None;
        let (send, receive) = mpsc::channel();
        self.confirm_image = false;
        let ctx = ctx.clone();
        match std::thread::Builder::new()
            .name("read-import".to_owned())
            .spawn(move || {
                let _ = send.send(operation());
                ctx.request_repaint();
            }) {
            Ok(_) => {
                self.image = Some(receive);
                self.worker_error = Some(error);
            }
            Err(_) => self.error = Some(error),
        }
    }
}

fn clipboard_text(text: String) -> Result<String, Key> {
    if text.len() > vpn_presentation::import::MAX_TEXT_BYTES {
        return Err(Key::ClipboardTextTooLarge);
    }
    if payload(&text).is_empty() {
        return Err(Key::ClipboardEmpty);
    }
    Ok(text)
}

pub fn read_file(path: PathBuf) -> Result<String, Key> {
    let file = File::open(path).map_err(|_| Key::QrUnreadableImage)?;
    let mut data = Vec::new();
    file.take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| Key::QrUnreadableImage)?;
    vpn_image_import::image(&data).map_err(Error::key)
}

fn read_screenshot(image: &egui::ColorImage) -> Result<String, Key> {
    vpn_image_import::check_dimensions(image.size[0], image.size[1]).map_err(Error::key)?;
    let gray: Vec<u8> = image
        .pixels
        .iter()
        .map(|pixel| {
            let [red, green, blue, _] = pixel.to_array().map(u16::from);
            ((77 * red + 150 * green + 29 * blue) / 256) as u8
        })
        .collect();
    vpn_image_import::gray(image.size[0], image.size[1], &gray).map_err(Error::key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start_picker(source: &mut ImportSource) -> mpsc::Sender<ImportResult> {
        let mut sender = None;
        source.start_native_qr(Key::QrUnreadableImage, |send| {
            sender = Some(send);
            true
        });
        assert!(source.busy());
        sender.unwrap()
    }

    #[test]
    fn native_picker_distinguishes_cancel_from_failure() {
        let mut source = ImportSource::default();
        let context = egui::Context::default();
        start_picker(&mut source).send(Ok(None)).unwrap();
        assert!(source.poll(&context, true).is_none());
        assert!(!source.busy());
        assert!(source.error.is_none());

        start_picker(&mut source)
            .send(Err(Key::QrUnreadableImage))
            .unwrap();
        assert!(source.poll(&context, true).is_none());
        assert!(!source.busy());
        assert_eq!(source.error, Some(Key::QrUnreadableImage));
    }

    #[test]
    fn native_result_belongs_to_the_draft_that_started_it() {
        let mut source = ImportSource::default();
        let old_picker = start_picker(&mut source);
        source = ImportSource::default();
        let current_picker = start_picker(&mut source);
        let context = egui::Context::default();

        assert!(old_picker.send(Ok(Some("old".into()))).is_err());
        assert!(source.poll(&context, true).is_none());
        assert!(source.busy());
        current_picker.send(Ok(Some("current".into()))).unwrap();
        assert_eq!(source.poll(&context, true).as_deref(), Some("current"));
        assert!(source.confirm_image);
    }

    #[test]
    fn handoff_capture_gate_tracks_the_qr_screenshot_worker() {
        let context = egui::Context::default();
        let mut source = ImportSource::default();
        let (release, proceed) = mpsc::channel();
        let proceed = std::sync::Mutex::new(proceed);
        source.capture_screen(
            &context,
            Arc::new(move || {
                proceed.lock().unwrap().recv().unwrap();
                Ok(None)
            }),
        );
        assert!(screen_capture_in_progress(&context));
        release.send(()).unwrap();
        source
            .image
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert!(!screen_capture_in_progress(&context));
    }
}
