//! macOS screen-video backend over ScreenCaptureKit + VideoToolbox.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::watch;

use crate::video::convert::fit_dimensions;
use crate::video::encode::h264_profile_level_idc;
use crate::video::{EncodedVideoFrame, VideoBackend, VideoConfig, VideoCursor, VideoStatus};

use super::ffi;

struct StatusState {
    enabled: bool,
    capturing: bool,
    detail: Option<String>,
    width: u32,
    height: u32,
    fps: u32,
}

pub(crate) struct MacVideoBackend {
    config: VideoConfig,
    available: bool,
    status: Arc<Mutex<StatusState>>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_supported: Arc<AtomicBool>,
    keyframe: Arc<AtomicU32>,
    frame_seq: Arc<AtomicU64>,
    bitrate_kbps: Arc<AtomicU32>,
    permission_requested: Arc<AtomicBool>,
    stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    generation: Arc<AtomicU64>,
}

impl MacVideoBackend {
    pub(crate) fn new(config: VideoConfig) -> Self {
        let config = VideoConfig {
            max_width: config.max_width.max(160) & !1,
            max_height: config.max_height.max(120) & !1,
            max_fps: config.max_fps.clamp(5, 60),
            bitrate_kbps: config.bitrate_kbps.clamp(300, 12_000),
        };
        let available = unsafe { ffi::pm_mac_video_available() != 0 };
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(None);
        Self {
            config,
            available,
            status: Arc::new(Mutex::new(StatusState {
                enabled: false,
                capturing: false,
                detail: if available {
                    None
                } else {
                    Some("屏幕采集需要 macOS 12.3 或更高版本".to_owned())
                },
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
            permission_requested: Arc::new(AtomicBool::new(false)),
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

impl Drop for MacVideoBackend {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

impl VideoBackend for MacVideoBackend {
    fn status(&self) -> VideoStatus {
        let status = self.status.lock().unwrap();
        VideoStatus {
            available: self.available,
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
        if !self.available {
            return;
        }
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
            permission_requested: self.permission_requested.clone(),
            generation,
            shared_generation: self.generation.clone(),
        };
        match std::thread::Builder::new()
            .name("palmpad-mac-video".into())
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
    permission_requested: Arc<AtomicBool>,
    generation: u64,
    shared_generation: Arc<AtomicU64>,
}

fn select_display() -> u32 {
    if let Ok(value) = std::env::var("PALMPAD_VIDEO_DISPLAY") {
        let value = value.trim();
        if !value.is_empty() && !value.eq_ignore_ascii_case("main") {
            if let Ok(index) = value.parse::<u32>() {
                let id = unsafe { ffi::pm_mac_display_id_at(index) };
                if id != 0 {
                    return id;
                }
            }
        }
    }
    unsafe { ffi::pm_mac_main_display() }
}

fn display_pixel_size(display_id: u32) -> (u32, u32) {
    let mut width = 0u32;
    let mut height = 0u32;
    let ok = unsafe { ffi::pm_mac_display_pixel_size(display_id, &mut width, &mut height) };
    if ok != 0 && width >= 16 && height >= 16 {
        (width, height)
    } else {
        (1920, 1080)
    }
}

fn should_request_permission(context: &WorkerContext) -> bool {
    let trusted = unsafe { ffi::pm_mac_screen_capture_preflight() != 0 };
    if trusted {
        return true;
    }
    if !context.permission_requested.swap(true, Ordering::Relaxed) {
        unsafe {
            ffi::pm_mac_request_screen_capture();
        }
    }
    if unsafe { ffi::pm_mac_screen_capture_preflight() != 0 } {
        return true;
    }
    set_detail(
        &context.status,
        Some(
            "需要「屏幕录制」权限：系统设置 → 隐私与安全性 → 屏幕录制，授权后重新启动 PalmPad"
                .to_owned(),
        ),
    );
    false
}

fn run_worker(context: WorkerContext) {
    let display_id = select_display();
    let (source_w, source_h) = display_pixel_size(display_id);
    let (fit_w, fit_h) = fit_dimensions(
        source_w,
        source_h,
        context.config.max_width,
        context.config.max_height,
    );
    let fit_w = fit_w.max(16);
    let fit_h = fit_h.max(16);
    let (_, _, level_idc) = h264_profile_level_idc(&context.config);

    'outer: while !context.stop.load(Ordering::Relaxed) {
        if !should_request_permission(&context) {
            sleep_interruptible(&context.stop, Duration::from_millis(500));
            continue;
        }
        let bitrate_bps = context
            .bitrate_kbps
            .load(Ordering::Relaxed)
            .clamp(200, 12_000)
            .saturating_mul(1000);
        let start = unsafe {
            ffi::pm_mac_video_start(
                display_id,
                fit_w,
                fit_h,
                context.config.max_fps,
                bitrate_bps,
                u32::from(level_idc),
            )
        };
        if start != 0 {
            let error = ffi::last_error();
            let detail = if start == ffi::ERR_PERMISSION {
                "需要「屏幕录制」权限：系统设置 → 隐私与安全性 → 屏幕录制，授权后重新启动 PalmPad"
                    .to_owned()
            } else if start == ffi::ERR_UNSUPPORTED {
                "屏幕采集需要 macOS 12.3 或更高版本".to_owned()
            } else {
                format!("屏幕采集启动失败：{error}")
            };
            tracing::warn!(%detail, "macOS screen capture failed to start");
            set_detail(&context.status, Some(detail));
            sleep_interruptible(&context.stop, Duration::from_millis(700));
            continue;
        }

        let started = Instant::now();
        let mut last_native_seq = 0u32;
        let mut handled_keyframes = context.keyframe.load(Ordering::Relaxed);
        let mut applied_bitrate = bitrate_bps;
        let mut last_cursor: Option<VideoCursor> = None;
        let mut last_cursor_at: Option<Instant> = None;
        context.cursor_supported.store(true, Ordering::Relaxed);
        if let Ok(mut status) = context.status.lock() {
            status.width = fit_w;
            status.height = fit_h;
            status.fps = context.config.max_fps;
            status.detail = None;
        }

        loop {
            if context.stop.load(Ordering::Relaxed) {
                break 'outer;
            }
            if unsafe { ffi::pm_mac_video_is_active() } == 0 {
                let error = ffi::last_error();
                set_detail(&context.status, Some(format!("屏幕采集已停止：{error}")));
                break;
            }

            let current_bitrate = context
                .bitrate_kbps
                .load(Ordering::Relaxed)
                .clamp(200, 12_000)
                .saturating_mul(1000);
            if current_bitrate != applied_bitrate {
                unsafe {
                    ffi::pm_mac_video_set_bitrate(current_bitrate);
                }
                applied_bitrate = current_bitrate;
            }

            let requested = context.keyframe.load(Ordering::Relaxed);
            if requested != handled_keyframes {
                unsafe {
                    ffi::pm_mac_video_request_keyframe();
                }
                handled_keyframes = requested;
            }

            if last_cursor_at.is_none_or(|at| at.elapsed() >= Duration::from_millis(33)) {
                last_cursor_at = Some(Instant::now());
                let mut x = 0.0f32;
                let mut y = 0.0f32;
                let mut visible = 0i32;
                if unsafe { ffi::pm_mac_cursor(display_id, &mut x, &mut y, &mut visible) } != 0 {
                    let cursor = VideoCursor {
                        x,
                        y,
                        visible: visible != 0,
                    };
                    if last_cursor != Some(cursor) {
                        last_cursor = Some(cursor);
                        context.cursor_tx.send_replace(Some(cursor));
                    }
                }
            }

            let mut out_w = 0u32;
            let mut out_h = 0u32;
            let mut out_seq = 0u32;
            let mut out_key = 0i32;
            let mut out_data: *mut u8 = std::ptr::null_mut();
            let mut out_len = 0usize;
            let got = unsafe {
                ffi::pm_mac_video_take_frame(
                    last_native_seq,
                    &mut out_w,
                    &mut out_h,
                    &mut out_seq,
                    &mut out_key,
                    &mut out_data,
                    &mut out_len,
                )
            };
            if got != 0 && !out_data.is_null() && out_len > 0 {
                let data = unsafe { std::slice::from_raw_parts(out_data, out_len) }.to_vec();
                unsafe {
                    ffi::pm_mac_free(out_data as *mut c_void);
                }
                last_native_seq = out_seq;
                let keyframe = out_key != 0;
                let frame = EncodedVideoFrame {
                    data,
                    width: out_w,
                    height: out_h,
                    pts_ms: started.elapsed().as_millis() as u64,
                    keyframe,
                    seq: context.frame_seq.fetch_add(1, Ordering::Relaxed),
                };
                if context.generation == context.shared_generation.load(Ordering::Acquire) {
                    context.frames_tx.send_replace(Some(Arc::new(frame)));
                    if let Ok(mut status) = context.status.lock() {
                        if status.enabled {
                            status.capturing = true;
                            status.width = out_w;
                            status.height = out_h;
                            status.fps = context.config.max_fps;
                            status.detail = None;
                        }
                    }
                }
            }
            sleep_interruptible(&context.stop, Duration::from_millis(5));
        }

        unsafe {
            ffi::pm_mac_video_stop();
        }
        if context.generation == context.shared_generation.load(Ordering::Acquire) {
            context.cursor_supported.store(false, Ordering::Relaxed);
            context.cursor_tx.send_replace(Some(VideoCursor {
                x: 0.0,
                y: 0.0,
                visible: false,
            }));
            if let Ok(mut status) = context.status.lock() {
                status.capturing = false;
            }
        }
        sleep_interruptible(&context.stop, Duration::from_millis(300));
    }

    unsafe {
        ffi::pm_mac_video_stop();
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
