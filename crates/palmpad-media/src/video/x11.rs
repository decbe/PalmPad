//! Linux X11 screen capture without an XDG portal.
//!
//! XFCE/X11 has no `org.freedesktop.impl.portal.ScreenCast` backend in Ubuntu
//! 24.04 (the Xapp backend only implements Screenshot/Wallpaper and the GNOME
//! backend needs Mutter), so the portal path cannot work there. Capture the
//! root window directly with MIT-SHM (falling back to XGetImage) and reuse the
//! shared I420 + OpenH264 pipeline.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use x11rb::connection::Connection;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder, Screen};
use x11rb::rust_connection::RustConnection;

use super::convert::{fit_dimensions, scale_convert_to_i420, PixelFormat, RawFrame};
use super::encode::{
    acknowledge_keyframe_requests, bitrate_changed, build_encoder, encode_i420, EncoderState,
};
use super::{EncodedVideoFrame, VideoBackend, VideoConfig, VideoCursor, VideoStatus};

/// Whether this session should use direct X11 capture instead of the portal.
///
/// Wayland sessions keep the portal (XWayland only shows X11 windows, so a
/// root-window grab would miss native Wayland surfaces). X11 sessions such as
/// XFCE use the direct backend regardless of whether a portal happens to be
/// installed.
pub(crate) fn preferred_for_session() -> bool {
    match std::env::var("PALMPAD_VIDEO_BACKEND").ok().as_deref() {
        Some("x11") => return true,
        Some("portal") => return false,
        _ => {}
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return false;
    }
    if std::env::var("XDG_SESSION_TYPE").is_ok_and(|value| value.eq_ignore_ascii_case("wayland")) {
        return false;
    }
    std::env::var_os("DISPLAY").is_some()
}

struct StatusState {
    enabled: bool,
    capturing: bool,
    detail: Option<String>,
    width: u32,
    height: u32,
    fps: u32,
}

