//! Linux GNOME/Wayland screen capture: xdg-desktop-portal ScreenCast + PipeWire
//! video stream + OpenH264 software encoder.
//!
//! The portal dialog is triggered when the desktop user enables screen
//! sharing; the selected monitor becomes a PipeWire node whose frames are
//! copied, scaled to the configured maximum size, converted to I420 and
//! encoded to Annex-B H.264 for the WebRTC writer.

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType, Stream};
use ashpd::desktop::{PersistMode, Session};
use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Level,
    Profile, RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVBuffer;
use openh264::OpenH264API;
use pipewire as pw;
use pw::properties::properties;
use tokio::sync::watch;

use super::{EncodedVideoFrame, VideoBackend, VideoConfig, VideoCursor, VideoStatus};

const STREAM_NAME: &str = "palm-pad-screen";

fn init_pipewire() {
    static INIT: Once = Once::new();
    INIT.call_once(pw::init);
}

struct StatusState {
    enabled: bool,
    capturing: bool,
    detail: Option<String>,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
}

pub struct PortalVideoBackend {
    config: VideoConfig,
    runtime: tokio::runtime::Handle,
    restore_path: Option<PathBuf>,
    status: Arc<Mutex<StatusState>>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_supported: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    bitrate_kbps: Arc<AtomicU32>,
    stop: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PortalVideoBackend {
    pub fn new(
        config: VideoConfig,
        runtime: tokio::runtime::Handle,
        restore_token_path: Option<PathBuf>,
    ) -> Self {
        let config = VideoConfig {
            max_width: (config.max_width.max(160) & !1),
            max_height: (config.max_height.max(120) & !1),
            max_fps: config.max_fps.clamp(5, 60),
            bitrate_kbps: config.bitrate_kbps.clamp(300, 12_000),
        };
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(None);
        Self {
            config,
            runtime,
            restore_path: restore_token_path,
            status: Arc::new(Mutex::new(StatusState {
                enabled: false,
                capturing: false,
                detail: None,
                width: config.max_width,
                height: config.max_height,
                fps: config.max_fps,
                bitrate_kbps: config.bitrate_kbps,
            })),
            frames_tx,
            cursor_tx,
            cursor_supported: Arc::new(AtomicBool::new(false)),
            keyframe: Arc::new(AtomicBool::new(false)),
            bitrate_kbps: Arc::new(AtomicU32::new(config.bitrate_kbps)),
            stop: Arc::new(Mutex::new(None)),
            task: Mutex::new(None),
        }
    }

    fn restore_token(&self) -> Option<String> {
        let path = self.restore_path.as_ref()?;
        std::fs::read_to_string(path)
            .ok()
            .map(|token| token.trim().to_owned())
            .filter(|token| !token.is_empty())
    }
}

impl VideoBackend for PortalVideoBackend {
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
            if enabled == status.enabled {
                return;
            }
            status.enabled = enabled;
            status.capturing = false;
            status.detail = if enabled {
                Some("正在选择要共享的屏幕…".to_owned())
            } else {
                None
            };
        }
        if !enabled {
            if let Some(stop) = self.stop.lock().unwrap().take() {
                stop.store(true, Ordering::Relaxed);
            }
            if let Some(task) = self.task.lock().unwrap().take() {
                task.abort();
            }
            self.frames_tx.send_replace(None);
            self.cursor_supported.store(false, Ordering::Relaxed);
            self.cursor_tx.send_replace(Some(VideoCursor {
                x: 0.0,
                y: 0.0,
                visible: false,
            }));
            return;
        }

        self.frames_tx.send_replace(None);
        self.cursor_supported.store(false, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.lock().unwrap() = Some(stop.clone());
        let context = PipelineContext {
            config: self.config,
            restore_token_path: self.restore_path.clone(),
            stop,
            status: self.status.clone(),
            frames_tx: self.frames_tx.clone(),
            cursor_tx: self.cursor_tx.clone(),
            cursor_supported: self.cursor_supported.clone(),
            keyframe: self.keyframe.clone(),
            bitrate_kbps: self.bitrate_kbps.clone(),
        };
        let restore_token = self.restore_token();
        let handle = self
            .runtime
            .spawn(async move { run_pipeline(context, restore_token).await });
        *self.task.lock().unwrap() = Some(handle);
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
        self.keyframe.store(true, Ordering::Relaxed);
    }

    fn set_bitrate(&self, bitrate_kbps: u32) {
        self.bitrate_kbps
            .store(bitrate_kbps.clamp(200, 12_000), Ordering::Relaxed);
    }
}

struct PipelineContext {
    config: VideoConfig,
    restore_token_path: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<StatusState>>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_supported: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    bitrate_kbps: Arc<AtomicU32>,
}

struct PortalCapture {
    _proxy: Screencast<'static>,
    _session: Session<'static, Screencast<'static>>,
    node_id: u32,
    fd: OwnedFd,
    restore_token: Option<String>,
    size: Option<(u32, u32)>,
    cursor_metadata: bool,
}

async fn open_portal(restore_token: Option<&str>) -> Result<PortalCapture, String> {
    let proxy: Screencast<'static> = Screencast::new()
        .await
        .map_err(|error| format!("ScreenCast portal unavailable: {error}"))?;
    let session = proxy
        .create_session()
        .await
        .map_err(|error| format!("portal CreateSession failed: {error}"))?;
    let persist = PersistMode::Application;
    // Cursor metadata lets the phone follow the PC pointer. Older portals
    // (for example wlroots without metadata support) keep the embedded cursor
    // and simply do not advertise the pointer-following mode.
    let cursor_metadata = proxy
        .available_cursor_modes()
        .await
        .map(|modes| modes.contains(CursorMode::Metadata))
        .unwrap_or(false);
    let cursor_mode = if cursor_metadata {
        CursorMode::Metadata
    } else {
        CursorMode::Embedded
    };
    let select = proxy
        .select_sources(
            &session,
            cursor_mode,
            SourceType::Monitor.into(),
            false,
            restore_token,
            persist,
        )
        .await
        .map_err(|error| format!("portal SelectSources failed: {error}"))?;
    select
        .response()
        .map_err(|error| format!("portal SelectSources rejected: {error}"))?;
    let response = proxy
        .start(&session, None)
        .await
        .map_err(|error| format!("portal Start failed: {error}"))?
        .response()
        .map_err(|error| format!("屏幕选择已取消: {error}"))?;
    let stream: Stream = response
        .streams()
        .first()
        .cloned()
        .ok_or_else(|| "portal did not return a screen stream".to_owned())?;
    let node_id = stream.pipe_wire_node_id();
    let size = stream.size().and_then(|(width, height)| {
        if width > 0 && height > 0 {
            Some((width as u32, height as u32))
        } else {
            None
        }
    });
    let restore_token = response.restore_token().map(str::to_owned);
    let fd = proxy
        .open_pipe_wire_remote(&session)
        .await
        .map_err(|error| format!("portal OpenPipeWireRemote failed: {error}"))?;
    Ok(PortalCapture {
        _proxy: proxy,
        _session: session,
        node_id,
        fd,
        restore_token,
        size,
        cursor_metadata,
    })
}

