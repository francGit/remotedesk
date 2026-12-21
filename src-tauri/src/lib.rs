mod client;
mod peer;
pub mod shortid;
pub mod proto;
mod store;

#[cfg(desktop)]
#[doc(hidden)]
pub mod capture;
#[cfg(target_os = "macos")]
mod mac_video;
#[cfg(any(desktop, target_os = "android"))]
mod host;
#[cfg(target_os = "android")]
mod android;

use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

use iroh::{endpoint::presets, Endpoint};
use serde::Serialize;
use tauri::{
    ipc::{Channel, InvokeBody, InvokeResponseBody, Request},
    AppHandle, Manager, State,
};

use peer::{Event, Role, Session};
use proto::{Input, Msg, Quality};
use store::{Device, Store};

pub struct AppState {
    store: Mutex<Store>,
    endpoint: tokio::sync::OnceCell<Endpoint>,
    dht: tokio::sync::OnceCell<mainline::async_dht::AsyncDht>,
    sessions: Mutex<HashMap<u64, Session>>,
    next_session: AtomicU64,
    #[cfg(any(desktop, target_os = "android"))]
    guard: host::Guard,
    /// The one access request waiting for an answer on this screen.
    request: Mutex<Option<(u64, tokio::sync::oneshot::Sender<bool>)>>,
}

impl AppState {
    async fn endpoint(&self) -> Endpoint {
        self.endpoint
            .get_or_init(|| async {
                let key = self.store.lock().unwrap().secret_key();
                loop {
                    match Endpoint::builder(presets::N0).secret_key(key.clone()).alpns(vec![proto::ALPN.to_vec()]).bind().await {
                        Ok(ep) => break ep,
                        Err(e) => {
                            tracing::error!("bind: {e}");
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        }
                    }
                }
            })
            .await
            .clone()
    }

    async fn dht(&self) -> anyhow::Result<mainline::async_dht::AsyncDht> {
        self.dht.get_or_try_init(|| async { shortid::start() }).await.cloned()
    }

    fn add_session(&self, session: Session) -> u64 {
        let id = self.next_session.fetch_add(1, Ordering::Relaxed) + 1;
        self.sessions.lock().unwrap().insert(id, session);
        id
    }

    /// True when the session was still registered (it ended on its own).
    fn remove_session(&self, id: u64) -> bool {
        self.sessions.lock().unwrap().remove(&id).is_some()
    }

    fn with_session<T>(&self, id: u64, f: impl FnOnce(&Session) -> T) -> Result<T, String> {
        self.sessions.lock().unwrap().get(&id).map(f).ok_or_else(|| "La sesión ya no está activa.".to_string())
    }
}

