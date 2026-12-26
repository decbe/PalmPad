//! PC → phone screen video contracts.
//!
//! The real capture/encode pipeline is platform specific (Linux uses
//! xdg-desktop-portal ScreenCast + PipeWire + OpenH264 under the `video`
//! feature). The trait and the synthetic backend live here so the server and
//! tests can run without a display server.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::watch;

#[cfg(feature = "video")]
pub(crate) mod bitstream;
#[cfg(feature = "video")]
pub(crate) mod convert;
pub(crate) mod cursor;
#[cfg(feature = "video")]
pub(crate) mod encode;

/// Encoder/capture limits chosen by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoConfig {
    pub max_width: u32,
    pub max_height: u32,
    pub max_fps: u32,
    pub bitrate_kbps: u32,
}

impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            // Keep native full-HD/2K monitor detail by default; smaller
            // displays stay at their native size because the scaler never
            // upscales. 10 Mbps is enough for screen text at 1440p on a LAN
            // and TWCC can lower it when the link is slower.
            max_width: 2560,
            max_height: 1440,
            max_fps: 30,
            bitrate_kbps: 10_000,
        }
    }
}

/// Current state of the screen-share backend, shown in the desktop UI and
/// pushed to the phone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoStatus {
    pub available: bool,
    /// The PC user turned screen sharing on.
    pub enabled: bool,
    /// A capture stream is producing frames right now.
    pub capturing: bool,
    /// Current encoded width/height (after any fit to the configured cap).
    pub width: u32,
    pub height: u32,
    /// Configured upper bound used for H.264 level/profile negotiation.
    pub max_width: u32,
    pub max_height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    /// Human-readable progress/error (portal prompt, permission denied, ...).
    pub detail: Option<String>,
}

/// Pointer hotspot inside the captured video, normalized to `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoCursor {
    pub x: f32,
    pub y: f32,
    pub visible: bool,
}

/// One encoded H.264 Annex-B access unit ready for RTP packetization.
#[derive(Debug, Clone)]
pub struct EncodedVideoFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pts_ms: u64,
    pub keyframe: bool,
    /// Monotonic frame counter owned by the backend, never derived from
    /// `pts_ms` (which wraps whenever the portal encoder is rebuilt) and never
    /// reset on bitrate/resolution changes. Consumers use gaps to detect a
    /// broken H.264 reference chain and wait for the next IDR.
    pub seq: u64,
}

/// The screen-sharing backend the rest of the host talks to.
pub trait VideoBackend: Send + Sync {
    fn status(&self) -> VideoStatus;
    /// Turn screen sharing on or off. On Linux, enabling starts the portal
    /// dialog asynchronously; watch [`VideoBackend::status`] for progress.
    fn set_enabled(&self, enabled: bool);
    /// Latest encoded frame. `None` means sharing is stopping or not started.
    fn frames(&self) -> watch::Receiver<Option<Arc<EncodedVideoFrame>>>;
    /// Pointer position updates when the capture backend exposes cursor
    /// metadata. `None` means this backend cannot follow the PC cursor.
    fn cursor(&self) -> Option<watch::Receiver<Option<VideoCursor>>> {
        None
    }
    /// Ask the encoder for an IDR on the next frame (RTCP PLI/FIR).
    fn request_keyframe(&self);
    /// Adapt the encoder bitrate (bandwidth estimate feedback).
    fn set_bitrate(&self, bitrate_kbps: u32);
}

/// Backend used when no capture implementation is compiled in or supported.
pub struct UnsupportedVideoBackend {
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
}

impl UnsupportedVideoBackend {
    pub fn new() -> Self {
        let (frames_tx, _rx) = watch::channel(None);
        Self { frames_tx }
    }

    /// Shared instance helper.
    pub fn shared() -> Arc<dyn VideoBackend> {
        Arc::new(Self::new())
    }
}

impl Default for UnsupportedVideoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoBackend for UnsupportedVideoBackend {
    fn status(&self) -> VideoStatus {
        VideoStatus::default()
    }

    fn set_enabled(&self, _enabled: bool) {}

    fn frames(&self) -> watch::Receiver<Option<Arc<EncodedVideoFrame>>> {
        self.frames_tx.subscribe()
    }

    fn request_keyframe(&self) {}

    fn set_bitrate(&self, _bitrate_kbps: u32) {}
}

/// A tiny synthetic H.264 stream for tests and `PALMPAD_VIDEO=synthetic`.
///
/// The NAL units carry valid Annex-B start codes and headers (SPS, PPS, IDR,
/// non-IDR slice) but no real picture data; they exercise the RTP packetizer
/// and the RTC session without a display server.
pub struct SyntheticVideoBackend {
    config: VideoConfig,
    state: Mutex<SyntheticState>,
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    keyframe: Arc<AtomicBool>,
    bitrate_kbps: Arc<AtomicU32>,
}

