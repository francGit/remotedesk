//! The side that controls (every platform).

use std::str::FromStr;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use iroh::EndpointId;
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    AppHandle, Manager,
};

use crate::peer::{self, Event, Role, Session, STREAM_FILE, STREAM_VIDEO};
use crate::proto::{self, Answer, Challenge, Input, Msg, Quality, Verdict, FRAME_HEADER};
use crate::AppState;

pub fn parse_id(id: &str) -> Result<EndpointId> {
    let clean: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    EndpointId::from_str(&clean).map_err(|_| anyhow!("Ese ID no es válido. Revisa que esté completo."))
}

/// Accepts the nine-digit ID or the full key; returns the session and the full key.
pub async fn connect(app: AppHandle, id: String, password: String, quality: Quality, frames: Channel<InvokeResponseBody>) -> Result<(u64, EndpointId)> {
    let state = app.state::<AppState>();
    let remote = match crate::shortid::parse(&id) {
        Some(code) => crate::shortid::resolve(&state.dht().await?, code).await?,
        None => parse_id(&id)?,
    };
    let endpoint = state.endpoint().await;
    if remote == endpoint.id() {
        bail!("Ese es el ID de este mismo equipo.");
    }
    let conn = tokio::time::timeout(Duration::from_secs(30), endpoint.connect(remote, proto::ALPN))
        .await
        .map_err(|_| anyhow!("No se encontró el equipo. ¿Está encendido y con RemoteDesk abierto?"))?
        .context("No se pudo conectar")?;

    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_all(&[proto::HELLO]).await?;
    let challenge: Challenge = tokio::time::timeout(Duration::from_secs(20), proto::read_msg(&mut recv)).await??;
    let proof = proto::proof(&proto::password_key(&password), &challenge.nonce, endpoint.id().as_bytes(), remote.as_bytes());
    let ask = password.trim().is_empty();
    proto::write_msg(&mut send, &Answer { proof, viewer_name: crate::device_name(), ask }).await?;
    // Asking waits for a person to click; the host gives up after 30 s.
    let wait = Duration::from_secs(if ask { 40 } else { 20 });
    let verdict = tokio::time::timeout(wait, proto::read_msg::<Verdict>(&mut recv))
        .await
        .map_err(|_| anyhow!("Nadie respondió en el otro equipo."))??;
    match verdict {
        Verdict::Ok => {}
        Verdict::Denied(reason) => {
            conn.close(0u32.into(), b"denied");
            bail!(reason);
        }
    }

    let out = peer::spawn_writer(send);
    let _ = out.send(Msg::Input(Input::Quality { quality }));
    let host_name = challenge.host_name.chars().take(64).collect::<String>();
    let session = state.add_session(Session { role: Role::Viewer, peer_name: host_name.clone(), conn: conn.clone(), out: out.clone() });
    peer::emit(&app, session, Event::Started { role: Role::Viewer, peer: host_name });
    peer::spawn_path_reporter(app.clone(), session, conn.clone());

    #[cfg(desktop)]
    let clip = {
        let clip = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        peer::spawn_clipboard_sync(conn.clone(), out.clone(), clip.clone());
        clip
    };

    // Unidirectional streams: video from the host, or files.
    let uni_app = app.clone();
    let uni_conn = conn.clone();
    tokio::spawn(async move {
        while let Ok(mut rs) = uni_conn.accept_uni().await {
            let mut tag = [0u8; 1];
            if rs.read_exact(&mut tag).await.is_err() {
                continue;
            }
            match tag[0] {
                STREAM_VIDEO => {
                    let frames = frames.clone();
                    tokio::spawn(async move {
                        let _ = pump_video(rs, frames).await;
                    });
                }
                STREAM_FILE => {
                    let app = uni_app.clone();
                    tokio::spawn(async move {
                        if let Err(e) = peer::receive_file(app, session, rs).await {
                            tracing::warn!("file: {e}");
                        }
                    });
                }
                _ => {}
            }
        }
    });

    let ctl_app = app.clone();
    tokio::spawn(async move {
        loop {
            let Ok(msg) = proto::read_msg::<Msg>(&mut recv).await else { break };
            match msg {
                Msg::Chat(text) => peer::emit(&ctl_app, session, Event::Chat { from_me: false, text }),
                Msg::Clipboard(text) => {
                    #[cfg(desktop)]
                    peer::set_clipboard(&text, &clip);
                    peer::emit(&ctl_app, session, Event::Clipboard { text });
                }
                Msg::Screen { monitors, current, name, touch, region } => peer::emit(&ctl_app, session, Event::Screen { monitors, current, name, touch, region }),
                Msg::Cursor { x, y } => peer::emit(&ctl_app, session, Event::Cursor { x, y }),
                Msg::Input(_) => {}
            }
        }
        let state = ctl_app.state::<AppState>();
        let reason = if state.remove_session(session) { "Conexión perdida." } else { "La sesión terminó." };
        peer::emit(&ctl_app, session, Event::Ended { reason: reason.into() });
    });

    Ok((session, remote))
}

/// Forwards each frame (header + Annex B) to the page, which decodes it.
async fn pump_video(mut rs: iroh::endpoint::RecvStream, frames: Channel<InvokeResponseBody>) -> Result<()> {
    loop {
        let mut header = [0u8; FRAME_HEADER];
        rs.read_exact(&mut header).await?;
        let len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
        if len > 32 << 20 {
            bail!("frame too large");
        }
        let mut frame = Vec::with_capacity(FRAME_HEADER + len);
        frame.extend_from_slice(&header);
        frame.resize(FRAME_HEADER + len, 0);
        rs.read_exact(&mut frame[FRAME_HEADER..]).await?;
        frames.send(InvokeResponseBody::Raw(frame))?;
    }
}