pub(crate) struct X11VideoBackend {
    config: VideoConfig,
    available: bool,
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

impl X11VideoBackend {
    pub(crate) fn new(config: VideoConfig, _runtime: tokio::runtime::Handle) -> Self {
        let config = VideoConfig {
            max_width: config.max_width.max(160) & !1,
            max_height: config.max_height.max(120) & !1,
            max_fps: config.max_fps.clamp(5, 60),
            bitrate_kbps: config.bitrate_kbps.clamp(300, 12_000),
        };
        let probe = probe_display();
        let (available, detail, width, height) = match probe {
            Ok((screen_w, screen_h)) => {
                let (cap_w, cap_h) = capture_dims(screen_w, screen_h);
                let fit = fit_dimensions(cap_w, cap_h, config.max_width, config.max_height);
                (true, None, fit.0, fit.1)
            }
            Err(error) => (false, Some(error), config.max_width, config.max_height),
        };
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(None);
        Self {
            config,
            available,
            status: Arc::new(Mutex::new(StatusState {
                enabled: false,
                capturing: false,
                detail,
                width,
                height,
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

impl Drop for X11VideoBackend {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

impl VideoBackend for X11VideoBackend {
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
            generation,
            shared_generation: self.generation.clone(),
        };
        match std::thread::Builder::new()
            .name("palmpad-x11-video".into())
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

fn probe_display() -> Result<(u32, u32), String> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|error| format!("无法连接 X11 显示：{error}"))?;
    let screen = &conn.setup().roots[screen_num];
    let _ = pixel_layout(&conn, screen)?;
    let width = (screen.width_in_pixels as u32).max(2);
    let height = (screen.height_in_pixels as u32).max(2);
    Ok((width, height))
}

fn capture_dims(width: u32, height: u32) -> (u32, u32) {
    let even = |value: u32| {
        let value = value.max(2);
        if value & 1 == 0 {
            value
        } else {
            value - 1
        }
    };
    (even(width), even(height))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PixelLayout {
    bits_per_pixel: u8,
    scanline_pad: u8,
}

impl PixelLayout {
    fn new(bits_per_pixel: u8, scanline_pad: u8, order: ImageOrder) -> Result<Self, String> {
        if order != ImageOrder::LSB_FIRST {
            return Err("不支持的 X11 图像字节序".to_owned());
        }
        if bits_per_pixel != 24 && bits_per_pixel != 32 {
            return Err(format!("不支持的 X11 像素格式：{bits_per_pixel} bpp"));
        }
        if scanline_pad == 0 || !scanline_pad.is_multiple_of(8) {
            return Err(format!("无效的 X11 行对齐：{scanline_pad}"));
        }
        Ok(Self {
            bits_per_pixel,
            scanline_pad,
        })
    }

    fn stride(self, width: u32) -> usize {
        let bits = width as usize * self.bits_per_pixel as usize;
        let pad = self.scanline_pad as usize;
        let padded = bits.div_ceil(pad) * pad;
        padded / 8
    }
}

fn pixel_layout(conn: &RustConnection, screen: &Screen) -> Result<PixelLayout, String> {
    let setup = conn.setup();
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == screen.root_depth)
        .ok_or_else(|| format!("X11 根窗口深度 {} 没有对应的图像格式", screen.root_depth))?;
    PixelLayout::new(
        format.bits_per_pixel,
        format.scanline_pad,
        setup.image_byte_order,
    )
}

/// One System V shared-memory segment mapped into both this process and the
/// X server (via `ShmAttach`). Only touched by the capture worker thread.
struct ShmSegment {
    shmid: i32,
    ptr: *mut u8,
    len: usize,
}

impl ShmSegment {
    fn new(len: usize) -> Result<Self, String> {
        let len = len.max(1);
        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600) };
        if shmid < 0 {
            return Err(format!(
                "X11 共享内存创建失败：{}",
                std::io::Error::last_os_error()
            ));
        }
        let ptr = unsafe { libc::shmat(shmid, std::ptr::null(), 0) };
        if ptr == (-1isize) as *mut libc::c_void {
            let error = std::io::Error::last_os_error();
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            }
            return Err(format!("X11 共享内存映射失败：{error}"));
        }
        Ok(Self {
            shmid,
            ptr: ptr as *mut u8,
            len,
        })
    }

    fn as_slice(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for ShmSegment {
    fn drop(&mut self) {
        unsafe {
            libc::shmdt(self.ptr as *const libc::c_void);
            libc::shmctl(self.shmid, libc::IPC_RMID, std::ptr::null_mut());
        }
    }
}

/// The current X11 hardware cursor sprite and pointer position.
///
/// Root-window capture never contains the cursor: it is drawn on a separate
/// sprite plane. Like the portal and Windows backends we composite the cursor
/// into the packed frame so every viewer sees the pointer move.
struct CursorSprite {
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
    x: i32,
    y: i32,
    /// Premultiplied ARGB pixels (`0xAARRGGBB`), one per sprite pixel.
    pixels: Vec<u32>,
}

struct X11Grabber {
    conn: RustConnection,
    root: x11rb::protocol::xproto::Window,
    screen_width: u32,
    screen_height: u32,
    width: u32,
    height: u32,
    stride: usize,
    layout: PixelLayout,
    shmseg: Option<u32>,
    shm: Option<ShmSegment>,
    use_shm: bool,
    xfixes: bool,
    cursor: Option<CursorSprite>,
}

impl X11Grabber {
    fn new(
        conn: RustConnection,
        root: x11rb::protocol::xproto::Window,
        screen_width: u32,
        screen_height: u32,
        layout: PixelLayout,
    ) -> Self {
        let (width, height) = capture_dims(screen_width, screen_height);
        let stride = layout.stride(width);
        let xfixes = conn
            .xfixes_query_version(5, 0)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some();
        let mut grabber = Self {
            conn,
            root,
            screen_width: screen_width.max(1),
            screen_height: screen_height.max(1),
            width,
            height,
            stride,
            layout,
            shmseg: None,
            shm: None,
            use_shm: false,
            xfixes,
            cursor: None,
        };
        if !xfixes {
            tracing::warn!("X11 XFIXES unavailable; cursor sprite cannot be composited");
        }
        grabber.setup_capture();
        grabber
    }

    fn setup_capture(&mut self) {
        self.use_shm = false;
        let shmseg = match self.conn.generate_id() {
            Ok(id) => id,
            Err(error) => {
                tracing::warn!(%error, "X11 MIT-SHM id allocation failed; using XGetImage");
                return;
            }
        };
        let version = match self
            .conn
            .shm_query_version()
            .map_err(|error| error.to_string())
            .and_then(|cookie| cookie.reply().map_err(|error| error.to_string()))
        {
            Ok(version) => version,
            Err(error) => {
                tracing::warn!(%error, "X11 MIT-SHM unavailable; using XGetImage");
                return;
            }
        };
        if version.major_version < 1 || (version.major_version == 1 && version.minor_version < 1) {
            tracing::warn!(
                major = version.major_version,
                minor = version.minor_version,
                "X11 MIT-SHM too old; using XGetImage"
            );
            return;
        }
        let len = self.stride * self.height as usize;
        let segment = match ShmSegment::new(len) {
            Ok(segment) => segment,
            Err(error) => {
                tracing::warn!(%error, "X11 MIT-SHM segment failed; using XGetImage");
                return;
            }
        };
        let attached = self
            .conn
            .shm_attach(shmseg, segment.shmid as u32, false)
            .map_err(|error| error.to_string())
            .and_then(|cookie| cookie.check().map_err(|error| error.to_string()));
        if let Err(error) = attached {
            tracing::warn!(%error, "X11 MIT-SHM attach failed; using XGetImage");
            let _ = self.conn.shm_detach(shmseg);
            return;
        }
        self.shmseg = Some(shmseg);
        self.shm = Some(segment);
        self.use_shm = true;
    }

    fn detach_shm(&mut self) {
        if let Some(shmseg) = self.shmseg.take() {
            if let Ok(cookie) = self.conn.shm_detach(shmseg) {
                let _ = cookie.check();
            }
        }
        self.shm = None;
        self.use_shm = false;
    }

    fn geometry(&self) -> Option<(u32, u32)> {
        let reply = self.conn.get_geometry(self.root).ok()?.reply().ok()?;
        Some((reply.width as u32, reply.height as u32))
    }

    fn resize(&mut self, screen_width: u32, screen_height: u32) {
        let (width, height) = capture_dims(screen_width, screen_height);
        if width == self.width
            && height == self.height
            && screen_width.max(1) == self.screen_width
            && screen_height.max(1) == self.screen_height
        {
            return;
        }
        self.detach_shm();
        self.screen_width = screen_width.max(1);
        self.screen_height = screen_height.max(1);
        self.width = width;
        self.height = height;
        self.stride = self.layout.stride(width);
        self.setup_capture();
    }

    /// Refresh the current cursor sprite and position. Returns the normalized
    /// metadata sent to phones (and used by their pointer magnifier).
    fn refresh_cursor(&mut self) -> Option<VideoCursor> {
        if !self.xfixes {
            return None;
        }
        let reply = match self
            .conn
            .xfixes_get_cursor_image()
            .map_err(|error| error.to_string())
            .and_then(|cookie| cookie.reply().map_err(|error| error.to_string()))
        {
            Ok(reply) => reply,
            Err(error) => {
                tracing::debug!(%error, "X11 cursor image query failed");
                self.cursor = None;
                return None;
            }
        };
        let width = reply.width as u32;
        let height = reply.height as u32;
        let count = width as usize * height as usize;
        let x = i32::from(reply.x);
        let y = i32::from(reply.y);
        let visible = width > 0
            && height > 0
            && reply.cursor_image.len() >= count
            && x >= 0
            && y >= 0
            && x < self.screen_width as i32
            && y < self.screen_height as i32;
        if visible {
            self.cursor = Some(CursorSprite {
                width,
                height,
                hot_x: i32::from(reply.xhot),
                hot_y: i32::from(reply.yhot),
                x,
                y,
                pixels: reply.cursor_image[..count].to_vec(),
            });
        } else {
            self.cursor = None;
        }
        Some(VideoCursor {
            x: (x as f32 / self.screen_width as f32).clamp(0.0, 1.0),
            y: (y as f32 / self.screen_height as f32).clamp(0.0, 1.0),
            visible,
        })
    }

    /// Grab one frame. Returns `Ok(None)` when neither the screen nor the
    /// cursor changed.
    fn capture(&mut self, cached: Option<&RawFrame>) -> Result<Option<RawFrame>, String> {
        let width = self.width;
        let height = self.height;
        let needed = self.stride * height as usize;
        let mut frame = if self.use_shm {
            let shmseg = self
                .shmseg
                .ok_or_else(|| "X11 共享内存段未附加".to_owned())?;
            let shm = self
                .shm
                .as_ref()
                .ok_or_else(|| "X11 共享内存不可用".to_owned())?;
            let reply = self
                .conn
                .shm_get_image(
                    self.root,
                    0,
                    0,
                    width as u16,
                    height as u16,
                    u32::MAX,
                    ImageFormat::Z_PIXMAP.into(),
                    shmseg,
                    0,
                )
                .map_err(|error| error.to_string())?
                .reply()
                .map_err(|error| error.to_string())?;
            if reply.size as usize > shm.len || (reply.size as usize) < needed {
                return Err(format!(
                    "X11 共享内存回读尺寸异常：{} 字节（期望 {needed}）",
                    reply.size
                ));
            }
            let src = &shm.as_slice()[..needed];
            build_bgrx_frame(self.layout, width, height, self.stride, src)?
        } else {
            let mut reply = self
                .conn
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    self.root,
                    0,
                    0,
                    width as u16,
                    height as u16,
                    u32::MAX,
                )
                .map_err(|error| error.to_string())?
                .reply()
                .map_err(|error| error.to_string())?;
            if reply.data.len() < needed {
                return Err(format!(
                    "X11 图像数据不足：{} 字节（期望 {needed}）",
                    reply.data.len()
                ));
            }
            reply.data.truncate(needed);
            build_bgrx_frame(self.layout, width, height, self.stride, &reply.data)?
        };
        if let Some(cursor) = self.cursor.as_ref() {
            composite_cursor(
                &mut frame.data,
                frame.width,
                frame.height,
                frame.stride,
                cursor,
            );
        }
        if let Some(prev) = cached {
            if same_frame(prev, &frame) {
                return Ok(None);
            }
        }
        Ok(Some(frame))
    }
}

impl Drop for X11Grabber {
    fn drop(&mut self) {
        self.detach_shm();
    }
}

fn build_bgrx_frame(
    layout: PixelLayout,
    width: u32,
    height: u32,
    src_stride: usize,
    src: &[u8],
) -> Result<RawFrame, String> {
    if layout.bits_per_pixel == 32 {
        return Ok(RawFrame {
            width,
            height,
            format: PixelFormat::Bgrx,
            stride: src_stride,
            data: src.to_vec(),
        });
    }
    // 24 bpp: X11 stores B, G, R with three bytes per pixel; expand to BGRX.
    let row_bytes = width as usize * 3;
    if src.len() < src_stride * height as usize || src_stride < row_bytes {
        return Err("X11 24 位图像行宽异常".to_owned());
    }
    let dst_stride = width as usize * 4;
    let mut data = vec![0u8; dst_stride * height as usize];
    for y in 0..height as usize {
        let src_row = &src[y * src_stride..y * src_stride + row_bytes];
        let dst_row = &mut data[y * dst_stride..(y + 1) * dst_stride];
        for x in 0..width as usize {
            let source = &src_row[x * 3..x * 3 + 3];
            let target = &mut dst_row[x * 4..x * 4 + 4];
            target[0] = source[0];
            target[1] = source[1];
            target[2] = source[2];
            target[3] = 0xff;
        }
    }
    Ok(RawFrame {
        width,
        height,
        format: PixelFormat::Bgrx,
        stride: dst_stride,
        data,
    })
}

fn same_frame(prev: &RawFrame, next: &RawFrame) -> bool {
    prev.width == next.width
        && prev.height == next.height
        && prev.format == next.format
        && prev.stride == next.stride
        && prev.data.as_slice() == next.data.as_slice()
}

/// Alpha-composite the XFixes cursor into a packed BGRx frame.
///
/// XFixes cursor pixels are premultiplied ARGB (`0xAARRGGBB`), so the blend is
/// `src + dst * (1 - alpha)` — the same formula the portal cursor path uses.
fn composite_cursor(
    frame: &mut [u8],
    frame_width: u32,
    frame_height: u32,
    frame_stride: usize,
    cursor: &CursorSprite,
) {
    if cursor.width == 0 || cursor.height == 0 || cursor.pixels.is_empty() {
        return;
    }
    let left = cursor.x - cursor.hot_x;
    let top = cursor.y - cursor.hot_y;
    for y in 0..cursor.height {
        let dst_y = top + y as i32;
        if dst_y < 0 || dst_y >= frame_height as i32 {
            continue;
        }
        let row_base = y as usize * cursor.width as usize;
        for x in 0..cursor.width {
            let dst_x = left + x as i32;
            if dst_x < 0 || dst_x >= frame_width as i32 {
                continue;
            }
            let Some(&pixel) = cursor.pixels.get(row_base + x as usize) else {
                continue;
            };
            let alpha = (pixel >> 24) & 0xff;
            if alpha == 0 {
                continue;
            }
            let source_r = (pixel >> 16) & 0xff;
            let source_g = (pixel >> 8) & 0xff;
            let source_b = pixel & 0xff;
            let dst = dst_y as usize * frame_stride + dst_x as usize * 4;
            if dst + 2 >= frame.len() {
                continue;
            }
            let inv = 255 - alpha;
            let blend = |source: u32, destination: u8| -> u8 {
                (source + (destination as u32 * inv + 127) / 255).min(255) as u8
            };
            frame[dst] = blend(source_b, frame[dst]);
            frame[dst + 1] = blend(source_g, frame[dst + 1]);
            frame[dst + 2] = blend(source_r, frame[dst + 2]);
        }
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

impl WorkerContext {
    fn is_current(&self) -> bool {
        self.generation == self.shared_generation.load(Ordering::Acquire)
    }
}

fn run_worker(context: WorkerContext) {
    if let Err(error) = run_worker_inner(&context) {
        tracing::warn!(%error, "X11 screen capture failed");
        if context.is_current() {
            context.frames_tx.send_replace(None);
            context.cursor_supported.store(false, Ordering::Relaxed);
            context.cursor_tx.send_replace(Some(VideoCursor {
                x: 0.0,
                y: 0.0,
                visible: false,
            }));
            if let Ok(mut status) = context.status.lock() {
                status.capturing = false;
                status.enabled = false;
                status.detail = Some(error);
            }
        }
    } else if context.is_current() {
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

fn run_worker_inner(context: &WorkerContext) -> Result<(), String> {
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|error| format!("无法连接 X11 显示：{error}"))?;
    let screen = conn.setup().roots[screen_num].clone();
    let layout = pixel_layout(&conn, &screen)?;
    let root = screen.root;
    let screen_width = (screen.width_in_pixels as u32).max(2);
    let screen_height = (screen.height_in_pixels as u32).max(2);
    let mut grabber = X11Grabber::new(conn, root, screen_width, screen_height, layout);
    context
        .cursor_supported
        .store(grabber.xfixes, Ordering::Relaxed);
    if grabber.xfixes {
        context.cursor_tx.send_replace(Some(VideoCursor {
            x: 0.0,
            y: 0.0,
            visible: false,
        }));
    }

    let min_interval = Duration::from_micros(1_000_000 / u64::from(context.config.max_fps.max(1)));
    let mut encoder: Option<EncoderState> = None;
    let mut started = Instant::now();
    let mut last_encoded: Option<Instant> = None;
    let mut cached: Option<Arc<RawFrame>> = None;
    let mut cached_i420: Option<(Vec<u8>, u32, u32)> = None;
    let mut dirty = false;
    let mut last_geometry_check = Instant::now();
    let mut last_cursor: Option<VideoCursor> = None;

    if let Ok(mut status) = context.status.lock() {
        let fit = fit_dimensions(
            grabber.width,
            grabber.height,
            context.config.max_width,
            context.config.max_height,
        );
        status.width = fit.0;
        status.height = fit.1;
    }

    while !context.stop.load(Ordering::Relaxed) {
        let loop_start = Instant::now();

        if last_geometry_check.elapsed() >= Duration::from_secs(1) {
            last_geometry_check = Instant::now();
            if let Some((new_width, new_height)) = grabber.geometry() {
                if new_width != grabber.screen_width || new_height != grabber.screen_height {
                    grabber.resize(new_width, new_height);
                    let fit = fit_dimensions(
                        grabber.width,
                        grabber.height,
                        context.config.max_width,
                        context.config.max_height,
                    );
                    if context.is_current() {
                        if let Ok(mut status) = context.status.lock() {
                            status.width = fit.0;
                            status.height = fit.1;
                        }
                    }
                    cached = None;
                    cached_i420 = None;
                    encoder = None;
                    dirty = true;
                }
            }
        }

        if let Some(cursor) = grabber.refresh_cursor() {
            if last_cursor != Some(cursor) {
                last_cursor = Some(cursor);
                context.cursor_tx.send_replace(Some(cursor));
            }
        }

        let keyframe_seq = context.keyframe.load(Ordering::Relaxed);
        let force_keyframe = keyframe_seq > 0;
        match grabber.capture(cached.as_deref()) {
            Ok(Some(frame)) => {
                cached = Some(Arc::new(frame));
                cached_i420 = None;
                dirty = true;
            }
            Ok(None) => {}
            Err(error) => return Err(error),
        }

        let requested_bitrate = context
            .bitrate_kbps
            .load(Ordering::Relaxed)
            .clamp(200, 12_000);
        let bitrate_dirty = encoder
            .as_ref()
            .is_some_and(|current| bitrate_changed(current.bitrate_kbps, requested_bitrate));
        let ready = cached.is_some();
        let should_encode = ready && (dirty || force_keyframe || bitrate_dirty);
        let paced = last_encoded.is_none_or(|at| at.elapsed() >= min_interval) || force_keyframe;
        if should_encode && paced {
            if cached_i420.is_none() {
                if let Some(raw) = cached.as_ref() {
                    cached_i420 = scale_convert_to_i420(
                        raw,
                        context.config.max_width,
                        context.config.max_height,
                    );
                }
            }
            if let Some((i420, width, height)) = cached_i420.as_ref() {
                let width = *width;
                let height = *height;
                let needs_rebuild = match encoder.as_ref() {
                    None => true,
                    Some(current) => {
                        current.width != width
                            || current.height != height
                            || bitrate_changed(current.bitrate_kbps, requested_bitrate)
                    }
                };
                if needs_rebuild {
                    let new_encoder =
                        build_encoder(&context.config, requested_bitrate, width, height)?;
                    encoder = Some(EncoderState {
                        encoder: new_encoder,
                        bitrate_kbps: requested_bitrate,
                        width,
                        height,
                        created: Instant::now(),
                    });
                    started = Instant::now();
                    last_encoded = None;
                }
                let current = encoder.as_mut().expect("encoder built above");
                let force = force_keyframe || current.created.elapsed() < Duration::from_millis(5);
                let (data, is_keyframe) =
                    encode_i420(&mut current.encoder, i420.clone(), width, height, force)?;
                if !data.is_empty() {
                    if is_keyframe {
                        acknowledge_keyframe_requests(&context.keyframe, keyframe_seq);
                    }
                    dirty = false;
                    last_encoded = Some(Instant::now());
                    if context.is_current() {
                        let frame = EncodedVideoFrame {
                            data,
                            width,
                            height,
                            pts_ms: started.elapsed().as_millis() as u64,
                            keyframe: is_keyframe,
                            seq: context.frame_seq.fetch_add(1, Ordering::Relaxed),
                        };
                        context.frames_tx.send_replace(Some(Arc::new(frame)));
                        if let Ok(mut status) = context.status.lock() {
                            if status.enabled {
                                status.capturing = true;
                                status.width = width;
                                status.height = height;
                                status.fps = context.config.max_fps;
                                status.detail = None;
                            }
                        }
                    }
                }
            }
        }

        let elapsed = loop_start.elapsed();
        if elapsed < min_interval {
            sleep_interruptible(&context.stop, min_interval - elapsed);
        }
    }
    Ok(())
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5).min(duration));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_layout_accepts_common_x11_formats() {
        let bgrx = PixelLayout::new(32, 32, ImageOrder::LSB_FIRST).unwrap();
        assert_eq!(bgrx.stride(1920), 1920 * 4);
        let bgr = PixelLayout::new(24, 32, ImageOrder::LSB_FIRST).unwrap();
        assert_eq!(bgr.stride(1921), ((1921usize * 24).div_ceil(32) * 32) / 8);
        assert!(PixelLayout::new(16, 32, ImageOrder::LSB_FIRST).is_err());
        assert!(PixelLayout::new(32, 32, ImageOrder::MSB_FIRST).is_err());
    }

    #[test]
    fn crop_and_expand_helpers_are_even_and_bgrx() {
        assert_eq!(capture_dims(1920, 1033), (1920, 1032));
        assert_eq!(capture_dims(1, 1), (2, 2));
        let layout = PixelLayout::new(24, 32, ImageOrder::LSB_FIRST).unwrap();
        // 2x2 BGR pixels, stride 8 (padded to 32-bit scanlines).
        let src = [1u8, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0];
        let frame = build_bgrx_frame(layout, 2, 2, 8, &src).unwrap();
        assert_eq!(frame.stride, 8);
        assert_eq!(&frame.data[0..4], &[1, 2, 3, 255]);
        assert_eq!(&frame.data[4..8], &[4, 5, 6, 255]);
        assert!(same_frame(&frame, &frame.clone()));
    }

    #[test]
    fn composites_premultiplied_argb_cursor_into_bgrx() {
        let mut frame = vec![0u8; 8 * 8 * 4];
        let cursor = CursorSprite {
            width: 2,
            height: 2,
            hot_x: 1,
            hot_y: 1,
            x: 3,
            y: 3,
            // Opaque red, half-transparent premultiplied red, transparent
            // pixel, opaque green.
            pixels: vec![0xffff0000, 0x80800000, 0x00000000, 0xff00ff00],
        };
        composite_cursor(&mut frame, 8, 8, 8 * 4, &cursor);
        let pixel = |x: usize, y: usize| {
            let base = y * 32 + x * 4;
            (frame[base], frame[base + 1], frame[base + 2])
        };
        assert_eq!(pixel(2, 2), (0, 0, 255));
        assert_eq!(pixel(3, 2), (0, 0, 128));
        assert_eq!(pixel(2, 3), (0, 0, 0));
        assert_eq!(pixel(3, 3), (0, 255, 0));
    }

    #[test]
    #[ignore = "needs an X11 display; run under xvfb-run"]
    fn x11_backend_captures_a_keyframe() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let backend = X11VideoBackend::new(
            VideoConfig {
                max_width: 640,
                max_height: 480,
                max_fps: 10,
                bitrate_kbps: 800,
            },
            runtime.handle().clone(),
        );
        assert!(backend.status().available, "{:?}", backend.status().detail);
        let rx = backend.frames();
        backend.set_enabled(true);
        let mut frame = None;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(current) = rx.borrow().clone() {
                frame = Some(current);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let frame = frame.expect("X11 backend produced no frame");
        assert!(frame.keyframe);
        assert!(frame.width <= 640 && frame.height <= 480);
        assert!(frame.width % 2 == 0 && frame.height % 2 == 0);
        assert!(frame.data.len() > 4);
        backend.set_enabled(false);
        assert!(!backend.status().enabled);
        assert!(!backend.status().capturing);
    }

    #[test]
    #[ignore = "needs an X11 display; run under xvfb-run"]
    fn x11_backend_bakes_and_moves_cursor() {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::ConnectionExt as _;

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let backend = X11VideoBackend::new(
            VideoConfig {
                max_width: 640,
                max_height: 480,
                max_fps: 10,
                bitrate_kbps: 800,
            },
            runtime.handle().clone(),
        );
        assert!(backend.status().available, "{:?}", backend.status().detail);
        let frames = backend.frames();
        backend.set_enabled(true);
        let mut cursor_rx = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && cursor_rx.is_none() {
            cursor_rx = backend.cursor();
            if cursor_rx.is_none() {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let cursor_rx = cursor_rx.expect("cursor metadata receiver");
        let mut first_seq = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(frame) = frames.borrow().clone() {
                first_seq = Some(frame.seq);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let first_seq = first_seq.expect("first frame");
        let (conn, screen_num) = x11rb::connect(None).unwrap();
        let root = conn.setup().roots[screen_num].root;
        let screen_w = conn.setup().roots[screen_num].width_in_pixels as f32;
        let screen_h = conn.setup().roots[screen_num].height_in_pixels as f32;
        let target = ((screen_w * 0.25) as i16, (screen_h * 0.25) as i16);
        conn.warp_pointer(0u32, root, 0, 0, 0, 0, target.0, target.1)
            .unwrap();
        conn.flush().unwrap();
        let mut moved = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let cursor = *cursor_rx.borrow();
            if let Some(cursor) = cursor {
                if cursor.visible
                    && (cursor.x - target.0 as f32 / screen_w).abs() < 0.05
                    && (cursor.y - target.1 as f32 / screen_h).abs() < 0.05
                {
                    moved = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(moved, "cursor metadata did not follow the pointer");
        let mut new_frame = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Some(frame) = frames.borrow().clone() {
                if frame.seq > first_seq {
                    new_frame = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(new_frame, "cursor movement produced no new video frame");
        backend.set_enabled(false);
    }
}
