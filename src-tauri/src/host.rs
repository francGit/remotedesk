//! The side being controlled (macOS and Windows).

use std::collections::{HashMap, VecDeque};
#[cfg(desktop)]
use std::sync::{atomic::Ordering, Arc};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
#[cfg(desktop)]
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use iroh::endpoint::Connection;
use rand::RngCore;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(desktop)]
use crate::capture::{self, Controls};
use crate::peer::{self, Event, Role, Session, STREAM_FILE, STREAM_VIDEO};
use crate::proto::{self, Answer, Challenge, Input, Msg, Verdict};
#[cfg(desktop)]
use crate::proto::MouseButton;
use crate::AppState;

/// Failed attempts, to slow down password guessing: per viewer, and in
/// total, because an attacker can make a new viewer ID for every try.
#[derive(Default)]
pub struct Guard {
    failures: Mutex<HashMap<[u8; 32], (u32, Instant)>>,
    recent: Mutex<VecDeque<Instant>>,
}

/// At most this many wrong passwords in GLOBAL_WINDOW, from anyone.
const GLOBAL_LIMIT: usize = 20;
const GLOBAL_WINDOW: Duration = Duration::from_secs(10 * 60);

impl Guard {
    /// Counts an attempt as failed before the password is checked, so
    /// parallel connections cannot slip past the limits; `clear` undoes it.
    fn begin(&self, id: [u8; 32]) -> Result<(), Duration> {
        let mut map = self.failures.lock().unwrap();
        let mut recent = self.recent.lock().unwrap();
        while recent.front().is_some_and(|t| t.elapsed() > GLOBAL_WINDOW) {
            recent.pop_front();
        }
        if recent.len() >= GLOBAL_LIMIT {
            return Err(GLOBAL_WINDOW.saturating_sub(recent[0].elapsed()));
        }
        let entry = map.entry(id).or_insert((0, Instant::now()));
        if entry.0 >= 3 {
            let wait = Duration::from_secs(5u64 << (entry.0 - 3).min(8));
            if let Some(left) = wait.checked_sub(entry.1.elapsed()) {
                return Err(left);
            }
        }
        entry.0 += 1;
        entry.1 = Instant::now();
        recent.push_back(Instant::now());
        Ok(())
    }

    fn clear(&self, id: &[u8; 32]) {
        self.failures.lock().unwrap().remove(id);
        self.recent.lock().unwrap().pop_back();
    }
}

fn android_busy() -> bool {
    #[cfg(target_os = "android")]
    return crate::android::busy();
    #[allow(unreachable_code)]
    false
}

/// Shows "X wants to connect" on this screen and waits for Accept or Reject.
async fn ask(app: &AppHandle, conn: &Connection, viewer: [u8; 32], name: &str) -> Verdict {
    #[derive(serde::Serialize, Clone)]
    struct Request<'a> {
        id: u64,
        name: &'a str,
        code: String,
    }
    let state = app.state::<AppState>();
    let id = state.next_session.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1_000_000;
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut slot = state.request.lock().unwrap();
        if slot.is_some() {
            return Verdict::Denied("Ese equipo está respondiendo otra solicitud. Prueba en un momento.".into());
        }
        *slot = Some((id, tx));
    }
    // Each request counts like a wrong password until accepted: limits prompt spam.
    if let Err(wait) = state.guard.begin(viewer) {
        state.request.lock().unwrap().take();
        return Verdict::Denied(format!("Demasiadas solicitudes. Espera {} s.", wait.as_secs() + 1));
    }
    let code = iroh::EndpointId::from_bytes(&viewer).map(|v| crate::shortid::format(crate::shortid::code_for(&v))).unwrap_or_default();
    let _ = app.emit("request", Request { id, name, code });
    #[cfg(desktop)]
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
    }
    #[cfg(target_os = "android")]
    crate::android::notify_request(name);
    let answer = tokio::select! {
        a = rx => a.ok(),
        _ = tokio::time::sleep(Duration::from_secs(30)) => None,
        _ = conn.closed() => None,
    };
    state.request.lock().unwrap().take_if(|(r, _)| *r == id);
    let _ = app.emit("request-closed", id);
    match answer {
        Some(true) => {
            state.guard.clear(&viewer);
            Verdict::Ok
        }
        Some(false) => Verdict::Denied("El otro equipo rechazó la conexión.".into()),
        None => Verdict::Denied("Nadie respondió en el otro equipo.".into()),
    }
}

