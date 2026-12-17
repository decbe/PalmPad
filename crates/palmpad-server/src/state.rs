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

/// What a redeemed media ticket authorizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaTicketKind {
    /// System audio only: the ticket carries no source choice.
    Audio { bitrate: u32 },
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
    /// Bumped on every ticket for the device, so a newer ticket supersedes an
    /// older media stream even within the same control session.
    pub audio_epoch: u64,
}

struct MediaTicket {
    device_id: String,
    handshake_hash: Vec<u8>,
    kind: MediaTicketKind,
    expires_at: Instant,
    session_generation: u64,
    audio_epoch: u64,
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

struct SessionEntry {
    push: tokio::sync::mpsc::UnboundedSender<ControlMessage>,
    handshake_hash: Vec<u8>,
    /// Distinguishes two sessions from the same device. A stale session's drop
    /// must not unregister the newer one that replaced it.
    generation: u64,
    /// Bumped on every new ticket and inherited (plus one) by a replacement
    /// session. Together with `generation` it forms the media lease: a stream
    /// is only allowed to run while this entry still matches its ticket.
    audio_epoch: u64,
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

/// Warning text for an input backend name and session type. Extracted from
/// `AppState::input_warning` so the Wayland fallback rules can be tested.
fn input_warning_for(name: &str, wayland: bool) -> Option<String> {
    if name == "unsupported" {
        return None;
    }
    if name == "linux-none" {
        return Some("输入注入不可用：没有可用的 X11 或 uinput 后端".into());
    }
    if wayland && name != "linux-uinput" {
        return Some(
            "Wayland 会话正在使用 X11 注入，只有 XWayland 窗口能收到输入；\
             原生 Wayland 窗口需要 /dev/uinput 权限（见 docs/linux-input.md）"
                .into(),
        );
    }
    None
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
    /// One device at a time owns pointer/keyboard control.
    control: Mutex<Option<String>>,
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
            control: Mutex::new(None),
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

    /// Validate and burn the one-time token used by a first pairing.
    pub fn verify_pairing_token(&self, candidate: &str) -> bool {
        let mut guard = self.pairing.lock().unwrap();
        match guard.as_mut() {
            Some(token) => token.verify_and_burn(candidate),
            None => false,
        }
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

    /// Acquire the control lease when it is free or already ours.
    pub fn claim_control(&self, device_id: &str) -> bool {
        let mut owner = self.control.lock().unwrap();
        match owner.as_deref() {
            None => {
                *owner = Some(device_id.to_owned());
                true
            }
            Some(current) => current == device_id,
        }
    }

    /// Force the lease to `device_id` (an explicit user takeover).
    pub fn take_control(&self, device_id: &str) {
        *self.control.lock().unwrap() = Some(device_id.to_owned());
    }

    pub fn release_control(&self, device_id: &str) {
        let mut owner = self.control.lock().unwrap();
        if owner.as_deref() == Some(device_id) {
            *owner = None;
        }
    }

    pub fn control_owner(&self) -> Option<String> {
        self.control.lock().unwrap().clone()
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
            },
        );
        drop(sessions);
        // A replacement control session retires the old media planes.
        self.cancel_rtc(device_id, "superseded");
        self.cancel_asr(device_id, None, "superseded");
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
        {
            let sessions = self.sessions.lock().unwrap();
            let entry = sessions.get(&ticket.device_id)?;
            if entry.generation != ticket.session_generation
                || entry.audio_epoch != ticket.audio_epoch
            {
                return None;
            }
        }
        let device = self.devices.find_by_id(&ticket.device_id)?;
        if device.revoked || !device.has_scope("audio") || self.is_revoked(&device.id) {
            return None;
        }
        Some(RedeemedMedia {
            device,
            handshake_hash: ticket.handshake_hash,
            kind: ticket.kind,
            format: AudioFormat::VOICE,
            session_generation: ticket.session_generation,
            audio_epoch: ticket.audio_epoch,
        })
    }

    /// Whether a media stream still belongs to the current control session and
    /// has not been superseded by a newer audio ticket.
    pub fn media_lease_current(
        &self,
        device_id: &str,
        session_generation: u64,
        audio_epoch: u64,
    ) -> bool {
        self.media_lease(device_id, session_generation, audio_epoch) == MediaLease::Current
    }

    /// The lease state, with enough detail for the stop audit reason.
    pub fn media_lease(
        &self,
        device_id: &str,
        session_generation: u64,
        audio_epoch: u64,
    ) -> MediaLease {
        let sessions = self.sessions.lock().unwrap();
        let Some(entry) = sessions.get(device_id) else {
            return MediaLease::ControlClosed;
        };
        if entry.generation != session_generation || entry.audio_epoch != audio_epoch {
            return MediaLease::Superseded;
        }
        MediaLease::Current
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
        let (handshake_hash, session_generation, audio_epoch) = {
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
        tickets
            .retain(|_, ticket| ticket.expires_at > now && ticket.device_id.as_str() != device_id);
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
                audio_epoch,
            },
        );
        Some(ticket)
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
        let mut rtc = self.rtc.lock().unwrap();
        if rtc
            .get(device_id)
            .is_some_and(|entry| entry.rtc_id == rtc_id)
        {
            rtc.remove(device_id);
        }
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

    /// Snapshot of the RTC capability/status sent as `config {key: "rtc"}`.
    pub fn rtc_config_json(&self) -> serde_json::Value {
        let status = self.video_status();
        let rtc = self.rtc.lock().unwrap();
        let video_active = rtc.values().any(|entry| entry.has_video);
        let mic_active = rtc.values().any(|entry| entry.has_mic);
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
            None => (false, None, None),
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
            "cursor": cursor_available,
            "codecs": ["h264", "opus"],
            "sharing": status.enabled,
            "capturing": status.capturing,
            "active": active_flag,
            "video_active": video_active,
            "mic_active": mic_active,
            "viewers": rtc.len(),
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
            "mic_packets_received": metrics.as_ref().map(|m| m.mic_packets_received.load(Ordering::Relaxed)).unwrap_or(0),
            "mic_bytes_received": metrics.as_ref().map(|m| m.mic_bytes_received.load(Ordering::Relaxed)).unwrap_or(0),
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
        assert!(state.verify_pairing_token(&info.token));
        assert!(!state.verify_pairing_token(&info.token));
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
        assert_eq!(redeemed.audio_epoch, 2);
        assert!(state.media_lease_current(&id, generation, 2));

        // A newer ticket bumps the lease; the old stream is no longer valid.
        let second = state.issue_audio_ticket(&id, generation, 48_000).unwrap();
        assert!(!state.media_lease_current(&id, generation, 2));
        assert!(state.media_lease_current(&id, generation, 3));
        let redeemed = state.redeem_media_ticket(&second).unwrap();
        assert_eq!(redeemed.audio_epoch, 3);

        // Removing the control session invalidates the lease and any new ticket.
        assert!(state.unregister_session(&id, generation));
        assert!(!state.media_lease_current(&id, generation, 3));
        assert!(state.issue_audio_ticket(&id, generation, 48_000).is_none());
    }

    #[test]
    fn control_lease_is_exclusive_until_takeover() {
        let state = state();
        assert!(state.claim_control("a"));
        assert!(state.claim_control("a"));
        assert!(!state.claim_control("b"));
        state.take_control("b");
        assert!(!state.claim_control("a"));
        assert_eq!(state.control_owner().as_deref(), Some("b"));
        state.release_control("a");
        assert_eq!(state.control_owner().as_deref(), Some("b"));
        state.release_control("b");
        assert!(state.claim_control("a"));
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
}
