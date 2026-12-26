//! Control-plane message schema.
//!
//! Every message is a MessagePack map with a `type` discriminator. Binary
//! payloads use MessagePack `bin` (via `serde_bytes`) so chunks never pay the
//! base64 tax. The enum is internally tagged, which keeps the wire shape flat:
//!
//! ```text
//! {"type":"text_commit","id":"...","text":"你好","auto_send":true}
//! ```

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    Phone,
    Desktop,
    Pwa,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Hello {
    pub protocol: u16,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub role: ClientRole,
    pub capabilities: Vec<String>,
}

/// A single Noise handshake message. The protocol layer treats it as opaque.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Auth {
    #[serde(with = "serde_bytes")]
    #[ts(type = "Uint8Array")]
    pub message: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AuthChallenge {
    #[serde(with = "serde_bytes")]
    #[ts(type = "Uint8Array")]
    pub message: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AuthProof {
    #[serde(with = "serde_bytes")]
    #[ts(type = "Uint8Array")]
    pub message: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AuthOk {
    pub device_id: String,
    pub server_time: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Config {
    pub key: String,
    #[ts(type = "unknown")]
    pub value: serde_json::Value,
}

/// One app the PC offers as a phone shortcut. Only the id, the display name and
/// an optional icon travel; the phone cannot name a path or a command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
    /// The application icon as a `data:image/...;base64,...` URI, read from the
    /// host's icon theme. Null when the host cannot resolve one.
    #[serde(default)]
    #[ts(optional)]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AppList {
    pub apps: Vec<AppInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AppActivate {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextPreview {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextCommit {
    pub id: String,
    pub text: String,
    pub auto_send: bool,
    /// Absolute paths of files the phone uploaded for this commit, in order.
    /// The host appends one path per line after `text` and inserts the result
    /// through the normal text pipeline. Empty for a text-only commit and for
    /// older clients that predate the field.
    #[serde(default)]
    pub attachments: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TextStatus {
    Inserted,
    Command,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextResult {
    pub id: String,
    pub status: TextStatus,
    pub detail: Option<String>,
    /// Foreground app the host saw when the text was inserted, when it could
    /// name one. Empty or absent means "unknown".
    #[serde(default)]
    #[ts(optional)]
    pub app: Option<String>,
    /// Row id of the history entry this commit created, if history is on.
    #[serde(default)]
    #[ts(optional)]
    pub entry_id: Option<i64>,
    /// Unix milliseconds of that history entry.
    #[serde(default)]
    #[ts(optional)]
    pub at: Option<u64>,
}

/// One sent-text entry from the host's `history.db`.
///
/// This carries the committed text itself: the host stores it so the phone can
/// read it back, which is the one place where content is persisted on purpose.
/// Access is gated by the `text` scope and the list is bounded by
/// `settings.history_limit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HistoryEntry {
    pub id: i64,
    /// Foreground app name at commit time; empty when unknown (Wayland, a
    /// headless host, or a platform that refused to answer).
    pub app: String,
    /// Focused window title, when the platform exposes it.
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    pub text: String,
    pub status: TextStatus,
    /// Unix milliseconds.
    pub at: u64,
    /// Phone that sent it (paired device name), for the desktop console.
    #[serde(default)]
    #[ts(optional)]
    pub device: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HistoryList {
    pub entries: Vec<HistoryEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Key {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    PrintScreen,
    Comma,
    Period,
    Slash,
    Semicolon,
    Quote,
    LeftBracket,
    RightBracket,
    Backslash,
    Minus,
    Equal,
    Backtick,
}

impl Key {
    /// Canonical lowercase name consumed by the platform input backend.
    pub fn wire_name(self) -> &'static str {
        match self {
            Key::A => "a",
            Key::B => "b",
            Key::C => "c",
            Key::D => "d",
            Key::E => "e",
            Key::F => "f",
            Key::G => "g",
            Key::H => "h",
            Key::I => "i",
            Key::J => "j",
            Key::K => "k",
            Key::L => "l",
            Key::M => "m",
            Key::N => "n",
            Key::O => "o",
            Key::P => "p",
            Key::Q => "q",
            Key::R => "r",
            Key::S => "s",
            Key::T => "t",
            Key::U => "u",
            Key::V => "v",
            Key::W => "w",
            Key::X => "x",
            Key::Y => "y",
            Key::Z => "z",
            Key::Digit0 => "0",
            Key::Digit1 => "1",
            Key::Digit2 => "2",
            Key::Digit3 => "3",
            Key::Digit4 => "4",
            Key::Digit5 => "5",
            Key::Digit6 => "6",
            Key::Digit7 => "7",
            Key::Digit8 => "8",
            Key::Digit9 => "9",
            Key::Enter => "enter",
            Key::Escape => "esc",
            Key::Tab => "tab",
            Key::Space => "space",
            Key::Backspace => "backspace",
            Key::Delete => "delete",
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Home => "home",
            Key::End => "end",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            Key::Insert => "insert",
            Key::F1 => "f1",
            Key::F2 => "f2",
            Key::F3 => "f3",
            Key::F4 => "f4",
            Key::F5 => "f5",
            Key::F6 => "f6",
            Key::F7 => "f7",
            Key::F8 => "f8",
            Key::F9 => "f9",
            Key::F10 => "f10",
            Key::F11 => "f11",
            Key::F12 => "f12",
            Key::VolumeUp => "volumeup",
            Key::VolumeDown => "volumedown",
            Key::VolumeMute => "volumemute",
            Key::PrintScreen => "printscreen",
            Key::Comma => ",",
            Key::Period => ".",
            Key::Slash => "/",
            Key::Semicolon => ";",
            Key::Quote => "'",
            Key::LeftBracket => "[",
            Key::RightBracket => "]",
            Key::Backslash => "\\",
            Key::Minus => "-",
            Key::Equal => "=",
            Key::Backtick => "`",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Press,
    Down,
    Up,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct KeyEvent {
    pub key: Key,
    pub mods: Modifiers,
    pub action: KeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Move,
    Click,
    Double,
    Down,
    Up,
    Wheel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub dx: i16,
    pub dy: i16,
    pub button: Option<MouseButton>,
    /// Vertical wheel steps for `wheel`.
    pub delta: i16,
    /// Horizontal wheel steps for `wheel`; absent on older clients.
    #[serde(default)]
    pub hdelta: i16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileOffer {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub mime: Option<String>,
    pub hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileAccept {
    pub id: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileChunk {
    pub id: String,
    pub offset: u64,
    #[serde(with = "serde_bytes")]
    #[ts(type = "Uint8Array")]
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileAck {
    pub id: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileComplete {
    pub id: String,
    pub hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileResult {
    pub id: String,
    pub status: FileStatus,
    pub path: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileCancel {
    pub id: String,
}

/// One entry in the PC's shared folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub modified: u64,
    /// A subdirectory the phone may list; `size` is 0 for directories.
    #[serde(default)]
    pub dir: bool,
}

/// Ask the PC for the list of downloadable files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileList {
    /// Subdirectory relative to the share root; `None` (or empty) is the root.
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileListResult {
    pub entries: Vec<FileEntry>,
    /// Present when listing failed (the list is then empty).
    pub detail: Option<String>,
}

/// Ask the PC to stream a file from its shared folder. The server answers with
/// `file_offer` (size + BLAKE3), a series of `file_chunk` frames, and finally
/// `file_result`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileFetch {
    pub id: String,
    pub name: String,
    /// Subdirectory relative to the share root; `None` is the root.
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioTicket {
    pub ticket: String,
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
    pub bitrate: u32,
    pub expires_ms: u64,
}

/// Start the PC's system-audio stream. There is no source choice: the host
/// only ever captures the default sink's monitor, never its microphone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioStart {
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
    pub bitrate: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioStop {
    pub stream: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioLevel {
    pub stream: u8,
    pub rms: f32,
}

/// Phone → PC: start or replace the WebSocket H.264 video fallback stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct VideoStart {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub options: Option<RtcOptions>,
}

/// PC → phone: one-shot ticket for `/ws/media?ticket=…` carrying video frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct VideoTicket {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub ticket: String,
    pub expires_ms: u64,
    /// e.g. `avc1.42c028`, derived from the host capture cap.
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub max_width: u32,
    pub max_height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct VideoStop {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
}

/// Phone → PC: ask the encoder for an IDR as soon as possible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct VideoKeyframe {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct VideoError {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub code: String,
    pub message: String,
}

/// Phone → PC: start the WebSocket microphone fallback (48 kHz mono s16le).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicStart {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicTicket {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub ticket: String,
    pub expires_ms: u64,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicStop {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
}

/// Phone → PC: report whether the browser has microphone permission.
/// Values: `granted`, `prompt`, `denied`, `unknown` (unsupported browsers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicPermission {
    pub state: String,
}

/// Phone → PC: the phone is done with the microphone and releases its lease.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicRelease {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
}

/// PC → phone: another device took over the virtual microphone. The phone must
/// stop its `getUserMedia` tracks immediately and show a standby hint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicPreempted {
    pub by_device_id: String,
    pub by_device_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MicError {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub code: String,
    pub message: String,
}

/// Optional request limits for a WebRTC media session. Values are clamped by
/// the host to what its capture/encoder supports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RtcOptions {
    #[serde(default)]
    #[ts(optional)]
    pub max_fps: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_width: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_height: Option<u32>,
    #[serde(default)]
    #[ts(optional)]
    pub max_bitrate_kbps: Option<u32>,
}

/// Browser → PC: start or replace the WebRTC media session. The SDP is
/// standard WebRTC offer SDP carried inside the Noise-encrypted control lane;
/// the host answers with `rtc_answer` or `rtc_error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RtcOffer {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub sdp: String,
    #[serde(default)]
    #[ts(optional)]
    pub options: Option<RtcOptions>,
}

/// PC → browser: the host's sendonly answer SDP.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RtcAnswer {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub sdp: String,
}

/// PC → browser: the offer was rejected. `code` is one of `permission`,
/// `rtc_unavailable`, `audio_unavailable`, `mic_unavailable`,
/// `capture_denied`, `bad_offer`, `not_ready`, or `superseded`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RtcError {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    pub code: String,
    pub message: String,
}

/// Stop the WebRTC media session. The phone sends this to close a viewer; the
/// host pushes it with a `reason` when the desktop stops sharing, the control
/// session is superseded, or the device is revoked/changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RtcStop {
    #[serde(default)]
    #[ts(optional)]
    pub request_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<String>,
}

/// Phone → PC: begin buffering one voice utterance for local transcription.
/// The phone resamples its microphone to 16 kHz mono s16le PCM and streams it
/// with `asr_chunk`; one capture is active per device and a new start replaces
/// the previous one. Needs the `asr` scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrStart {
    pub id: String,
}

/// Phone → PC: append 16 kHz mono s16le PCM (`bin`, never base64).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrChunk {
    pub id: String,
    #[serde(with = "serde_bytes")]
    #[ts(type = "Uint8Array")]
    pub data: Vec<u8>,
}

/// Phone → PC: finish the capture and transcribe it on the PC. The answer is
/// an asynchronous `asr_result` or `asr_error` carrying the same `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrStop {
    pub id: String,
}

/// Phone → PC: drop the capture and cancel any transcription in flight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrCancel {
    pub id: String,
}

/// PC → phone: recognised text for the matching `asr_start`/`asr_stop`.
/// The phone appends it to the draft; it never sends it automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrResult {
    pub id: String,
    pub text: String,
    #[serde(default)]
    #[ts(optional)]
    pub language: Option<String>,
}

/// PC → phone: voice transcription failed or was refused. `code` is one of
/// `asr_unavailable`, `too_long`, `empty_audio`, `invalid_state`, `not_ready`,
/// `engine_timeout`, `engine_error` (a missing scope is the control `error`
/// with code `permission`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AsrError {
    pub id: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Ping {
    pub t: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Pong {
    pub t: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ErrorMessage {
    pub code: String,
    pub message: String,
}

/// All control-plane messages. The `type` field is the discriminator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlMessage {
    Hello(Hello),
    Auth(Auth),
    AuthChallenge(AuthChallenge),
    AuthProof(AuthProof),
    AuthOk(AuthOk),
    Config(Config),
    AppList(AppList),
    AppActivate(AppActivate),
    TextPreview(TextPreview),
    TextCommit(TextCommit),
    TextResult(TextResult),
    HistoryList(HistoryList),
    Key(KeyEvent),
    Mouse(MouseEvent),
    FileOffer(FileOffer),
    FileAccept(FileAccept),
    FileChunk(FileChunk),
    FileAck(FileAck),
    FileComplete(FileComplete),
    FileResult(FileResult),
    FileCancel(FileCancel),
    FileEntry(FileEntry),
    FileList(FileList),
    FileListResult(FileListResult),
    FileFetch(FileFetch),
    AudioStart(AudioStart),
    AudioStop(AudioStop),
    AudioTicket(AudioTicket),
    AudioLevel(AudioLevel),
    VideoStart(VideoStart),
    VideoTicket(VideoTicket),
    VideoStop(VideoStop),
    VideoKeyframe(VideoKeyframe),
    VideoError(VideoError),
    MicStart(MicStart),
    MicTicket(MicTicket),
    MicStop(MicStop),
    MicError(MicError),
    MicPermission(MicPermission),
    MicRelease(MicRelease),
    MicPreempted(MicPreempted),
    RtcOffer(RtcOffer),
    RtcAnswer(RtcAnswer),
    RtcError(RtcError),
    RtcStop(RtcStop),
    AsrStart(AsrStart),
    AsrChunk(AsrChunk),
    AsrStop(AsrStop),
    AsrCancel(AsrCancel),
    AsrResult(AsrResult),
    AsrError(AsrError),
    Ping(Ping),
    Pong(Pong),
    Error(ErrorMessage),
}
