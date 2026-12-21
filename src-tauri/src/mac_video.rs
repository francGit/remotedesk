//! macOS fast path: ScreenCaptureKit hands over GPU frames, already scaled and
//! only when the screen changes; VideoToolbox encodes them in hardware.
//! Same output as the software path (Annex B, 9-byte header, network pacing),
//! so the viewer does not change. Any failure falls back to the software path.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{atomic::Ordering, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, AllocAnyThread, DefinedClass};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_media::{kCMSampleAttachmentKey_NotSync, kCMTimeInvalid, CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex};
use objc2_core_video::CVImageBuffer;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};
use objc2_video_toolbox::*;
use tokio::sync::mpsc;

use crate::capture::{self, frame, profile, Controls, Pacer};

/// How long the screen must stay still before the sharp refresh, and how many
/// times the normal bitrate that one frame may use.
const SHARPEN_AFTER: Duration = Duration::from_millis(600);
const SHARPEN_BOOST: u32 = 6;

/// kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange: what the encoder eats natively.
const PIXEL_420V: u32 = u32::from_be_bytes(*b"420v");
/// kCMVideoCodecType_H264.
const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");

/// A retained pixel buffer; CoreVideo buffers are safe to hand between threads.
struct Buf(CFRetained<CVImageBuffer>);
unsafe impl Send for Buf {}

/// Newest frame from ScreenCaptureKit; older ones are simply replaced.
#[derive(Default)]
struct Slot {
    frame: Mutex<Option<Buf>>,
    ready: Condvar,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RemoteDeskFrameSink"]
    #[ivars = Arc<Slot>]
    struct FrameSink;

    unsafe impl NSObjectProtocol for FrameSink {}

    unsafe impl SCStreamOutput for FrameSink {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen || !frame_complete(sample) {
                return;
            }
            if let Some(buf) = unsafe { sample.image_buffer() } {
                *self.ivars().frame.lock().unwrap() = Some(Buf(buf));
                self.ivars().ready.notify_one();
            }
        }
    }
);

impl FrameSink {
    fn new(slot: Arc<Slot>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(slot);
        unsafe { msg_send![super(this), init] }
    }
}

/// ScreenCaptureKit also sends "nothing changed" samples; only complete ones carry a new image.
fn frame_complete(sample: &CMSampleBuffer) -> bool {
    let Some(attachments) = (unsafe { sample.sample_attachments_array(false) }) else { return false };
    // CFArray / CFDictionary are toll-free bridged to their Foundation types.
    let array: &NSArray<NSDictionary<NSString, NSNumber>> = unsafe { &*(CFRetained::as_ptr(&attachments).as_ptr() as *const _) };
    let Some(info) = array.firstObject() else { return false };
    let Some(status) = info.objectForKey(unsafe { SCStreamFrameInfoStatus }) else { return false };
    status.integerValue() == 0 // SCFrameStatusComplete
}

/// Encoded output of one frame, filled by the VideoToolbox callback.
#[derive(Default)]
struct Output {
    data: Vec<u8>,
    key: bool,
    failed: bool,
}

unsafe extern "C-unwind" fn on_encoded(refcon: *mut c_void, _frame: *mut c_void, status: i32, _flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer) {
    let out = unsafe { &*(refcon as *const Mutex<Output>) };
    let mut out = out.lock().unwrap();
    let Some(sample) = (unsafe { sample.as_ref() }) else {
        // Null sample with OK status: the encoder dropped the frame.
        out.failed |= status != 0;
        return;
    };
    if status != 0 {
        out.failed = true;
        return;
    }
    let key = is_sync(sample);
    let mut data = Vec::new();
    if key {
        // Parameter sets go in front of every keyframe so any keyframe can start decoding.
        if let Some(desc) = unsafe { sample.format_description() } {
            for i in 0..2 {
                let (mut ptr, mut len) = (std::ptr::null(), 0usize);
                let st = unsafe { CMVideoFormatDescriptionGetH264ParameterSetAtIndex(&desc, i, &mut ptr, &mut len, std::ptr::null_mut(), std::ptr::null_mut()) };
                if st == 0 && !ptr.is_null() {
                    data.extend_from_slice(&[0, 0, 0, 1]);
                    data.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr, len) });
                }
            }
        }
    }
    let Some(block) = (unsafe { sample.data_buffer() }) else { return };
    let len = unsafe { block.data_length() };
    let mut avcc = vec![0u8; len];
    if len == 0 || unsafe { block.copy_data_bytes(0, len, NonNull::new(avcc.as_mut_ptr().cast()).unwrap()) } != 0 {
        return;
    }
    // AVCC (4-byte lengths) → Annex B (start codes).
    let mut i = 0;
    while i + 4 <= avcc.len() {
        let n = u32::from_be_bytes([avcc[i], avcc[i + 1], avcc[i + 2], avcc[i + 3]]) as usize;
        i += 4;
        if i + n > avcc.len() {
            break;
        }
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(&avcc[i..i + n]);
        i += n;
    }
    out.data.extend_from_slice(&data);
    out.key |= key;
}