async fn run_pipeline(context: PipelineContext, restore_token: Option<String>) {
    let capture = match open_portal(restore_token.as_deref()).await {
        Ok(capture) => capture,
        Err(error) => {
            tracing::warn!(%error, "screen capture portal failed");
            if let Ok(mut status) = context.status.lock() {
                status.enabled = false;
                status.capturing = false;
                status.detail = Some(error);
            }
            context.frames_tx.send_replace(None);
            return;
        }
    };
    if let Some(token) = capture.restore_token.as_deref() {
        if let Some(path) = context.restore_token_path.as_ref() {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, token);
        }
    }
    let PortalCapture {
        _proxy,
        _session,
        node_id,
        fd,
        restore_token: _,
        size,
        cursor_metadata,
    } = capture;
    context
        .cursor_supported
        .store(cursor_metadata, Ordering::Relaxed);
    if !cursor_metadata {
        context.cursor_tx.send_replace(None);
    }
    if let Some((width, height)) = size {
        let fit = fit_dimensions(
            width,
            height,
            context.config.max_width,
            context.config.max_height,
        );
        if let Ok(mut status) = context.status.lock() {
            status.width = fit.0;
            status.height = fit.1;
            status.detail = None;
        }
    }

    let shared_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (raw_tx, raw_rx) = sync_channel::<RawFrame>(2);

    let stop_capture = context.stop.clone();
    let stop_encoder = context.stop.clone();
    let status_capture = context.status.clone();
    let status_encoder = context.status.clone();
    let error_capture = shared_error.clone();
    let error_encoder = shared_error.clone();
    let keyframe = context.keyframe.clone();
    let bitrate = context.bitrate_kbps.clone();
    let frames_tx = context.frames_tx.clone();
    let cursor_tx = context.cursor_tx.clone();
    let config = context.config;

    let error_capture_inner = error_capture.clone();
    let capture_thread = std::thread::Builder::new()
        .name("palmpad-screen".into())
        .spawn(move || {
            if let Err(error) = run_pipewire_capture(
                fd,
                node_id,
                config,
                size,
                stop_capture,
                raw_tx,
                status_capture,
                cursor_tx,
                error_capture_inner,
            ) {
                tracing::warn!(%error, "PipeWire screen capture failed");
                if let Ok(mut slot) = error_capture.lock() {
                    *slot = Some(error);
                }
            }
        });
    let error_encoder_inner = error_encoder.clone();
    let encoder_thread = std::thread::Builder::new()
        .name("palmpad-h264".into())
        .spawn(move || {
            if let Err(error) = run_encoder(
                config,
                stop_encoder,
                raw_rx,
                frames_tx,
                keyframe,
                bitrate,
                status_encoder,
                error_encoder_inner,
            ) {
                tracing::warn!(%error, "H.264 encoder failed");
                if let Ok(mut slot) = error_encoder.lock() {
                    *slot = Some(error);
                }
            }
        });
    let (Ok(capture_thread), Ok(encoder_thread)) = (capture_thread, encoder_thread) else {
        context.stop.store(true, Ordering::Relaxed);
        return;
    };

    // Keep the portal session/proxy alive and wait for a stop request or a
    // worker failure.
    loop {
        if context.stop.load(Ordering::Relaxed) {
            break;
        }
        if capture_thread.is_finished() || encoder_thread.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    context.stop.store(true, Ordering::Relaxed);
    let error = shared_error.lock().ok().and_then(|slot| slot.clone());
    let _ = tokio::task::spawn_blocking(move || {
        let _ = capture_thread.join();
        let _ = encoder_thread.join();
    })
    .await;
    drop((_proxy, _session));
    context.frames_tx.send_replace(None);
    context.cursor_supported.store(false, Ordering::Relaxed);
    context.cursor_tx.send_replace(Some(VideoCursor {
        x: 0.0,
        y: 0.0,
        visible: false,
    }));
    if let Ok(mut status) = context.status.lock() {
        status.capturing = false;
        if let Some(error) = error {
            status.enabled = false;
            status.detail = Some(error);
        } else if status.enabled {
            // Capture ended without the user turning sharing off (for
            // example the portal session was revoked).
            status.enabled = false;
            status.detail = Some("屏幕采集已停止".to_owned());
        }
    }
}

// ---------------------------------------------------------------------------
// PipeWire capture
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelFormat {
    Bgrx,
    Rgbx,
    Rgba,
    Bgra,
}

impl PixelFormat {
    fn from_spa(format: pw::spa::param::video::VideoFormat) -> Option<Self> {
        use pw::spa::param::video::VideoFormat;
        if format == VideoFormat::BGRx {
            Some(Self::Bgrx)
        } else if format == VideoFormat::RGBx {
            Some(Self::Rgbx)
        } else if format == VideoFormat::RGBA {
            Some(Self::Rgba)
        } else if format == VideoFormat::BGRA {
            Some(Self::Bgra)
        } else {
            None
        }
    }
}

pub(crate) struct RawFrame {
    width: u32,
    height: u32,
    format: PixelFormat,
    stride: usize,
    data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorFormat {
    Rgba,
    Bgra,
    Bgrx,
    Rgbx,
    Argb,
    Abgr,
    Xrgb,
    Xbgr,
}

impl CursorFormat {
    fn from_spa(format: pw::spa::param::video::VideoFormat) -> Option<Self> {
        use pw::spa::param::video::VideoFormat;
        if format == VideoFormat::RGBA {
            Some(Self::Rgba)
        } else if format == VideoFormat::BGRA {
            Some(Self::Bgra)
        } else if format == VideoFormat::BGRx {
            Some(Self::Bgrx)
        } else if format == VideoFormat::RGBx {
            Some(Self::Rgbx)
        } else if format == VideoFormat::ARGB {
            Some(Self::Argb)
        } else if format == VideoFormat::ABGR {
            Some(Self::Abgr)
        } else if format == VideoFormat::xRGB {
            Some(Self::Xrgb)
        } else if format == VideoFormat::xBGR {
            Some(Self::Xbgr)
        } else {
            None
        }
    }