pub fn device_name() -> String {
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("scutil").args(["--get", "ComputerName"]).output() {
        let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !name.is_empty() {
            return name;
        }
    }
    #[cfg(target_os = "android")]
    for prop in ["ro.product.marketname", "ro.product.model"] {
        if let Ok(out) = std::process::Command::new("getprop").arg(prop).output() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    #[allow(unreachable_code)]
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Equipo".into())
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    id: String,
    code: String,
    name: String,
    password: String,
    has_fixed: bool,
    allow_access: bool,
    allow_requests: bool,
    can_host: bool,
    platform: &'static str,
    devices: Vec<Device>,
    qr: String,
}

#[tauri::command]
async fn info(state: State<'_, AppState>) -> Result<Info, String> {
    let ep_id = state.endpoint().await.id();
    let code = shortid::format(shortid::code_for(&ep_id));
    let id = ep_id.to_string();
    let qr = qrcode::QrCode::new(id.as_bytes())
        .map(|code| code.render::<qrcode::render::svg::Color>().min_dimensions(160, 160).quiet_zone(false).build())
        .unwrap_or_default();
    let store = state.store.lock().unwrap();
    Ok(Info {
        id,
        code,
        name: device_name(),
        password: store.config.password.clone(),
        has_fixed: !store.config.fixed_key.is_empty(),
        allow_access: store.config.allow_access,
        allow_requests: store.config.allow_requests,
        can_host: cfg!(any(desktop, target_os = "android")),
        platform: std::env::consts::OS,
        devices: with_codes(store.config.devices.clone()),
        qr,
    })
}

/// Waits until the relay is reachable, so the UI can say "ready".
#[tauri::command]
async fn wait_online(state: State<'_, AppState>) -> Result<bool, String> {
    let ep = state.endpoint().await;
    Ok(tokio::time::timeout(std::time::Duration::from_secs(20), ep.online()).await.is_ok())
}

/// New automatic password; the fixed one, if any, keeps working.
#[tauri::command]
fn set_password(state: State<'_, AppState>) -> Result<String, String> {
    let password = store::random_password();
    let mut store = state.store.lock().unwrap();
    store.config.password = password.clone();
    store.save().map_err(err)?;
    Ok(password)
}

/// Sets (Some) or removes (None) the fixed password.
#[tauri::command]
fn set_fixed_password(state: State<'_, AppState>, password: Option<String>) -> Result<(), String> {
    let key = match password.map(|p| p.trim().to_string()) {
        Some(p) if p.chars().count() < 6 => return Err("Usa al menos 6 caracteres.".into()),
        Some(p) => store::hex(&proto::password_key(&p)),
        None => String::new(),
    };
    let mut store = state.store.lock().unwrap();
    store.config.fixed_key = key;
    store.save().map_err(err)
}

#[tauri::command]
fn set_allow_access(state: State<'_, AppState>, allow: bool) -> Result<(), String> {
    let mut store = state.store.lock().unwrap();
    store.config.allow_access = allow;
    store.save().map_err(err)
}

#[tauri::command]
fn set_allow_requests(state: State<'_, AppState>, allow: bool) -> Result<(), String> {
    let mut store = state.store.lock().unwrap();
    store.config.allow_requests = allow;
    store.save().map_err(err)
}

/// The person at this screen accepted or rejected an access request.
#[tauri::command]
fn answer_request(state: State<'_, AppState>, id: u64, accept: bool) {
    let mut slot = state.request.lock().unwrap();
    if slot.as_ref().is_some_and(|(r, _)| *r == id) {
        let (_, tx) = slot.take().unwrap();
        let _ = tx.send(accept);
    }
}

#[tauri::command]
fn save_device(state: State<'_, AppState>, device: Device) -> Result<Vec<Device>, String> {
    let ep_id = client::parse_id(&device.id).map_err(err)?;
    let id = ep_id.to_string();
    let name = match device.name.trim() {
        "" => format!("Equipo {}", &id[..5]),
        n => n.chars().take(48).collect(),
    };
    let mut store = state.store.lock().unwrap();
    store.config.devices.retain(|d| d.id != id);
    store.config.devices.insert(0, Device { name, id, code: shortid::format(shortid::code_for(&ep_id)), password: device.password });
    store.save().map_err(err)?;
    Ok(store.config.devices.clone())
}

fn with_codes(mut devices: Vec<Device>) -> Vec<Device> {
    for d in &mut devices {
        if let Ok(id) = client::parse_id(&d.id) {
            d.code = shortid::format(shortid::code_for(&id));
        }
    }
    devices
}

#[tauri::command]
fn remove_device(state: State<'_, AppState>, id: String) -> Result<Vec<Device>, String> {
    let mut store = state.store.lock().unwrap();
    store.config.devices.retain(|d| d.id != id);
    store.save().map_err(err)?;
    Ok(with_codes(store.config.devices.clone()))
}

#[derive(Serialize)]
struct Connected {
    session: u64,
    id: String,
}

#[tauri::command]
async fn connect(app: AppHandle, id: String, password: String, quality: Quality, frames: Channel<InvokeResponseBody>) -> Result<Connected, String> {
    client::connect(app, id, password, quality, frames).await.map(|(session, id)| Connected { session, id: id.to_string() }).map_err(|e| {
        let msg = e.to_string();
        if msg.contains("No se") || msg.contains("Contraseña") || msg.contains("ID") || msg.contains("acceso") || msg.contains("intentos") || msg.contains("mismo") || msg.contains("rechaz") || msg.contains("respond") || msg.contains("solicitud") {
            msg
        } else {
            format!("No se pudo conectar: {msg}")
        }
    })
}

#[tauri::command]
fn send_input(state: State<'_, AppState>, session: u64, input: Input) -> Result<(), String> {
    state.with_session(session, |s| {
        let _ = s.out.send(Msg::Input(input));
    })
}

#[tauri::command]
fn send_chat(app: AppHandle, state: State<'_, AppState>, session: u64, text: String) -> Result<(), String> {
    let text: String = text.chars().take(4000).collect();
    state.with_session(session, |s| {
        let _ = s.out.send(Msg::Chat(text.clone()));
    })?;
    peer::emit(&app, session, Event::Chat { from_me: true, text });
    Ok(())
}

#[tauri::command]
fn send_clipboard(state: State<'_, AppState>, session: u64, text: String) -> Result<(), String> {
    state.with_session(session, |s| {
        let _ = s.out.send(Msg::Clipboard(text));
    })
}

/// Raw body: the file bytes. Headers: x-session, x-name (URI-encoded).
#[tauri::command]
async fn send_file(app: AppHandle, request: Request<'_>) -> Result<(), String> {
    let header = |k: &str| request.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let session: u64 = header("x-session").parse().map_err(err)?;
    let name = peer::percent_decode(&header("x-name"));
    let InvokeBody::Raw(data) = request.body() else { return Err("Archivo no válido.".into()) };
    let data = data.clone();
    let conn = app.state::<AppState>().with_session(session, |s| s.conn.clone())?;
    peer::send_file(app, session, conn, name, data).await.map_err(err)
}

#[tauri::command]
fn disconnect(state: State<'_, AppState>, session: u64) {
    if let Some(s) = state.sessions.lock().unwrap().remove(&session) {
        s.conn.close(0u32.into(), b"bye");
    }
}

#[derive(Serialize)]
struct SessionInfo {
    id: u64,
    role: Role,
    peer: String,
}

#[tauri::command]
fn sessions(state: State<'_, AppState>) -> Vec<SessionInfo> {
    state.sessions.lock().unwrap().iter().map(|(id, s)| SessionInfo { id: *id, role: s.role, peer: s.peer_name.clone() }).collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Permissions {
    screen: bool,
    input: bool,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}
#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

#[tauri::command]
fn permissions() -> Permissions {
    #[cfg(target_os = "macos")]
    unsafe {
        return Permissions { screen: CGPreflightScreenCaptureAccess(), input: AXIsProcessTrusted() };
    }
    // Android asks for the screen on every session; touch needs Accessibility.
    #[cfg(target_os = "android")]
    return Permissions { screen: true, input: android::accessibility_enabled() };
    #[allow(unreachable_code)]
    Permissions { screen: true, input: true }
}

/// Opens the system prompt or settings pane for a missing permission.
#[tauri::command]
fn request_permission(kind: String) {
    #[cfg(target_os = "android")]
    android::open_accessibility_settings();
    #[cfg(target_os = "macos")]
    {
        let pane = if kind == "screen" {
            unsafe { CGRequestScreenCaptureAccess() };
            "Privacy_ScreenCapture"
        } else {
            "Privacy_Accessibility"
        };
        let _ = std::process::Command::new("open").arg(format!("x-apple.systempreferences:com.apple.preference.security?{pane}")).spawn();
    }
    let _ = kind;
}

fn start_accepting(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let ep = state.endpoint().await;
        // Hosts publish their nine-digit ID on the DHT.
        match state.dht().await {
            Ok(dht) => {
                tauri::async_runtime::spawn(shortid::publish_forever(dht, ep.id()));
            }
            Err(e) => tracing::warn!("dht: {e}"),
        }
        while let Some(incoming) = ep.accept().await {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let Ok(conn) = incoming.await else { return };
                #[cfg(any(desktop, target_os = "android"))]
                if let Err(e) = host::handle(app, conn).await {
                    tracing::info!("host session: {e}");
                }
                #[cfg(not(any(desktop, target_os = "android")))]
                {
                    let _ = app;
                    conn.close(1u32.into(), b"viewer only");
                }
            });
        }
    });
}

