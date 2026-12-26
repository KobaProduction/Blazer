//! Android egui adapter. Each Activity owns a surface while the client core lives in the process.

mod input;
mod packet;
mod textures;
mod updates;

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use client_ui::{BlazerView, UiHost};
use jni::objects::{Global, JByteArray, JClass, JString, JValue};
use jni::refs::Reference;
use jni::sys::{jboolean, jfloat, jint, jlong};
use jni::{Env, JavaVM, NativeMethod, jni_sig, jni_str, native_method};
use vpn_presentation::{Controller, localization::Key};

use super::bridge::{self, AttachedClient};
use input::{InputEvent, InputQueue};

static ACTIVE_SURFACE: Mutex<Option<Arc<Surface>>> = Mutex::new(None);
static NEXT_SURFACE: AtomicI64 = AtomicI64::new(1);
static NEXT_QR_OPERATION: AtomicI64 = AtomicI64::new(1);

jni::bind_java_type! {
    Viewport => "com.kobaproduction.blazer.EguiNative$Viewport",
    methods {
        fn width() -> jint,
        fn height() -> jint,
        fn density() -> jfloat,
    },
}

jni::bind_java_type! {
    Pointer => "com.kobaproduction.blazer.EguiNative$Pointer",
    methods {
        fn id() -> jint,
        fn x() -> jfloat,
        fn y() -> jfloat,
    },
}

jni::bind_java_type! {
    KeyStroke => "com.kobaproduction.blazer.EguiNative$KeyStroke",
    methods {
        fn code() -> jint,
        fn down() -> jboolean,
        fn modifiers() -> jint,
    },
}

jni::bind_java_type! {
    QrRequest => "com.kobaproduction.blazer.EguiNative$QrRequest",
    methods {
        fn handle() -> jlong,
        fn operation() -> jlong,
    },
}

const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    static extern fn create(update_revision: jint, github_updates: jboolean) -> jlong,
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    type_map = { Viewport => "com.kobaproduction.blazer.EguiNative$Viewport" },
    name = "renderFrame",
    static extern fn render(handle: jlong, viewport: Viewport, now_nanos: jlong) -> [jbyte],
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    type_map = { Pointer => "com.kobaproduction.blazer.EguiNative$Pointer" },
    name = "pointerEvent",
    static extern fn touch(handle: jlong, action: jint, pointer: Pointer),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    static extern fn text(handle: jlong, value: JString),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    type_map = { KeyStroke => "com.kobaproduction.blazer.EguiNative$KeyStroke" },
    name = "keyEvent",
    static extern fn key(handle: jlong, stroke: KeyStroke),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    static extern fn paste(handle: jlong, value: JString),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    static extern fn ime(handle: jlong, phase: jint, value: JString),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    name = "deleteSurrounding",
    static extern fn delete_surrounding(handle: jlong, before_chars: jint, after_chars: jint),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    type_map = { QrRequest => "com.kobaproduction.blazer.EguiNative$QrRequest" },
    name = "qrResult",
    static extern fn imported_qr(request: QrRequest, status: jint, value: JString),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    name = "surfaceReset",
    static extern fn surface_reset(handle: jlong),
};
const _: NativeMethod = native_method! {
    java_type = "com.kobaproduction.blazer.EguiNative",
    static extern fn destroy(handle: jlong),
};

struct Surface {
    java: Arc<JavaUi>,
    client: AttachedClient,
    dirty: Arc<AtomicBool>,
    input: Mutex<InputQueue>,
    renderer: Mutex<Option<Renderer>>,
    update_revision: jint,
    github_updates: bool,
}

struct JavaUi {
    handle: jlong,
    vm: JavaVM,
    class: Global<JClass<'static>>,
    pending_qr: Mutex<Option<QrOperation>>,
}

type QrResult = Result<Option<String>, Key>;

struct QrOperation {
    id: jlong,
    send: mpsc::Sender<QrResult>,
    error: Key,
}

impl JavaUi {
    fn repaint(&self, delay: Duration) {
        let Ok(delay_ms) = jlong::try_from(delay.as_millis()) else {
            return;
        };
        let _ = self.vm.attach_current_thread(|env| {
            env.call_static_method(
                &*self.class,
                jni_str!("requestRender"),
                jni_sig!("(JJ)V"),
                &[JValue::Long(self.handle), JValue::Long(delay_ms)],
            )?;
            Ok::<_, jni::errors::Error>(())
        });
    }