fn is_sync(sample: &CMSampleBuffer) -> bool {
    let Some(attachments) = (unsafe { sample.sample_attachments_array(false) }) else { return true };
    let array: &NSArray<NSDictionary<NSString, objc2::runtime::AnyObject>> = unsafe { &*(CFRetained::as_ptr(&attachments).as_ptr() as *const _) };
    let Some(info) = array.firstObject() else { return true };
    let key: &NSString = unsafe { &*(kCMSampleAttachmentKey_NotSync as *const CFString as *const NSString) };
    match info.objectForKey(key) {
        Some(v) => !v.downcast_ref::<NSNumber>().is_some_and(|n| n.boolValue()),
        None => true,
    }
}

fn cf(n: i64) -> CFRetained<CFNumber> {
    CFNumber::new_i64(n)
}

fn set(session: &VTCompressionSession, key: &CFString, value: &CFType) -> i32 {
    unsafe { VTSessionSetProperty(session, key, Some(value)) }
}

struct Encoder {
    session: CFRetained<VTCompressionSession>,
    out: Box<Mutex<Output>>,
    pts: i64,
}

impl Encoder {
    fn new(w: u32, h: u32, fps: u32, bps: u32) -> Result<Self> {
        let out: Box<Mutex<Output>> = Box::default();
        // Not the "low latency" rate control: it starves every keyframe after the
        // first, which leaves text blurry. Without B-frames latency stays low anyway.
        let spec = CFDictionary::<CFString, CFBoolean>::from_slices(
            unsafe { &[kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder] },
            &[CFBoolean::new(true)],
        );
        let mut raw: *mut VTCompressionSession = std::ptr::null_mut();
        let st = unsafe {
            VTCompressionSession::create(
                None,
                w as i32,
                h as i32,
                CODEC_H264,
                Some(spec.as_opaque()),
                None,
                None,
                Some(on_encoded),
                &*out as *const Mutex<Output> as *mut c_void,
                NonNull::from(&mut raw),
            )
        };
        let session = NonNull::new(raw).filter(|_| st == 0).ok_or_else(|| anyhow!("VTCompressionSessionCreate {st}"))?;
        let session = unsafe { CFRetained::from_raw(session) };
        let yes: &CFType = CFBoolean::new(true);
        let no: &CFType = CFBoolean::new(false);
        unsafe {
            set(&session, kVTCompressionPropertyKey_RealTime, yes);
            // No B-frames: each frame is sent the moment it is encoded.
            set(&session, kVTCompressionPropertyKey_AllowFrameReordering, no);
            set(&session, kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_Main_AutoLevel);
            set(&session, kVTCompressionPropertyKey_ExpectedFrameRate, &cf(fps as i64));
            // A keyframe at least every 10 s so a lost frame heals by itself.
            set(&session, kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, &cf(10));
        }
        let enc = Encoder { session, out, pts: 0 };
        enc.set_bitrate(bps);
        unsafe { enc.session.prepare_to_encode_frames() };
        Ok(enc)
    }

    fn set_bitrate(&self, bps: u32) {
        unsafe {
            set(&self.session, kVTCompressionPropertyKey_AverageBitRate, &cf(bps as i64));
            // Hard cap at 1.5× per second: bursts are what cause lag on mobile data.
            let limits = NSArray::from_retained_slice(&[NSNumber::new_i64(bps as i64 * 3 / 16), NSNumber::new_f64(1.0)]);
            let limits: &CFType = &*(Retained::as_ptr(&limits) as *const CFType);
            set(&self.session, kVTCompressionPropertyKey_DataRateLimits, limits);
        }
    }