    /// Byte offsets of `(r, g, b, alpha)`; `None` alpha means opaque.
    fn channels(self) -> (usize, usize, usize, Option<usize>) {
        match self {
            Self::Rgba => (0, 1, 2, Some(3)),
            Self::Bgra => (2, 1, 0, Some(3)),
            Self::Bgrx => (2, 1, 0, None),
            Self::Rgbx => (0, 1, 2, None),
            Self::Argb => (1, 2, 3, Some(0)),
            Self::Abgr => (3, 2, 1, Some(0)),
            Self::Xrgb => (1, 2, 3, None),
            Self::Xbgr => (3, 2, 1, None),
        }
    }
}

#[derive(Clone)]
struct CursorBitmap {
    width: usize,
    height: usize,
    stride: usize,
    bottom_up: bool,
    format: CursorFormat,
    data: Vec<u8>,
}

#[derive(Default)]
struct CursorCache {
    bitmap: Option<CursorBitmap>,
}

#[derive(Clone, Copy)]
struct CursorSample {
    x: f32,
    y: f32,
    visible: bool,
    position: (i32, i32),
    hotspot: (i32, i32),
}

impl CursorCache {
    fn sample(
        &mut self,
        cursor: &pw::spa::buffer::meta::MetaCursor,
        width: u32,
        height: u32,
    ) -> Option<CursorSample> {
        if !cursor.is_valid() {
            return None;
        }
        let position = cursor.position();
        let hotspot = cursor.hotspot();
        // A zero bitmap_offset means "no new bitmap"; the compositor only
        // re-sends the sprite when it changes (Mutter does this every frame
        // for the position, and only on change for the bitmap).
        if cursor.bitmap_offset() != 0 {
            self.bitmap = cursor.bitmap().and_then(|bitmap| {
                if !bitmap.is_valid() {
                    return None;
                }
                let size = bitmap.size();
                let bitmap_width = size.width as usize;
                let bitmap_height = size.height as usize;
                if bitmap_width == 0 || bitmap_height == 0 {
                    return None;
                }
                let format = CursorFormat::from_spa(bitmap.format())?;
                let stride = bitmap.stride();
                let stride_abs = stride.unsigned_abs() as usize;
                if stride_abs < bitmap_width * 4 {
                    return None;
                }
                let data = bitmap.bitmap_data()?;
                if data.len() < bitmap_height * stride_abs {
                    return None;
                }
                Some(CursorBitmap {
                    width: bitmap_width,
                    height: bitmap_height,
                    stride: stride_abs,
                    bottom_up: stride < 0,
                    format,
                    data: data.to_vec(),
                })
            });
        }
        let inside = position.x >= 0
            && position.y >= 0
            && (position.x as u32) < width
            && (position.y as u32) < height;
        let has_bitmap = self
            .bitmap
            .as_ref()
            .is_some_and(|bitmap| bitmap.width > 0 && bitmap.height > 0);
        Some(CursorSample {
            x: (position.x as f32 / width.max(1) as f32).clamp(0.0, 1.0),
            y: (position.y as f32 / height.max(1) as f32).clamp(0.0, 1.0),
            visible: inside && has_bitmap,
            position: (position.x, position.y),
            hotspot: (hotspot.x, hotspot.y),
        })
    }
}

fn frame_channels(format: PixelFormat) -> (usize, usize, usize) {
    match format {
        PixelFormat::Bgrx | PixelFormat::Bgra => (2, 1, 0),
        PixelFormat::Rgbx | PixelFormat::Rgba => (0, 1, 2),
    }
}

/// Alpha-composite the cursor sprite into a packed BGRx/RGBx/RGBA/BGRA frame.
/// PipeWire cursor bitmaps are premultiplied (Mutter reads them as
/// `RGBA_8888_PRE`), so the blend is `src + dst * (1 - alpha)`.
fn composite_cursor(
    frame: &mut [u8],
    frame_width: u32,
    frame_height: u32,
    frame_stride: usize,
    frame_format: PixelFormat,
    sample: &CursorSample,
    bitmap: &CursorBitmap,
) {
    if !sample.visible || bitmap.width == 0 || bitmap.height == 0 {
        return;
    }
    let (fr, fg, fb) = frame_channels(frame_format);
    let (sr, sg, sb, sa) = bitmap.format.channels();
    let left = sample.position.0 - sample.hotspot.0;
    let top = sample.position.1 - sample.hotspot.1;
    for y in 0..bitmap.height {
        let dst_y = top + y as i32;
        if dst_y < 0 || dst_y >= frame_height as i32 {
            continue;
        }
        let src_row = if bitmap.bottom_up {
            bitmap.height - 1 - y
        } else {
            y
        };
        let src_base = src_row * bitmap.stride;
        for x in 0..bitmap.width {
            let dst_x = left + x as i32;
            if dst_x < 0 || dst_x >= frame_width as i32 {
                continue;
            }
            let src = src_base + x * 4;
            if src + 3 >= bitmap.data.len() {
                continue;
            }
            let alpha = sa.map(|index| bitmap.data[src + index]).unwrap_or(255);
            if alpha == 0 {
                continue;
            }
            let dst = dst_y as usize * frame_stride + dst_x as usize * 4;
            if dst + 3 >= frame.len() {
                continue;
            }
            let inv = 255 - alpha as u32;
            let blend = |source: u8, destination: u8| -> u8 {
                (source as u32 + (destination as u32 * inv + 127) / 255).min(255) as u8
            };
            frame[dst + fr] = blend(bitmap.data[src + sr], frame[dst + fr]);
            frame[dst + fg] = blend(bitmap.data[src + sg], frame[dst + fg]);
            frame[dst + fb] = blend(bitmap.data[src + sb], frame[dst + fb]);
        }
    }
}

struct CaptureData {
    format: pw::spa::param::video::VideoInfoRaw,
    stop: Arc<AtomicBool>,
    mainloop: pw::main_loop::MainLoopRc,
    raw_tx: SyncSender<RawFrame>,
    status: Arc<Mutex<StatusState>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    cursor_cache: CursorCache,
    last_cursor: Option<VideoCursor>,
    cursor_meta_requested: bool,
}

fn cursor_meta_size(width: i32, height: i32) -> i32 {
    let base = std::mem::size_of::<pw::spa::sys::spa_meta_cursor>()
        + std::mem::size_of::<pw::spa::sys::spa_meta_bitmap>();
    let base = i32::try_from(base).unwrap_or(i32::MAX);
    base.saturating_add(width.saturating_mul(height).saturating_mul(4))
}

fn meta_property(key: u32, value: pw::spa::pod::Value) -> pw::spa::pod::Property {
    pw::spa::pod::Property {
        key,
        flags: pw::spa::pod::PropertyFlags::empty(),
        value,
    }
}

fn meta_size_choice(value: i32, min: i32, max: i32) -> pw::spa::pod::Value {
    pw::spa::pod::Value::Choice(pw::spa::pod::ChoiceValue::Int(pw::spa::utils::Choice(
        pw::spa::utils::ChoiceFlags::empty(),
        pw::spa::utils::ChoiceEnum::Range {
            default: value,
            min,
            max,
        },
    )))
}

/// Tell PipeWire which buffer metadata this consumer needs. Screen-cast
/// producers only attach `SPA_META_Cursor` when the stream subscribes to it;
/// without this the portal may be in metadata cursor mode but every buffer
/// still arrives without a cursor.
///
/// This must be sent while the link is negotiating its format, before the
/// first buffers are allocated: PipeWire reuses a producer's output buffers
/// for every consumer link, so a missed subscription cannot be added later.
/// The cursor size is advertised as a range so it matches whichever exact
/// size the producer asked for (Mutter uses `CURSOR_META_SIZE(384, 384)`)
/// and fixates to that producer value.
fn request_cursor_metadata(stream: &pw::stream::Stream) -> Result<(), String> {
    let cursor = cursor_meta_size(64, 64);
    let cursor_min = cursor_meta_size(1, 1);
    let cursor_max = cursor_meta_size(1024, 1024);
    let header =
        i32::try_from(std::mem::size_of::<pw::spa::sys::spa_meta_header>()).unwrap_or(i32::MAX);
    let objects = vec![
        pw::spa::pod::Object {
            type_: pw::spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
            id: pw::spa::param::ParamType::Meta.as_raw(),
            properties: vec![
                meta_property(
                    pw::spa::sys::SPA_PARAM_META_type,
                    pw::spa::pod::Value::Id(pw::spa::utils::Id(pw::spa::sys::SPA_META_Cursor)),
                ),
                meta_property(
                    pw::spa::sys::SPA_PARAM_META_size,
                    meta_size_choice(cursor, cursor_min, cursor_max),
                ),
            ],
        },
        pw::spa::pod::Object {
            type_: pw::spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
            id: pw::spa::param::ParamType::Meta.as_raw(),
            properties: vec![
                meta_property(
                    pw::spa::sys::SPA_PARAM_META_type,
                    pw::spa::pod::Value::Id(pw::spa::utils::Id(pw::spa::sys::SPA_META_Header)),
                ),
                meta_property(
                    pw::spa::sys::SPA_PARAM_META_size,
                    pw::spa::pod::Value::Int(header),
                ),
            ],
        },
    ];
    let mut serialized = Vec::with_capacity(objects.len());
    for object in objects {
        let bytes = pw::spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &pw::spa::pod::Value::Object(object),
        )
        .map_err(|error| format!("cannot build cursor metadata param: {error:?}"))?
        .0
        .into_inner();
        serialized.push(bytes);
    }
    let mut params: Vec<&pw::spa::pod::Pod> = Vec::with_capacity(serialized.len());
    for bytes in &serialized {
        if let Some(pod) = pw::spa::pod::Pod::from_bytes(bytes) {
            params.push(pod);
        }
    }
    stream
        .update_params(&mut params)
        .map_err(|error| format!("cannot request cursor metadata: {error}"))
}