    fn request_tunnel_start(&self) -> bool {
        self.vm
            .attach_current_thread(|env| {
                env.call_static_method(
                    &*self.class,
                    jni_str!("requestVpnConsent"),
                    jni_sig!("(J)Z"),
                    &[JValue::Long(self.handle)],
                )?
                .z()
            })
            .unwrap_or(false)
    }

    fn start_qr(
        &self,
        send: mpsc::Sender<QrResult>,
        error: Key,
        start: impl FnOnce(jlong) -> bool,
    ) -> bool {
        let id = NEXT_QR_OPERATION.fetch_add(1, Ordering::Relaxed);
        {
            let Ok(mut pending) = self.pending_qr.lock() else {
                return false;
            };
            *pending = Some(QrOperation { id, send, error });
        }
        let started = start(id);
        if !started {
            self.take_qr(id);
        }
        started
    }

    fn take_qr(&self, id: jlong) -> Option<QrOperation> {
        let mut pending = self.pending_qr.lock().ok()?;
        if pending.as_ref()?.id != id {
            return None;
        }
        pending.take()
    }

    fn pick_qr(&self, operation: jlong, title: &str) -> bool {
        self.vm
            .attach_current_thread(|env| {
                let title = env.new_string(title)?;
                env.call_static_method(
                    &*self.class,
                    jni_str!("pickQrImage"),
                    jni_sig!("(JJLjava/lang/String;)Z"),
                    &[
                        JValue::Long(self.handle),
                        JValue::Long(operation),
                        JValue::Object(title.as_ref()),
                    ],
                )?
                .z()
            })
            .unwrap_or(false)
    }

    fn scan_qr_camera(&self, operation: jlong, title: &str, hint: &str, cancel: &str) -> bool {
        self.vm
            .attach_current_thread(|env| {
                let title = env.new_string(title)?;
                let hint = env.new_string(hint)?;
                let cancel = env.new_string(cancel)?;
                env.call_static_method(
                    &*self.class,
                    jni_str!("scanQrCamera"),
                    jni_sig!("(JJLjava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z"),
                    &[
                        JValue::Long(self.handle),
                        JValue::Long(operation),
                        JValue::Object(title.as_ref()),
                        JValue::Object(hint.as_ref()),
                        JValue::Object(cancel.as_ref()),
                    ],
                )?
                .z()
            })
            .unwrap_or(false)
    }
}

impl Surface {
    fn new_renderer(&self) -> Renderer {
        let context = egui::Context::default();
        let repaint = self.java.clone();
        context.set_request_repaint_callback(move |request| repaint.repaint(request.delay));
        let host = self.ui_host();
        let controller = Controller::new(self.client.clone(), self.dirty.clone());
        let view = BlazerView::new(&context, controller, host);
        Renderer {
            context,
            view,
            input: input::InputState::default(),
            ime_owner: None,
            textures: textures::Textures::default(),
        }
    }

    fn ui_host(&self) -> UiHost {
        let tunnel = self.java.clone();
        let qr = self.java.clone();
        let camera = self.java.clone();
        UiHost {
            request_tunnel_start: Some(Arc::new(move || tunnel.request_tunnel_start())),
            native_qr_picker: Some(Arc::new(move |title, send| {
                qr.start_qr(send, Key::QrUnreadableImage, |operation| {
                    qr.pick_qr(operation, title)
                })
            })),
            scan_qr_camera: Some(Arc::new(move |title, hint, cancel, send| {
                camera.start_qr(send, Key::QrCameraUnavailable, |operation| {
                    camera.scan_qr_camera(operation, title, hint, cancel)
                })
            })),
            app_updates: updates::controls(self),
            ..UiHost::default()
        }
    }

    fn render(&self, frame: Frame) -> Option<Vec<u8>> {
        let mut state = self.renderer.lock().ok()?;
        let renderer = state.get_or_insert_with(|| self.new_renderer());
        let incoming = std::mem::take(&mut *self.input.lock().ok()?);
        renderer.render(frame, incoming)
    }
}

struct Renderer {
    context: egui::Context,
    view: BlazerView,
    input: input::InputState,
    ime_owner: Option<egui::Id>,
    textures: textures::Textures,
}

#[derive(Clone, Copy)]
struct Frame {
    size_pixels: egui::Vec2,
    density: f32,
    now_seconds: f64,
}

impl Frame {
    fn new(width: jint, height: jint, density: jfloat, now_nanos: jlong) -> Option<Self> {
        if width <= 0 || height <= 0 || !density.is_finite() || density <= 0.0 {
            return None;
        }
        Some(Self {
            size_pixels: egui::vec2(width as f32, height as f32),
            density,
            now_seconds: now_nanos as f64 * 1e-9,
        })
    }
}

