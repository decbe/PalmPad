//! Windows screen-video backend: DXGI capture + hardware/software H.264.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::video::convert::{self, i420_to_nv12_padded, RawFrame};
use crate::video::encode;
use crate::video::{EncodedVideoFrame, VideoBackend, VideoConfig, VideoCursor, VideoStatus};

use super::capture::{self, CaptureOutcome, DesktopCapture, MonitorInfo};
use super::encoder::WindowsMfEncoder;

struct StatusState {
    enabled: bool,
    capturing: bool,
    detail: Option<String>,
    width: u32,
    height: u32,
    fps: u32,
}

pub(crate) struct WindowsVideoBackend {
    config: VideoConfig,
    status: Arc<Mutex<StatusState>>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_supported: Arc<AtomicBool>,
    keyframe: Arc<AtomicU32>,
    frame_seq: Arc<AtomicU64>,
    bitrate_kbps: Arc<AtomicU32>,
    stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: Arc<AtomicU64>,
}

impl WindowsVideoBackend {
    pub(crate) fn new(config: VideoConfig, _runtime: tokio::runtime::Handle) -> Self {
        let config = VideoConfig {
            max_width: config.max_width.max(160) & !1,
            max_height: config.max_height.max(120) & !1,
            max_fps: config.max_fps.clamp(5, 60),
            bitrate_kbps: config.bitrate_kbps.clamp(300, 12_000),
        };
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(None);
        Self {
            config,
            status: Arc::new(Mutex::new(StatusState {
                enabled: false,
                capturing: false,
                detail: None,
                width: config.max_width,
                height: config.max_height,
                fps: config.max_fps,
            })),
            frames_tx,
            cursor_tx,
            cursor_supported: Arc::new(AtomicBool::new(false)),
            keyframe: Arc::new(AtomicU32::new(0)),
            frame_seq: Arc::new(AtomicU64::new(0)),
            bitrate_kbps: Arc::new(AtomicU32::new(config.bitrate_kbps)),
            stop: Arc::new(Mutex::new(None)),
            thread: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
        }
    }

    fn stop_worker(&self) {
        if let Some(stop) = self.stop.lock().unwrap().take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
        if let Ok(mut status) = self.status.lock() {
            status.capturing = false;
        }
        self.frames_tx.send_replace(None);
        self.cursor_supported.store(false, Ordering::Relaxed);
        self.cursor_tx.send_replace(Some(VideoCursor {
            x: 0.0,
            y: 0.0,
            visible: false,
        }));
    }
}

impl Drop for WindowsVideoBackend {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

impl VideoBackend for WindowsVideoBackend {
    fn status(&self) -> VideoStatus {
        let status = self.status.lock().unwrap();
        VideoStatus {
            available: true,
            enabled: status.enabled,
            capturing: status.capturing,
            width: status.width,
            height: status.height,
            max_width: self.config.max_width,
            max_height: self.config.max_height,
            fps: status.fps,
            bitrate_kbps: self.bitrate_kbps.load(Ordering::Relaxed),
            detail: status.detail.clone(),
        }
    }

    fn set_enabled(&self, enabled: bool) {
        {
            let mut status = self.status.lock().unwrap();
            if status.enabled == enabled {
                return;
            }
            status.enabled = enabled;
            status.capturing = false;
            status.detail = if enabled {
                Some("正在启动屏幕采集…".to_owned())
            } else {
                None
            };
        }
        if !enabled {
            self.stop_worker();
            return;
        }
        self.frames_tx.send_replace(None);
        self.cursor_supported.store(false, Ordering::Relaxed);
        self.keyframe.store(0, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::AcqRel);
        let generation = self.generation.load(Ordering::Acquire);
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.lock().unwrap() = Some(stop.clone());
        let context = WorkerContext {
            config: self.config,
            stop,
            status: self.status.clone(),
            frames_tx: self.frames_tx.clone(),
            cursor_tx: self.cursor_tx.clone(),
            cursor_supported: self.cursor_supported.clone(),
            keyframe: self.keyframe.clone(),
            frame_seq: self.frame_seq.clone(),
            bitrate_kbps: self.bitrate_kbps.clone(),
            generation,
            shared_generation: self.generation.clone(),
        };
        match std::thread::Builder::new()
            .name("palmpad-win-video".into())
            .spawn(move || run_worker(context))
        {
            Ok(handle) => *self.thread.lock().unwrap() = Some(handle),
            Err(error) => {
                let mut status = self.status.lock().unwrap();
                status.enabled = false;
                status.detail = Some(format!("无法启动视频线程：{error}"));
            }
        }
    }

