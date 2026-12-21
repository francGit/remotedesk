//! Wire protocol shared by host and viewer.
//!
//! One iroh QUIC connection per session (ALPN below). The viewer opens a
//! bidirectional *control* stream, authenticates, then both sides exchange
//! length-prefixed JSON messages on it. The host pushes video on one
//! unidirectional stream; every file travels on its own unidirectional stream.

use anyhow::{bail, Result};
use iroh::endpoint::{RecvStream, SendStream};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub const ALPN: &[u8] = b"remotedesk/1";
/// The viewer writes this first: a QUIC stream is invisible to the peer until data flows.
pub const HELLO: u8 = 1;
const MAX_MSG: usize = 1 << 20;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Quality {
    /// Mobile data: small frames, low bitrate.
    Low,
    Auto,
    High,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Viewer → host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Input {
    /// Normalised 0..1 coordinates on the shown monitor.
    Move { x: f32, y: f32 },
    Button { button: MouseButton, down: bool },
    Scroll { dx: i32, dy: i32 },
    /// A named key (see `host::key_from_name`), pressed or released.
    Key { key: String, down: bool },
    /// Typed text, used by on-screen keyboards.
    Text { text: String },
    Quality { quality: Quality },
    Monitor { index: u32 },
    Keyframe,
    /// The part of the screen the viewer is looking at (normalised). The host
    /// sends only that part, at full detail; 0,0,1,1 is the whole screen.
    /// Only sent to hosts that announce `region` in `Screen`.
    View { x: f32, y: f32, w: f32, h: f32 },
}

/// Either direction, after authentication.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Msg {
    Input(Input),
    Chat(String),
    Clipboard(String),
    /// Host → viewer: monitors available and the one being shown.
    Screen {
        monitors: u32,
        current: u32,
        name: String,
        /// The host is a touch screen (Android): the viewer shows back/home/recents.
        #[serde(default)]
        touch: bool,
        /// The host understands `Input::View` (zoomed detail).
        #[serde(default)]
        region: bool,
    },
    /// Host → viewer: pointer position, normalised on the shown monitor.
    Cursor { x: f32, y: f32 },
}

/// Host → viewer, first message on the control stream.
#[derive(Debug, Serialize, Deserialize)]
pub struct Challenge {
    pub nonce: [u8; 32],
    pub host_name: String,
}

/// Viewer → host.
#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub proof: [u8; 32],
    pub viewer_name: String,
    /// No password: ask the person at the host to accept.
    #[serde(default)]
    pub ask: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Verdict {
    Ok,
    Denied(String),
}

/// Header that opens a file stream.
#[derive(Debug, Serialize, Deserialize)]
pub struct FileHeader {
    pub name: String,
    pub size: u64,
}

/// Proof that the viewer knows the password, bound to this nonce and both
/// endpoint ids so it cannot be replayed to another host or by another viewer.
pub fn proof(password_key: &[u8; 32], nonce: &[u8; 32], viewer: &[u8; 32], host: &[u8; 32]) -> [u8; 32] {
    let mut h = blake3::Hasher::new_keyed(password_key);
    h.update(nonce);
    h.update(viewer);
    h.update(host);
    *h.finalize().as_bytes()
}

pub fn password_key(password: &str) -> [u8; 32] {
    blake3::derive_key("remotedesk password v1", password.trim().as_bytes())
}

pub async fn write_msg<T: Serialize>(send: &mut SendStream, msg: &T) -> Result<()> {
    let bytes = serde_json::to_vec(msg)?;
    send.write_all(&(bytes.len() as u32).to_le_bytes()).await?;
    send.write_all(&bytes).await?;
    Ok(())
}

pub async fn read_msg<T: DeserializeOwned>(recv: &mut RecvStream) -> Result<T> {
    let mut len = [0u8; 4];
    recv.read_exact(&mut len).await?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MSG {
        bail!("message too large");
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

/// Video frame header: flags(1) width(2) height(2) len(4), then Annex B bytes.
pub const FRAME_HEADER: usize = 9;
pub const FLAG_KEY: u8 = 1;
/// The frame shows only part of the screen: 8 more header bytes follow with
/// x, y, w, h as u16 fractions of 65535.
pub const FLAG_REGION: u8 = 2;
