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
    pub seq: u32,
    /// Server-issued live session this preview belongs to. Absent for clients
    /// that only update the HUD.
    #[serde(default)]
    #[ts(optional)]
    pub live_id: Option<String>,
    /// True while the phone IME is composing. The host keeps the text but
    /// must not write it into the target field yet.
    #[serde(default)]
    pub composing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextCommit {
    pub id: String,
    pub text: String,
    pub auto_send: bool,
    /// Live session being finalized, when the phone bound a field.
    #[serde(default)]
    #[ts(optional)]
    pub live_id: Option<String>,
    /// Explicit user choice to overwrite a paused target with the phone text.
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextCancel {
    pub id: String,
    /// Live session to end.
    #[serde(default)]
    #[ts(optional)]
    pub live_id: Option<String>,
    /// Restore the field to its bind-time value instead of keeping it.
    #[serde(default)]
    pub restore: bool,
}

/// Phone asks to bind a live text target. `field` comes from a recent
/// `text_field_list_result`; `None` means "whatever has focus now".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextBind {
    pub request: String,
    pub draft: String,
    #[serde(default)]
    #[ts(optional)]
    pub field: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TextTargetStatus {
    Bound,
    NeedsFocus,
    Unsupported,
    Busy,
    Failed,
}

/// Everything the phone needs to describe and seed a bound field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextTargetInfo {
    pub app: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub role: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub label: Option<String>,
    /// Current field value, capped by the host. Password fields omit it.
    #[serde(default)]
    #[ts(optional)]
    pub value: Option<String>,
    pub secure: bool,
    /// Live mirroring is safe (readable, caret at end, no selection).
    pub live: bool,
    pub readable: bool,
    pub caret_at_end: bool,
    pub has_selection: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextTarget {
    pub request: String,
    pub draft: String,
    pub status: TextTargetStatus,
    #[serde(default)]
    #[ts(optional)]
    pub live_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub target: Option<TextTargetInfo>,
    #[serde(default)]
    #[ts(optional)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextFieldListRequest {
    pub request: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextFieldInfo {
    /// Opaque server-issued handle; valid for a short time.
    pub id: String,
    pub role: String,
    #[serde(default)]
    #[ts(optional)]
    pub label: Option<String>,
    /// Short value snippet for identification. Password fields omit it.
    #[serde(default)]
    #[ts(optional)]
    pub value: Option<String>,
    pub focused: bool,
    pub secure: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextFieldListResult {
    pub request: String,
    pub app: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    pub fields: Vec<TextFieldInfo>,
    #[serde(default)]
    #[ts(optional)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TextSyncState {
    Syncing,
    PausedFocus,
    PausedCaret,
    PausedConflict,
    PausedUnsupported,
    TargetLost,
    Ended,
}

/// Pushed by the host when a live session's health changes. Sent only on
/// transitions, not for every preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextSync {
    pub live_id: String,
    pub state: TextSyncState,
    #[serde(default)]
    #[ts(optional)]
    pub detail: Option<String>,
}

/// The computer edited the bound field and the phone is idle; the phone may
/// adopt this value into its draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TextTargetValue {
    pub live_id: String,
    pub text: String,
    /// Unix milliseconds.
    pub at: u64,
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

/// Encoding of the audio payload on the media lane.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    /// 20 ms Opus packets, media kind 0x10. The PWA uses this.
    #[default]
    Opus,
    /// Raw signed 16-bit little-endian PCM, media kind 0x11. Used by the
    /// WeChat mini program, which has no Opus decoder.
    PcmS16Le,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioTicket {
    pub ticket: String,
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
    pub bitrate: u32,
    pub expires_ms: u64,
    #[serde(default)]
    pub codec: AudioCodec,
}

/// Start the PC's system-audio stream. There is no source choice: the host
/// only ever captures the default sink's monitor, never its microphone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioStart {
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
    pub bitrate: u32,
    /// Session audio encoding. Omitted or null by older clients, which means
    /// Opus; the mini program sends `pcm_s16_le`.
    #[serde(default)]
    pub codec: Option<AudioCodec>,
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
    TextCancel(TextCancel),
    TextResult(TextResult),
    TextBind(TextBind),
    TextTarget(TextTarget),
    TextFieldList(TextFieldListRequest),
    TextFieldListResult(TextFieldListResult),
    TextSync(TextSync),
    TextTargetValue(TextTargetValue),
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
    Ping(Ping),
    Pong(Pong),
    Error(ErrorMessage),
}