pub async fn handle(app: AppHandle, conn: Connection) -> Result<()> {
    let state = app.state::<AppState>();
    let viewer = *conn.remote_id().as_bytes();
    let host = *state.endpoint().await.id().as_bytes();
    let (mut send, mut recv) = tokio::time::timeout(Duration::from_secs(20), conn.accept_bi()).await??;
    let mut hello = [0u8; 1];
    recv.read_exact(&mut hello).await?;
    if hello[0] != proto::HELLO {
        return Err(anyhow!("unsupported version"));
    }

    let mut nonce = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce);
    let host_name = crate::device_name();
    proto::write_msg(&mut send, &Challenge { nonce, host_name }).await?;
    let answer: Answer = tokio::time::timeout(Duration::from_secs(30), proto::read_msg(&mut recv)).await??;

    // The automatic password and, if set, the fixed one.
    let (allowed, requests, keys) = {
        let store = state.store.lock().unwrap();
        let mut keys = vec![proto::password_key(&store.config.password)];
        let fixed: Vec<u8> = (0..store.config.fixed_key.len() / 2)
            .filter_map(|i| u8::from_str_radix(store.config.fixed_key.get(i * 2..i * 2 + 2)?, 16).ok())
            .collect();
        if let Ok(fixed) = fixed.try_into() {
            keys.push(fixed);
        }
        (store.config.allow_access, store.config.allow_requests, keys)
    };
    let viewer_name = answer.viewer_name.chars().take(64).collect::<String>();
    let verdict = if !allowed {
        Verdict::Denied("El acceso remoto está desactivado en ese equipo.".into())
    } else if cfg!(target_os = "android") && android_busy() {
        Verdict::Denied("Este celular ya está compartiendo pantalla con otro equipo.".into())
    } else if answer.ask && !requests {
        Verdict::Denied("Ese equipo no acepta solicitudes: escribe su contraseña.".into())
    } else if answer.ask {
        ask(&app, &conn, viewer, &viewer_name).await
    } else if let Err(wait) = state.guard.begin(viewer) {
        Verdict::Denied(format!("Demasiados intentos. Espera {} s.", wait.as_secs() + 1))
    } else if keys.iter().any(|key| blake3::Hash::from(proto::proof(key, &nonce, &viewer, &host)) == blake3::Hash::from(answer.proof)) {
        state.guard.clear(&viewer);
        Verdict::Ok
    } else {
        tokio::time::sleep(Duration::from_secs(1)).await;
        Verdict::Denied("Contraseña incorrecta.".into())
    };
    let ok = matches!(verdict, Verdict::Ok);
    proto::write_msg(&mut send, &verdict).await?;
    if !ok {
        let _ = send.finish();
        tokio::time::sleep(Duration::from_millis(300)).await;
        return Err(anyhow!("auth refused"));
    }

    // Android: the phone's user must accept "start recording" first.
    #[cfg(target_os = "android")]
    let mut rx = crate::android::start_capture(proto::Quality::Auto)?;
    let out = peer::spawn_writer(send);
    let id = state.add_session(Session { role: Role::Host, peer_name: viewer_name.clone(), conn: conn.clone(), out: out.clone() });
    peer::emit(&app, id, Event::Started { role: Role::Host, peer: viewer_name });
    peer::spawn_path_reporter(app.clone(), id, conn.clone());
    #[cfg(desktop)]
    let clip = Arc::new(Mutex::new(String::new()));
    #[cfg(desktop)]
    peer::spawn_clipboard_sync(conn.clone(), out.clone(), clip.clone());

    #[cfg(desktop)]
    let controls = Arc::new(Controls::default());
    #[cfg(desktop)]
    controls.set_quality(proto::Quality::Auto);
    #[cfg(desktop)]
    let names = capture::monitor_names();
    // Cached so mouse moves do not enumerate displays every time.
    #[cfg(desktop)]
    let rect = Arc::new(Mutex::new(capture::monitor_rect(0).map(|r| (r.x, r.y, r.width, r.height))));
    #[cfg(desktop)]
    spawn_cursor_reporter(app.clone(), conn.clone(), out.clone(), rect.clone());
    #[cfg(desktop)]
    let _ = out.send(Msg::Screen { monitors: names.len() as u32, current: 0, name: names.first().cloned().unwrap_or_default(), touch: false, region: true });

    // Video: encoder thread → channel → one unidirectional stream.
    #[cfg(desktop)]
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(1);
    #[cfg(desktop)]
    let enc_controls = controls.clone();
    #[cfg(desktop)]
    std::thread::spawn(move || capture::run(enc_controls, tx));
    #[cfg(target_os = "android")]
    let _ = out.send(Msg::Screen { monitors: 1, current: 0, name: "Android".into(), touch: true, region: false });
    #[cfg(target_os = "android")]
    let mut touch = crate::android::Touch::default();
    let video_conn = conn.clone();
    tokio::spawn(async move {
        let Ok(mut vs) = video_conn.open_uni().await else { return };
        if vs.write_all(&[STREAM_VIDEO]).await.is_err() {
            return;
        }
        while let Some(frame) = rx.recv().await {
            if vs.write_all(&frame).await.is_err() {
                break;
            }
        }
        // Sharing refused or stopped on the phone: end the session.
        #[cfg(target_os = "android")]
        video_conn.close(0u32.into(), b"capture ended");
    });

    // Files from the viewer.
    let file_app = app.clone();
    let file_conn = conn.clone();
    tokio::spawn(async move {
        while let Ok(mut rs) = file_conn.accept_uni().await {
            let mut tag = [0u8; 1];
            if rs.read_exact(&mut tag).await.is_err() || tag[0] != STREAM_FILE {
                continue;
            }
            let app = file_app.clone();
            tokio::spawn(async move {
                if let Err(e) = peer::receive_file(app, id, rs).await {
                    tracing::warn!("file: {e}");
                }
            });
        }
    });

    // Control messages until the viewer leaves.
    let result: Result<()> = async {
        loop {
            let msg: Msg = proto::read_msg(&mut recv).await?;
            match msg {
                #[cfg(target_os = "android")]
                Msg::Input(Input::Quality { quality }) => crate::android::set_quality(quality),
                #[cfg(target_os = "android")]
                Msg::Input(Input::Keyframe) => crate::android::request_keyframe(),
                #[cfg(target_os = "android")]
                Msg::Input(input) => touch.input(input),
                #[cfg(target_os = "android")]
                Msg::Clipboard(_) => {}
                #[cfg(desktop)]
                Msg::Input(Input::Quality { quality }) => controls.set_quality(quality),
                #[cfg(desktop)]
                Msg::Input(Input::Keyframe) => controls.keyframe.store(true, Ordering::Relaxed),
                #[cfg(desktop)]
                Msg::Input(Input::View { x, y, w, h }) => controls.set_view(x, y, w, h),
                #[cfg(desktop)]
                Msg::Input(Input::Monitor { index }) => {
                    let names = capture::monitor_names();
                    let index = index.min(names.len().saturating_sub(1) as u32);
                    controls.monitor.store(index, Ordering::Relaxed);
                    controls.set_view(0.0, 0.0, 1.0, 1.0);
                    *rect.lock().unwrap() = capture::monitor_rect(index).map(|r| (r.x, r.y, r.width, r.height));
                    controls.keyframe.store(true, Ordering::Relaxed);
                    let _ = out.send(Msg::Screen { monitors: names.len() as u32, current: index, name: names.get(index as usize).cloned().unwrap_or_default(), touch: false, region: true });
                }
                #[cfg(desktop)]
                Msg::Input(input) => inject(&app, input, *rect.lock().unwrap()),
                Msg::Chat(text) => peer::emit(&app, id, Event::Chat { from_me: false, text }),
                #[cfg(desktop)]
                Msg::Clipboard(text) => peer::set_clipboard(&text, &clip),
                Msg::Screen { .. } | Msg::Cursor { .. } => {}
            }
        }
    }
    .await;

    #[cfg(desktop)]
    controls.stop.store(true, Ordering::Relaxed);
    #[cfg(target_os = "android")]
    crate::android::stop_capture();
    state.remove_session(id);
    let reason = if conn.close_reason().is_some() { "La sesión terminó." } else { "Conexión perdida." };
    peer::emit(&app, id, Event::Ended { reason: reason.into() });
    conn.close(0u32.into(), b"bye");
    result
}