fn run_pipewire_capture(
    fd: OwnedFd,
    node_id: u32,
    config: VideoConfig,
    source_size: Option<(u32, u32)>,
    stop: Arc<AtomicBool>,
    raw_tx: SyncSender<RawFrame>,
    status: Arc<Mutex<StatusState>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    error_slot: Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    init_pipewire();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context.connect_fd_rc(fd, None).map_err(|e| e.to_string())?;

    let data = CaptureData {
        format: Default::default(),
        stop: stop.clone(),
        mainloop: mainloop.clone(),
        raw_tx,
        status: status.clone(),
        cursor_tx,
        cursor_cache: CursorCache::default(),
        last_cursor: None,
        cursor_meta_requested: false,
    };

    let stream = pw::stream::StreamRc::new(
        core,
        STREAM_NAME,
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| e.to_string())?;

    let mainloop_state = mainloop.clone();
    let error_slot_state = error_slot.clone();
    let _listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(move |_, user_data, _old, new| {
            use pw::stream::StreamState;
            match new {
                StreamState::Streaming => {
                    if let Ok(mut status) = user_data.status.lock() {
                        status.capturing = true;
                        status.detail = None;
                    }
                }
                StreamState::Error(message) => {
                    if let Ok(mut slot) = error_slot_state.lock() {
                        if slot.is_none() {
                            *slot = Some(format!("PipeWire stream error: {message}"));
                        }
                    }
                    user_data.stop.store(true, Ordering::Relaxed);
                    mainloop_state.quit();
                }
                _ => {}
            }
        })
        .param_changed(move |stream, user_data, id, param| {
            let Some(param) = param else {
                return;
            };
            if id != pw::spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = pw::spa::param::format_utils::parse_format(param)
            else {
                return;
            };
            if media_type != pw::spa::param::format::MediaType::Video
                || media_subtype != pw::spa::param::format::MediaSubtype::Raw
            {
                return;
            }
            if let Err(error) = user_data.format.parse(param) {
                tracing::warn!(%error, "cannot parse PipeWire video format");
                return;
            }
            if !user_data.cursor_meta_requested {
                match request_cursor_metadata(&stream) {
                    Ok(()) => user_data.cursor_meta_requested = true,
                    Err(error) => tracing::warn!(%error, "cursor metadata unavailable"),
                }
            }
            let size = user_data.format.size();
            let fit = fit_dimensions(
                size.width.max(1),
                size.height.max(1),
                config.max_width,
                config.max_height,
            );
            if let Ok(mut status) = user_data.status.lock() {
                status.width = fit.0;
                status.height = fit.1;
            }
        })
        .process(|stream, user_data| {
            if user_data.stop.load(Ordering::Relaxed) {
                user_data.mainloop.quit();
                return;
            }
            let width = user_data.format.size().width;
            let height = user_data.format.size().height;
            if width == 0 || height == 0 {
                return;
            }
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let cursor = buffer
                .find_meta::<pw::spa::buffer::meta::MetaCursor>()
                .and_then(|meta| user_data.cursor_cache.sample(meta, width, height));
            let video_cursor = match cursor {
                Some(sample) => VideoCursor {
                    x: sample.x,
                    y: sample.y,
                    visible: sample.visible,
                },
                None => VideoCursor {
                    x: 0.0,
                    y: 0.0,
                    visible: false,
                },
            };
            if user_data.last_cursor != Some(video_cursor) {
                user_data.last_cursor = Some(video_cursor);
                user_data.cursor_tx.send_replace(Some(video_cursor));
            }
            let datas = buffer.datas_mut();
            if datas.is_empty() {
                return;
            }
            let data = &mut datas[0];
            let format = PixelFormat::from_spa(user_data.format.format());
            let Some(format) = format else {
                return;
            };
            let chunk_size = data.chunk().size() as usize;
            let offset = data.chunk().offset() as usize;
            let stride = data.chunk().stride();
            let row_bytes = width as usize * 4;
            let stride = if stride > 0 {
                stride as usize
            } else {
                row_bytes
            };
            let Some(src) = data.data() else {
                return;
            };
            // The chunk can describe a sub-rectangle of the buffer; copy the
            // visible rows into a tightly packed frame so the encoder thread
            // can release the PipeWire buffer immediately.
            let needed = offset.saturating_add(stride.saturating_mul(height as usize));
            if needed > src.len() || stride < row_bytes {
                return;
            }
            let available = chunk_size.min(src.len().saturating_sub(offset));
            let rows = available / stride.max(1);
            if rows == 0 {
                return;
            }
            let copy_height = (rows as u32).min(height) as usize;
            let mut packed = vec![0u8; row_bytes * copy_height];
            for y in 0..copy_height {
                let src_start = offset + y * stride;
                let dst_start = y * row_bytes;
                let copy = row_bytes.min(src.len().saturating_sub(src_start));
                if copy > 0 {
                    packed[dst_start..dst_start + copy]
                        .copy_from_slice(&src[src_start..src_start + copy]);
                }
            }
            if let Some(sample) = cursor {
                if sample.visible {
                    if let Some(bitmap) = user_data.cursor_cache.bitmap.as_ref() {
                        composite_cursor(
                            &mut packed,
                            width,
                            copy_height as u32,
                            row_bytes,
                            format,
                            &sample,
                            bitmap,
                        );
                    }
                }
            }
            let _ = user_data.raw_tx.try_send(RawFrame {
                width,
                height: copy_height as u32,
                format,
                stride: row_bytes,
                data: packed,
            });
        })
        .register()
        .map_err(|e| e.to_string())?;

    // Ask the compositor for the source's native size, capped to the
    // configured HD ceiling. A smaller monitor is never upscaled; a 4K
    // monitor is captured at the 2K cap instead of incurring a 4K copy and
    // scale on the CPU.
    let preferred = source_size
        .map(|(width, height)| {
            fit_dimensions(
                width.max(1),
                height.max(1),
                config.max_width,
                config.max_height,
            )
        })
        .unwrap_or((config.max_width, config.max_height));

    let obj = pw::spa::pod::object!(
        pw::spa::utils::SpaTypes::ObjectParamFormat,
        pw::spa::param::ParamType::EnumFormat,
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaType,
            Id,
            pw::spa::param::format::MediaType::Video
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaSubtype,
            Id,
            pw::spa::param::format::MediaSubtype::Raw
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            pw::spa::param::video::VideoFormat::BGRx,
            pw::spa::param::video::VideoFormat::BGRx,
            pw::spa::param::video::VideoFormat::RGBx,
            pw::spa::param::video::VideoFormat::RGBA,
            pw::spa::param::video::VideoFormat::BGRA
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            pw::spa::utils::Rectangle {
                width: preferred.0,
                height: preferred.1,
            },
            pw::spa::utils::Rectangle {
                width: 1,
                height: 1,
            },
            pw::spa::utils::Rectangle {
                width: 8192,
                height: 8192,
            }
        ),
    );
    let values = pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(obj),
    )
    .map_err(|e| format!("cannot build PipeWire format pod: {e:?}"))?
    .0
    .into_inner();
    let pod = pw::spa::pod::Pod::from_bytes(&values).ok_or("invalid PipeWire format pod")?;
    let mut params = [pod];

    stream
        .connect(
            pw::spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| e.to_string())?;

    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

