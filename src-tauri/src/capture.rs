//! Screen capture and H.264 encoding, paced by the network.
//!
//! The encoder thread hands each frame to a channel of capacity one. When the
//! link is slow the send blocks, the frame rate drops, and the bitrate is
//! lowered; when frames flow freely the bitrate climbs back up. Unchanged
//! screens send nothing.

use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use openh264::{
    encoder::{BitRate, Encoder, EncoderConfig, FrameRate, RateControlMode, UsageType},
    formats::{RgbaSliceU8, YUVBuffer},
    OpenH264API,
};
use tokio::sync::mpsc;

use crate::proto::{Quality, FLAG_KEY, FRAME_HEADER};

/// Settings the session changes while the encoder runs.
#[derive(Default)]
pub struct Controls {
    pub quality: AtomicU8,
    pub monitor: AtomicU32,
    pub keyframe: AtomicBool,
    pub stop: AtomicBool,
}

impl Controls {
    pub fn set_quality(&self, q: Quality) {
        self.quality.store(q as u8, Ordering::Relaxed);
        self.keyframe.store(true, Ordering::Relaxed);
    }
    fn quality(&self) -> Quality {
        match self.quality.load(Ordering::Relaxed) {
            0 => Quality::Low,
            2 => Quality::High,
            _ => Quality::Auto,
        }
    }
}

struct Profile {
    max_width: u32,
    fps: u32,
    min_bps: u32,
    start_bps: u32,
    max_bps: u32,
}

fn profile(q: Quality) -> Profile {
    match q {
        Quality::Low => Profile { max_width: 1280, fps: 12, min_bps: 150_000, start_bps: 700_000, max_bps: 1_500_000 },
        Quality::Auto => Profile { max_width: 1600, fps: 24, min_bps: 250_000, start_bps: 2_000_000, max_bps: 6_000_000 },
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

/// Runs on a blocking thread until `stop` is set or the receiver goes away.
pub fn run(controls: Arc<Controls>, tx: mpsc::Sender<Vec<u8>>) {
    let mut encoder: Option<(Encoder, u32, u32, u32)> = None; // encoder, width, height, bps
    let mut quality = controls.quality();
    let mut bps = profile(quality).start_bps;
    let mut monitor_index = u32::MAX;
    let mut monitor: Option<xcap::Monitor> = None;
    let mut last_hash = [0u8; 32];
    let mut last_sent = Instant::now();
    // Frame-rate bookkeeping for bitrate adaptation.
    let mut window_start = Instant::now();
    let mut window_frames = 0u32;
    let mut window_slow = 0u32;

    while !controls.stop.load(Ordering::Relaxed) {
        let tick = Instant::now();
        let q = controls.quality();
        if q != quality {
            quality = q;
            bps = profile(q).start_bps;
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
        }
        let Some(mon) = monitor.as_ref() else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        let image = match mon.capture_image() {
            Ok(img) => img,
            Err(e) => {
                tracing::warn!("capture failed: {e}");
                monitor = None;
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        let (sw, sh) = image.dimensions();
        let (tw, th) = target_size(sw, sh, prof.max_width);
        let rgba = downscale(image.as_raw(), sw, sh, tw, th);

        let force_key = controls.keyframe.swap(false, Ordering::Relaxed);
        let hash = *blake3::hash(&rgba).as_bytes();
        if hash == last_hash && !force_key && last_sent.elapsed() < Duration::from_secs(1) {
            sleep_rest(tick, frame_time);
            continue;
        }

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
        let mut frame = Vec::with_capacity(FRAME_HEADER + data.len());
        frame.push(if key { FLAG_KEY } else { 0 });
        frame.extend_from_slice(&(tw as u16).to_le_bytes());
        frame.extend_from_slice(&(th as u16).to_le_bytes());
        frame.extend_from_slice(&(data.len() as u32).to_le_bytes());
        frame.extend_from_slice(&data);

        let send_start = Instant::now();
        if tx.blocking_send(frame).is_err() {
            return;
        }
        last_sent = Instant::now();
        window_frames += 1;
        if send_start.elapsed() > frame_time / 2 {
            window_slow += 1;
        }

        // Adapt the bitrate every two seconds.
        if window_start.elapsed() >= Duration::from_secs(2) {
            if window_slow * 3 > window_frames {
                bps = ((bps as f32 * 0.7) as u32).max(prof.min_bps);
            } else if window_slow == 0 && window_frames > 0 {
                bps = ((bps as f32 * 1.15) as u32).min(prof.max_bps);
            }
            window_start = Instant::now();
            window_frames = 0;
            window_slow = 0;
        }
        sleep_rest(tick, frame_time);
    }
}

fn sleep_rest(start: Instant, frame_time: Duration) {
    if let Some(rest) = frame_time.checked_sub(start.elapsed()) {
        std::thread::sleep(rest);
    }
}

fn target_size(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    let tw = w.min(max_w).max(2);
    let th = ((h as u64 * tw as u64) / w.max(1) as u64) as u32;
    (tw & !1, th.max(2) & !1)
}

/// Box-averages by the largest whole factor, then samples to the exact size.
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