    fn frames(&self) -> watch::Receiver<Option<Arc<EncodedVideoFrame>>> {
        self.frames_tx.subscribe()
    }

    fn cursor(&self) -> Option<watch::Receiver<Option<VideoCursor>>> {
        self.cursor_supported
            .load(Ordering::Relaxed)
            .then(|| self.cursor_tx.subscribe())
    }

    fn request_keyframe(&self) {
        self.keyframe.fetch_add(1, Ordering::Relaxed);
    }

    fn set_bitrate(&self, bitrate_kbps: u32) {
        self.bitrate_kbps
            .store(bitrate_kbps.clamp(200, 12_000), Ordering::Relaxed);
    }
}

struct WorkerContext {
    config: VideoConfig,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<StatusState>>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_supported: Arc<AtomicBool>,
    keyframe: Arc<AtomicU32>,
    frame_seq: Arc<AtomicU64>,
    bitrate_kbps: Arc<AtomicU32>,
    generation: u64,
    shared_generation: Arc<AtomicU64>,
}

enum Encoder {
    Mf(WindowsMfEncoder),
    Software {
        encoder: Box<openh264::encoder::Encoder>,
        bitrate_kbps: u32,
    },
}

impl Encoder {
    fn build(
        config: &VideoConfig,
        width: u32,
        height: u32,
        bitrate_kbps: u32,
        allow_hardware: bool,
    ) -> Result<Self, String> {
        if allow_hardware {
            match WindowsMfEncoder::new(config, width, height, bitrate_kbps) {
                Ok(encoder) => {
                    tracing::info!(
                        hardware = encoder.is_hardware(),
                        width,
                        height,
                        "Media Foundation H.264 encoder ready"
                    );
                    return Ok(Self::Mf(encoder));
                }
                Err(error) => {
                    tracing::warn!(%error, "Media Foundation H.264 unavailable; using OpenH264");
                }
            }
        }
        let encoder = encode::build_encoder(config, bitrate_kbps, width, height)?;
        Ok(Self::Software {
            encoder: Box::new(encoder),
            bitrate_kbps,
        })
    }

    fn width_height(&self, software_dims: (u32, u32)) -> (u32, u32) {
        match self {
            Self::Mf(encoder) => encoder.dimensions(),
            Self::Software { .. } => software_dims,
        }
    }

    fn encode(
        &mut self,
        i420: &[u8],
        width: u32,
        height: u32,
        force_keyframe: bool,
    ) -> Result<Option<(Vec<u8>, bool)>, String> {
        match self {
            Self::Mf(encoder) => {
                let stride = encoder.stride();
                let nv12 = i420_to_nv12_padded(i420, width as usize, height as usize, stride)
                    .ok_or_else(|| "I420 to NV12 conversion failed".to_owned())?;
                encoder.encode_nv12(&nv12, force_keyframe)
            }
            Self::Software { encoder, .. } => {
                let (data, keyframe) = encode::encode_i420(
                    encoder.as_mut(),
                    i420.to_vec(),
                    width,
                    height,
                    force_keyframe,
                )?;
                if data.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some((data, keyframe)))
                }
            }
        }
    }

    fn set_bitrate(&mut self, _config: &VideoConfig, bitrate_kbps: u32) -> Result<(), String> {
        match self {
            Self::Mf(encoder) => {
                encoder.set_bitrate(bitrate_kbps);
                Ok(())
            }
            Self::Software {
                encoder: _,
                bitrate_kbps: current,
            } => {
                // The caller rebuilt the software encoder when the rate moved
                // by 20%; just keep the stored value in sync.
                *current = bitrate_kbps;
                Ok(())
            }
        }
    }
}