#[cfg(desktop)]
/// Sends the pointer position to the viewer whenever it changes, so the
/// trackpad cursor drawn on the phone matches the real one.
fn spawn_cursor_reporter(app: AppHandle, conn: Connection, out: tokio::sync::mpsc::UnboundedSender<Msg>, rect: Arc<Mutex<Option<(i32, i32, u32, u32)>>>) {
    tokio::spawn(async move {
        let mut last = (i32::MIN, i32::MIN);
        while conn.close_reason().is_none() {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = app.run_on_main_thread(move || {
                let pos = ENIGO.with(|cell| with_enigo(&mut cell.borrow_mut(), |e| e.location().ok()));
                let _ = tx.send(pos.flatten());
            });
            let Ok(Some(pos)) = rx.await else { continue };
            let Some((rx_, ry, rw, rh)) = *rect.lock().unwrap() else { continue };
            if pos == last || rw == 0 || rh == 0 {
                continue;
            }
            last = pos;
            let x = (pos.0 - rx_) as f32 / rw as f32;
            let y = (pos.1 - ry) as f32 / rh as f32;
            if out.send(Msg::Cursor { x, y }).is_err() {
                break;
            }
        }
    });
}

#[cfg(desktop)]
fn with_enigo<T>(slot: &mut Option<Enigo>, f: impl FnOnce(&mut Enigo) -> T) -> Option<T> {
    if slot.is_none() {
        // No system prompt per click: the home screen shows the missing permission.
        *slot = Enigo::new(&Settings { open_prompt_to_get_permissions: false, ..Settings::default() }).ok();
    }
    slot.as_mut().map(f)
}