// ---------------------------------------------------------------------------
// H.264 encoder
// ---------------------------------------------------------------------------

struct EncoderState {
    encoder: Encoder,
    bitrate_kbps: u32,
    width: u32,
    height: u32,
    created: Instant,
}

fn h264_level_for_cap(width: u32, height: u32) -> Level {
    if width > 1920 || height > 1080 {
        Level::Level_5_0
    } else if width > 1280 || height > 720 {
        Level::Level_4_0
    } else {
        Level::Level_3_1
    }
}

pub(crate) fn build_encoder(
    config: &VideoConfig,
    bitrate_kbps: u32,
    _width: u32,
    _height: u32,
) -> Result<Encoder, String> {
    // Keep the SPS level consistent with the capability advertised in the
    // WebRTC answer. The cap decides the level even when a smaller monitor is
    // captured, so a session never changes H.264 level mid-stream.
    let level = h264_level_for_cap(config.max_width, config.max_height);
    let encoder_config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(bitrate_kbps.saturating_mul(1000)))
        .max_frame_rate(FrameRate::from_hz(config.max_fps as f32))
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .profile(Profile::Baseline)
        .level(level)
        .complexity(Complexity::Low)
        .skip_frames(true)
        .adaptive_quantization(false)
        .background_detection(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(config.max_fps.max(1)))
        .vui(VuiConfig::bt709());
    Encoder::with_api_config(OpenH264API::from_source(), encoder_config)
        .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
