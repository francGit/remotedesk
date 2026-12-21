//! Android as the controlled side: the Kotlin code (NativeBridge.kt) captures
//! the screen with MediaProjection, encodes it with the phone's H.264 encoder,
//! and replays input through an accessibility service.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use anyhow::{anyhow, Result};
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JValue};
use jni::sys::{jboolean, jint, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use tokio::sync::mpsc;

use crate::proto::{Input, MouseButton, Quality, FLAG_KEY, FRAME_HEADER};

struct Bridge {
    vm: JavaVM,
    class: GlobalRef,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();
/// Where encoded frames go while a viewer is connected.
static FRAMES: Mutex<Option<mpsc::Sender<Vec<u8>>>> = Mutex::new(None);

#[no_mangle]
pub extern "system" fn Java_com_franedv_remotedesk_NativeBridge_nativeInit(env: JNIEnv, class: JClass) {
    if BRIDGE.get().is_some() {
        return;
    }
    if let (Ok(vm), Ok(class)) = (env.get_java_vm(), env.new_global_ref(class)) {
        let _ = BRIDGE.set(Bridge { vm, class });
    }
}

#[no_mangle]
pub extern "system" fn Java_com_franedv_remotedesk_NativeBridge_onFrame(env: JNIEnv, _class: JClass, data: JByteArray, key: jboolean, width: jint, height: jint) -> jboolean {
    let Some(tx) = FRAMES.lock().unwrap().clone() else { return JNI_FALSE };
    let Ok(data) = env.convert_byte_array(&data) else { return JNI_FALSE };
    let mut frame = Vec::with_capacity(FRAME_HEADER + data.len());
    frame.push(if key == JNI_TRUE { FLAG_KEY } else { 0 });
    frame.extend_from_slice(&(width as u16).to_le_bytes());
    frame.extend_from_slice(&(height as u16).to_le_bytes());
    frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
    frame.extend_from_slice(&data);
    // Blocking here paces the encoder to the network, like the desktop side.
    if tx.blocking_send(frame).is_ok() { JNI_TRUE } else { JNI_FALSE }
}

#[no_mangle]
pub extern "system" fn Java_com_franedv_remotedesk_NativeBridge_onCaptureEnded(_env: JNIEnv, _class: JClass) {
    FRAMES.lock().unwrap().take();
}

/// Runs `f` with a JNI env and the NativeBridge class; clears Java exceptions.
fn with_env<R>(f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<R>) -> Option<R> {
    let b = BRIDGE.get()?;
    let mut env = b.vm.attach_current_thread_permanently().ok()?;
    let class: &JClass = b.class.as_obj().into();
    let out = f(&mut env, class);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    out.ok()
}

fn call(name: &str, sig: &str, args: &[JValue]) -> Option<()> {
    with_env(|env, class| env.call_static_method(class, name, sig, args).map(|_| ()))
}

fn call_str(name: &str, text: &str) {
    with_env(|env, class| {
        let s = JObject::from(env.new_string(text)?);
        env.call_static_method(class, name, "(Ljava/lang/String;)V", &[JValue::Object(&s)]).map(|_| ())
    });
}

fn profile(q: Quality) -> (i32, i32, i32) {
    // Long side in pixels, bits per second, frames per second.
    match q {
        Quality::Low => (960, 600_000, 15),
        Quality::Auto => (1280, 1_500_000, 24),
        Quality::High => (1920, 4_000_000, 30),
    }
}

/// Asks the phone's user to allow sharing and returns the encoded frames.
pub fn start_capture(q: Quality) -> Result<mpsc::Receiver<Vec<u8>>> {
    let (tx, rx) = mpsc::channel(1);
    *FRAMES.lock().unwrap() = Some(tx);
    let (dim, bps, fps) = profile(q);
    call("startCapture", "(III)V", &[JValue::Int(dim), JValue::Int(bps), JValue::Int(fps)]).ok_or_else(|| anyhow!("No se pudo iniciar la captura en Android."))?;
    Ok(rx)
}

/// One viewer at a time: there is only one screen to share.
pub fn busy() -> bool {
    FRAMES.lock().unwrap().as_ref().is_some_and(|f| !f.is_closed())
}

pub fn stop_capture() {
    FRAMES.lock().unwrap().take();
    let _ = call("stopCapture", "()V", &[]);
}

pub fn set_quality(q: Quality) {
    let _ = call("setBitrate", "(I)V", &[JValue::Int(profile(q).1)]);
    request_keyframe();
}

pub fn request_keyframe() {
    let _ = call("requestKeyframe", "()V", &[]);
}

pub fn accessibility_enabled() -> bool {
    with_env(|env, class| env.call_static_method(class, "accessibilityEnabled", "()Z", &[])?.z()).unwrap_or(false)
}

/// Someone asked to connect: tell the phone's user even if the app is in the background.
pub fn notify_request(name: &str) {
    call_str("notifyRequest", name);
}

pub fn open_accessibility_settings() {
    let _ = call("openAccessibilitySettings", "()V", &[]);
}

/// Mouse-style input from the viewer, turned into touches.
#[derive(Default)]
pub struct Touch {
    pos: (f32, f32),
    down: Option<(Instant, Vec<(f32, f32)>)>,
}

impl Touch {
    pub fn input(&mut self, input: Input) {
        match input {
            Input::Move { x, y } => {
                self.pos = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
                if let Some((_, path)) = &mut self.down {
                    let last = *path.last().unwrap();
                    if (last.0 - x).abs() + (last.1 - y).abs() > 0.003 {
                        path.push(self.pos);
                    }
                }
            }
            Input::Button { button: MouseButton::Left, down: true } => self.down = Some((Instant::now(), vec![self.pos])),
            Input::Button { button: MouseButton::Left, down: false } => {
                let Some((at, path)) = self.down.take() else { return };
                let held = at.elapsed().as_millis() as i32;
                let duration = if path.len() == 1 {
                    // A tap, or a long press when held.
                    if held > 500 { 650 } else { 50 }
                } else {
                    held.clamp(120, 4000)
                };
                let points: Vec<f32> = path.iter().flat_map(|p| [p.0, p.1]).collect();
                gesture(&points, duration);
            }
            // Right click goes back, the middle button goes home.
            Input::Button { button: MouseButton::Right, down: true } => key("AndroidBack"),
            Input::Button { button: MouseButton::Middle, down: true } => key("AndroidHome"),
            Input::Button { .. } => {}
            Input::Scroll { dx, dy } => {
                let _ = call("scroll", "(FFII)V", &[JValue::Float(self.pos.0), JValue::Float(self.pos.1), JValue::Int(dx), JValue::Int(dy)]);
            }
            Input::Key { key: k, down: true } => key(&k),
            Input::Key { .. } => {}
            Input::Text { text } => call_str("typeText", &text),
            Input::Quality { .. } | Input::Monitor { .. } | Input::Keyframe | Input::View { .. } => {}
        }
    }
}

fn gesture(points: &[f32], duration: i32) {
    with_env(|env, class| {
        let arr = env.new_float_array(points.len() as i32)?;
        env.set_float_array_region(&arr, 0, points)?;
        let arr = JObject::from(arr);
        env.call_static_method(class, "gesture", "([FI)V", &[JValue::Object(&arr), JValue::Int(duration)]).map(|_| ())
    });
}

fn key(name: &str) {
    call_str("key", name);
}
