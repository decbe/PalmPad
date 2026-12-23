use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::asr::{
    AsrEngine, AsrError, AsrStatus, MAX_ASR_AUDIO_MS, MAX_ASR_PCM_BYTES, MIN_ASR_PCM_BYTES,
};
use palmpad_core::{ControlMessage, ErrorMessage, TextResult};
use palmpad_crypto::Identity;
use palmpad_input::InputBackend;
use palmpad_media::video::{VideoBackend, VideoStatus};
use palmpad_media::{AudioFormat, AudioSourceFactory, VirtualMic};

use crate::audit::{AuditExport, AuditLog, RotationPolicy};
use crate::devices::{Device, DeviceStore};
use crate::pairing::{
    generate_token, PairingApprover, PairingInfo, PairingToken, PAIRING_TOKEN_TTL,
};
use crate::settings::Settings;
use crate::share::ShareFolder;
use crate::text::TextSink;
use crate::tls::CaBundle;
use crate::transfer::TransferManager;

const MAX_REMEMBERED_RESULTS: usize = 4096;

/// A media ticket is handed to an already-authenticated control session and is
/// valid for one `/ws/media` upgrade. Keep it short: the client connects
/// immediately after asking for it.
pub const MEDIA_TICKET_TTL: Duration = Duration::from_secs(60);

/// How long screen capture may stay enabled with no viewer before it is
/// automatically stopped. A manual toggle on the desktop is a temporary
/// pre-authorization, not a permanent capture lease.
pub const VIDEO_IDLE_GRACE: Duration = Duration::from_secs(10);

/// What a redeemed media ticket authorizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaTicketKind {
    /// System audio only: the ticket carries no source choice.
    Audio { bitrate: u32 },
    /// Screen video fallback, with the host-clamped capture options.
    Video {
        max_fps: u32,
        max_width: u32,
        max_height: u32,
        bitrate_kbps: u32,
    },
    /// Phone microphone fallback (48 kHz mono s16le).
    Mic {
        sample_rate: u32,
        channels: u8,
        frame_ms: u16,
    },
}

/// Why a media stream's lease is (or is not) still valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLease {
    Current,
    /// The device's control session went away.
    ControlClosed,
    /// A newer control session or a newer audio ticket took over.
    Superseded,
}

pub struct RedeemedMedia {
    pub device: Device,
    pub handshake_hash: Vec<u8>,
    pub kind: MediaTicketKind,
    pub format: AudioFormat,
    /// The control session that minted the ticket. A media stream is only
    /// valid while this session is still the current one for the device.
    pub session_generation: u64,
    /// Bumped on every ticket of the same kind, so a newer ticket supersedes
    /// an older stream of that kind without touching the other kinds.
    pub epoch: u64,
}

struct MediaTicket {
    device_id: String,
    handshake_hash: Vec<u8>,
    kind: MediaTicketKind,
    expires_at: Instant,
    session_generation: u64,
    epoch: u64,
}

/// A download waiting for one ack from the device that asked for it.
struct FetchAck {
    device_id: String,
    sender: tokio::sync::oneshot::Sender<u64>,
}

/// PCM being captured for one device's `asr_start` .. `asr_stop`.
struct AsrCapture {
    id: String,
    generation: u64,
    pcm: Vec<u8>,
}

/// A transcription job in flight for one device. `cancel` wakes the job so it
/// stops waiting, ignores the result and kills the helper process.
struct AsrJob {
    id: String,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

/// Who currently owns pointer/keyboard control. A third state lets the
/// desktop reclaim control without disconnecting a phone: the phone keeps
/// its session and media, but all input it sends is silently ignored until
/// it explicitly takes control back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlOwner {
    /// Nobody is injecting input right now.
    Free,
    /// One paired device holds the lease.
    Device(String),
    /// The desktop console itself holds the lease.
    Desktop,
}

impl ControlOwner {
    pub fn device_id(&self) -> Option<&str> {
        match self {
            Self::Device(id) => Some(id),
            _ => None,
        }
    }
}

fn owner_label(owner: &ControlOwner, state: &AppState) -> Option<String> {
    match owner {
        ControlOwner::Free => None,
        ControlOwner::Desktop => Some("desktop".into()),
        ControlOwner::Device(id) => Some(
            state
                .devices
                .find_by_id(id)
                .map(|device| device.name)
                .unwrap_or_else(|| id.clone()),
        ),
    }
}

struct SessionEntry {
    push: tokio::sync::mpsc::UnboundedSender<ControlMessage>,
    handshake_hash: Vec<u8>,
    /// Distinguishes two sessions from the same device. A stale session's drop
    /// must not unregister the newer one that replaced it.
    generation: u64,
    /// Per-kind ticket counters. Together with `generation` they form each
    /// stream's lease; opening a video ticket must not retire an audio stream.
    audio_epoch: u64,
    video_epoch: u64,
    mic_epoch: u64,
}

impl SessionEntry {
    fn epoch_for(&self, kind: &MediaTicketKind) -> u64 {
        match kind {
            MediaTicketKind::Audio { .. } => self.audio_epoch,
            MediaTicketKind::Video { .. } => self.video_epoch,
            MediaTicketKind::Mic { .. } => self.mic_epoch,
        }
    }
}

/// Shared counters for one active RTC media session, read by the desktop UI
/// and the `rtc` config message.
#[derive(Clone, Default)]
pub struct RtcMetrics {
    pub connected: Arc<AtomicBool>,
    pub frames_sent: Arc<std::sync::atomic::AtomicU64>,
    pub bytes_sent: Arc<std::sync::atomic::AtomicU64>,
    pub keyframes_sent: Arc<std::sync::atomic::AtomicU64>,
    pub bitrate_kbps: Arc<std::sync::atomic::AtomicU32>,
    pub mic_packets_received: Arc<std::sync::atomic::AtomicU64>,
    pub mic_bytes_received: Arc<std::sync::atomic::AtomicU64>,
}

struct ActiveRtc {
    session_generation: u64,
    rtc_id: u64,
    /// Whether the negotiated session carries the screen video track.
    has_video: bool,
    /// Whether the negotiated session carries PC system audio to the phone.
    has_audio: bool,
    /// Whether the negotiated session carries the phone microphone track.
    has_mic: bool,
    cancel: Option<tokio::sync::oneshot::Sender<String>>,
    metrics: RtcMetrics,
}

/// One active WebSocket media fallback stream.
#[derive(Clone)]
pub struct WsMedia {
    pub device_id: String,
    pub kind: MediaTicketKind,
    pub session_generation: u64,
    pub epoch: u64,
    pub metrics: RtcMetrics,
}

/// Warning text for an input backend name and session type. Extracted from
/// `AppState::input_warning` so the Wayland fallback rules can be tested.
#[cfg(any(target_os = "linux", test))]
fn input_warning_for(name: &str, wayland: bool) -> Option<String> {
    if name == "unsupported" {
        return None;
    }
    if name == "linux-none" {
        return Some(
            "手机暂时无法控制电脑：没有可用的输入后端。安装并授予 /dev/uinput 权限即可（见 docs/linux-input.md）"
                .into(),
        );
    }
    if wayland && name != "linux-uinput" {
        return Some(
            "当前经 XWayland 注入：原生 Wayland 窗口收不到键盘鼠标。\
             授予 uinput 权限可覆盖全部窗口（见 docs/linux-input.md）"
                .into(),
        );
    }
    None
}

fn ws_kind_name(kind: &MediaTicketKind) -> &'static str {
    match kind {
        MediaTicketKind::Audio { .. } => "audio",
        MediaTicketKind::Video { .. } => "video",
        MediaTicketKind::Mic { .. } => "mic",
    }
}

pub struct AppState {
    pub identity: Identity,
    pub host: String,
    pub port: u16,
    /// HTTPS listener port once TLS is active; `None` keeps pairing HTTP-only.
    tls_port: Mutex<Option<u16>>,
    /// Public CA material served by `/palm-pad-ca.crt` and `.mobileconfig`.
    tls_ca: Mutex<Option<Arc<CaBundle>>>,
    /// Display name used by discovery and `/health`; the hostname by default,
    /// overridable with `PALMPAD_NAME`.
    server_name: Mutex<String>,
    pairing: Mutex<Option<PairingToken>>,
    pub devices: Arc<dyn DeviceStore>,
    pub input: Arc<dyn InputBackend>,
    pub text: Arc<dyn TextSink>,
    pub approver: Arc<dyn PairingApprover>,
    /// Commit results per (device, commit id). A retry must not insert twice,
    /// and one device must never read another device's cached result.
    committed: Mutex<HashMap<(String, String), TextResult>>,
    /// Commits currently executing, keyed like `committed`. Two frames with
    /// the same id must not insert the same text twice.
    committing: Mutex<HashSet<(String, String)>>,
    /// Where incoming files land. `None` means file transfer is disabled.
    downloads: Mutex<Option<Arc<TransferManager>>>,
    /// Who owns keyboard/pointer control: a device, the desktop, or nobody.
    control: Mutex<ControlOwner>,
    /// Devices revoked while their session is open, so the loop can drop them.
    revoked_now: Mutex<HashSet<String>>,
    /// Live control sessions, keyed by device id, for server-initiated pushes
    /// and for the handshake transcript needed by the media lane.
    sessions: Mutex<HashMap<String, SessionEntry>>,
    /// One-time tickets that authorize a single `/ws/media` connection.
    media_tickets: Mutex<HashMap<String, MediaTicket>>,
    session_generation: AtomicU64,
    /// Fast-pointer frames the control lane delivered, and how many of them
    /// the input backend refused. A rising frame count with a flat error
    /// count means the phone reaches the server and injection works; a flat
    /// frame count means the touchpad events never arrive.
    pointer_frames: AtomicU64,
    pointer_errors: AtomicU64,
    /// Where audio comes from. `None` disables audio.
    audio: Mutex<Option<Arc<dyn AudioSourceFactory>>>,
    /// Where screen video comes from. `None` disables the WebRTC video track.
    video: Mutex<Option<Arc<dyn VideoBackend>>>,
    /// Persistent virtual microphone for the phone mic RTC track.
    virtual_mic: Mutex<Option<Arc<dyn VirtualMic>>>,
    /// Local speech-to-text engine. `None` means voice transcription is not
    /// configured on this host.
    asr: Mutex<Option<Arc<dyn AsrEngine>>>,
    /// One in-progress utterance per device, keyed by device id.
    asr_captures: Mutex<HashMap<String, AsrCapture>>,
    /// Transcription jobs currently running, keyed by device id.
    asr_jobs: Mutex<HashMap<String, AsrJob>>,
    /// Active WebRTC media sessions keyed by device id.
    rtc: Mutex<HashMap<String, ActiveRtc>>,
    rtc_ids: AtomicU64,
    /// Active WebSocket fallback streams, keyed by (device, kind name).
    ws_media: Mutex<HashMap<(String, String), WsMedia>>,
    ws_media_cancel: Mutex<HashMap<(String, String), tokio::sync::mpsc::UnboundedSender<String>>>,
    /// Deadline for auto-stopping idle screen capture. `Some` means grace is
    /// armed; see `update_video_grace` for the invariant.
    video_grace: Mutex<Option<Instant>>,
    video_grace_period: Mutex<Duration>,
    /// PC settings (`settings.json`): insertion mode, phone defaults.
    settings: Mutex<Settings>,
    /// Apps the phone may activate. `None` means the shortcut row is empty.
    apps: Mutex<Option<Arc<crate::apps::AppRegistry>>>,
    /// Sent-text history. `None` means text commits are not recorded.
    history: Mutex<Option<Arc<dyn crate::history::HistoryStore>>>,
    /// PC → phone shared folder. `None` disables downloads.
    share: Mutex<Option<Arc<ShareFolder>>>,
    /// Outbound downloads waiting for the phone's ack, keyed by transfer id.
    /// The device id travels with the sender so one phone cannot ack (and thus
    /// accelerate or end) another phone's download by guessing its id.
    fetch_acks: Mutex<HashMap<String, FetchAck>>,
    audit: AuditLog,
}