#[cfg(desktop)]
fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;
    let show = MenuItem::with_id(app, "show", "Abrir RemoteDesk", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("RemoteDesk")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // REMOTEDESK_DATA lets a second copy run with its own identity (testing).
            let dir = match std::env::var_os("REMOTEDESK_DATA") {
                Some(d) => d.into(),
                None => app.path().app_data_dir()?,
            };
            let store = Store::load(dir).map_err(|e| e.to_string())?;
            app.manage(AppState {
                store: Mutex::new(store),
                endpoint: tokio::sync::OnceCell::new(),
                dht: tokio::sync::OnceCell::new(),
                sessions: Mutex::new(HashMap::new()),
                next_session: AtomicU64::new(0),
                #[cfg(any(desktop, target_os = "android"))]
                guard: host::Guard::default(),
                request: Mutex::new(None),
            });
            #[cfg(desktop)]
            setup_tray(app)?;
            start_accepting(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window keeps the app reachable from the tray.
            #[cfg(desktop)]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            let _ = (window, event);
        })
        .invoke_handler(tauri::generate_handler![
            info,
            wait_online,
            set_password,
            set_fixed_password,
            set_allow_access,
            set_allow_requests,
            answer_request,
            save_device,
            remove_device,
            connect,
            send_input,
            send_chat,
            send_clipboard,
            send_file,
            disconnect,
            sessions,
            permissions,
            request_permission
        ])
        .run(tauri::generate_context!())
        .expect("error while running RemoteDesk");
}