    /// Encodes one frame synchronously; returns Annex B bytes and whether it is a keyframe.
    fn encode(&mut self, buf: &CVImageBuffer, force_key: bool) -> Result<(Vec<u8>, bool)> {
        let props = force_key.then(|| CFDictionary::<CFString, CFBoolean>::from_slices(unsafe { &[kVTEncodeFrameOptionKey_ForceKeyFrame] }, &[CFBoolean::new(true)]));
        self.pts += 1;
        let st = unsafe {
            self.session.encode_frame(buf, CMTime::new(self.pts, 600), kCMTimeInvalid, props.as_deref().map(|p| p.as_opaque()), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if st != 0 {
            bail!("VTCompressionSessionEncodeFrame {st}");
        }
        unsafe { self.session.complete_frames(kCMTimeInvalid) };
        let mut out = self.out.lock().unwrap();
        if std::mem::take(&mut out.failed) {
            bail!("encoder reported an error");
        }
        let key = std::mem::take(&mut out.key);
        Ok((std::mem::take(&mut out.data), key))
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            self.session.complete_frames(kCMTimeInvalid);
            self.session.invalidate();
        }
    }
}

/// Runs an Objective-C call that reports through a completion handler and waits for it.
fn wait_error(start: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>)) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let block = RcBlock::new(move |err: *mut NSError| {
        let _ = tx.try_send(unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()));
    });
    start(&block);
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(None) => Ok(()),
        Ok(Some(e)) => bail!("{e}"),
        Err(_) => bail!("ScreenCaptureKit did not answer"),
    }
}

fn display(id: u32) -> Result<Retained<SCDisplay>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut NSError| {
        let found = unsafe { content.as_ref() }.and_then(|c| unsafe { c.displays() }.iter().find(|d| unsafe { d.displayID() } == id));
        let _ = tx.try_send(found.ok_or_else(|| unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "display not found".into())));
    });
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&block) };
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow!("ScreenCaptureKit did not answer"))?.map_err(|e| anyhow!(e))
}

#[allow(non_snake_case)]
extern "C" {
    fn CGDisplayCopyDisplayMode(display: u32) -> *mut c_void;
    fn CGDisplayModeGetPixelWidth(mode: *mut c_void) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: *mut c_void) -> usize;
    fn CGDisplayModeRelease(mode: *mut c_void);
}

/// Physical pixels of a display (Retina counts double).
fn pixel_size(id: u32) -> Option<(u32, u32)> {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if mode.is_null() {
            return None;
        }
        let size = (CGDisplayModeGetPixelWidth(mode) as u32, CGDisplayModeGetPixelHeight(mode) as u32);
        CGDisplayModeRelease(mode);
        Some(size)
    }
}

struct Capture {
    stream: Retained<SCStream>,
    config: Retained<SCStreamConfiguration>,
    _sink: Retained<FrameSink>,
    width: u32,
    height: u32,
    /// Display size in points (what sourceRect is measured in).
    points: (f64, f64),
}

impl Capture {
    fn start(display_id: u32, max_width: u32, fps: u32, slot: Arc<Slot>) -> Result<Self> {
        let display = display(display_id)?;
        let (pw, ph) = pixel_size(display_id).ok_or_else(|| anyhow!("display mode"))?;
        let (width, height) = capture::target_size(pw, ph, max_width);
        let filter = unsafe { SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), &display, &NSArray::new()) };
        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth(width as usize);
            config.setHeight(height as usize);
            config.setPixelFormat(PIXEL_420V);
            config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            // The viewer draws its own pointer from Cursor messages.
            config.setShowsCursor(false);
            config.setQueueDepth(3);
        }
        let stream = unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &config, None) };
        let sink = FrameSink::new(slot);
        let queue = DispatchQueue::new("remotedesk.capture", None);
        unsafe { stream.addStreamOutput_type_sampleHandlerQueue_error(ProtocolObject::from_ref(&*sink), SCStreamOutputType::Screen, Some(&queue)) }
            .map_err(|e| anyhow!("{}", e.localizedDescription()))?;
        wait_error(|done| unsafe { stream.startCaptureWithCompletionHandler(Some(done)) })?;
        let points = unsafe { (display.width() as f64, display.height() as f64) };
        Ok(Capture { stream, config, _sink: sink, width, height, points })
    }

    /// Captures only part of the display (normalised), scaled by the GPU to the
    /// same output size: zooming in gives real detail, not bigger pixels.
    fn set_region(&self, region: Option<[f32; 4]>) -> Result<()> {
        let [x, y, w, h] = region.unwrap_or([0.0, 0.0, 1.0, 1.0]).map(|v| v as f64);
        let (pw, ph) = self.points;
        let rect = CGRect { origin: CGPoint { x: x * pw, y: y * ph }, size: CGSize { width: w * pw, height: h * ph } };
        unsafe { self.config.setSourceRect(rect) };
        wait_error(|done| unsafe { self.stream.updateConfiguration_completionHandler(&self.config, Some(done)) })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = wait_error(|done| unsafe { self.stream.stopCaptureWithCompletionHandler(Some(done)) });
    }
}