fn run_worker(context: WorkerContext) {
    capture::init_thread_dpi_awareness();
    let com = unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        )
    };
    let _com_guard = ComGuard {
        active: com.is_ok(),
    };

    let min_interval = Duration::from_micros(1_000_000 / u64::from(context.config.max_fps.max(1)));
    let mut monitor: Option<MonitorInfo> = match capture::select_monitor() {
        Ok(current) => Some(current),
        Err(error) => {
            set_detail(&context.status, Some(error));
            None
        }
    };
    let mut capture: Option<DesktopCapture> = None;
    let mut encoder: Option<Encoder> = None;
    let mut encoder_dims: (u32, u32) = (0, 0);
    let mut allow_hardware = true;
    let mut cached_frame: Option<Arc<RawFrame>> = None;
    let mut cached_i420: Option<(Vec<u8>, u32, u32)> = None;
    let mut last_encoded: Option<Instant> = None;
    let mut dirty = false;
    let mut started = Instant::now();
    let mut last_monitor_refresh = Instant::now();
    let mut last_capture_error: Option<String> = None;

    while !context.stop.load(Ordering::Relaxed) {
        if last_monitor_refresh.elapsed() > Duration::from_secs(2) {
            last_monitor_refresh = Instant::now();
            match capture::select_monitor() {
                Ok(current) => {
                    let changed = monitor.as_ref().is_none_or(|old| !old.matches(&current));
                    if changed {
                        monitor = Some(current);
                        capture = None;
                    }
                }
                Err(error) => {
                    set_detail(&context.status, Some(error));
                }
            }
        }
        let Some(current_monitor) = monitor.as_ref() else {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        };

        if capture.is_none() {
            match DesktopCapture::new(current_monitor) {
                Ok(new_capture) => {
                    capture = Some(new_capture);
                    context.cursor_supported.store(true, Ordering::Relaxed);
                    last_capture_error = None;
                }
                Err(error) => {
                    if last_capture_error.as_deref() != Some(error.as_str()) {
                        tracing::warn!(%error, "Windows screen capture unavailable");
                        last_capture_error = Some(error.clone());
                    }
                    set_detail(&context.status, Some(error));
                    sleep_interruptible(&context.stop, Duration::from_millis(500));
                    continue;
                }
            }
        }
        let Some(capture_ref) = capture.as_mut() else {
            continue;
        };

        // Cursor metadata is refreshed even when the desktop is static.
        let cursor = capture::query_cursor(current_monitor);
        context.cursor_tx.send_replace(Some(cursor));

        let keyframe_seq = context.keyframe.load(Ordering::Relaxed);
        let force_keyframe = keyframe_seq > 0;
        let timeout_ms = if let Some(last) = last_encoded {
            let elapsed = last.elapsed();
            if elapsed < min_interval {
                (min_interval - elapsed).as_millis().clamp(1, 1000) as u32
            } else {
                min_interval.as_millis().clamp(1, 1000) as u32
            }
        } else {
            min_interval.as_millis().clamp(1, 1000) as u32
        };
        let outcome = capture_ref.capture(timeout_ms);
        let (frame_opt, capture_lost) = match outcome {
            Ok(CaptureOutcome::Frame(frame)) => (Some(Arc::new(frame)), false),
            Ok(CaptureOutcome::NoChange) => (None, false),
            Ok(CaptureOutcome::Lost) => (None, true),
            Err(error) => {
                if last_capture_error.as_deref() != Some(error.as_str()) {
                    tracing::warn!(%error, "Windows screen capture failed; reacquiring");
                    last_capture_error = Some(error);
                }
                capture = None;
                continue;
            }
        };

        if capture_lost {
            capture = None;
            context.keyframe.fetch_add(1, Ordering::Relaxed);
            sleep_interruptible(&context.stop, Duration::from_millis(40));
            continue;
        }
        if let Some(frame) = frame_opt {
            cached_i420 = None;
            cached_frame = Some(frame);
            dirty = true;
        }

        let should_encode = (dirty || force_keyframe) && cached_frame.is_some();
        if !should_encode {
            continue;
        }
        if let Some(last) = last_encoded {
            if !force_keyframe && last.elapsed() < min_interval {
                continue;
            }
        }
        let Some(frame) = cached_frame.as_ref() else {
            continue;
        };

        // Convert/scale only when we have a fresh frame or the cached I420
        // belongs to a previous resolution.
        let need_convert = cached_i420.is_none();
        if need_convert {
            match convert::scale_convert_to_i420(
                frame,
                context.config.max_width,
                context.config.max_height,
            ) {
                Some((yuv, width, height)) => cached_i420 = Some((yuv, width, height)),
                None => continue,
            }
        }
        let Some((i420, width, height)) = cached_i420.as_ref() else {
            continue;
        };
        let requested_bitrate = context
            .bitrate_kbps
            .load(Ordering::Relaxed)
            .clamp(200, 12_000);
        let needs_rebuild = match encoder.as_ref() {
            None => true,
            Some(current) => {
                encoder_dims != (*width, *height)
                    || match current {
                        Encoder::Software {
                            bitrate_kbps: current_rate,
                            ..
                        } => encode::bitrate_changed(*current_rate, requested_bitrate),
                        Encoder::Mf(_) => false,
                    }
            }
        };
        if needs_rebuild {
            match Encoder::build(
                &context.config,
                *width,
                *height,
                requested_bitrate,
                allow_hardware,
            ) {
                Ok(new_encoder) => {
                    encoder_dims = new_encoder.width_height((*width, *height));
                    encoder = Some(new_encoder);
                    started = Instant::now();
                    last_encoded = None;
                }
                Err(error) => {
                    set_detail(&context.status, Some(error));
                    sleep_interruptible(&context.stop, Duration::from_millis(200));
                    continue;
                }
            }
        }
        let Some(current_encoder) = encoder.as_mut() else {
            continue;
        };
        if let Err(error) = current_encoder.set_bitrate(&context.config, requested_bitrate) {
            tracing::warn!(%error, "video bitrate update failed");
        }
        let force = force_keyframe || started.elapsed() < Duration::from_millis(5);
        let encode_result = current_encoder.encode(i420, *width, *height, force);
        let (data, keyframe) = match encode_result {
            Ok(Some(result)) => result,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(%error, "H.264 encode failed; switching to software encoder");
                if matches!(current_encoder, Encoder::Mf(_)) {
                    allow_hardware = false;
                    encoder = None;
                    continue;
                }
                set_detail(&context.status, Some(error));
                sleep_interruptible(&context.stop, Duration::from_millis(100));
                continue;
            }
        };
        if keyframe {
            encode::acknowledge_keyframe_requests(&context.keyframe, keyframe_seq);
        }
        dirty = false;
        last_encoded = Some(Instant::now());
        let frame = EncodedVideoFrame {
            data,
            width: *width,
            height: *height,
            pts_ms: started.elapsed().as_millis() as u64,
            keyframe,
            seq: context.frame_seq.fetch_add(1, Ordering::Relaxed),
        };
        if context.generation == context.shared_generation.load(Ordering::Acquire) {
            context.frames_tx.send_replace(Some(Arc::new(frame)));
            if let Ok(mut status) = context.status.lock() {
                if status.enabled {
                    status.capturing = true;
                    status.width = *width;
                    status.height = *height;
                    status.fps = context.config.max_fps;
                    status.detail = None;
                }
            }
        }
    }

    if context.generation == context.shared_generation.load(Ordering::Acquire) {
        context.frames_tx.send_replace(None);
        context.cursor_supported.store(false, Ordering::Relaxed);
        context.cursor_tx.send_replace(Some(VideoCursor {
            x: 0.0,
            y: 0.0,
            visible: false,
        }));
        if let Ok(mut status) = context.status.lock() {
            status.capturing = false;
            if status.enabled {
                status.detail = Some("屏幕采集已停止".to_owned());
            }
        }
    }
}

fn set_detail(status: &Arc<Mutex<StatusState>>, detail: Option<String>) {
    if let Ok(mut status) = status.lock() {
        status.detail = detail;
    }
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5).min(duration));
    }
}

struct ComGuard {
    active: bool,
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}