struct SyntheticState {
    enabled: bool,
    capturing: bool,
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
}

impl SyntheticVideoBackend {
    pub fn new(config: VideoConfig) -> Self {
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(Some(VideoCursor {
            x: 0.0,
            y: 0.0,
            visible: false,
        }));
        Self {
            config,
            state: Mutex::new(SyntheticState {
                enabled: false,
                capturing: false,
                stop: None,
                thread: None,
            }),
            frames_tx,
            cursor_tx,
            keyframe: Arc::new(AtomicBool::new(false)),
            bitrate_kbps: Arc::new(AtomicU32::new(config.bitrate_kbps)),
        }
    }

    /// Construct an already-enabled synthetic backend (tests).
    pub fn enabled(config: VideoConfig) -> Arc<dyn VideoBackend> {
        let backend = Arc::new(Self::new(config));
        backend.set_enabled(true);
        backend
    }
}

impl VideoBackend for SyntheticVideoBackend {
    fn status(&self) -> VideoStatus {
        let state = self.state.lock().unwrap();
        VideoStatus {
            available: true,
            enabled: state.enabled,
            capturing: state.capturing,
            width: self.config.max_width,
            height: self.config.max_height,
            max_width: self.config.max_width,
            max_height: self.config.max_height,
            fps: self.config.max_fps,
            bitrate_kbps: self.bitrate_kbps.load(Ordering::Relaxed),
            detail: None,
        }
    }

    fn set_enabled(&self, enabled: bool) {
        let mut state = self.state.lock().unwrap();
        if enabled == state.enabled {
            return;
        }
        if !enabled {
            state.enabled = false;
            state.capturing = false;
            if let Some(stop) = state.stop.take() {
                stop.store(true, Ordering::Relaxed);
            }
            if let Some(thread) = state.thread.take() {
                let _ = thread.join();
            }
            self.frames_tx.send_replace(None);
            self.cursor_tx.send_replace(Some(VideoCursor {
                x: 0.0,
                y: 0.0,
                visible: false,
            }));
            return;
        }
        state.enabled = true;
        state.capturing = true;
        let stop = Arc::new(AtomicBool::new(false));
        state.stop = Some(stop.clone());
        let tx = self.frames_tx.clone();
        let cursor_tx = self.cursor_tx.clone();
        let keyframe = self.keyframe.clone();
        #[cfg(feature = "video")]
        let bitrate = self.bitrate_kbps.clone();
        let config = self.config;
        let interval = Duration::from_micros(1_000_000 / u64::from(config.max_fps.max(1)));
        state.thread = Some(std::thread::spawn(move || {
            let mut seq: u64 = 0;
            #[cfg(feature = "video")]
            let mut encoder = SyntheticEncoder::new(&config, bitrate.load(Ordering::Relaxed));
            while !stop.load(Ordering::Relaxed) {
                let force_keyframe =
                    keyframe.swap(false, Ordering::Relaxed) || seq.is_multiple_of(30);
                #[cfg(feature = "video")]
                let frame = encoder
                    .as_mut()
                    .and_then(|encoder| encoder.encode(seq, force_keyframe, &config, &bitrate))
                    .unwrap_or_else(|| {
                        synthetic_frame(seq, force_keyframe, config.max_width, config.max_height)
                    });
                #[cfg(not(feature = "video"))]
                let frame =
                    synthetic_frame(seq, force_keyframe, config.max_width, config.max_height);
                tx.send_replace(Some(Arc::new(frame)));
                let phase = (seq as f32) * 0.08;
                cursor_tx.send_replace(Some(VideoCursor {
                    x: 0.5 + 0.32 * phase.sin(),
                    y: 0.5 + 0.28 * phase.cos(),
                    visible: true,
                }));
                seq = seq.wrapping_add(1);
                // Sleep in small slices so disabling is immediate.
                let started = std::time::Instant::now();
                while started.elapsed() < interval {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5).min(interval));
                }
            }
        }));
    }

    fn frames(&self) -> watch::Receiver<Option<Arc<EncodedVideoFrame>>> {
        self.frames_tx.subscribe()
    }

    fn cursor(&self) -> Option<watch::Receiver<Option<VideoCursor>>> {
        Some(self.cursor_tx.subscribe())
    }

    fn request_keyframe(&self) {
        self.keyframe.store(true, Ordering::Relaxed);
    }

    fn set_bitrate(&self, bitrate_kbps: u32) {
        self.bitrate_kbps
            .store(bitrate_kbps.clamp(200, 20_000), Ordering::Relaxed);
    }
}

