//! What host and viewer sessions share: the control channel, chat, clipboard
//! and file transfer.

use std::path::PathBuf;

use anyhow::{bail, Result};
use iroh::endpoint::{Connection, RecvStream};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::{io::AsyncWriteExt, sync::mpsc};

use crate::proto::{self, FileHeader, Msg};

pub const STREAM_VIDEO: u8 = 0;
pub const STREAM_FILE: u8 = 1;
const MAX_FILE: u64 = 8 << 30;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Host,
    Viewer,
}

/// A live session, as the UI addresses it.
pub struct Session {
    pub role: Role,
    pub peer_name: String,
    pub conn: Connection,
    pub out: mpsc::UnboundedSender<Msg>,
}

/// Everything the UI hears about a session goes through this one event.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
    Started { role: Role, peer: String },
    Path { relay: bool, rtt_ms: u64 },
    Screen { monitors: u32, current: u32, name: String, touch: bool, region: bool },
    Cursor { x: f32, y: f32 },
    Chat { from_me: bool, text: String },
    Clipboard { text: String },
    File { name: String, done: u64, size: u64, incoming: bool, path: Option<String> },
    Ended { reason: String },
}

pub fn emit(app: &AppHandle, session: u64, event: Event) {
    #[derive(Serialize, Clone)]
    struct Payload {
        session: u64,
        #[serde(flatten)]
        event: Event,
    }
    let _ = app.emit("session", Payload { session, event });
}

/// Writes queued control messages to the stream until the session ends.
pub fn spawn_writer(mut send: iroh::endpoint::SendStream) -> mpsc::UnboundedSender<Msg> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if proto::write_msg(&mut send, &msg).await.is_err() {
                break;
            }
        }
    });
    tx
}

/// Reports whether traffic goes direct or through a relay, every few seconds.
pub fn spawn_path_reporter(app: AppHandle, session: u64, conn: Connection) {
    tokio::spawn(async move {
        loop {
            let selected = conn.paths().into_iter().find(|p| p.is_selected()).map(|p| (p.is_relay(), p.id()));
            if let Some((relay, id)) = selected {
                let rtt_ms = conn.rtt(id).map(|d| d.as_millis() as u64).unwrap_or(0);
                emit(&app, session, Event::Path { relay, rtt_ms });
            }
            tokio::select! {
                _ = conn.closed() => break,
                _ = tokio::time::sleep(std::time::Duration::from_secs(3)) => {}
            }
        }
    });
}

pub async fn send_file(app: AppHandle, session: u64, conn: Connection, name: String, data: Vec<u8>) -> Result<()> {
    let size = data.len() as u64;
    let mut send = conn.open_uni().await?;
    send.write_all(&[STREAM_FILE]).await?;
    proto::write_msg(&mut send, &FileHeader { name: name.clone(), size }).await?;
    let mut done = 0u64;
    for chunk in data.chunks(256 * 1024) {
        send.write_all(chunk).await?;
        done += chunk.len() as u64;
        emit(&app, session, Event::File { name: name.clone(), done, size, incoming: false, path: None });
    }
    send.finish()?;
    Ok(())
}

/// Receives one file stream (its tag byte already read) into Downloads.
pub async fn receive_file(app: AppHandle, session: u64, mut recv: RecvStream) -> Result<()> {
    let header: FileHeader = proto::read_msg(&mut recv).await?;
    if header.size > MAX_FILE {
        bail!("file too large");
    }
    let path = unique_path(download_dir(&app), &header.name);
    let mut file = tokio::fs::File::create(&path).await?;
    let mut done = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = 0u64;
    while done < header.size {
        let want = buf.len().min((header.size - done) as usize);
        let Some(n) = recv.read(&mut buf[..want]).await? else { break };
        file.write_all(&buf[..n]).await?;
        done += n as u64;
        if done - last >= 512 * 1024 || done == header.size {
            last = done;
            let finished = done == header.size;
            emit(&app, session, Event::File {
                name: header.name.clone(),
                done,
                size: header.size,
                incoming: true,
                path: finished.then(|| path.display().to_string()),
            });
        }
    }
    file.flush().await?;
    if done != header.size {
        let _ = tokio::fs::remove_file(&path).await;
        bail!("transfer interrupted");
    }
    Ok(())
}

fn download_dir(app: &AppHandle) -> PathBuf {
    let dir = app
        .path()
        .download_dir()
        .ok()
        .filter(|d| std::fs::create_dir_all(d).is_ok())
        .or_else(|| app.path().app_data_dir().ok())
        .unwrap_or_else(std::env::temp_dir)
        .join("RemoteDesk");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Keeps only the final path component and never overwrites an existing file.
fn unique_path(dir: PathBuf, name: &str) -> PathBuf {
    let name = std::path::Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
        .unwrap_or("archivo");
    // Characters Windows forbids (":" would even write a hidden stream).
    let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).take(200).collect();
    let name = name.as_str();
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .unwrap()
}

/// Mirrors the local clipboard to the peer when it changes (desktop only).
#[cfg(desktop)]
pub fn spawn_clipboard_sync(conn: Connection, out: mpsc::UnboundedSender<Msg>, last: std::sync::Arc<std::sync::Mutex<String>>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_millis(800));
        loop {
            tokio::select! {
                _ = conn.closed() => break,
                _ = tick.tick() => {}
            }
            let text = tokio::task::spawn_blocking(|| arboard::Clipboard::new().and_then(|mut c| c.get_text()).ok())
                .await
                .ok()
                .flatten();
            let Some(text) = text else { continue };
            let mut seen = last.lock().unwrap();
            if *seen != text && text.len() < 512 * 1024 {
                *seen = text.clone();
                if out.send(Msg::Clipboard(text)).is_err() {
                    break;
                }
            }
        }
    });
}

#[cfg(desktop)]
pub fn set_clipboard(text: &str, last: &std::sync::Mutex<String>) {
    *last.lock().unwrap() = text.to_string();
    if let Ok(mut c) = arboard::Clipboard::new() {
        let _ = c.set_text(text.to_string());
    }
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