fn run_encoder(
    config: VideoConfig,
    stop: Arc<AtomicBool>,
    raw_rx: std::sync::mpsc::Receiver<RawFrame>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    keyframe: Arc<AtomicBool>,
    bitrate_kbps: Arc<AtomicU32>,
    status: Arc<Mutex<StatusState>>,
    error_slot: Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    let mut state: Option<EncoderState> = None;
    let mut started = Instant::now();
    let min_interval = Duration::from_micros(1_000_000 / u64::from(config.max_fps.max(1)));
    let mut last_encoded: Option<Instant> = None;

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let raw = match raw_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(raw) => raw,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let force_keyframe = keyframe.swap(false, Ordering::Relaxed);
        if let Some(last) = last_encoded {
            if !force_keyframe && last.elapsed() < min_interval {
                continue;
            }
        }
        let requested_bitrate = bitrate_kbps.load(Ordering::Relaxed).clamp(200, 12_000);
        let Some((yuv, width, height)) =
            scale_convert_to_i420(&raw, config.max_width, config.max_height)
        else {
            continue;
        };
        let needs_rebuild = match state.as_ref() {
            None => true,
            Some(current) => {
                current.width != width
                    || current.height != height
                    || bitrate_changed(current.bitrate_kbps, requested_bitrate)
            }
        };
        if needs_rebuild {
            let new_encoder = build_encoder(&config, requested_bitrate, width, height)?;
            state = Some(EncoderState {
                encoder: new_encoder,
                bitrate_kbps: requested_bitrate,
                width,
                height,
                created: Instant::now(),
            });
            started = Instant::now();
            last_encoded = None;
        }
        let current = state.as_mut().unwrap();
        if force_keyframe || current.created.elapsed() < Duration::from_millis(5) {
            current.encoder.force_intra_frame();
        }
        let yuv_buffer = YUVBuffer::from_vec(yuv, width as usize, height as usize);
        let bitstream = current
            .encoder
            .encode(&yuv_buffer)
            .map_err(|error| error.to_string())?;
        let frame_type = bitstream.frame_type();
        let is_keyframe = matches!(frame_type, FrameType::IDR | FrameType::I);
        let data = bitstream.to_vec();
        if data.is_empty() {
            continue;
        }
        last_encoded = Some(Instant::now());
        let frame = EncodedVideoFrame {
            data,
            width,
            height,
            pts_ms: started.elapsed().as_millis() as u64,
            keyframe: is_keyframe,
        };
        frames_tx.send_replace(Some(Arc::new(frame)));
        if let Ok(mut status) = status.lock() {
            status.capturing = true;
            status.width = width;
            status.height = height;
            status.fps = config.max_fps;
            status.bitrate_kbps = requested_bitrate;
            status.detail = None;
        }
        let _ = &error_slot;
    }
    Ok(())
}

pub(crate) fn bitrate_changed(previous: u32, next: u32) -> bool {
    if previous == 0 {
        return true;
    }
    let diff = previous.abs_diff(next);
    diff * 100 / previous.max(1) >= 20
}

// ---------------------------------------------------------------------------
// Pixel conversion
// ---------------------------------------------------------------------------

/// Fit `width x height` inside `max_width x max_height`, preserving aspect and
/// rounding to even dimensions (H.264 4:2:0 requirement).
pub fn fit_dimensions(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let width = width.max(2);
    let height = height.max(2);
    let max_width = max_width.max(2);
    let max_height = max_height.max(2);
    let scale_w = max_width as f64 / width as f64;
    let scale_h = max_height as f64 / height as f64;
    let scale = scale_w.min(scale_h).min(1.0);
    let mut out_w = ((width as f64 * scale).round() as u32).max(2) & !1;
    let mut out_h = ((height as f64 * scale).round() as u32).max(2) & !1;
    if out_w > max_width {
        out_w = max_width & !1;
    }
    if out_h > max_height {
        out_h = max_height & !1;
    }
    (out_w.max(2), out_h.max(2))
}