impl Renderer {
    fn render(&mut self, frame: Frame, mut incoming: InputQueue) -> Option<Vec<u8>> {
        let pixels_per_point = frame.density * self.context.zoom_factor();
        let raw = self.input.take_raw(&mut incoming, frame, pixels_per_point);
        let mut output = self.context.run_ui(raw, |ui| self.view.ui(ui));
        if self.textures.prepare(&mut output.textures_delta).is_none() {
            output.textures_delta.clear();
            self.textures.request_replay();
            return None;
        }
        let keyboard = self.update_keyboard(&output);
        let packet = packet::encode(&self.context, output, frame, keyboard);
        if packet.is_none() {
            self.textures.request_replay();
        }
        packet
    }
    fn update_keyboard(&mut self, output: &egui::FullOutput) -> packet::Keyboard {
        // Resizing for the IME can clip a focused text edit for a frame.
        // Only the same editor may keep the keyboard open across that gap.
        let focused = self.context.memory(|memory| memory.focused());
        if output.platform_output.ime.is_some() {
            self.ime_owner = focused;
        } else if focused != self.ime_owner {
            self.ime_owner = None;
        }
        packet::Keyboard {
            keep_open: self.ime_owner.is_some(),
            paste: self.input.take_paste_request(),
        }
    }
}

fn create(
    env: &mut Env<'_>,
    class: JClass<'_>,
    update_revision: jint,
    github_updates: jboolean,
) -> jni::errors::Result<jlong> {
    let Some(client) = bridge::attach_client() else {
        return Ok(0);
    };
    let handle = NEXT_SURFACE.fetch_add(1, Ordering::Relaxed);
    let java = java_surface(env, &class, handle)?;
    let Ok(mut active) = ACTIVE_SURFACE.lock() else {
        return Ok(0);
    };
    *active = Some(Arc::new(Surface {
        java: Arc::new(java),
        client,
        dirty: Arc::new(AtomicBool::new(true)),
        input: Mutex::new(InputQueue::default()),
        renderer: Mutex::new(None),
        update_revision,
        github_updates,
    }));
    Ok(handle)
}

fn java_surface(
    env: &mut Env<'_>,
    class: &JClass<'_>,
    handle: jlong,
) -> jni::errors::Result<JavaUi> {
    Ok(JavaUi {
        handle,
        vm: env.get_java_vm()?,
        class: env.new_global_ref(class)?,
        pending_qr: Mutex::new(None),
    })
}

fn current_surface(handle: jlong) -> Option<Arc<Surface>> {
    ACTIVE_SURFACE
        .lock()
        .ok()?
        .as_ref()
        .filter(|surface| surface.java.handle == handle)
        .cloned()
}

pub(super) fn wake_from_client_core() {
    let surface = ACTIVE_SURFACE.lock().ok().and_then(|active| active.clone());
    if let Some(surface) = surface {
        surface.dirty.store(true, Ordering::Release);
        surface.java.repaint(Duration::ZERO);
    }
}

fn render<'local>(
    env: &mut Env<'local>,
    _: JClass<'local>,
    handle: jlong,
    viewport: Viewport<'local>,
    now_nanos: jlong,
) -> jni::errors::Result<JByteArray<'local>> {
    let data = Frame::new(
        viewport.width(env)?,
        viewport.height(env)?,
        viewport.density(env)?,
        now_nanos,
    )
    .zip(current_surface(handle))
    .and_then(|(frame, surface)| surface.render(frame));
    data.map_or_else(
        || Ok(JByteArray::null()),
        |data| env.byte_array_from_slice(&data),
    )
}

fn surface_reset(_: &mut Env<'_>, _: JClass<'_>, handle: jlong) -> jni::errors::Result<()> {
    if let Some(surface) = current_surface(handle)
        && let Ok(mut renderer) = surface.renderer.lock()
        && let Some(renderer) = renderer.as_mut()
    {
        renderer.textures.request_replay();
    }
    Ok(())
}

fn destroy(_: &mut Env<'_>, _: JClass<'_>, handle: jlong) -> jni::errors::Result<()> {
    if let Ok(mut active) = ACTIVE_SURFACE.lock()
        && active
            .as_ref()
            .is_some_and(|surface| surface.java.handle == handle)
    {
        *active = None;
    }
    Ok(())
}

mod events;
use events::*;
