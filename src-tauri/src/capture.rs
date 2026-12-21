//! Screen capture and H.264 encoding, paced by the network.
//!
//! The encoder thread hands each frame to a channel of capacity one. When the
//! link is slow the send blocks, the frame rate drops, and the bitrate is
//! lowered; when frames flow freely the bitrate climbs back up. Unchanged
//! screens send nothing.

use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

use openh264::{
    encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode, UsageType},
    formats::{RgbaSliceU8, YUVBuffer},
    OpenH264API,
};
use tokio::sync::mpsc;

use crate::proto::{Quality, FLAG_KEY, FLAG_REGION, FRAME_HEADER};

/// Settings the session changes while the encoder runs.
#[derive(Default)]
pub struct Controls {
    pub quality: AtomicU8,
    pub monitor: AtomicU32,
    pub keyframe: AtomicBool,
    pub stop: AtomicBool,
    /// Zoomed part of the screen [x, y, side, side], or None for all of it.
    view: Mutex<Option<[f32; 4]>>,
    pub view_changed: AtomicBool,
}

impl Controls {
    pub fn set_quality(&self, q: Quality) {
        self.quality.store(q as u8, Ordering::Relaxed);
        self.keyframe.store(true, Ordering::Relaxed);
    }
    /// What the viewer looks at. Squared in normalised units so the frame keeps
    /// the screen's shape (and the encoder its size); near-full means full.
    pub fn set_view(&self, x: f32, y: f32, w: f32, h: f32) {
        let side = w.max(h).clamp(0.15, 1.0);
        let view = if !(x.is_finite() && y.is_finite() && side.is_finite()) || side > 0.92 {
            None
        } else {
            let cx = (x + w / 2.0).clamp(0.0, 1.0);
            let cy = (y + h / 2.0).clamp(0.0, 1.0);
            Some([(cx - side / 2.0).clamp(0.0, 1.0 - side), (cy - side / 2.0).clamp(0.0, 1.0 - side), side, side])
        };
        let mut cur = self.view.lock().unwrap();
        if *cur != view {
            *cur = view;
            self.view_changed.store(true, Ordering::Relaxed);
            self.keyframe.store(true, Ordering::Relaxed);
        }
    }

    pub fn view(&self) -> Option<[f32; 4]> {
        *self.view.lock().unwrap()
    }

    pub(crate) fn quality(&self) -> Quality {
        match self.quality.load(Ordering::Relaxed) {
            0 => Quality::Low,
            2 => Quality::High,
            _ => Quality::Auto,
        }
    }
}

pub(crate) struct Profile {
    pub max_width: u32,
    pub fps: u32,
    pub min_bps: u32,
    pub start_bps: u32,
    pub max_bps: u32,
}

pub(crate) fn profile(q: Quality) -> Profile {
    match q {
        // Mobile data: sharp text first (resolution), fewer frames per second.
        Quality::Low => Profile { max_width: 1920, fps: 15, min_bps: 300_000, start_bps: 1_200_000, max_bps: 3_000_000 },
        Quality::Auto => Profile { max_width: 1920, fps: 30, min_bps: 300_000, start_bps: 2_500_000, max_bps: 8_000_000 },
        Quality::High => Profile { max_width: 2560, fps: 30, min_bps: 1_000_000, start_bps: 6_000_000, max_bps: 16_000_000 },
    }
}

pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Logical position of a monitor, for mapping viewer clicks.
pub fn monitor_rect(index: u32) -> Option<Monitor> {
    let m = xcap::Monitor::all().ok()?.into_iter().nth(index as usize)?;
    Some(Monitor { x: m.x().ok()?, y: m.y().ok()?, width: m.width().ok()?, height: m.height().ok()? })
}

pub fn monitor_names() -> Vec<String> {
    xcap::Monitor::all()
        .map(|all| all.iter().map(|m| m.friendly_name().or_else(|_| m.name()).unwrap_or_default()).collect())
        .unwrap_or_default()
}

/// Network-paced bitrate: a send that blocks means the link is full.
pub(crate) struct Pacer {
    pub bps: u32,
    window_start: Instant,
    frames: u32,
    slow: u32,
}

impl Pacer {
    pub fn new(bps: u32) -> Self {
        Pacer { bps, window_start: Instant::now(), frames: 0, slow: 0 }
    }

    /// Records one send; every two seconds lowers or raises the bitrate.
    pub fn sent(&mut self, took: Duration, frame_time: Duration, prof: &Profile) {
        self.frames += 1;
        if took > frame_time / 2 {
            self.slow += 1;
        }
        if self.window_start.elapsed() >= Duration::from_secs(2) {
            if self.slow * 3 > self.frames {
                self.bps = ((self.bps as f32 * 0.7) as u32).max(prof.min_bps);
            } else if self.slow == 0 && self.frames > 0 {
                self.bps = ((self.bps as f32 * 1.15) as u32).min(prof.max_bps);
            }
            *self = Pacer { bps: self.bps, ..Pacer::new(0) };
        }
    }
}