#[cfg(feature = "video")]
struct SyntheticEncoder {
    encoder: openh264::encoder::Encoder,
    width: u32,
    height: u32,
    bitrate_kbps: u32,
}

#[cfg(feature = "video")]
impl SyntheticEncoder {
    fn new(config: &VideoConfig, bitrate_kbps: u32) -> Option<Self> {
        let width = config.max_width.max(2) & !1;
        let height = config.max_height.max(2) & !1;
        // Reuse the platform-neutral encoder setup so tests and demos get the
        // same SPS profile/level as the real capture path.
        let encoder =
            crate::video::encode::build_encoder(config, bitrate_kbps, width, height).ok()?;
        Some(Self {
            encoder,
            width,
            height,
            bitrate_kbps,
        })
    }

    fn encode(
        &mut self,
        seq: u64,
        force_keyframe: bool,
        config: &VideoConfig,
        bitrate_kbps: &AtomicU32,
    ) -> Option<EncodedVideoFrame> {
        let requested = bitrate_kbps.load(Ordering::Relaxed).clamp(200, 12_000);
        if crate::video::encode::bitrate_changed(self.bitrate_kbps, requested) {
            let rebuilt =
                crate::video::encode::build_encoder(config, requested, self.width, self.height)
                    .ok()?;
            self.encoder = rebuilt;
            self.bitrate_kbps = requested;
            self.encoder.force_intra_frame();
        }
        if force_keyframe {
            self.encoder.force_intra_frame();
        }
        let yuv = synthetic_i420(self.width, self.height, seq);
        let buffer =
            openh264::formats::YUVBuffer::from_vec(yuv, self.width as usize, self.height as usize);
        let bitstream = self.encoder.encode(&buffer).ok()?;
        let keyframe = matches!(
            bitstream.frame_type(),
            openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I
        );
        let data = bitstream.to_vec();
        if data.is_empty() {
            return None;
        }
        Some(EncodedVideoFrame {
            data,
            width: self.width,
            height: self.height,
            pts_ms: seq.saturating_mul(1000 / u64::from(config.max_fps.max(1))),
            keyframe,
            seq,
        })
    }
}

/// A moving colour-bar I420 picture so a browser decodes visible motion.
#[cfg(feature = "video")]
fn synthetic_i420(width: u32, height: u32, seq: u64) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let y_size = w * h;
    let uv_w = w / 2;
    let uv_h = h / 2;
    let mut out = vec![0u8; y_size + uv_w * uv_h * 2];
    let shift = (seq.wrapping_mul(3) % w.max(1) as u64) as usize;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let sx = (x + shift) % w.max(1);
            let band = (sx * 6 / w.max(1)) % 6;
            let stripe = ((y * 8 / h.max(1)) + band) % 2;
            let base = 48 + (band as u8) * 30;
            let luma = if stripe == 0 { base + 24 } else { base };
            out[row + x] = luma.min(235);
        }
    }
    let uv_base = y_size;
    for y in 0..uv_h {
        for x in 0..uv_w {
            let band = ((x * 6 / uv_w.max(1)) % 6) as u8;
            out[uv_base + y * uv_w + x] = 96 + band * 10;
            out[uv_base + uv_w * uv_h + y * uv_w + x] = 160 - band * 8;
        }
    }
    out
}

/// Build one synthetic Annex-B access unit.
pub fn synthetic_frame(seq: u64, keyframe: bool, width: u32, height: u32) -> EncodedVideoFrame {
    // SPS (type 7) + PPS (type 8) precede every IDR; P frames are a single
    // non-IDR slice (type 1). Payload bytes are synthetic but structurally
    // valid Annex-B.
    const SPS: &[u8] = &[0, 0, 0, 1, 0x67, 0x42, 0xe0, 0x1f, 0x8a, 0x02, 0x10];
    const PPS: &[u8] = &[0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80];
    const IDR_HEAD: &[u8] = &[0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00];
    const SLICE_HEAD: &[u8] = &[0, 0, 0, 1, 0x41, 0x9a, 0x22, 0x11];

    let mut data = Vec::with_capacity(64);
    if keyframe {
        data.extend_from_slice(SPS);
        data.extend_from_slice(PPS);
        data.extend_from_slice(IDR_HEAD);
    } else {
        data.extend_from_slice(SLICE_HEAD);
    }
    // Vary the tail with the sequence number so frames are distinguishable.
    data.extend_from_slice(&(seq as u32).to_be_bytes());
    data.extend_from_slice(&(seq as u32).rotate_left(7).to_be_bytes());
    data.extend_from_slice(&0u32.to_be_bytes());
    data.extend_from_slice(&0u16.to_be_bytes());

    EncodedVideoFrame {
        data,
        width,
        height,
        pts_ms: seq.saturating_mul(1000 / 30).max(seq),
        keyframe,
        seq,
    }
}