/// Returns Ok when the session ends (stop or viewer gone), Err if this path cannot run.
pub fn run(controls: &Controls, tx: &mpsc::Sender<Vec<u8>>) -> Result<()> {
    let slot = Arc::new(Slot::default());
    let mut quality = controls.quality();
    let mut monitor_index = controls.monitor.load(Ordering::Relaxed);
    let mut prof = profile(quality);
    let start = |index: u32, max_width: u32, fps: u32| -> Result<Capture> {
        let id = capture::monitor_id(index).ok_or_else(|| anyhow!("no display"))?;
        Capture::start(id, max_width, fps, slot.clone())
    };
    let mut cap = start(monitor_index, prof.max_width, prof.fps)?;
    let mut pacer = Pacer::new(prof.start_bps);
    let mut enc = Encoder::new(cap.width, cap.height, prof.fps, pacer.bps)?;
    let mut last: Option<Buf> = None;
    let mut last_sent = Instant::now();
    let mut last_motion = Instant::now();
    let mut sharpened = false;
    let mut sent_bps = pacer.bps;
    let mut region: Option<[f32; 4]> = None;

    while !controls.stop.load(Ordering::Relaxed) {
        let q = controls.quality();
        let wanted = controls.monitor.load(Ordering::Relaxed);
        if q != quality || wanted != monitor_index {
            quality = q;
            monitor_index = wanted;
            prof = profile(q);
            drop(cap);
            cap = start(monitor_index, prof.max_width, prof.fps)?;
            pacer = Pacer::new(prof.start_bps);
            enc = Encoder::new(cap.width, cap.height, prof.fps, pacer.bps)?;
            sent_bps = pacer.bps;
            last = None;
            region = None;
            controls.view_changed.store(controls.view().is_some(), Ordering::Relaxed);
        }
        if controls.view_changed.swap(false, Ordering::Relaxed) {
            region = controls.view();
            cap.set_region(region)?;
            // Frames still in flight show the old area: wait for the new one.
            slot.frame.lock().unwrap().take();
            last = None;
            last_motion = Instant::now();
            sharpened = false;
        }
        let frame_time = Duration::from_millis(1000 / prof.fps as u64);

        // Wait for a new screen image, at most until the next keep-alive.
        let fresh = {
            let guard = slot.frame.lock().unwrap();
            let (mut guard, _) = slot.ready.wait_timeout_while(guard, Duration::from_millis(250), |f| f.is_none()).unwrap();
            guard.take()
        };
        let mut force_key = controls.keyframe.swap(false, Ordering::Relaxed);
        // Once real motion stops (a blinking caret does not count), one sharp
        // keyframe with extra bits: text becomes readable and smudges heal.
        let sharpen = !sharpened && last_motion.elapsed() > SHARPEN_AFTER;
        force_key |= sharpen;
        let buf = match fresh {
            Some(b) => {
                last = Some(Buf(b.0.clone()));
                b
            }
            None => {
                // Nothing new: only the sharp refresh, a keyframe request, or a
                // tiny repeat each second so the viewer knows we are alive.
                let Some(prev) = last.as_ref() else { continue };
                if !force_key && last_sent.elapsed() < Duration::from_secs(1) {
                    continue;
                }
                Buf(prev.0.clone())
            }
        };

        let want_bps = if sharpen { pacer.bps.saturating_mul(SHARPEN_BOOST) } else { pacer.bps };
        if want_bps != sent_bps {
            enc.set_bitrate(want_bps);
            sent_bps = want_bps;
        }
        let (data, key) = enc.encode(&buf.0, force_key)?;
        sharpened |= sharpen;
        if !key && data.len() as u32 > pacer.bps / 8 / prof.fps / 8 {
            last_motion = Instant::now();
            sharpened = false;
        }
        if data.is_empty() {
            continue;
        }
        let send_start = Instant::now();
        if tx.blocking_send(frame(key, cap.width, cap.height, region, &data)).is_err() {
            return Ok(());
        }
        last_sent = Instant::now();
        // A sharpening frame is big on purpose: it must not make the link look slow.
        if !sharpen {
            pacer.sent(send_start.elapsed(), frame_time, &prof);
        }
    }
    Ok(())
}