/// Builds the 9-byte header (+8 for a region) plus Annex B payload.
pub(crate) fn frame(key: bool, w: u32, h: u32, region: Option<[f32; 4]>, data: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(FRAME_HEADER + 8 + data.len());
    frame.push(if key { FLAG_KEY } else { 0 } | if region.is_some() { FLAG_REGION } else { 0 });
    frame.extend_from_slice(&(w as u16).to_le_bytes());
    frame.extend_from_slice(&(h as u16).to_le_bytes());
    // The length covers everything after the header, region bytes included.
    let extra = if region.is_some() { 8 } else { 0 };
    frame.extend_from_slice(&((data.len() + extra) as u32).to_le_bytes());
    if let Some(r) = region {
        for v in r {
            frame.extend_from_slice(&((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes());
        }
    }
    frame.extend_from_slice(data);
    frame
}

/// Display ID of the monitor at `index` (macOS: CGDirectDisplayID).
#[cfg(target_os = "macos")]
pub(crate) fn monitor_id(index: u32) -> Option<u32> {
    let all = xcap::Monitor::all().ok()?;
    let n = all.len();
    all.into_iter().nth((index as usize).min(n.saturating_sub(1)))?.id().ok()
}

/// Runs on a blocking thread until `stop` is set or the receiver goes away.
/// Uses the hardware path when it can, else this portable one.
pub fn run(controls: Arc<Controls>, tx: mpsc::Sender<Vec<u8>>) {
    #[cfg(target_os = "macos")]
    if std::env::var("REMOTEDESK_VIDEO").as_deref() != Ok("legacy") {
        match crate::mac_video::run(&controls, &tx) {
            Ok(()) => return,
            Err(e) => tracing::warn!("hardware video unavailable, using software: {e}"),
        }
    }
    run_software(controls, tx)
}

fn run_software(controls: Arc<Controls>, tx: mpsc::Sender<Vec<u8>>) {
    let mut encoder: Option<(Encoder, u32, u32, u32)> = None; // encoder, width, height, bps
    let mut quality = controls.quality();
    let mut pacer = Pacer::new(profile(quality).start_bps);
    let mut monitor_index = u32::MAX;
    let mut monitor: Option<xcap::Monitor> = None;
    // Windows: Desktop Duplication (DXGI) streams frames only when the screen
    // changes and is far faster than a GDI screenshot each tick.
    #[cfg(windows)]
    let mut recorder: Option<(xcap::VideoRecorder, xcap::FrameReceiver)> = None;
    #[cfg(windows)]
    let mut latest: Option<xcap::Frame> = None;
    let mut last_hash = [0u8; 32];
    let mut last_sent = Instant::now();

    while !controls.stop.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let q = controls.quality();
        if q != quality {
            quality = q;
            pacer = Pacer::new(profile(q).start_bps);
            encoder = None;
        }
        let prof = profile(quality);
        let frame_time = Duration::from_millis(1000 / prof.fps as u64);

        let wanted = controls.monitor.load(Ordering::Relaxed);
        if wanted != monitor_index || monitor.is_none() {
            monitor = xcap::Monitor::all().ok().and_then(|all| {
                let n = all.len();
                all.into_iter().nth((wanted as usize).min(n.saturating_sub(1)))
            });
            monitor_index = wanted;
            encoder = None;
            #[cfg(windows)]
            {
                recorder = monitor.as_ref().and_then(|m| start_recorder(m, prof.fps));
                latest = None;
            }
        }
        let Some(mon) = monitor.as_ref() else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        #[cfg(windows)]
        if let Some((_, frames)) = &recorder {
            if let Some(f) = frames.try_iter().last() {
                latest = Some(f);
            }
            if latest.is_none() {
                // Desktop Duplication sends its first frame shortly after starting.
                sleep_rest(tick, frame_time);
                continue;
            }
        }
        let image;
        #[cfg(windows)]
        let from_recorder = latest.as_ref().filter(|f| !f.raw.is_empty()).map(|f| (f.width, f.height, f.raw.as_slice()));
        #[cfg(not(windows))]
        let from_recorder: Option<(u32, u32, &[u8])> = None;
        let (sw, sh, raw) = match from_recorder {
            Some(f) => f,
            None => {
                image = match mon.capture_image() {
                    Ok(img) => img,
                    Err(e) => {
                        tracing::warn!("capture failed: {e}");
                        monitor = None;
                        std::thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                };
                (image.width(), image.height(), image.as_raw().as_slice())
            }
        };
        let (tw, th) = target_size(sw, sh, prof.max_width);
        // Zoomed in: cut out the part the viewer looks at, then scale that.
        let region = controls.view();
        let cropped;
        let rgba = match region {
            Some([x, y, w, h]) => {
                let (cx, cy) = ((x * sw as f32) as u32, (y * sh as f32) as u32);
                let cw = ((w * sw as f32) as u32).clamp(2, sw - cx);
                let ch = ((h * sh as f32) as u32).clamp(2, sh - cy);
                cropped = crop(raw, sw, cx, cy, cw, ch);
                downscale(&cropped, cw, ch, tw, th)
            }
            None => downscale(raw, sw, sh, tw, th),
        };

        let force_key = controls.keyframe.swap(false, Ordering::Relaxed);
        let hash = *blake3::hash(&rgba).as_bytes();
        if hash == last_hash && !force_key && last_sent.elapsed() < Duration::from_secs(1) {
            sleep_rest(tick, frame_time);
            continue;
        }

        let bps = pacer.bps;
        let rebuild = match &encoder {
            Some((_, w, h, b)) => *w != tw || *h != th || (*b as f32 - bps as f32).abs() / *b as f32 > 0.25,
            None => true,
        };
        if rebuild {
            let config = EncoderConfig::new()
                .usage_type(UsageType::ScreenContentRealTime)
                .rate_control_mode(RateControlMode::Bitrate)
                .bitrate(BitRate::from_bps(bps))
                .max_frame_rate(FrameRate::from_hz(prof.fps as f32))
                .skip_frames(true);
            match Encoder::with_api_config(OpenH264API::from_source(), config) {
                Ok(enc) => encoder = Some((enc, tw, th, bps)),
                Err(e) => {
                    tracing::error!("encoder: {e}");
                    return;
                }
            }
        }
        let (enc, ..) = encoder.as_mut().unwrap();
        if force_key || rebuild {
            enc.force_intra_frame();
        }
        let yuv = YUVBuffer::from_rgb_source(RgbaSliceU8::new(&rgba, (tw as usize, th as usize)));
        let data = match enc.encode(&yuv) {
            Ok(bits) => bits.to_vec(),
            Err(e) => {
                tracing::warn!("encode: {e}");
                encoder = None;
                continue;
            }
        };
        last_hash = hash;
        if data.is_empty() {
            sleep_rest(tick, frame_time);
            continue;
        }
        let key = is_keyframe(&data);
        let send_start = Instant::now();
        if tx.blocking_send(frame(key, tw, th, region, &data)).is_err() {
            return;
        }
        last_sent = Instant::now();
        pacer.sent(send_start.elapsed(), frame_time, &prof);
        sleep_rest(tick, frame_time);
    }
}

#[cfg(windows)]
fn start_recorder(mon: &xcap::Monitor, fps: u32) -> Option<(xcap::VideoRecorder, xcap::FrameReceiver)> {
    let options = xcap::VideoRecorderOptions { fps, captures_cursor: false, channel_capacity: Some(1), ..Default::default() };
    match mon.video_recorder_with_options(options).and_then(|(rec, rx)| rec.start().map(|_| (rec, rx))) {
        Ok(r) => Some(r),
        Err(e) => {
            tracing::warn!("desktop duplication unavailable, using screenshots: {e}");
            None
        }
    }
}

fn sleep_rest(start: Instant, frame_time: Duration) {
    if let Some(rest) = frame_time.checked_sub(start.elapsed()) {
        std::thread::sleep(rest);
    }
}

pub(crate) fn target_size(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    let tw = w.min(max_w).max(2);
    let th = ((h as u64 * tw as u64) / w.max(1) as u64) as u32;
    (tw & !1, th.max(2) & !1)
}

/// Box-averages by the largest whole factor, then samples to the exact size.
fn crop(src: &[u8], sw: u32, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in y..y + h {
        let start = ((row * sw + x) * 4) as usize;
        out.extend_from_slice(&src[start..start + (w * 4) as usize]);
    }
    out
}

fn downscale(src: &[u8], sw: u32, sh: u32, tw: u32, th: u32) -> Vec<u8> {
    let k = (sw / tw).max(1);
    let (bw, bh, boxed);
    let base: &[u8] = if k > 1 {
        bw = sw / k;
        bh = sh / k;
        let mut out = vec![0u8; (bw * bh * 4) as usize];
        let area = k * k;
        for y in 0..bh {
            for x in 0..bw {
                let mut acc = [0u32; 4];
                for dy in 0..k {
                    let row = ((y * k + dy) * sw + x * k) as usize * 4;
                    for dx in 0..k as usize {
                        let p = row + dx * 4;
                        acc[0] += src[p] as u32;
                        acc[1] += src[p + 1] as u32;
                        acc[2] += src[p + 2] as u32;
                    }
                }
                let o = ((y * bw + x) * 4) as usize;
                out[o] = (acc[0] / area) as u8;
                out[o + 1] = (acc[1] / area) as u8;
                out[o + 2] = (acc[2] / area) as u8;
                out[o + 3] = 255;
            }
        }
        boxed = out;
        &boxed
    } else {
        bw = sw;
        bh = sh;
        src
    };
    if bw == tw && bh == th {
        return base.to_vec();
    }
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        let sy = (y as u64 * bh as u64 / th as u64) as u32;
        for x in 0..tw {
            let sx = (x as u64 * bw as u64 / tw as u64) as u32;
            let s = ((sy * bw + sx) * 4) as usize;
            let o = ((y * tw + x) * 4) as usize;
            out[o..o + 4].copy_from_slice(&base[s..s + 4]);
        }
    }
    out
}

/// True when the Annex B stream holds an IDR slice (NAL type 5).
fn is_keyframe(data: &[u8]) -> bool {
    data.windows(4).any(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && (w[3] & 0x1f) == 5)
}