/// Host-clamped video ticket metadata. Used by both the WS ticket control
/// message and internal tests; the codec profile must match the host cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedVideoTicket {
    pub ticket: String,
    pub width: u32,
    pub height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

impl AppState {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        devices: Arc<dyn DeviceStore>,
        input: Arc<dyn InputBackend>,
        text: Arc<dyn TextSink>,
        approver: Arc<dyn PairingApprover>,
    ) -> Arc<Self> {
        let identity = Identity::generate().expect("OS random source");
        Self::with_identity(host, port, identity, devices, input, text, approver)
    }

    pub fn with_identity(
        host: impl Into<String>,
        port: u16,
        identity: Identity,
        devices: Arc<dyn DeviceStore>,
        input: Arc<dyn InputBackend>,
        text: Arc<dyn TextSink>,
        approver: Arc<dyn PairingApprover>,
    ) -> Arc<Self> {
        Arc::new(Self {
            identity,
            host: host.into(),
            port,
            tls_port: Mutex::new(None),
            tls_ca: Mutex::new(None),
            server_name: Mutex::new("PalmPad".to_owned()),
            pairing: Mutex::new(None),
            devices,
            input,
            text,
            approver,
            committed: Mutex::new(HashMap::new()),
            committing: Mutex::new(HashSet::new()),
            downloads: Mutex::new(None),
            control: Mutex::new(ControlOwner::Free),
            revoked_now: Mutex::new(HashSet::new()),
            sessions: Mutex::new(HashMap::new()),
            media_tickets: Mutex::new(HashMap::new()),
            session_generation: AtomicU64::new(1),
            pointer_frames: AtomicU64::new(0),
            pointer_errors: AtomicU64::new(0),
            audio: Mutex::new(None),
            video: Mutex::new(None),
            virtual_mic: Mutex::new(None),
            asr: Mutex::new(None),
            asr_captures: Mutex::new(HashMap::new()),
            asr_jobs: Mutex::new(HashMap::new()),
            rtc: Mutex::new(HashMap::new()),
            rtc_ids: AtomicU64::new(1),
            ws_media: Mutex::new(HashMap::new()),
            ws_media_cancel: Mutex::new(HashMap::new()),
            video_grace: Mutex::new(None),
            video_grace_period: Mutex::new(VIDEO_IDLE_GRACE),
            settings: Mutex::new(Settings::default()),
            apps: Mutex::new(None),
            history: Mutex::new(None),
            share: Mutex::new(None),
            fetch_acks: Mutex::new(HashMap::new()),
            audit: AuditLog::disabled(),
        })
    }

    /// Display name for discovery and `/health`. A poisoned lock is not worth
    /// panicking over; the fallback keeps the server announcing something.
    pub fn server_name(&self) -> String {
        self.server_name
            .lock()
            .map(|name| name.clone())
            .unwrap_or_else(|_| "PalmPad".to_owned())
    }

    pub fn set_server_name(&self, name: impl Into<String>) {
        if let Ok(mut current) = self.server_name.lock() {
            *current = name.into();
        }
    }

    /// Issue a fresh QR token, invalidating any previous one.
    pub fn rotate_pairing_token(&self) -> PairingInfo {
        let token = generate_token();
        *self.pairing.lock().unwrap() = Some(PairingToken::new(token.clone(), PAIRING_TOKEN_TTL));
        let info = PairingInfo::new(&self.identity, &self.host, self.port, &token);
        match self.tls_port() {
            Some(tls_port) => info.with_tls(tls_port),
            None => info,
        }
    }

    /// Remember the HTTPS listener port so pairing links carry `https://…`.
    pub fn set_tls_port(&self, port: u16) {
        *self.tls_port.lock().unwrap() = Some(port);
    }

    pub fn tls_port(&self) -> Option<u16> {
        *self.tls_port.lock().unwrap()
    }

    /// Publish the public CA certificate for download. The CA private key is
    /// never stored here.
    pub fn configure_tls_ca(&self, ca: CaBundle) {
        *self.tls_ca.lock().unwrap() = Some(Arc::new(ca));
    }

    pub fn tls_ca(&self) -> Option<Arc<CaBundle>> {
        self.tls_ca.lock().unwrap().clone()
    }

    /// Validate a pairing token without consuming it. A first pairing only
    /// burns the token after `auth_ok` is delivered, so transport drops and
    /// rejected approval prompts can be retried inside the TTL.
    pub fn check_pairing_token(&self, candidate: &str) -> bool {
        let guard = self.pairing.lock().unwrap();
        match guard.as_ref() {
            Some(token) => token.check(candidate),
            None => false,
        }
    }

    /// Consume a pairing token after a successful first pairing handshake.
    pub fn burn_pairing_token(&self, candidate: &str) -> bool {
        let mut guard = self.pairing.lock().unwrap();
        match guard.as_mut() {
            Some(token) => token.burn(candidate),
            None => false,
        }
    }

    /// Backwards-compatible alias for a consuming validation.
    pub fn verify_pairing_token(&self, candidate: &str) -> bool {
        self.burn_pairing_token(candidate)
    }

    /// Enable incoming file transfer into `dir`.
    pub fn configure_downloads(&self, dir: impl AsRef<Path>) -> std::io::Result<()> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        *self.downloads.lock().unwrap() = Some(Arc::new(TransferManager::new(dir)));
        Ok(())
    }

    pub fn transfers(&self) -> Option<Arc<TransferManager>> {
        self.downloads.lock().unwrap().clone()
    }

    pub fn downloads_dir(&self) -> Option<PathBuf> {
        self.transfers().map(|t| t.root().to_path_buf())
    }

    /// Enable the audit log with the default rotation policy (8 MiB per file,
    /// five segments), so a server left running cannot fill the disk.
    pub fn configure_audit(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        self.configure_audit_with_rotation(path, RotationPolicy::from_env())
    }

    /// Enable the audit log with an explicit policy.
    pub fn configure_audit_with_rotation(
        &self,
        path: impl AsRef<Path>,
        policy: RotationPolicy,
    ) -> std::io::Result<()> {
        self.audit
            .enable_with_rotation(path.as_ref().to_path_buf(), policy)
    }

    pub fn audit(&self, event: &str, device: Option<&Device>, detail: serde_json::Value) {
        self.audit.record(event, device, detail);
    }

    /// The configured audit log path, if auditing is on.
    pub fn audit_path(&self) -> Option<PathBuf> {
        self.audit.path()
    }

    pub fn audit_policy(&self) -> Option<RotationPolicy> {
        self.audit.policy()
    }

    /// Every audit line, oldest first, across rotated segments.
    pub fn audit_text(&self) -> std::io::Result<String> {
        self.audit.read_all()
    }

    /// Segment files currently on disk, oldest first.
    pub fn audit_segments(&self) -> Vec<PathBuf> {
        self.audit.segments()
    }

    /// Move the live log aside now. `Ok(None)` means there was nothing to move.
    pub fn rotate_audit(&self) -> std::io::Result<Option<PathBuf>> {
        self.audit.rotate_now()
    }

    /// Write every audit segment to `target`.
    pub fn export_audit(&self, target: impl AsRef<Path>) -> std::io::Result<AuditExport> {
        self.audit.export_to(target.as_ref())
    }

    /// Check that a phone may inject input right now. Every current session
    /// is allowed to control concurrently; `Device` only records the most
    /// recent sender for the owner label/badge. A stale session (different
    /// generation) can never claim control for a device whose session was
    /// replaced, and a desktop reclaim blocks all phones until one takes back.
    pub fn claim_control(&self, device_id: &str, generation: u64) -> bool {
        if !self.session_current(device_id, generation) {
            return false;
        }
        let mut owner = self.control.lock().unwrap();
        match &*owner {
            ControlOwner::Desktop => false,
            ControlOwner::Free => {
                *owner = ControlOwner::Device(device_id.to_owned());
                true
            }
            ControlOwner::Device(current) => {
                if current != device_id {
                    *owner = ControlOwner::Device(device_id.to_owned());
                }
                true
            }
        }
    }

    /// Force the lease to `device_id` (an explicit user takeover).
    pub fn take_control(&self, device_id: &str) {
        *self.control.lock().unwrap() = ControlOwner::Device(device_id.to_owned());
    }

    /// Give the lease to the desktop console, releasing any pressed keys and
    /// buttons first. This never disconnects a device: its input is simply
    /// ignored until it takes control back.
    pub fn reclaim_control_for_desktop(&self) {
        self.input.release_all();
        let previous = std::mem::replace(&mut *self.control.lock().unwrap(), ControlOwner::Desktop);
        self.audit(
            "control_desktop",
            None,
            serde_json::json!({ "previous": owner_label(&previous, self) }),
        );
        self.broadcast_control_config();
    }

    pub fn release_control(&self, device_id: &str) {
        let mut owner = self.control.lock().unwrap();
        if owner.device_id() == Some(device_id) {
            *owner = ControlOwner::Free;
        }
    }

    /// Release any lease held by `device_id` regardless of who owns it now is
    /// intentionally NOT provided: only the current owner may release.
    /// Device id that currently holds the lease, if any. Desktop ownership
    /// returns `None` here; use [`AppState::control_state`] for the full state.
    pub fn control_owner(&self) -> Option<String> {
        self.control.lock().unwrap().device_id().map(str::to_owned)
    }

    /// Full control ownership, including desktop reclaim.
    pub fn control_state(&self) -> ControlOwner {
        self.control.lock().unwrap().clone()
    }

    /// Drop the lease unconditionally (used by the desktop to hand control
    /// back to whichever device asks for it next).
    pub fn set_control_free(&self) {
        *self.control.lock().unwrap() = ControlOwner::Free;
    }

    /// Push a structured `control` config to all live sessions so phones can
    /// block input and show the "desktop is controlling" hint immediately.
    pub fn broadcast_control_config(&self) {
        self.broadcast_control_config_except(None);
    }

    /// Push the structured config, optionally skipping one session. Used for
    /// take/release so the requester receives only the legacy string ack on
    /// its direct response channel; every other session is told the new owner
    /// immediately.
    pub fn broadcast_control_config_except(&self, except_device: Option<&str>) {
        let config = ControlMessage::Config(palmpad_core::Config {
            key: "control".into(),
            value: self.control_config_json(),
        });
        let sessions = self.sessions.lock().unwrap();
        for (id, entry) in sessions.iter() {
            if except_device == Some(id.as_str()) {
                continue;
            }
            let _ = entry.push.send(config.clone());
        }
    }

    /// Human-readable control owner for the desktop UI: device name for a
    /// phone, "桌面端" for a desktop reclaim, "空闲" when nobody holds it.
    pub fn control_owner_display(&self) -> String {
        match self.control_state() {
            ControlOwner::Desktop => "桌面端".to_owned(),
            ControlOwner::Device(id) => self
                .devices
                .find_by_id(&id)
                .map(|device| device.name)
                .unwrap_or_else(|| id),
            ControlOwner::Free => "空闲".to_owned(),
        }
    }

    /// Machine-readable control state, kept compatible with older clients
    /// that only understand `taken`/`released` string values.
    pub fn control_config_json(&self) -> serde_json::Value {
        match self.control_state() {
            ControlOwner::Free => serde_json::json!({
                "owner": "idle", "label": "空闲", "can_take": true
            }),
            ControlOwner::Desktop => serde_json::json!({
                "owner": "desktop", "label": "桌面端", "can_take": true
            }),
            ControlOwner::Device(id) => {
                let label = self.devices.find_by_id(&id).map(|d| d.name);
                serde_json::json!({
                    "owner": "device", "id": id,
                    "label": label, "can_take": true
                })
            }
        }
    }

    /// Replace a device's scopes. Running sessions keep the scopes they
    /// authenticated with until they reconnect.
    pub fn set_scopes(&self, id: &str, scopes: &[String]) -> Option<Device> {
        let device = self.devices.update_scopes(id, scopes)?;
        // Cancel only when the active session actually uses a scope that was
        // just removed. A mic-only or audio-only session must survive unrelated
        // scope edits, and removing `mic`/`audio` must stop it immediately even
        // when `video` is still granted.
        let rtc_loses_scope = {
            let rtc = self.rtc.lock().unwrap();
            rtc.get(id).is_some_and(|entry| {
                (entry.has_video && !device.has_scope("video"))
                    || (entry.has_audio && !device.has_scope("audio"))
                    || (entry.has_mic && !device.has_scope("mic"))
            })
        };
        if rtc_loses_scope {
            self.cancel_rtc(id, "permission");
        }
        let ws_loses_scope = {
            let media = self.ws_media.lock().unwrap();
            media.values().any(|entry| {
                entry.device_id == id
                    && match &entry.kind {
                        MediaTicketKind::Video { .. } => !device.has_scope("video"),
                        MediaTicketKind::Audio { .. } => !device.has_scope("audio"),
                        MediaTicketKind::Mic { .. } => !device.has_scope("mic"),
                    }
            })
        };
        if ws_loses_scope {
            self.cancel_ws_media_device(id, "permission");
        }
        if !device.has_scope("asr") {
            self.cancel_asr(id, None, "permission");
        }
        self.audit(
            "device_scopes",
            Some(&device),
            serde_json::json!({ "scopes": device.scopes }),
        );
        Some(device)
    }

    /// Revoke a device and make its open session drop on the next frame.
    pub fn revoke_device(&self, id: &str) -> bool {
        let device = self.devices.find_by_id(id);
        if !self.devices.revoke(id) {
            return false;
        }
        self.revoked_now.lock().unwrap().insert(id.to_owned());
        self.cancel_rtc(id, "revoked");
        self.cancel_asr(id, None, "revoked");
        self.cancel_ws_media_device(id, "revoked");
        // A revoked device must not keep holding keyboard/pointer control;
        // announce the new owner to every remaining session.
        let held = self.control_state().device_id() == Some(id);
        self.release_control(id);
        if held {
            self.broadcast_control_config();
        }
        if let Some(device) = device {
            self.audit("device_revoked", Some(&device), serde_json::json!({}));
        }
        true
    }

    pub fn is_revoked(&self, id: &str) -> bool {
        self.revoked_now.lock().unwrap().contains(id)
    }

    /// Whether the device holds a live control session right now.
    ///
    /// The device record only has `last_seen`, which a management UI cannot
    /// distinguish from "connected earlier today", so presence comes from the
    /// session table instead.
    pub fn is_online(&self, id: &str) -> bool {
        self.sessions.lock().unwrap().contains_key(id)
    }

    /// Ids of the devices with a live session, for the management UI.
    pub fn online_devices(&self) -> Vec<String> {
        self.sessions.lock().unwrap().keys().cloned().collect()
    }

    /// Register a live session so the server can push messages to it. The
    /// handshake hash lets the media lane derive the same keys as the control
    /// lane without a second handshake.
    pub fn register_session(
        &self,
        device_id: &str,
        handshake_hash: &[u8],
    ) -> (tokio::sync::mpsc::UnboundedReceiver<ControlMessage>, u64) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let generation = self.session_generation.fetch_add(1, Ordering::Relaxed);
        let mut sessions = self.sessions.lock().unwrap();
        let previous = sessions.remove(device_id);
        let audio_epoch = previous
            .as_ref()
            .map(|entry| entry.audio_epoch.wrapping_add(1))
            .unwrap_or(1);
        let video_epoch = previous
            .as_ref()
            .map(|entry| entry.video_epoch.wrapping_add(1))
            .unwrap_or(1);
        let mic_epoch = previous
            .as_ref()
            .map(|entry| entry.mic_epoch.wrapping_add(1))
            .unwrap_or(1);
        if let Some(previous) = &previous {
            // Tell the page that is being replaced why its control lane is
            // closing. The phone stops auto-reconnecting on this code instead
            // of reconnecting and superseding the new page in a loop.
            let _ = previous.push.send(ControlMessage::Error(ErrorMessage {
                code: "superseded".into(),
                message: "another session took over".into(),
            }));
        }
        sessions.insert(
            device_id.to_owned(),
            SessionEntry {
                push: tx,
                handshake_hash: handshake_hash.to_vec(),
                generation,
                audio_epoch,
                video_epoch,
                mic_epoch,
            },
        );
        drop(sessions);
        // A replacement control session retires the old media planes.
        self.cancel_rtc(device_id, "superseded");
        self.cancel_asr(device_id, None, "superseded");
        self.cancel_ws_media_device(device_id, "superseded");
        (rx, generation)
    }

    /// Remove a session only when it is still the current one for the device.
    /// Returns true when this call actually removed it, so a late Drop from a
    /// replaced session cannot release the new session's control lease or live
    /// text mirror.
    pub fn unregister_session(&self, device_id: &str, generation: u64) -> bool {
        let removed = {
            let mut sessions = self.sessions.lock().unwrap();
            if sessions
                .get(device_id)
                .is_some_and(|entry| entry.generation == generation)
            {
                sessions.remove(device_id);
                true
            } else {
                false
            }
        };
        if removed {
            self.cancel_rtc(device_id, "control_closed");
            self.cancel_asr(device_id, None, "control_closed");
            self.cancel_ws_media_device(device_id, "control_closed");
        }
        removed
    }

    /// Queue a message for one device; false when it has no live session.
    pub fn push_to_device(&self, device_id: &str, message: ControlMessage) -> bool {
        self.sessions
            .lock()
            .unwrap()
            .get(device_id)
            .map(|entry| entry.push.send(message).is_ok())
            .unwrap_or(false)
    }

    /// Queue a message for every live session (e.g. a HUD setting change).
    pub fn broadcast(&self, message: ControlMessage) -> usize {
        let sessions = self.sessions.lock().unwrap();
        sessions
            .values()
            .filter(|entry| entry.push.send(message.clone()).is_ok())
            .count()
    }

    /// Expose `dir` for phone → PC downloads.
    pub fn configure_share(&self, dir: impl AsRef<Path>) -> std::io::Result<()> {
        let share = ShareFolder::open(dir.as_ref().to_path_buf())?;
        *self.share.lock().unwrap() = Some(Arc::new(share));
        Ok(())
    }

    pub fn share(&self) -> Option<Arc<ShareFolder>> {
        self.share.lock().unwrap().clone()
    }

    /// Register the ack channel for a download `device_id` asked for.
    pub fn register_fetch_ack(
        &self,
        id: &str,
        device_id: &str,
    ) -> tokio::sync::oneshot::Receiver<u64> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.fetch_acks.lock().unwrap().insert(
            id.to_owned(),
            FetchAck {
                device_id: device_id.to_owned(),
                sender: tx,
            },
        );
        rx
    }

    pub fn unregister_fetch_ack(&self, id: &str) {
        self.fetch_acks.lock().unwrap().remove(id);
    }

    /// Deliver a chunk acknowledgement to the streaming task.
    ///
    /// Only the device that requested the download may ack it; a mismatch
    /// leaves the pending channel alone so the real owner can still finish.
    pub fn ack_fetch(&self, id: &str, device_id: &str, offset: u64) -> bool {
        let mut acks = self.fetch_acks.lock().unwrap();
        let Some(pending) = acks.get(id) else {
            return false;
        };
        if pending.device_id != device_id {
            return false;
        }
        let Some(pending) = acks.remove(id) else {
            return false;
        };
        pending.sender.send(offset).is_ok()
    }

    /// Arm the ack channel for the next chunk of the same download.
    pub fn next_fetch_ack(
        &self,
        id: &str,
        device_id: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<u64>> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.fetch_acks.lock().unwrap().insert(
            id.to_owned(),
            FetchAck {
                device_id: device_id.to_owned(),
                sender: tx,
            },
        );
        Some(rx)
    }

    /// Burn a media ticket and return everything the media lane needs.
    pub fn redeem_media_ticket(&self, ticket: &str) -> Option<RedeemedMedia> {
        let ticket = self.media_tickets.lock().unwrap().remove(ticket)?;
        if Instant::now() >= ticket.expires_at {
            return None;
        }
        // The media lane is a lease on the control session that minted the
        // ticket. A ticket from a replaced session or an older ticket for the
        // same session is stale, even within its TTL.
        let scope = match &ticket.kind {
            MediaTicketKind::Audio { .. } => "audio",
            MediaTicketKind::Video { .. } => "video",
            MediaTicketKind::Mic { .. } => "mic",
        };
        {
            let sessions = self.sessions.lock().unwrap();
            let entry = sessions.get(&ticket.device_id)?;
            if entry.generation != ticket.session_generation
                || entry.epoch_for(&ticket.kind) != ticket.epoch
            {
                return None;
            }
        }
        let device = self.devices.find_by_id(&ticket.device_id)?;
        if device.revoked || !device.has_scope(scope) || self.is_revoked(&device.id) {
            return None;
        }
        if matches!(ticket.kind, MediaTicketKind::Mic { .. }) && !self.mic_available() {
            return None;
        }
        Some(RedeemedMedia {
            device,
            handshake_hash: ticket.handshake_hash,
            kind: ticket.kind,
            format: AudioFormat::VOICE,
            session_generation: ticket.session_generation,
            epoch: ticket.epoch,
        })
    }

    /// Whether a media stream still belongs to the current control session and
    /// has not been superseded by a newer ticket of the same kind.
    pub fn media_lease_current_kind(
        &self,
        device_id: &str,
        session_generation: u64,
        kind: &MediaTicketKind,
        epoch: u64,
    ) -> bool {
        self.media_lease_kind(device_id, session_generation, kind, epoch) == MediaLease::Current
    }

    /// The lease state, with enough detail for the stop audit reason.
    pub fn media_lease_kind(
        &self,
        device_id: &str,
        session_generation: u64,
        kind: &MediaTicketKind,
        epoch: u64,
    ) -> MediaLease {
        let sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.get(device_id) else {
            return MediaLease::ControlClosed;
        };
        if entry.generation != session_generation || entry.epoch_for(kind) != epoch {
            return MediaLease::Superseded;
        }
        MediaLease::Current
    }

    /// Audio lease helper kept for the legacy audio-stream tests and callers.
    pub fn media_lease(
        &self,
        device_id: &str,
        session_generation: u64,
        audio_epoch: u64,
    ) -> MediaLease {
        self.media_lease_kind(
            device_id,
            session_generation,
            &MediaTicketKind::Audio { bitrate: 0 },
            audio_epoch,
        )
    }

    pub fn media_lease_current(
        &self,
        device_id: &str,
        session_generation: u64,
        audio_epoch: u64,
    ) -> bool {
        self.media_lease(device_id, session_generation, audio_epoch) == MediaLease::Current
    }

    /// Name of the active input-injection backend (`linux-uinput`,
    /// `linux-x11`, `linux-none`, ...), for diagnostics and the desktop UI.
    pub fn input_name(&self) -> &'static str {
        self.input.name()
    }

    /// Why a preferred backend was not used, when the platform reported one.
    pub fn input_detail(&self) -> Option<String> {
        self.input.detail()
    }

    /// Record one delivered fast-pointer frame and whether it injected.
    pub fn record_pointer_frame(&self, injected: bool) {
        self.pointer_frames.fetch_add(1, Ordering::Relaxed);
        if !injected {
            self.pointer_errors.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Total fast-pointer frames delivered to the input backend.
    pub fn pointer_frames(&self) -> u64 {
        self.pointer_frames.load(Ordering::Relaxed)
    }

    /// Frames the backend refused (`SendInput` failure and friends).
    pub fn pointer_errors(&self) -> u64 {
        self.pointer_errors.load(Ordering::Relaxed)
    }

    /// A warning when the active backend cannot reach the current desktop
    /// session (Wayland without `/dev/uinput`), or `None` when it can.
    pub fn input_warning(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            return input_warning_for(
                self.input.name(),
                std::env::var_os("WAYLAND_DISPLAY").is_some(),
            );
        }
        #[allow(unreachable_code)]
        None
    }

    /// Enable audio capture for the media lane.
    pub fn configure_audio(&self, factory: Arc<dyn AudioSourceFactory>) {
        *self.audio.lock().unwrap() = Some(factory);
    }

    /// Replace the PC settings, e.g. after loading or importing them.
    pub fn configure_settings(&self, settings: Settings) {
        // The store owns the live retention limit; settings are the source of
        // truth, so a change applies without rebuilding the sink.
        if let Some(store) = self.history() {
            store.set_limit(settings.history_limit);
        }
        *self.settings.lock().unwrap() = settings;
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Install the sent-text history store.
    pub fn configure_history(&self, store: Arc<dyn crate::history::HistoryStore>) {
        store.set_limit(self.settings().history_limit);
        *self.history.lock().unwrap() = Some(store);
    }

    pub fn history(&self) -> Option<Arc<dyn crate::history::HistoryStore>> {
        self.history.lock().unwrap().clone()
    }

    /// Install the app shortcut registry (selected ids come from settings).
    pub fn configure_apps(&self, registry: crate::apps::AppRegistry) {
        *self.apps.lock().unwrap() = Some(Arc::new(registry));
    }

    pub fn apps(&self) -> Option<Arc<crate::apps::AppRegistry>> {
        self.apps.lock().unwrap().clone()
    }

    /// The selected apps as the phone sees them; empty when unconfigured.
    pub fn app_list(&self) -> Vec<palmpad_core::AppInfo> {
        self.apps()
            .map(|registry| registry.list())
            .unwrap_or_default()
    }

    pub fn audio_factory(&self) -> Option<Arc<dyn AudioSourceFactory>> {
        self.audio.lock().unwrap().clone()
    }

    /// Name of the configured audio capture path, for the phone's HUD.
    pub fn audio_backend_name(&self) -> Option<String> {
        self.audio_factory()
            .map(|factory| factory.name().to_owned())
    }

    /// Mint an audio ticket. `None` when audio is not configured, the caller is
    /// not the device's current control session, the device has no live
    /// session, or it lacks the `audio` scope.
    pub fn issue_audio_ticket(
        &self,
        device_id: &str,
        caller_generation: u64,
        bitrate: u32,
    ) -> Option<String> {
        self.audio_factory()?;
        let device = self.devices.find_by_id(device_id)?;
        if !device.has_scope("audio") {
            return None;
        }
        // One lock covers the generation check and the epoch bump: a stale
        // control socket cannot mint a ticket bound to the new session's
        // handshake hash, and two tickets for the same device are ordered.
        let (handshake_hash, session_generation, epoch) = {
            let mut sessions = self.sessions.lock().unwrap();
            let entry = sessions.get_mut(device_id)?;
            if entry.generation != caller_generation {
                return None;
            }
            entry.audio_epoch = entry.audio_epoch.wrapping_add(1);
            (
                entry.handshake_hash.clone(),
                entry.generation,
                entry.audio_epoch,
            )
        };
        let ticket = generate_token();
        let now = Instant::now();
        let mut tickets = self.media_tickets.lock().unwrap();
        tickets.retain(|_, ticket| {
            ticket.expires_at > now
                && !(ticket.device_id.as_str() == device_id
                    && matches!(ticket.kind, MediaTicketKind::Audio { .. }))
        });
        tickets.insert(
            ticket.clone(),
            MediaTicket {
                device_id: device_id.to_owned(),
                handshake_hash,
                kind: MediaTicketKind::Audio {
                    bitrate: bitrate.clamp(16_000, 128_000),
                },
                expires_at: now + MEDIA_TICKET_TTL,
                session_generation,
                epoch,
            },
        );
        Some(ticket)
    }

    /// Mint a video ticket after clamping the requested capture options to
    /// the host's configured cap. `None` when video is unavailable, the caller
    /// is stale, or the device lacks the `video` scope.
    pub fn issue_video_ticket(
        &self,
        device_id: &str,
        caller_generation: u64,
        options: Option<&palmpad_core::RtcOptions>,
    ) -> Option<IssuedVideoTicket> {
        let status = self.video_status();
        if !status.available {
            return None;
        }
        let device = self.devices.find_by_id(device_id)?;
        if !device.has_scope("video") {
            return None;
        }
        let max_width = status.max_width.max(2);
        let max_height = status.max_height.max(2);
        let max_fps = status.fps.max(1);
        let max_bitrate = 12_000u32;
        let width = options
            .and_then(|o| o.max_width)
            .unwrap_or(max_width)
            .min(max_width)
            .max(2);
        let height = options
            .and_then(|o| o.max_height)
            .unwrap_or(max_height)
            .min(max_height)
            .max(2);
        let fps = options
            .and_then(|o| o.max_fps)
            .unwrap_or(max_fps)
            .min(max_fps)
            .max(1);
        let bitrate_kbps = options
            .and_then(|o| o.max_bitrate_kbps)
            .unwrap_or(max_bitrate)
            .min(max_bitrate)
            .max(300);
        let (handshake_hash, session_generation, epoch) = {
            let mut sessions = self.sessions.lock().unwrap();
            let entry = sessions.get_mut(device_id)?;
            if entry.generation != caller_generation {
                return None;
            }
            entry.video_epoch = entry.video_epoch.wrapping_add(1);
            (
                entry.handshake_hash.clone(),
                entry.generation,
                entry.video_epoch,
            )
        };
        let ticket = generate_token();
        let now = Instant::now();
        let mut tickets = self.media_tickets.lock().unwrap();
        tickets.retain(|_, ticket| {
            ticket.expires_at > now
                && !(ticket.device_id.as_str() == device_id
                    && matches!(ticket.kind, MediaTicketKind::Video { .. }))
        });
        tickets.insert(
            ticket.clone(),
            MediaTicket {
                device_id: device_id.to_owned(),
                handshake_hash,
                kind: MediaTicketKind::Video {
                    max_fps: fps,
                    max_width: width,
                    max_height: height,
                    bitrate_kbps,
                },
                expires_at: now + MEDIA_TICKET_TTL,
                session_generation,
                epoch,
            },
        );
        Some(IssuedVideoTicket {
            ticket,
            width,
            height,
            max_width,
            max_height,
            fps,
            bitrate_kbps,
        })
    }

    /// Mint a microphone ticket. `None` when the host has no virtual mic, the
    /// caller is stale, or the device lacks the `mic` scope.
    pub fn issue_mic_ticket(&self, device_id: &str, caller_generation: u64) -> Option<String> {
        if !self.mic_available() {
            return None;
        }
        let device = self.devices.find_by_id(device_id)?;
        if !device.has_scope("mic") {
            return None;
        }
        let (handshake_hash, session_generation, epoch) = {
            let mut sessions = self.sessions.lock().unwrap();
            let entry = sessions.get_mut(device_id)?;
            if entry.generation != caller_generation {
                return None;
            }
            entry.mic_epoch = entry.mic_epoch.wrapping_add(1);
            (
                entry.handshake_hash.clone(),
                entry.generation,
                entry.mic_epoch,
            )
        };
        let ticket = generate_token();
        let now = Instant::now();
        let mut tickets = self.media_tickets.lock().unwrap();
        tickets.retain(|_, ticket| {
            ticket.expires_at > now
                && !(ticket.device_id.as_str() == device_id
                    && matches!(ticket.kind, MediaTicketKind::Mic { .. }))
        });
        tickets.insert(
            ticket.clone(),
            MediaTicket {
                device_id: device_id.to_owned(),
                handshake_hash,
                kind: MediaTicketKind::Mic {
                    sample_rate: 48_000,
                    channels: 1,
                    frame_ms: 20,
                },
                expires_at: now + MEDIA_TICKET_TTL,
                session_generation,
                epoch,
            },
        );
        Some(ticket)
    }

    /// Invalidate a device's current ticket/stream of one kind (used by the
    /// corresponding `*_stop` control message).
    pub fn retire_media_ticket(&self, device_id: &str, kind: MediaTicketKind) {
        let mut tickets = self.media_tickets.lock().unwrap();
        let now = Instant::now();
        tickets.retain(|_, ticket| {
            ticket.expires_at > now
                && !(ticket.device_id.as_str() == device_id
                    && ws_kind_name(&ticket.kind) == ws_kind_name(&kind))
        });
        if let Ok(mut sessions) = self.sessions.lock() {
            if let Some(entry) = sessions.get_mut(device_id) {
                match kind {
                    MediaTicketKind::Audio { .. } => {
                        entry.audio_epoch = entry.audio_epoch.wrapping_add(1)
                    }
                    MediaTicketKind::Video { .. } => {
                        entry.video_epoch = entry.video_epoch.wrapping_add(1)
                    }
                    MediaTicketKind::Mic { .. } => {
                        entry.mic_epoch = entry.mic_epoch.wrapping_add(1)
                    }
                }
            }
        }
    }

    /// Install the screen-video backend.
    pub fn configure_video(&self, backend: Arc<dyn VideoBackend>) {
        *self.video.lock().unwrap() = Some(backend);
    }

    pub fn video_backend(&self) -> Option<Arc<dyn VideoBackend>> {
        self.video.lock().unwrap().clone()
    }

    pub fn video_status(&self) -> VideoStatus {
        self.video_backend()
            .map(|backend| backend.status())
            .unwrap_or_default()
    }

    /// Install the persistent virtual microphone backend (Linux: PipeWire).
    pub fn configure_virtual_mic(&self, backend: Arc<dyn VirtualMic>) {
        *self.virtual_mic.lock().unwrap() = Some(backend);
    }

    pub fn virtual_mic(&self) -> Option<Arc<dyn VirtualMic>> {
        self.virtual_mic.lock().unwrap().clone()
    }

    /// Whether the host can receive the phone microphone: the build needs
    /// Opus decoding and a healthy persistent virtual microphone source.
    pub fn mic_available(&self) -> bool {
        cfg!(feature = "audio") && self.virtual_mic().is_some_and(|mic| mic.available())
    }

    /// True while `generation` is still the device's current control session.
    pub fn session_current(&self, device_id: &str, generation: u64) -> bool {
        self.sessions
            .lock()
            .unwrap()
            .get(device_id)
            .is_some_and(|entry| entry.generation == generation)
    }

    pub fn next_rtc_id(&self) -> u64 {
        self.rtc_ids.fetch_add(1, Ordering::Relaxed)
    }

    /// Register a new RTC media session for a device, cancelling any previous
    /// one. Returns false when the control session is no longer current.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_rtc(
        &self,
        device_id: &str,
        generation: u64,
        rtc_id: u64,
        has_video: bool,
        has_audio: bool,
        has_mic: bool,
        cancel: tokio::sync::oneshot::Sender<String>,
        metrics: RtcMetrics,
    ) -> bool {
        let old = {
            let sessions = self.sessions.lock().unwrap();
            match sessions.get(device_id) {
                Some(entry) if entry.generation == generation => {}
                _ => return false,
            }
            let mut rtc = self.rtc.lock().unwrap();
            let previous = rtc.insert(
                device_id.to_owned(),
                ActiveRtc {
                    session_generation: generation,
                    rtc_id,
                    has_video,
                    has_audio,
                    has_mic,
                    cancel: Some(cancel),
                    metrics,
                },
            );
            previous.and_then(|mut old| old.cancel.take())
        };
        if let Some(sender) = old {
            let _ = sender.send("replaced".to_owned());
        }
        self.update_video_grace();
        true
    }

    /// Stop the device's active RTC session, if any.
    pub fn cancel_rtc(&self, device_id: &str, reason: &str) -> bool {
        let sender = {
            let mut rtc = self.rtc.lock().unwrap();
            rtc.get_mut(device_id).and_then(|entry| entry.cancel.take())
        };
        match sender {
            Some(sender) => {
                let _ = sender.send(reason.to_owned());
                true
            }
            None => false,
        }
    }

    /// Stop every active RTC session (device/session lifecycle changes).
    pub fn cancel_rtc_all(&self, reason: &str) -> usize {
        let senders: Vec<tokio::sync::oneshot::Sender<String>> = {
            let mut rtc = self.rtc.lock().unwrap();
            rtc.values_mut()
                .filter_map(|entry| entry.cancel.take())
                .collect()
        };
        let count = senders.len();
        for sender in senders {
            let _ = sender.send(reason.to_owned());
        }
        count
    }

    /// Stop only sessions that carry the screen video track; audio-only RTC
    /// sessions keep running when the desktop turns screen sharing off.
    pub fn cancel_rtc_video(&self, reason: &str) -> usize {
        let senders: Vec<tokio::sync::oneshot::Sender<String>> = {
            let mut rtc = self.rtc.lock().unwrap();
            rtc.values_mut()
                .filter(|entry| entry.has_video)
                .filter_map(|entry| entry.cancel.take())
                .collect()
        };
        let count = senders.len();
        for sender in senders {
            let _ = sender.send(reason.to_owned());
        }
        count
    }

    /// Remove the session entry only when it still belongs to `rtc_id`.
    pub fn finish_rtc(&self, device_id: &str, rtc_id: u64) {
        {
            let mut rtc = self.rtc.lock().unwrap();
            if rtc
                .get(device_id)
                .is_some_and(|entry| entry.rtc_id == rtc_id)
            {
                rtc.remove(device_id);
            }
        }
        self.update_video_grace();
    }

    /// True while this RTC session is still the current one for the device
    /// and its control session has not been replaced.
    pub fn rtc_session_current(&self, device_id: &str, generation: u64, rtc_id: u64) -> bool {
        let sessions = self.sessions.lock().unwrap();
        if !sessions
            .get(device_id)
            .is_some_and(|entry| entry.generation == generation)
        {
            return false;
        }
        let rtc = self.rtc.lock().unwrap();
        rtc.get(device_id)
            .is_some_and(|entry| entry.rtc_id == rtc_id && entry.session_generation == generation)
    }

    /// Register a running WS fallback stream. Returns a cancel sender and the
    /// metrics snapshot shared with the `rtc` config message.
    pub fn begin_ws_media(
        &self,
        device_id: &str,
        kind: MediaTicketKind,
        session_generation: u64,
        epoch: u64,
    ) -> (tokio::sync::mpsc::UnboundedReceiver<String>, RtcMetrics) {
        let key = (device_id.to_owned(), ws_kind_name(&kind).to_owned());
        // Replacing a stream of the same kind must retire the old one first.
        if let Some(old) = self.ws_media_cancel.lock().unwrap().remove(&key) {
            let _ = old.send("replaced".to_owned());
        }
        let (cancel, receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        let metrics = RtcMetrics::default();
        self.ws_media.lock().unwrap().insert(
            key.clone(),
            WsMedia {
                device_id: device_id.to_owned(),
                kind,
                session_generation,
                epoch,
                metrics: metrics.clone(),
            },
        );
        self.ws_media_cancel
            .lock()
            .unwrap()
            .insert(key, cancel.clone());
        self.update_video_grace();
        (receiver, metrics)
    }

    /// Remove a finished WS stream only when it still matches this incarnation.
    pub fn finish_ws_media(
        &self,
        device_id: &str,
        kind: &MediaTicketKind,
        session_generation: u64,
        epoch: u64,
    ) {
        let key = (device_id.to_owned(), ws_kind_name(kind).to_owned());
        // One critical section: a new stream may have replaced this key between
        // two separate locks. Only remove it if it is still this incarnation.
        let mut media = self.ws_media.lock().unwrap();
        let matches = media.get(&key).is_some_and(|entry| {
            entry.session_generation == session_generation && entry.epoch == epoch
        });
        if matches {
            // Keep the ws_media lock while removing the cancel sender: a new
            // stream cannot be inserted for this key until both are removed,
            // so a stale finish can never delete a newer stream's sender.
            media.remove(&key);
            self.ws_media_cancel.lock().unwrap().remove(&key);
        }
        drop(media);
        self.update_video_grace();
    }

    /// Cancel WS streams by predicate. Returns the number signalled.
    fn cancel_ws_media_by(&self, reason: &str, predicate: impl Fn(&WsMedia) -> bool) -> usize {
        let keys: Vec<(String, String)> = {
            let media = self.ws_media.lock().unwrap();
            media
                .values()
                .filter(|entry| predicate(entry))
                .map(|entry| {
                    (
                        entry.device_id.clone(),
                        ws_kind_name(&entry.kind).to_owned(),
                    )
                })
                .collect()
        };
        let mut cancel = self.ws_media_cancel.lock().unwrap();
        let mut count = 0;
        for key in keys {
            if let Some(sender) = cancel.remove(&key) {
                let _ = sender.send(reason.to_owned());
                count += 1;
            }
        }
        count
    }

    /// Cancel only the video streams of one device, leaving audio/mic intact.
    pub fn cancel_ws_media_video_device(&self, device_id: &str, reason: &str) -> usize {
        self.cancel_ws_media_by(reason, |entry| {
            entry.device_id == device_id && matches!(entry.kind, MediaTicketKind::Video { .. })
        })
    }

    /// Cancel only the mic streams of one device, leaving audio/video intact.
    pub fn cancel_ws_media_mic_device(&self, device_id: &str, reason: &str) -> usize {
        self.cancel_ws_media_by(reason, |entry| {
            entry.device_id == device_id && matches!(entry.kind, MediaTicketKind::Mic { .. })
        })
    }

    pub fn cancel_ws_media_device(&self, device_id: &str, reason: &str) -> usize {
        let keys: Vec<(String, String)> = {
            let media = self.ws_media.lock().unwrap();
            media
                .values()
                .filter(|entry| entry.device_id == device_id)
                .map(|entry| {
                    (
                        entry.device_id.clone(),
                        ws_kind_name(&entry.kind).to_owned(),
                    )
                })
                .collect()
        };
        let mut cancel = self.ws_media_cancel.lock().unwrap();
        let mut count = 0;
        for key in keys {
            if let Some(sender) = cancel.remove(&key) {
                let _ = sender.send(reason.to_owned());
                count += 1;
            }
        }
        count
    }

    pub fn cancel_ws_media_video(&self, reason: &str) -> usize {
        self.cancel_ws_media_by(reason, |entry| {
            matches!(entry.kind, MediaTicketKind::Video { .. })
        })
    }

    pub fn cancel_ws_media_all(&self, reason: &str) -> usize {
        let senders: Vec<_> = std::mem::take(&mut *self.ws_media_cancel.lock().unwrap())
            .into_values()
            .collect();
        let count = senders.len();
        for sender in senders {
            let _ = sender.send(reason.to_owned());
        }
        count
    }

    /// True while any RTC video session or WS video fallback stream is live.
    /// Shared by `rtc_config_json` and the idle-stop supervisor so they cannot
    /// disagree about whether a viewer is present.
    pub fn video_active(&self) -> bool {
        let rtc = self.rtc.lock().unwrap();
        let ws = self.ws_media.lock().unwrap();
        Self::video_active_with(&rtc, &ws)
    }

    fn video_active_with(
        rtc: &HashMap<String, ActiveRtc>,
        ws: &HashMap<(String, String), WsMedia>,
    ) -> bool {
        rtc.values().any(|entry| entry.has_video)
            || ws
                .values()
                .any(|entry| matches!(entry.kind, MediaTicketKind::Video { .. }))
    }

    /// Re-derive the idle-stop grace deadline from live state.
    ///
    /// Invariant: grace is armed iff `backend.status().enabled && !video_active()`.
    /// An existing deadline is never extended by subsequent no-viewer updates,
    /// so a brief stream cannot keep the capture alive indefinitely.
    pub fn update_video_grace(&self) {
        let enabled = self
            .video_backend()
            .is_some_and(|backend| backend.status().enabled);
        let active = self.video_active();
        let period = *self.video_grace_period.lock().unwrap();
        let mut grace = self.video_grace.lock().unwrap();
        if enabled && !active {
            if grace.is_none() {
                *grace = Some(Instant::now() + period);
            }
        } else {
            *grace = None;
        }
    }

    pub fn video_grace_deadline(&self) -> Option<Instant> {
        *self.video_grace.lock().unwrap()
    }

    pub fn cancel_video_grace(&self) {
        *self.video_grace.lock().unwrap() = None;
    }

    /// Override the idle grace period (tests only).
    pub fn set_video_grace_period(&self, period: Duration) {
        *self.video_grace_period.lock().unwrap() = period;
        self.update_video_grace();
    }

    /// Ensure the video backend is enabled for a phone-initiated stream.
    /// Returns `false` only when sharing was requested but could not start.
    /// Shared by the RTC offer and the WS video ticket paths so the passive
    /// permission request cannot drift between transports.
    pub fn ensure_video_sharing(&self, device: &crate::devices::Device) -> bool {
        let Some(backend) = self.video_backend() else {
            return false;
        };
        if !backend.status().enabled {
            self.audit(
                "rtc_share_requested",
                Some(device),
                serde_json::json!({ "scope": "video" }),
            );
            backend.set_enabled(true);
            if !backend.status().enabled {
                self.update_video_grace();
                return false;
            }
            self.broadcast_rtc_config();
        }
        self.update_video_grace();
        true
    }

    /// Snapshot of the RTC capability/status sent as `config {key: "rtc"}`.
    pub fn rtc_config_json(&self) -> serde_json::Value {
        let status = self.video_status();
        let rtc = self.rtc.lock().unwrap();
        let ws = self.ws_media.lock().unwrap();
        let ws_video = ws
            .values()
            .filter(|entry| matches!(entry.kind, MediaTicketKind::Video { .. }))
            .last();
        let ws_mic = ws
            .values()
            .filter(|entry| matches!(entry.kind, MediaTicketKind::Mic { .. }))
            .last();
        let video_active = Self::video_active_with(&rtc, &ws);
        let mic_active = rtc.values().any(|entry| entry.has_mic) || ws_mic.is_some();
        let audio_active = rtc.values().any(|entry| entry.has_audio);
        // `active` must reflect any live media session, including a WS-only
        // microphone stream with no video or RTC peer connection.
        let any_active = video_active || mic_active || audio_active;
        let latest_video = rtc
            .iter()
            .filter(|(_, entry)| entry.has_video)
            .last()
            .or_else(|| rtc.iter().last());
        let (active_flag, viewer, metrics) = match latest_video {
            Some((device_id, entry)) => (
                true,
                self.devices.find_by_id(device_id).map(|device| device.name),
                Some(entry.metrics.clone()),
            ),
            None => match ws_video {
                Some(entry) => (
                    true,
                    self.devices
                        .find_by_id(&entry.device_id)
                        .map(|device| device.name),
                    Some(entry.metrics.clone()),
                ),
                None => (false, None, None),
            },
        };
        let audio_available = cfg!(feature = "audio") && self.audio_factory().is_some();
        let mic_available = self.mic_available();
        let cursor_available = self
            .video_backend()
            .map(|backend| backend.cursor().is_some())
            .unwrap_or(false);
        serde_json::json!({
            "available": status.available,
            "video": status.available,
            "audio": audio_available,
            "mic": mic_available,
            "ws_media": true,
            "cursor": cursor_available,
            "codecs": ["h264", "opus"],
            "sharing": status.enabled,
            "capturing": status.capturing,
            "active": active_flag || any_active,
            "video_active": video_active,
            "mic_active": mic_active,
            "viewers": rtc.len() + ws.values().filter(|e| matches!(e.kind, MediaTicketKind::Video { .. })).count(),
            "viewer": viewer,
            "width": status.width,
            "height": status.height,
            "max_width": status.max_width,
            "max_height": status.max_height,
            "fps": status.fps,
            "bitrate_kbps": status.bitrate_kbps,
            "detail": status.detail,
            "connected": metrics.as_ref().map(|m| m.connected.load(Ordering::Relaxed)).unwrap_or(false),
            "frames_sent": metrics.as_ref().map(|m| m.frames_sent.load(Ordering::Relaxed)).unwrap_or(0),
            "bytes_sent": metrics.as_ref().map(|m| m.bytes_sent.load(Ordering::Relaxed)).unwrap_or(0),
            "mic_packets_received": metrics.as_ref().map(|m| m.mic_packets_received.load(Ordering::Relaxed)).unwrap_or(0)
                + ws_mic.map(|m| m.metrics.mic_packets_received.load(Ordering::Relaxed)).unwrap_or(0),
            "mic_bytes_received": metrics.as_ref().map(|m| m.mic_bytes_received.load(Ordering::Relaxed)).unwrap_or(0)
                + ws_mic.map(|m| m.metrics.mic_bytes_received.load(Ordering::Relaxed)).unwrap_or(0),
        })
    }

    /// Push the current `rtc` status config to every live control session.
    pub fn broadcast_rtc_config(&self) {
        let config = ControlMessage::Config(palmpad_core::Config {
            key: "rtc".into(),
            value: self.rtc_config_json(),
        });
        self.broadcast(config);
    }

    /// Install the local speech-to-text engine.
    pub fn configure_asr(&self, engine: Arc<dyn AsrEngine>) {
        *self.asr.lock().unwrap() = Some(engine);
    }

    pub fn asr_engine(&self) -> Option<Arc<dyn AsrEngine>> {
        self.asr.lock().unwrap().clone()
    }

    /// Whether the host can currently transcribe, and why not when it cannot.
    pub fn asr_status(&self) -> AsrStatus {
        match self.asr_engine() {
            Some(engine) => engine.status(),
            None => AsrStatus {
                available: false,
                detail: Some("电脑端未配置本地语音识别".into()),
            },
        }
    }

    /// Start buffering a new utterance, replacing any capture or job the
    /// device still had in flight.
    pub fn begin_asr_capture(
        &self,
        device_id: &str,
        generation: u64,
        id: &str,
    ) -> Result<(), AsrError> {
        if !self.session_current(device_id, generation) {
            return Err(AsrError::new(
                "not_ready",
                "控制会话已失效，请重新连接后再试",
            ));
        }
        self.cancel_asr(device_id, None, "replaced");
        let mut captures = self.asr_captures.lock().unwrap();
        captures.insert(
            device_id.to_owned(),
            AsrCapture {
                id: id.to_owned(),
                generation,
                pcm: Vec::new(),
            },
        );
        Ok(())
    }

    /// Append PCM bytes to the device's active capture, enforcing the
    /// utterance length cap.
    pub fn append_asr_chunk(
        &self,
        device_id: &str,
        generation: u64,
        id: &str,
        data: &[u8],
    ) -> Result<(), AsrError> {
        if !self.session_current(device_id, generation) {
            return Err(AsrError::new(
                "not_ready",
                "控制会话已失效，请重新连接后再试",
            ));
        }
        let too_long = {
            let mut captures = self.asr_captures.lock().unwrap();
            let Some(capture) = captures.get_mut(device_id) else {
                return Err(AsrError::new(
                    "invalid_state",
                    "没有进行中的录音，请重新开始",
                ));
            };
            if capture.id != id || capture.generation != generation {
                return Err(AsrError::new("invalid_state", "录音会话不匹配，请重新开始"));
            }
            if capture.pcm.len().saturating_add(data.len()) > MAX_ASR_PCM_BYTES {
                captures.remove(device_id);
                true
            } else {
                capture.pcm.extend_from_slice(data);
                false
            }
        };
        if too_long {
            return Err(AsrError::new(
                "too_long",
                format!("单次语音最长 {} 秒，已自动结束", MAX_ASR_AUDIO_MS / 1000),
            ));
        }
        Ok(())
    }

    /// Finish the capture and hand its PCM to the transcription job. Empty or
    /// too-short recordings are rejected before the engine is involved.
    pub fn finish_asr_capture(
        &self,
        device_id: &str,
        generation: u64,
        id: &str,
    ) -> Result<Vec<u8>, AsrError> {
        if !self.session_current(device_id, generation) {
            return Err(AsrError::new(
                "not_ready",
                "控制会话已失效，请重新连接后再试",
            ));
        }
        let capture = {
            let mut captures = self.asr_captures.lock().unwrap();
            if captures
                .get(device_id)
                .is_some_and(|capture| capture.id == id && capture.generation == generation)
            {
                captures.remove(device_id)
            } else {
                None
            }
        };
        let Some(mut capture) = capture else {
            return Err(AsrError::new(
                "invalid_state",
                "没有进行中的录音，请重新开始",
            ));
        };
        if capture.pcm.len() % 2 == 1 {
            capture.pcm.pop();
        }
        if capture.pcm.len() < MIN_ASR_PCM_BYTES {
            return Err(AsrError::new("empty_audio", "录音太短或没有声音，请重试"));
        }
        Ok(capture.pcm)
    }

    /// Register a running transcription job and get the channel that cancels
    /// it. Returns `None` when the control session is stale.
    pub fn begin_asr_job(
        &self,
        device_id: &str,
        generation: u64,
        id: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<()>> {
        if !self.session_current(device_id, generation) {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let previous = {
            let mut jobs = self.asr_jobs.lock().unwrap();
            jobs.insert(
                device_id.to_owned(),
                AsrJob {
                    id: id.to_owned(),
                    cancel: Some(tx),
                },
            )
        };
        if let Some(mut previous) = previous {
            if let Some(engine) = self.asr_engine() {
                engine.cancel(&previous.id);
            }
            if let Some(tx) = previous.cancel.take() {
                let _ = tx.send(());
            }
        }
        Some(rx)
    }

    /// Remove the job entry only when it still belongs to `id`.
    pub fn finish_asr_job(&self, device_id: &str, id: &str) {
        let mut jobs = self.asr_jobs.lock().unwrap();
        if jobs.get(device_id).is_some_and(|job| job.id == id) {
            jobs.remove(device_id);
        }
    }

    /// Drop a device's capture and/or cancel its transcription job. `id`
    /// limits the action to one request; `None` cancels whatever is active.
    /// Returns whether anything was actually cancelled.
    pub fn cancel_asr(&self, device_id: &str, id: Option<&str>, reason: &str) -> bool {
        let capture_removed = {
            let mut captures = self.asr_captures.lock().unwrap();
            if captures
                .get(device_id)
                .is_some_and(|capture| id.is_none_or(|want| want == capture.id))
            {
                captures.remove(device_id);
                true
            } else {
                false
            }
        };
        let cancelled_job = {
            let mut jobs = self.asr_jobs.lock().unwrap();
            if jobs
                .get(device_id)
                .is_some_and(|job| id.is_none_or(|want| want == job.id))
            {
                jobs.remove(device_id)
            } else {
                None
            }
        };
        let job_cancelled = cancelled_job.is_some();
        if let Some(mut job) = cancelled_job {
            if let Some(engine) = self.asr_engine() {
                engine.cancel(&job.id);
            }
            if let Some(tx) = job.cancel.take() {
                let _ = tx.send(());
            }
        }
        let changed = capture_removed || job_cancelled;
        if changed {
            let device = self.devices.find_by_id(device_id);
            self.audit(
                "asr_cancel",
                device.as_ref(),
                serde_json::json!({
                    "reason": reason,
                    "phase": if job_cancelled { "transcribing" } else { "recording" },
                }),
            );
        }
        changed
    }

    pub fn result_for(&self, device_id: &str, id: &str) -> Option<TextResult> {
        self.committed
            .lock()
            .unwrap()
            .get(&(device_id.to_owned(), id.to_owned()))
            .cloned()
    }

    pub fn remember_result(&self, device_id: &str, id: &str, result: TextResult) {
        let mut results = self.committed.lock().unwrap();
        if results.len() >= MAX_REMEMBERED_RESULTS {
            results.clear();
        }
        results.insert((device_id.to_owned(), id.to_owned()), result);
    }

    /// Claim a commit id for execution. False means another frame is already
    /// inserting with this id.
    pub fn begin_commit(&self, device_id: &str, id: &str) -> bool {
        self.committing
            .lock()
            .unwrap()
            .insert((device_id.to_owned(), id.to_owned()))
    }

    pub fn end_commit(&self, device_id: &str, id: &str) {
        self.committing
            .lock()
            .unwrap()
            .remove(&(device_id.to_owned(), id.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::MemoryDeviceStore;
    use crate::pairing::AutoApprover;
    use crate::text::RecordingTextSink;
    use palmpad_core::{TextStatus, PROTOCOL_VERSION};
    use palmpad_input::UnsupportedBackend;

    fn state() -> Arc<AppState> {
        AppState::new(
            "127.0.0.1",
            12000,
            Arc::new(MemoryDeviceStore::new()),
            Arc::new(UnsupportedBackend),
            Arc::new(RecordingTextSink::new()),
            Arc::new(AutoApprover),
        )
    }

    #[test]
    fn ws_media_tickets_have_independent_epochs() {
        let state = state();
        let device = Device::new("phone", vec![18u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        state.set_scopes(
            &id,
            &[
                "text".into(),
                "pointer".into(),
                "files".into(),
                "audio".into(),
                "video".into(),
                "mic".into(),
                "asr".into(),
                "apps".into(),
                "commands".into(),
            ],
        );
        state.configure_audio(Arc::new(palmpad_media::SyntheticAudioFactory));
        state.configure_video(Arc::new(palmpad_media::video::SyntheticVideoBackend::new(
            Default::default(),
        )));
        let (_rx, generation) = state.register_session(&id, &[3u8; 32]);

        let audio = state.issue_audio_ticket(&id, generation, 48_000).unwrap();
        let video = state
            .issue_video_ticket(&id, generation, None)
            .unwrap()
            .ticket;
        let audio_redeemed = state.redeem_media_ticket(&audio).unwrap();
        let video_redeemed = state.redeem_media_ticket(&video).unwrap();
        assert_eq!(audio_redeemed.epoch, 2);
        assert_eq!(video_redeemed.epoch, 2);

        // A second audio ticket must not retire the video stream, and vice
        // versa: epochs are tracked per kind.
        let audio2 = state.issue_audio_ticket(&id, generation, 48_000).unwrap();
        assert!(!state.media_lease_current_kind(
            &id,
            generation,
            &MediaTicketKind::Audio { bitrate: 0 },
            2,
        ));
        assert!(state.media_lease_current_kind(
            &id,
            generation,
            &MediaTicketKind::Video {
                max_fps: 30,
                max_width: 1280,
                max_height: 720,
                bitrate_kbps: 8000,
            },
            2,
        ));
        assert_eq!(state.redeem_media_ticket(&audio2).unwrap().epoch, 3);
    }

    #[test]
    fn ws_media_activity_is_reflected_in_rtc_config() {
        let state = state();
        let device = Device::new("phone", vec![18u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        let (_rx, generation) = state.register_session(&id, &[3u8; 32]);
        let kind = MediaTicketKind::Video {
            max_fps: 30,
            max_width: 1280,
            max_height: 720,
            bitrate_kbps: 8000,
        };
        let config = state.rtc_config_json();
        assert_eq!(config["ws_media"], serde_json::json!(true));
        assert_eq!(config["video_active"], serde_json::json!(false));

        let (cancel, metrics) = state.begin_ws_media(&id, kind.clone(), generation, 1);
        metrics.frames_sent.store(7, Ordering::Relaxed);
        let config = state.rtc_config_json();
        assert_eq!(config["video_active"], serde_json::json!(true));
        assert_eq!(config["active"], serde_json::json!(true));
        assert_eq!(config["viewers"], serde_json::json!(1));
        assert_eq!(config["frames_sent"], serde_json::json!(7));

        state.finish_ws_media(&id, &kind, generation, 1);
        let config = state.rtc_config_json();
        assert_eq!(config["video_active"], serde_json::json!(false));
        assert_eq!(config["viewers"], serde_json::json!(0));
        drop(cancel);
    }

    #[test]
    fn input_warning_explains_the_wayland_fallback() {
        assert!(input_warning_for("linux-uinput", true).is_none());
        assert!(input_warning_for("linux-x11", false).is_none());
        assert!(input_warning_for("linux-x11", true)
            .unwrap()
            .contains("uinput"));
        assert!(input_warning_for("linux-none", true).is_some());
        assert!(input_warning_for("unsupported", true).is_none());
    }

    #[test]
    fn pairing_token_is_single_use() {
        let state = state();
        let info = state.rotate_pairing_token();
        // Checking is repeatable; only burn consumes it.
        assert!(state.check_pairing_token(&info.token));
        assert!(state.check_pairing_token(&info.token));
        assert!(state.burn_pairing_token(&info.token));
        assert!(!state.check_pairing_token(&info.token));
        assert!(!state.burn_pairing_token(&info.token));
        assert_eq!(
            info.uri.split("v=").nth(1).unwrap().chars().next(),
            Some('1')
        );
        assert_eq!(PROTOCOL_VERSION, 6);
        let pong = || ControlMessage::Pong(palmpad_core::Pong { t: 1 });
        assert!(!state.push_to_device("missing", pong()));
    }

    #[test]
    fn stale_session_drop_keeps_the_newer_one() {
        let state = state();
        let device = Device::new("phone", vec![17u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        let (mut old_rx, old_generation) = state.register_session(&id, &[1u8; 32]);
        let (mut new_rx, new_generation) = state.register_session(&id, &[2u8; 32]);
        assert_ne!(old_generation, new_generation);

        // The replaced session is told why it lost the lane.
        match old_rx.try_recv() {
            Ok(ControlMessage::Error(error)) => assert_eq!(error.code, "superseded"),
            other => panic!("replaced session must be told it was superseded: {other:?}"),
        }

        // The old socket closes after the new one registered.
        assert!(!state.unregister_session(&id, old_generation));
        state.push_to_device(&id, ControlMessage::Pong(palmpad_core::Pong { t: 7 }));
        match new_rx.try_recv() {
            Ok(ControlMessage::Pong(pong)) => assert_eq!(pong.t, 7),
            other => panic!("new session must survive: {other:?}"),
        }
        assert!(state.unregister_session(&id, new_generation));
        assert!(!state.push_to_device(&id, ControlMessage::Pong(palmpad_core::Pong { t: 8 })));
    }

    #[test]
    fn audio_ticket_is_a_lease_on_the_current_session() {
        let state = state();
        let device = Device::new("phone", vec![18u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        state.configure_audio(Arc::new(palmpad_media::SyntheticAudioFactory));

        let (_rx, generation) = state.register_session(&id, &[3u8; 32]);
        // A stale generation cannot mint a ticket.
        assert!(state
            .issue_audio_ticket(&id, generation.wrapping_add(1), 48_000)
            .is_none());

        let first = state.issue_audio_ticket(&id, generation, 48_000).unwrap();
        let redeemed = state.redeem_media_ticket(&first).unwrap();
        assert_eq!(redeemed.epoch, 2);
        assert!(state.media_lease_current(&id, generation, 2));

        // A newer ticket bumps the lease; the old stream is no longer valid.
        let second = state.issue_audio_ticket(&id, generation, 48_000).unwrap();
        assert!(!state.media_lease_current(&id, generation, 2));
        assert!(state.media_lease_current(&id, generation, 3));
        let redeemed = state.redeem_media_ticket(&second).unwrap();
        assert_eq!(redeemed.epoch, 3);

        // Removing the control session invalidates the lease and any new ticket.
        assert!(state.unregister_session(&id, generation));
        assert!(!state.media_lease_current(&id, generation, 3));
        assert!(state.issue_audio_ticket(&id, generation, 48_000).is_none());
    }

    #[test]
    fn control_accepts_multiple_devices_until_desktop_reclaims() {
        let state = state();
        let a = Device::new("a", vec![1u8; 32]);
        let b = Device::new("b", vec![2u8; 32]);
        let aid = a.id.clone();
        let bid = b.id.clone();
        state.devices.insert(a);
        state.devices.insert(b);
        let (_, ga) = state.register_session(&aid, &[1u8; 32]);
        let (_, gb) = state.register_session(&bid, &[2u8; 32]);
        // Every current session can control; the owner label follows the
        // latest sender for display without excluding the other device.
        assert!(state.claim_control(&aid, ga));
        assert!(state.claim_control(&aid, ga));
        assert!(state.claim_control(&bid, gb));
        assert_eq!(state.control_state().device_id(), Some(bid.as_str()));
        assert!(state.claim_control(&aid, ga));
        assert_eq!(state.control_state().device_id(), Some(aid.as_str()));
        // Desktop reclaim is the only global gate; any phone may take back.
        state.reclaim_control_for_desktop();
        assert!(!state.claim_control(&aid, ga));
        assert!(!state.claim_control(&bid, gb));
        state.take_control(&bid);
        assert!(state.claim_control(&aid, ga));
        assert!(state.claim_control(&bid, gb));
        // A stale session cannot claim or steal control.
        assert!(!state.claim_control(&aid, ga.wrapping_add(1)));
        // Only the latest owner label is cleared when that device releases.
        assert_eq!(state.control_state().device_id(), Some(bid.as_str()));
        state.release_control(&aid);
        assert_eq!(state.control_state().device_id(), Some(bid.as_str()));
        state.release_control(&bid);
        assert_eq!(state.control_state(), ControlOwner::Free);
        assert!(state.claim_control(&aid, ga));
    }

    #[test]
    fn desktop_reclaim_ignores_phone_input_until_taken_back() {
        use palmpad_core::ControlMessage;
        let state = state();
        let phone = Device::new("phone", vec![7u8; 32]);
        let id = phone.id.clone();
        state.devices.insert(phone);
        let (mut pushed, generation) = state.register_session(&id, &[7u8; 32]);
        assert!(state.claim_control(&id, generation));
        state.reclaim_control_for_desktop();
        assert_eq!(state.control_state(), ControlOwner::Desktop);
        assert!(!state.claim_control(&id, generation));
        // The desktop's reclaim is announced to the phone as a config push.
        let config = pushed.try_recv().expect("control config pushed");
        match config {
            ControlMessage::Config(config) => {
                assert_eq!(config.key, "control");
                assert_eq!(config.value["owner"], "desktop");
            }
            other => panic!("expected control config, got {other:?}"),
        }
        // Taking back restores phone control.
        state.take_control(&id);
        assert!(state.claim_control(&id, generation));
    }

    #[test]
    fn control_owner_display_covers_desktop_device_and_idle() {
        let state = state();
        assert_eq!(state.control_owner_display(), "空闲");
        let phone = Device::new("phone", vec![4u8; 32]);
        let id = phone.id.clone();
        state.devices.insert(phone);
        let (_pushed, generation) = state.register_session(&id, &[4u8; 32]);
        state.take_control(&id);
        assert_eq!(state.control_owner_display(), "phone");
        state.reclaim_control_for_desktop();
        assert_eq!(state.control_owner_display(), "桌面端");
        state.set_control_free();
        assert_eq!(state.control_owner_display(), "空闲");
        let _ = generation;
    }

    #[test]
    fn take_control_broadcasts_the_new_owner_to_other_sessions() {
        use palmpad_core::ControlMessage;
        let state = state();
        let a = Device::new("a", vec![1u8; 32]);
        let b = Device::new("b", vec![2u8; 32]);
        let aid = a.id.clone();
        let bid = b.id.clone();
        state.devices.insert(a);
        state.devices.insert(b);
        let (mut pushed_a, ga) = state.register_session(&aid, &[1u8; 32]);
        let (mut pushed_b, gb) = state.register_session(&bid, &[2u8; 32]);
        state.take_control(&bid);
        state.broadcast_control_config_except(Some(&bid));
        // B (the requester) gets no structured echo; A does.
        assert!(pushed_b.try_recv().is_err());
        assert!(state.session_current(&aid, ga) && state.session_current(&bid, gb));
        let config = pushed_a
            .try_recv()
            .expect("other session told about the new owner");
        match config {
            ControlMessage::Config(config) => {
                assert_eq!(config.key, "control");
                assert_eq!(config.value["owner"], "device");
                assert_eq!(config.value["id"], bid);
            }
            other => panic!("expected control config, got {other:?}"),
        }
    }

    #[test]
    fn revoke_marks_the_device_and_active_sessions() {
        let state = state();
        let device = Device::new("phone", vec![6u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        assert!(!state.is_revoked(&id));
        assert!(state.revoke_device(&id));
        assert!(state.is_revoked(&id));
        assert!(state.devices.find_by_id(&id).unwrap().revoked);
        assert!(!state.revoke_device("missing"));
    }

    #[test]
    fn scopes_can_be_replaced() {
        let state = state();
        let device = Device::new("phone", vec![7u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        let updated = state
            .set_scopes(&id, &["text".into(), "audio".into()])
            .unwrap();
        assert_eq!(updated.scopes, vec!["text", "audio"]);
        assert!(state.set_scopes("missing", &[]).is_none());
    }

    #[test]
    fn results_are_remembered_by_id() {
        let state = state();
        let result = TextResult {
            id: "id-1".into(),
            status: TextStatus::Inserted,
            detail: None,
            app: None,
            entry_id: None,
            at: None,
        };
        state.remember_result("device-1", "id-1", result.clone());
        assert_eq!(state.result_for("device-1", "id-1"), Some(result));
        assert_eq!(state.result_for("device-1", "missing"), None);
        // Results are scoped per device: one phone cannot replay another
        // phone's committed draft ids.
        assert_eq!(state.result_for("device-2", "id-1"), None);
    }

    #[test]
    fn video_grace_is_armed_only_when_enabled_without_a_viewer() {
        use palmpad_media::video::{SyntheticVideoBackend, VideoConfig};
        let state = state();
        let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig::default()));
        state.configure_video(backend.clone());

        assert!(state.video_grace_deadline().is_none());
        backend.set_enabled(true);
        state.update_video_grace();
        let deadline = state.video_grace_deadline().expect("grace should be armed");

        // Repeated no-viewer updates must not extend the deadline.
        std::thread::sleep(Duration::from_millis(20));
        state.update_video_grace();
        assert_eq!(state.video_grace_deadline(), Some(deadline));

        let (_, generation) = state.register_session("phone", &[7u8; 32]);
        let (cancel, _rx) = tokio::sync::oneshot::channel();
        assert!(state.begin_rtc(
            "phone",
            generation,
            1,
            true,
            false,
            false,
            cancel,
            Default::default(),
        ));
        assert!(state.video_grace_deadline().is_none());

        state.finish_rtc("phone", 1);
        assert!(state.video_grace_deadline().is_some());

        state.update_video_grace();
        backend.set_enabled(false);
        crate::rtc::on_sharing_changed(&state, false);
        assert!(state.video_grace_deadline().is_none());
    }

    #[test]
    fn ws_video_stream_arms_and_clears_video_grace() {
        use palmpad_media::video::{SyntheticVideoBackend, VideoConfig};
        let state = state();
        let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig::default()));
        state.configure_video(backend.clone());
        backend.set_enabled(true);
        state.update_video_grace();
        assert!(state.video_grace_deadline().is_some());

        let (_, generation) = state.register_session("phone", &[7u8; 32]);
        let kind = MediaTicketKind::Video {
            max_fps: 20,
            max_width: 320,
            max_height: 240,
            bitrate_kbps: 500,
        };
        state.begin_ws_media("phone", kind.clone(), generation, 1);
        assert!(state.video_active());
        assert!(state.video_grace_deadline().is_none());

        state.finish_ws_media("phone", &kind, generation, 1);
        assert!(!state.video_active());
        assert!(state.video_grace_deadline().is_some());
    }
}