#[cfg(desktop)]
thread_local! {
    static ENIGO: std::cell::RefCell<Option<Enigo>> = const { std::cell::RefCell::new(None) };
}

/// Input runs on the main thread: macOS keyboard layout APIs require it.
#[cfg(desktop)]
fn inject(app: &AppHandle, input: Input, rect: Option<(i32, i32, u32, u32)>) {
    let _ = app.run_on_main_thread(move || {
        ENIGO.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                // No system prompt per click: the home screen shows the missing permission.
                *slot = Enigo::new(&Settings { open_prompt_to_get_permissions: false, ..Settings::default() }).ok();
            }
            let Some(enigo) = slot.as_mut() else { return };
            let result = match input {
                Input::Move { x, y } => match rect {
                    Some((rx, ry, rw, rh)) => {
                        let px = rx + (x.clamp(0.0, 1.0) * rw as f32) as i32;
                        let py = ry + (y.clamp(0.0, 1.0) * rh as f32) as i32;
                        enigo.move_mouse(px, py, Coordinate::Abs)
                    }
                    None => Ok(()),
                },
                Input::Button { button, down } => {
                    let b = match button {
                        MouseButton::Left => Button::Left,
                        MouseButton::Right => Button::Right,
                        MouseButton::Middle => Button::Middle,
                    };
                    enigo.button(b, if down { Direction::Press } else { Direction::Release })
                }
                Input::Scroll { dx, dy } => {
                    let r = if dy != 0 { enigo.scroll(dy, Axis::Vertical) } else { Ok(()) };
                    r.and_then(|_| if dx != 0 { enigo.scroll(dx, Axis::Horizontal) } else { Ok(()) })
                }
                Input::Key { key, down } => match key_from_name(&key) {
                    Some(k) => enigo.key(k, if down { Direction::Press } else { Direction::Release }),
                    None => Ok(()),
                },
                Input::Text { text } => enigo.text(&text),
                _ => Ok(()),
            };
            if let Err(e) = result {
                tracing::warn!("input: {e}");
            }
        });
    });
}

/// Maps a browser `KeyboardEvent.key` value to a key.
#[cfg(desktop)]
fn key_from_name(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return Some(if c == ' ' { Key::Space } else { Key::Unicode(c.to_ascii_lowercase()) });
    }
    Some(match name {
        "Enter" => Key::Return,
        "Backspace" => Key::Backspace,
        "Tab" => Key::Tab,
        "Escape" => Key::Escape,
        "Delete" => Key::Delete,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Shift" => Key::Shift,
        "Control" => Key::Control,
        "Alt" => Key::Alt,
        "Meta" => Key::Meta,
        "CapsLock" => Key::CapsLock,
        "F1" => Key::F1,
        "F2" => Key::F2,
        "F3" => Key::F3,
        "F4" => Key::F4,
        "F5" => Key::F5,
        "F6" => Key::F6,
        "F7" => Key::F7,
        "F8" => Key::F8,
        "F9" => Key::F9,
        "F10" => Key::F10,
        "F11" => Key::F11,
        "F12" => Key::F12,
        _ => return None,
    })
}