pub(crate) fn scale_convert_to_i420(
    frame: &RawFrame,
    max_width: u32,
    max_height: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if frame.width < 2 || frame.height < 2 {
        return None;
    }
    let (dst_w, dst_h) = fit_dimensions(frame.width, frame.height, max_width, max_height);
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let src_stride = frame.stride.max(src_w * 4);
    if frame.data.len() < src_stride * src_h {
        return None;
    }
    let (r_off, g_off, b_off) = match frame.format {
        PixelFormat::Bgrx => (2usize, 1usize, 0usize),
        PixelFormat::Rgbx => (0, 1, 2),
        PixelFormat::Rgba => (0, 1, 2),
        PixelFormat::Bgra => (2, 1, 0),
    };
    let dst_w_u = dst_w as usize;
    let dst_h_u = dst_h as usize;
    let y_size = dst_w_u * dst_h_u;
    let uv_w = dst_w_u / 2;
    let uv_h = dst_h_u / 2;
    let mut y_plane = vec![0u8; y_size];
    let mut u_plane = vec![0u8; uv_w * uv_h];
    let mut v_plane = vec![0u8; uv_w * uv_h];

    // Fixed-point source coordinate mapping (16.16). Destination pixel centers
    // map to source pixel centers; coordinates are clamped to the source.
    let map_x: Vec<(usize, usize, u32)> = (0..dst_w_u)
        .map(|x| {
            let sx = (((2 * x as u64 + 1) * src_w as u64) << 15) / dst_w as u64;
            let sx = sx.saturating_sub(32768);
            let max = ((src_w - 1) as u64) << 16;
            let sx = sx.min(max);
            let x0 = (sx >> 16) as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let frac = (sx & 0xFFFF) as u32;
            (x0, x1, frac)
        })
        .collect();
    let map_y: Vec<(usize, usize, u32)> = (0..dst_h_u)
        .map(|y| {
            let sy = (((2 * y as u64 + 1) * src_h as u64) << 15) / dst_h as u64;
            let sy = sy.saturating_sub(32768);
            let max = ((src_h - 1) as u64) << 16;
            let sy = sy.min(max);
            let y0 = (sy >> 16) as usize;
            let y1 = (y0 + 1).min(src_h - 1);
            let frac = (sy & 0xFFFF) as u32;
            (y0, y1, frac)
        })
        .collect();

    let sample = |x: usize, y: usize| -> (u32, u32, u32) {
        let base = y * src_stride + x * 4;
        let r = frame.data[base + r_off] as u32;
        let g = frame.data[base + g_off] as u32;
        let b = frame.data[base + b_off] as u32;
        (r, g, b)
    };

    let mut u_row = vec![0u32; uv_w];
    let mut v_row = vec![0u32; uv_w];
    for (dy, &(y0, y1, fy)) in map_y.iter().enumerate() {
        let row_off = dy * dst_w_u;
        let uv_row = dy / 2;
        if dy % 2 == 0 {
            u_row.fill(0);
            v_row.fill(0);
        }
        for dx in 0..dst_w_u {
            let (x0, x1, fx) = map_x[dx];
            let p00 = sample(x0, y0);
            let p10 = sample(x1, y0);
            let p01 = sample(x0, y1);
            let p11 = sample(x1, y1);
            let inv_fx = 65_536u64 - fx as u64;
            let inv_fy = 65_536u64 - fy as u64;
            let w00 = ((inv_fx * inv_fy) >> 16) as u32;
            let w10 = ((fx as u64 * inv_fy) >> 16) as u32;
            let w01 = ((inv_fx * fy as u64) >> 16) as u32;
            let w11 = ((fx as u64 * fy as u64) >> 16) as u32;
            let weight_sum = w00 + w10 + w01 + w11;
            let r = (p00.0 * w00 + p10.0 * w10 + p01.0 * w01 + p11.0 * w11) / weight_sum;
            let g = (p00.1 * w00 + p10.1 * w10 + p01.1 * w01 + p11.1 * w11) / weight_sum;
            let b = (p00.2 * w00 + p10.2 * w10 + p01.2 * w01 + p11.2 * w11) / weight_sum;
            // BT.709 limited range, fixed point 14-bit coefficients.
            let y = ((2992 * r + 10_066 * g + 1016 * b + 8192) >> 14) + 16;
            y_plane[row_off + dx] = y.clamp(16, 235) as u8;
            let u = ((-1649i32 * r as i32 - 5546 * g as i32 + 7193 * b as i32 + 8192) >> 14) + 128;
            let v = ((7193 * r as i32 - 6534 * g as i32 - 659 * b as i32 + 8192) >> 14) + 128;
            let ci = dx / 2;
            u_row[ci] += u.clamp(0, 255) as u32;
            v_row[ci] += v.clamp(0, 255) as u32;
        }
        if dy % 2 == 1 {
            let uv_off = uv_row * uv_w;
            for cx in 0..uv_w {
                u_plane[uv_off + cx] = (u_row[cx] / 4) as u8;
                v_plane[uv_off + cx] = (v_row[cx] / 4) as u8;
            }
        }
    }

    let mut out = Vec::with_capacity(y_size + uv_w * uv_h * 2);
    out.extend_from_slice(&y_plane);
    out.extend_from_slice(&u_plane);
    out.extend_from_slice(&v_plane);
    Some((out, dst_w, dst_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_video_config() -> VideoConfig {
        VideoConfig {
            max_width: 320,
            max_height: 200,
            ..VideoConfig::default()
        }
    }

    fn sps_profile_level(data: &[u8]) -> [u8; 3] {
        let sps_pos = data
            .windows(5)
            .position(|window| window == [0, 0, 0, 1, 0x67])
            .expect("SPS NAL in keyframe");
        let sps = &data[sps_pos + 4..];
        [sps[1], sps[2], sps[3]]
    }

    fn raw_solid(width: u32, height: u32, r: u8, g: u8, b: u8) -> RawFrame {
        let stride = width as usize * 4;
        let mut data = vec![0u8; stride * height as usize];
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel[0] = b;
            pixel[1] = g;
            pixel[2] = r;
            pixel[3] = 255;
        }
        RawFrame {
            width,
            height,
            format: PixelFormat::Bgrx,
            stride,
            data,
        }
    }

    #[test]
    fn fit_dimensions_preserves_aspect_and_evenness() {
        assert_eq!(fit_dimensions(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(1366, 768, 1280, 720), (1280, 720));
        assert_eq!(fit_dimensions(800, 600, 1280, 720), (800, 600));
        assert_eq!(fit_dimensions(641, 481, 1280, 720), (640, 480));
        assert_eq!(fit_dimensions(3840, 2160, 2560, 1440), (2560, 1440));
        assert_eq!(fit_dimensions(1920, 1080, 2560, 1440), (1920, 1080));
        assert_eq!(fit_dimensions(2560, 1440, 1920, 1080), (1920, 1080));
    }

    #[test]
    fn converts_bgrx_to_i420_limited_range() {
        let white = raw_solid(4, 2, 255, 255, 255);
        let (yuv, w, h) = scale_convert_to_i420(&white, 4, 2).unwrap();
        assert_eq!((w, h), (4, 2));
        // White luma ~235, chroma ~128 in limited range.
        assert!((230..=240).contains(&yuv[0]), "Y={}", yuv[0]);
        assert!((120..=135).contains(&yuv[8]), "U={}", yuv[8]);
        assert!((120..=135).contains(&yuv[10]), "V={}", yuv[10]);

        let red = raw_solid(4, 2, 255, 0, 0);
        let (yuv, _, _) = scale_convert_to_i420(&red, 4, 2).unwrap();
        assert!((55..=80).contains(&yuv[0]), "red Y={}", yuv[0]);
        assert!(yuv[8] < 110, "red U={}", yuv[8]);
        assert!(yuv[10] > 200, "red V={}", yuv[10]);
    }

    #[test]
    fn scales_down_with_bilinear() {
        let frame = raw_solid(8, 4, 128, 128, 128);
        let (yuv, w, h) = scale_convert_to_i420(&frame, 4, 2).unwrap();
        assert_eq!((w, h), (4, 2));
        assert_eq!(yuv.len(), 4 * 2 * 3 / 2);
    }

    #[test]
    fn reads_mutter_style_cursor_metadata_from_a_buffer() {
        use pw::spa::buffer::meta::MetaCursor;
        use pw::spa::param::video::VideoFormat;
        use std::mem::size_of;

        let cursor_size = size_of::<pw::spa::sys::spa_meta_cursor>();
        let bitmap_size = size_of::<pw::spa::sys::spa_meta_bitmap>();
        let data_offset = cursor_size + bitmap_size;
        let mut storage = vec![0u32; (data_offset + 16).div_ceil(4)];
        let base = storage.as_mut_ptr() as *mut u8;
        let mut cursor: pw::spa::sys::spa_meta_cursor = unsafe { std::mem::zeroed() };
        cursor.id = 1;
        cursor.position = pw::spa::sys::spa_point { x: 50, y: 60 };
        cursor.hotspot = pw::spa::sys::spa_point { x: 1, y: 1 };
        cursor.bitmap_offset = cursor_size as u32;
        let mut bitmap: pw::spa::sys::spa_meta_bitmap = unsafe { std::mem::zeroed() };
        bitmap.format = VideoFormat::RGBA.0;
        bitmap.size = pw::spa::sys::spa_rectangle {
            width: 2,
            height: 2,
        };
        bitmap.stride = 8;
        bitmap.offset = bitmap_size as u32;
        unsafe {
            std::ptr::write(base as *mut pw::spa::sys::spa_meta_cursor, cursor);
            std::ptr::write(
                base.add(cursor_size) as *mut pw::spa::sys::spa_meta_bitmap,
                bitmap,
            );
            let pixels = std::slice::from_raw_parts_mut(base.add(data_offset), 16);
            pixels.copy_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        let meta = unsafe { &*(base as *const MetaCursor) };
        let mut cache = CursorCache::default();
        let sample = cache.sample(meta, 100, 100).expect("cursor sample");
        assert!(sample.visible);
        assert!((sample.x - 0.5).abs() < f32::EPSILON);
        assert!((sample.y - 0.6).abs() < f32::EPSILON);
        let cached = cache.bitmap.as_ref().expect("cached bitmap");
        assert_eq!((cached.width, cached.height), (2, 2));
        assert_eq!(cached.format, CursorFormat::Rgba);
    }

    #[test]
    fn composites_cursor_at_hotspot_with_premultiplied_alpha() {
        let mut frame = vec![0u8; 8 * 8 * 4];
        // 2x2 RGBA cursor: opaque red, half-transparent premultiplied red,
        // transparent blue, opaque green.
        let bitmap = CursorBitmap {
            width: 2,
            height: 2,
            stride: 8,
            bottom_up: false,
            format: CursorFormat::Rgba,
            data: vec![255, 0, 0, 255, 128, 0, 0, 128, 0, 0, 255, 0, 0, 255, 0, 255],
        };
        let sample = CursorSample {
            x: 0.5,
            y: 0.5,
            visible: true,
            position: (3, 3),
            hotspot: (1, 1),
        };
        composite_cursor(&mut frame, 8, 8, 8 * 4, PixelFormat::Bgrx, &sample, &bitmap);
        // BGRx: blue at +0, green at +1, red at +2.
        let pixel = |x: usize, y: usize| {
            let base = y * 32 + x * 4;
            (frame[base], frame[base + 1], frame[base + 2])
        };
        assert_eq!(pixel(2, 2), (0, 0, 255));
        assert_eq!(pixel(3, 2), (0, 0, 128));
        assert_eq!(pixel(2, 3), (0, 0, 0));
        assert_eq!(pixel(3, 3), (0, 255, 0));
        assert_eq!(pixel(4, 3), (0, 0, 0));
    }

    #[test]
    fn cursor_composite_clips_at_frame_edges_and_handles_bottom_up() {
        let mut frame = vec![0u8; 4 * 4 * 4];
        let bitmap = CursorBitmap {
            width: 2,
            height: 2,
            stride: 8,
            bottom_up: true,
            format: CursorFormat::Bgra,
            data: vec![255, 0, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0],
        };
        let sample = CursorSample {
            x: 0.0,
            y: 0.0,
            visible: true,
            position: (0, 0),
            hotspot: (1, 1),
        };
        composite_cursor(&mut frame, 4, 4, 4 * 4, PixelFormat::Bgrx, &sample, &bitmap);
        // Top-left is clipped, so the only visible bitmap pixel is (1, 1):
        // the bottom-right sprite pixel stored in the first bottom-up row.
        assert_eq!(frame[2], 255, "red channel at (0,0)");
        assert_eq!(frame[0], 0, "blue channel at (0,0)");
    }

    #[test]
    fn encoder_emits_annex_b_keyframe_with_parameter_sets() {
        let frame = raw_solid(320, 200, 30, 120, 200);
        let (yuv, w, h) = scale_convert_to_i420(&frame, 320, 200).unwrap();
        let mut encoder = build_encoder(&small_video_config(), 800, w, h).unwrap();
        encoder.force_intra_frame();
        let yuv = YUVBuffer::from_vec(yuv, w as usize, h as usize);
        let bitstream = encoder.encode(&yuv).unwrap();
        let data = bitstream.to_vec();
        assert!(
            data.starts_with(&[0, 0, 0, 1]),
            "Annex-B start code expected"
        );
        let mut nal_types = Vec::new();
        let mut i = 0;
        while i + 4 < data.len() {
            if data[i..i + 4] == [0, 0, 0, 1] {
                nal_types.push(data[i + 4] & 0x1f);
                i += 4;
            } else {
                i += 1;
            }
        }
        assert!(nal_types.contains(&7), "SPS in keyframe: {nal_types:?}");
        assert!(nal_types.contains(&8), "PPS in keyframe: {nal_types:?}");
        assert!(nal_types.contains(&5), "IDR in keyframe: {nal_types:?}");
        // The WebRTC answer advertises the same profile-level-id.
        assert_eq!(sps_profile_level(&data), [0x42, 0xc0, 0x1f]);
    }

    #[test]
    fn encoder_level_tracks_configured_hd_cap() {
        // Level is chosen from the configured cap, not the current frame, so
        // the SPS stays consistent with the SDP answer for the session.
        let frame = raw_solid(16, 16, 30, 120, 200);
        let (yuv, w, h) = scale_convert_to_i420(&frame, 16, 16).unwrap();
        for (max_width, max_height, level_idc) in
            [(1280, 720, 0x1f), (1920, 1080, 0x28), (2560, 1440, 0x32)]
        {
            let config = VideoConfig {
                max_width,
                max_height,
                ..VideoConfig::default()
            };
            let mut encoder = build_encoder(&config, 800, w, h).unwrap();
            encoder.force_intra_frame();
            let yuv = YUVBuffer::from_vec(yuv.clone(), w as usize, h as usize);
            let data = encoder.encode(&yuv).unwrap().to_vec();
            assert_eq!(
                sps_profile_level(&data),
                [0x42, 0xc0, level_idc],
                "cap {max_width}x{max_height}"
            );
        }
    }

    #[test]
    #[ignore = "manual 2K software-encoder smoke test"]
    fn encoder_handles_a_2k_frame() {
        let frame = raw_solid(2560, 1440, 30, 120, 200);
        let (yuv, w, h) = scale_convert_to_i420(&frame, 2560, 1440).unwrap();
        assert_eq!((w, h), (2560, 1440));
        let mut encoder = build_encoder(&VideoConfig::default(), 10_000, w, h).unwrap();
        encoder.force_intra_frame();
        let yuv = YUVBuffer::from_vec(yuv, w as usize, h as usize);
        let data = encoder.encode(&yuv).unwrap().to_vec();
        assert!(!data.is_empty());
        assert_eq!(sps_profile_level(&data), [0x42, 0xc0, 0x32]);
    }

    #[test]
    fn encoder_can_set_bitrate_without_panicking() {
        let frame = raw_solid(160, 120, 50, 50, 50);
        let (yuv, w, h) = scale_convert_to_i420(&frame, 160, 120).unwrap();
        let mut encoder = build_encoder(&small_video_config(), 500, w, h).unwrap();
        encoder.force_intra_frame();
        let yuv = YUVBuffer::from_vec(yuv, w as usize, h as usize);
        let stream = encoder.encode(&yuv).unwrap();
        assert!(!stream.to_vec().is_empty());
    }
}