/// Environment-selected backend for hosts without the desktop shell.
pub fn platform_video_backend(
    config: VideoConfig,
    runtime: tokio::runtime::Handle,
    restore_token_path: Option<std::path::PathBuf>,
) -> Arc<dyn VideoBackend> {
    match std::env::var("PALMPAD_VIDEO").as_deref() {
        Ok("off") | Ok("0") => UnsupportedVideoBackend::shared(),
        Ok("synthetic") => Arc::new(SyntheticVideoBackend::new(config)),
        _ => platform_backend(config, runtime, restore_token_path),
    }
}

#[cfg(all(target_os = "linux", feature = "video"))]
fn platform_backend(
    config: VideoConfig,
    runtime: tokio::runtime::Handle,
    restore_token_path: Option<std::path::PathBuf>,
) -> Arc<dyn VideoBackend> {
    // X11 sessions (XFCE, Xorg KDE/GNOME, xrdp) capture the root window
    // directly: Ubuntu 24.04 has no ScreenCast portal backend for XFCE, and
    // direct XShm capture avoids a portal round-trip everywhere else too.
    // Wayland sessions keep the portal so native Wayland surfaces are seen.
    if x11::preferred_for_session() {
        return Arc::new(x11::X11VideoBackend::new(config, runtime));
    }
    Arc::new(portal::PortalVideoBackend::new(
        config,
        runtime,
        restore_token_path,
    ))
}

#[cfg(all(target_os = "macos", feature = "video"))]
fn platform_backend(
    config: VideoConfig,
    _runtime: tokio::runtime::Handle,
    _restore_token_path: Option<std::path::PathBuf>,
) -> Arc<dyn VideoBackend> {
    Arc::new(crate::macos::MacVideoBackend::new(config))
}

#[cfg(all(target_os = "windows", feature = "video"))]
fn platform_backend(
    config: VideoConfig,
    runtime: tokio::runtime::Handle,
    _restore_token_path: Option<std::path::PathBuf>,
) -> Arc<dyn VideoBackend> {
    Arc::new(crate::windows::WindowsVideoBackend::new(config, runtime))
}

#[cfg(not(any(
    all(target_os = "linux", feature = "video"),
    all(target_os = "macos", feature = "video"),
    all(target_os = "windows", feature = "video")
)))]
fn platform_backend(
    _config: VideoConfig,
    _runtime: tokio::runtime::Handle,
    _restore_token_path: Option<std::path::PathBuf>,
) -> Arc<dyn VideoBackend> {
    UnsupportedVideoBackend::shared()
}

#[cfg(all(target_os = "linux", feature = "video"))]
pub mod portal;
#[cfg(all(target_os = "linux", feature = "video"))]
pub mod x11;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_backend_emits_keyframes_and_stops() {
        // Keep the unit test fast: a 2K synthetic encoder would dominate the
        // suite even though the default production cap is 1440p.
        let backend = SyntheticVideoBackend::new(VideoConfig {
            max_width: 320,
            max_height: 240,
            ..VideoConfig::default()
        });
        assert!(!backend.status().enabled);
        backend.set_enabled(true);
        let rx = backend.frames();
        // The producer can advance past seq 0 before a loaded CI thread polls
        // the watch channel, so wait for the next keyframe (seq 30) instead of
        // requiring the very first observed frame to be it.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut first = None;
        while std::time::Instant::now() < deadline {
            if let Some(frame) = rx.borrow().clone() {
                if frame.keyframe {
                    first = Some(frame);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let first = first.expect("a synthetic keyframe");
        assert!(first.data.starts_with(&[0, 0, 0, 1, 0x67]));
        backend.set_enabled(false);
        assert!(!backend.status().enabled);
        assert!(backend.frames().borrow().is_none());
    }

    #[test]
    fn default_video_config_is_hd() {
        let config = VideoConfig::default();
        assert_eq!((config.max_width, config.max_height), (2560, 1440));
        assert_eq!(config.max_fps, 30);
        assert_eq!(config.bitrate_kbps, 10_000);
    }

    #[test]
    fn unsupported_backend_reports_unavailable() {
        let backend = UnsupportedVideoBackend::new();
        assert!(!backend.status().available);
        backend.set_enabled(true);
        assert!(!backend.status().enabled);
    }
}
