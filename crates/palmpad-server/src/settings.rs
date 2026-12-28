//! The PC's own settings file (`<data>/settings.json`).
//!
//! Only the keys the Rust app actually reads live here. The legacy Python app's
//! `settings.json` carries many more (HUD, tray, network selection, language);
//! the importer maps the subset that still means something and reports the rest
//! as dropped, so nothing is silently lost.
//!
//! Everything has a default, and unknown keys in the file are preserved on a
//! rewrite — a hand-edited file keeps its comments-to-be.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How text is inserted on the PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsertMode {
    /// Clipboard + Ctrl+V. Fast and Unicode-safe.
    Paste,
    /// Simulated keystrokes, character by character.
    Type,
    /// Type while previewing, replacing with a backspace diff.
    Direct,
}

impl InsertMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Paste => "paste",
            Self::Type => "type",
            Self::Direct => "direct",
        }
    }

    /// Parse the wire/legacy spelling. Unknown values fall back to `Paste`,
    /// matching the legacy app's validation behaviour.
    pub fn parse(value: &str) -> Self {
        match value {
            "type" => Self::Type,
            "direct" => Self::Direct,
            _ => Self::Paste,
        }
    }
}

/// When the phone commits text, should it send immediately?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendMode {
    /// Commit as soon as the user taps 发送 (the default).
    Auto,
    /// Leave the text in the composer for review.
    Manual,
}

impl SendMode {
    /// Legacy `mobile_send_mode`: `""` means "unset", which behaved as auto.
    pub fn parse(value: &str) -> Self {
        match value {
            "manual" => Self::Manual,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        }
    }
}

/// A quick-action button shown under the phone's composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickAction {
    /// A comma-separated key sequence, e.g. `ctrl+a, delete`.
    pub keys: String,
    /// Optional label. Omitted means "use the built-in translated name".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Where the phone draws the always-on telemetry HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudMode {
    /// Hidden; the PC can turn the panel off from its settings page.
    Off,
    /// Fields in the touchpad's top-right corner, right-aligned; the default.
    Watermark,
    /// Two small lines pinned to the top of the screen.
    Strip,
}

/// Phone HUD appearance. Text is always present and read-only; this only
/// chooses where it is drawn and how strongly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudSettings {
    pub mode: HudMode,
    /// 0.1 – 0.6, applied as the text's opacity.
    pub opacity: f32,
}

impl Default for HudSettings {
    fn default() -> Self {
        Self {
            mode: HudMode::Watermark,
            opacity: 0.22,
        }
    }
}

impl HudSettings {
    pub fn sanitized(mut self) -> Self {
        if !self.opacity.is_finite() {
            self.opacity = HudSettings::default().opacity;
        }
        self.opacity = self.opacity.clamp(HUD_OPACITY_MIN, HUD_OPACITY_MAX);
        self
    }
}

/// How many custom phone shortcut buttons the PC shares with connected phones.
pub const SHORTCUT_MAX: usize = 12;
/// Maximum label length, counted in Unicode characters.
pub const SHORTCUT_LABEL_MAX: usize = 12;

/// Modifier chord for one custom shortcut; all false means a bare key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ShortcutMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

/// One custom shortcut button configured on the PC and shared with the phone.
/// `key` is a `palmpad_core::Key` serde name (e.g. `escape`, `digit0`,
/// `page_up`), never the platform `wire_name()` spelling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutBinding {
    #[serde(default)]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub mods: ShortcutMods,
}

/// Parse `Settings.shortcuts` one entry at a time from any JSON value so a
/// hand-edited bad entry cannot make the whole settings file fall back to
/// defaults. Unknown keys are kept until [`sanitize_shortcuts`] drops them.
fn deserialize_shortcuts<'de, D>(deserializer: D) -> Result<Vec<ShortcutBinding>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    let Some(items) = value.as_array() else {
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let object = item.as_object()?;
            let key = object.get("key")?.as_str()?.to_owned();
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let label = object
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let mods = match object.get("mods").and_then(Value::as_object) {
                Some(mods) => ShortcutMods {
                    ctrl: mods.get("ctrl").and_then(Value::as_bool).unwrap_or(false),
                    alt: mods.get("alt").and_then(Value::as_bool).unwrap_or(false),
                    shift: mods.get("shift").and_then(Value::as_bool).unwrap_or(false),
                    meta: mods.get("meta").and_then(Value::as_bool).unwrap_or(false),
                },
                None => ShortcutMods::default(),
            };
            Some(ShortcutBinding {
                id,
                label,
                key,
                mods,
            })
        })
        .collect())
}

/// Drop unknown keys/duplicates, normalise labels and ids and cap the list.
pub fn sanitize_shortcuts(shortcuts: &[ShortcutBinding]) -> Vec<ShortcutBinding> {
    let valid: Vec<(&ShortcutBinding, String)> = shortcuts
        .iter()
        .filter_map(|binding| {
            let key = binding.key.trim();
            if key.is_empty() {
                return None;
            }
            // Validate against the real Rust enum so the list can never drift
            // from what `ControlMessage::Key` decodes.
            serde_json::from_value::<palmpad_core::Key>(Value::String(key.to_owned())).ok()?;
            Some((binding, key.to_owned()))
        })
        .take(SHORTCUT_MAX)
        .collect();
    // Reserve every explicit id first so regenerated ids never steal one that
    // appears later in the list.
    let mut reserved: std::collections::HashSet<String> = valid
        .iter()
        .filter_map(|(binding, _)| {
            let id = binding.id.trim();
            (!id.is_empty()).then(|| id.to_owned())
        })
        .collect();
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut sequence = 0usize;
    let mut out = Vec::with_capacity(valid.len());
    for (binding, key) in valid {
        let mut id = binding.id.trim().to_owned();
        if id.is_empty() || !used.insert(id.clone()) {
            loop {
                sequence += 1;
                let candidate = format!("shortcut-{sequence}");
                if !used.contains(&candidate) && !reserved.contains(&candidate) {
                    reserved.insert(candidate.clone());
                    used.insert(candidate.clone());
                    id = candidate;
                    break;
                }
            }
        }
        out.push(ShortcutBinding {
            id,
            label: binding.label.as_deref().and_then(sanitize_shortcut_label),
            key,
            mods: binding.mods,
        });
    }
    out
}

fn sanitize_shortcut_label(label: &str) -> Option<String> {
    let cleaned: String = label.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed.chars().take(SHORTCUT_LABEL_MAX).collect();
    let trimmed = truncated.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Shared `config {key: "shortcuts"}` payload for the server reply and desktop
/// broadcast, so both sides always carry the same shape.
pub fn shortcuts_json(shortcuts: &[ShortcutBinding]) -> Value {
    serde_json::json!({ "shortcuts": shortcuts })
}

/// Where the desktop input HUD window sits, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HudPosition {
    pub x: i32,
    pub y: i32,
}

/// The desktop overlay that mirrors the phone's draft text while typing.
/// Unlike the phone-side [`HudSettings`], this is a window on the PC and the
/// user can move or hide it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputHudSettings {
    /// Off hides the overlay; previewing and committing text still work.
    pub enabled: bool,
    /// Top-left of the HUD window in physical pixels. `None` means the default
    /// bottom-centre position on the primary monitor. Kept in physical pixels
    /// because logical coordinates are ambiguous across mixed-DPI monitors.
    pub position: Option<HudPosition>,
    /// When true the HUD stays put: hovering still shows the lock control, but
    /// dragging the card is disabled until it is unlocked.
    pub locked: bool,
}

impl Default for InputHudSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            position: None,
            locked: false,
        }
    }
}

/// How many app shortcuts fit on the phone's home row.
pub const APP_SHORTCUT_MAX: usize = 12;

pub const HUD_OPACITY_MIN: f32 = 0.1;
pub const HUD_OPACITY_MAX: f32 = 0.6;

/// Phone-side screen magnifier size. The phone maps these to relative lens
/// diameters so the same choice works on small and large phone screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MagnifierSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MagnifierSettings {
    pub size: MagnifierSize,
}

impl Default for MagnifierSettings {
    fn default() -> Self {
        Self {
            size: MagnifierSize::Medium,
        }
    }
}

/// Touchpad feel, applied on the phone (the pointer deltas are computed there
/// so the PC only sees whole pixels).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PointerSettings {
    /// Base pixels per CSS pixel of finger travel.
    pub sensitivity: f32,
    /// Extra gain proportional to speed, so fast swipes cross the screen.
    pub acceleration: f32,
    /// Coast time after lift-off; 0 disables inertia.
    pub inertia: f32,
    /// Map three/four-finger swipes to Alt+Tab / Alt+arrows.
    pub gestures: bool,
}

impl Default for PointerSettings {
    fn default() -> Self {
        Self {
            sensitivity: 1.6,
            acceleration: 0.35,
            inertia: 0.0,
            gestures: true,
        }
    }
}

impl PointerSettings {
    pub fn sanitized(mut self) -> Self {
        let defaults = PointerSettings::default();
        if !self.sensitivity.is_finite() {
            self.sensitivity = defaults.sensitivity;
        }
        if !self.acceleration.is_finite() {
            self.acceleration = defaults.acceleration;
        }
        if !self.inertia.is_finite() {
            self.inertia = defaults.inertia;
        }
        self.sensitivity = self.sensitivity.clamp(0.5, 3.0);
        self.acceleration = self.acceleration.clamp(0.0, 2.0);
        self.inertia = self.inertia.clamp(0.0, 1.5);
        self
    }
}

/// Limits the legacy app enforced; kept so imported values stay valid.
pub const QUICK_ACTION_MAX: usize = 6;
pub const QUICK_LABEL_MAX_CHARS: usize = 8;
pub const MOBILE_MAX_RECORDS_MIN: i64 = 5;
pub const MOBILE_MAX_RECORDS_MAX: i64 = 50;

/// How many sent-text entries the host keeps in `history.db`. `0` disables the
/// history entirely (nothing is written and the phone receives an empty list).
pub const HISTORY_LIMIT_MIN: i64 = 20;
pub const HISTORY_LIMIT_MAX: i64 = 1000;
pub const HISTORY_LIMIT_DEFAULT: i64 = 200;

/// A logical-pixel rectangle: the desktop console window's remembered
/// position and size. Logical (not physical) so a scale change between runs
/// does not halve or double the restored window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl WindowRect {
    /// The smallest console window the five pages can render without clipping.
    pub const MIN_WIDTH: f32 = 560.;
    pub const MIN_HEIGHT: f32 = 480.;

    /// Drop values a hand-edited file could make unusable; a rectangle that
    /// cannot be repaired becomes `None` and the default position is used.
    pub fn sanitized(self) -> Option<Self> {
        if ![self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
        {
            return None;
        }
        if self.width < Self::MIN_WIDTH || self.height < Self::MIN_HEIGHT {
            return None;
        }
        Some(Self {
            x: self.x.clamp(-32_768., 32_768.),
            y: self.y.clamp(-32_768., 32_768.),
            width: self.width.clamp(Self::MIN_WIDTH, 32_768.),
            height: self.height.clamp(Self::MIN_HEIGHT, 32_768.),
        })
    }
}

/// Remembered geometry of the desktop console window, written when the user
/// resizes/moves it and read again on the next launch or wake-up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ConsoleWindowSettings {
    /// `None` means "open at the default position and size".
    pub bounds: Option<WindowRect>,
    /// The window was maximized when it was last seen. `bounds` keeps the
    /// restore size in that case.
    pub maximized: bool,
}

impl ConsoleWindowSettings {
    pub fn sanitized(mut self) -> Self {
        self.bounds = self.bounds.and_then(WindowRect::sanitized);
        self
    }
}

/// Device-record housekeeping shared by the server and the desktop console.
pub const REVOKED_RETENTION_DEFAULT_DAYS: u64 = 7;
/// The choices the desktop offers: 3 days, 7 days, or keep forever.
pub const REVOKED_RETENTION_OPTIONS: [u64; 3] = [3, 7, 0];

/// How long revoked device records stay visible before they are purged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// Days to keep an already-revoked device (`0` = keep forever).
    pub revoked_retention_days: u64,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            revoked_retention_days: REVOKED_RETENTION_DEFAULT_DAYS,
        }
    }
}

impl DeviceSettings {
    pub fn sanitized(mut self) -> Self {
        if !REVOKED_RETENTION_OPTIONS.contains(&self.revoked_retention_days) {
            self.revoked_retention_days = REVOKED_RETENTION_DEFAULT_DAYS;
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub insert_mode: InsertMode,
    pub send_mode: SendMode,
    pub max_records: i64,
    /// Entries kept in the host-side send history (`0` = disabled).
    pub history_limit: i64,
    pub show_clear_button: bool,
    pub show_quick_bar: bool,
    pub resend_confirm: bool,
    pub quick_actions: Vec<QuickAction>,
    pub hud: HudSettings,
    pub input_hud: InputHudSettings,
    pub magnifier: MagnifierSettings,
    pub pointer: PointerSettings,
    /// Selected app ids (desktop-file ids). Display names live on the PC.
    pub apps: Vec<String>,
    /// Custom shortcut buttons shared with connected phones.
    #[serde(default, deserialize_with = "deserialize_shortcuts")]
    pub shortcuts: Vec<ShortcutBinding>,
    /// Desktop console window geometry.
    pub console_window: ConsoleWindowSettings,
    /// Device-record retention.
    pub devices: DeviceSettings,
    /// Audio processing chain (default disabled, zero side effects).
    #[serde(default)]
    pub audio: palmpad_audio::AudioSettings,
    /// Keys this build does not understand, kept so a rewrite is lossless.
    #[serde(flatten, default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            insert_mode: InsertMode::Paste,
            send_mode: SendMode::Auto,
            max_records: 10,
            history_limit: HISTORY_LIMIT_DEFAULT,
            show_clear_button: true,
            show_quick_bar: false,
            resend_confirm: true,
            quick_actions: default_quick_actions(),
            hud: HudSettings::default(),
            input_hud: InputHudSettings::default(),
            magnifier: MagnifierSettings::default(),
            pointer: PointerSettings::default(),
            apps: Vec::new(),
            shortcuts: Vec::new(),
            console_window: ConsoleWindowSettings::default(),
            devices: DeviceSettings::default(),
            audio: palmpad_audio::AudioSettings::default(),
            extra: Map::new(),
        }
    }
}

/// The legacy app's default quick bar, with the built-in (unlabelled) names.
fn default_quick_actions() -> Vec<QuickAction> {
    vec![
        QuickAction {
            keys: "ctrl+a, delete".into(),
            label: None,
        },
        QuickAction {
            keys: "ctrl+z".into(),
            label: None,
        },
        QuickAction {
            keys: "shift+enter".into(),
            label: None,
        },
        QuickAction {
            keys: "enter".into(),
            label: None,
        },
    ]
}

impl Settings {
    /// Load from `path`. A missing file yields defaults; an unreadable or
    /// malformed one yields defaults plus a warning, never a crash — a bad
    /// settings file must not stop the server from starting.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Settings>(&text) {
                Ok(settings) => settings.sanitized(),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "settings.json is invalid; using defaults");
                    Self::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "settings.json could not be read");
                Self::default()
            }
        }
    }

    /// Load, and create the file with defaults when it does not exist yet.
    pub fn load_or_create(path: &Path) -> Self {
        let settings = Self::load(path);
        if !path.exists() {
            if let Err(error) = settings.save(path) {
                tracing::warn!(path = %path.display(), %error, "could not write settings.json");
            }
        }
        settings
    }

    /// Write atomically (temp file + rename), creating the directory.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, text)?;
        std::fs::rename(&temp, path)?;
        Ok(())
    }

    /// Clamp values that a hand-edited file could put out of range.
    pub fn sanitized(mut self) -> Self {
        self.max_records = self
            .max_records
            .clamp(MOBILE_MAX_RECORDS_MIN, MOBILE_MAX_RECORDS_MAX);
        self.history_limit = if self.history_limit <= 0 {
            0
        } else {
            self.history_limit
                .clamp(HISTORY_LIMIT_MIN, HISTORY_LIMIT_MAX)
        };
        self.quick_actions = sanitize_quick_actions(&self.quick_actions);
        self.hud = self.hud.sanitized();
        self.pointer = self.pointer.sanitized();
        self.apps = crate::apps::sanitize_selected(&self.apps);
        self.shortcuts = sanitize_shortcuts(&self.shortcuts);
        self.console_window = self.console_window.sanitized();
        self.devices = self.devices.sanitized();
        self.audio = self.audio.sanitized();
        self
    }
}

/// Drop invalid buttons and cap the list, mirroring the legacy validator: a
/// button without `keys` is unusable, and more than six do not fit one row.
pub fn sanitize_quick_actions(actions: &[QuickAction]) -> Vec<QuickAction> {
    actions
        .iter()
        .filter_map(|action| {
            let keys = action.keys.trim();
            if keys.is_empty() || keys.chars().count() > 40 {
                return None;
            }
            // Only characters the key parser accepts: letters, digits, F-keys,
            // punctuation used by combos, `+` for modifiers, `,` for sequences.
            let lower = keys.to_lowercase();
            if !lower
                .chars()
                .all(|ch| ch.is_alphanumeric() || "+ ,-_./;'[]\\=`".contains(ch))
            {
                return None;
            }
            let label = action.label.as_ref().and_then(|label| {
                let trimmed = label.trim();
                if trimmed.is_empty() || trimmed.chars().count() > QUICK_LABEL_MAX_CHARS {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            });
            Some(QuickAction {
                keys: keys.to_owned(),
                label,
            })
        })
        .take(QUICK_ACTION_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "palmpad-settings-{name}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_match_the_legacy_app() {
        let settings = Settings::default();
        assert_eq!(settings.insert_mode, InsertMode::Paste);
        assert_eq!(settings.send_mode, SendMode::Auto);
        assert_eq!(settings.max_records, 10);
        assert!(settings.show_clear_button);
        assert!(!settings.show_quick_bar);
        assert!(settings.resend_confirm);
        assert_eq!(settings.quick_actions.len(), 4);
        assert!(settings.quick_actions.iter().all(|a| a.label.is_none()));
        // The corner panel is on by default; the PC can switch to off/strip.
        assert_eq!(settings.hud.mode, HudMode::Watermark);
        assert!((settings.hud.opacity - 0.22).abs() < f32::EPSILON);
        assert_eq!(settings.history_limit, HISTORY_LIMIT_DEFAULT);
        assert!(settings.input_hud.enabled);
        assert_eq!(settings.input_hud.position, None);
        assert!(!settings.input_hud.locked);
        assert_eq!(settings.magnifier.size, MagnifierSize::Medium);
        assert!((settings.pointer.sensitivity - 1.6).abs() < f32::EPSILON);
        assert!(settings.pointer.gestures);
    }

    #[test]
    fn console_window_settings_are_clamped_and_round_trip() {
        let path = temp_path("console-window");
        std::fs::write(
            &path,
            r#"{"console_window":{"bounds":{"x":120.5,"y":80,"width":1100,"height":760},"maximized":true}}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(
            settings.console_window.bounds,
            Some(WindowRect {
                x: 120.5,
                y: 80.,
                width: 1100.,
                height: 760.
            })
        );
        assert!(settings.console_window.maximized);
        settings.save(&path).unwrap();
        assert_eq!(
            Settings::load(&path).console_window,
            settings.console_window
        );

        // Too small / non-finite rectangles fall back to the default position.
        std::fs::write(
            &path,
            r#"{"console_window":{"bounds":{"x":0,"y":0,"width":120,"height":90}}}"#,
        )
        .unwrap();
        assert_eq!(Settings::load(&path).console_window.bounds, None);
        std::fs::write(
            &path,
            r#"{"console_window":{"bounds":{"x":0,"y":0,"width":980,"height":700}}}"#,
        )
        .unwrap();
        assert!(Settings::load(&path).console_window.bounds.is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn device_retention_accepts_only_the_offered_choices() {
        let path = temp_path("device-retention");
        std::fs::write(&path, r#"{"devices":{"revoked_retention_days":3}}"#).unwrap();
        assert_eq!(Settings::load(&path).devices.revoked_retention_days, 3);
        std::fs::write(&path, r#"{"devices":{"revoked_retention_days":0}}"#).unwrap();
        assert_eq!(Settings::load(&path).devices.revoked_retention_days, 0);
        std::fs::write(&path, r#"{"devices":{"revoked_retention_days":30}}"#).unwrap();
        assert_eq!(
            Settings::load(&path).devices.revoked_retention_days,
            REVOKED_RETENTION_DEFAULT_DAYS
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn input_hud_settings_round_trip() {
        let path = temp_path("input-hud");
        std::fs::write(
            &path,
            r#"{"input_hud":{"enabled":false,"position":{"x":120,"y":860},"locked":true}}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert!(!settings.input_hud.enabled);
        assert_eq!(
            settings.input_hud.position,
            Some(HudPosition { x: 120, y: 860 })
        );
        assert!(settings.input_hud.locked);
        // Writing the file back keeps the same values, so a restart restores
        // the overlay exactly where it was left.
        settings.save(&path).unwrap();
        let reloaded = Settings::load(&path);
        assert_eq!(reloaded.input_hud, settings.input_hud);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pointer_settings_are_clamped() {
        let path = temp_path("pointer");
        std::fs::write(
            &path,
            r#"{"pointer":{"sensitivity":9,"acceleration":-1,"inertia":8,"gestures":false}}"#,
        )
        .unwrap();
        let pointer = Settings::load(&path).pointer;
        assert!((pointer.sensitivity - 3.0).abs() < f32::EPSILON);
        assert_eq!(pointer.acceleration, 0.0);
        assert!((pointer.inertia - 1.5).abs() < f32::EPSILON);
        assert!(!pointer.gestures);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn magnifier_size_defaults_to_medium_and_round_trips() {
        let path = temp_path("magnifier");
        std::fs::write(&path, r#"{"magnifier":{"size":"large"}}"#).unwrap();
        assert_eq!(Settings::load(&path).magnifier.size, MagnifierSize::Large);
        std::fs::write(&path, r#"{"magnifier":{"size":"small"}}"#).unwrap();
        assert_eq!(Settings::load(&path).magnifier.size, MagnifierSize::Small);
        std::fs::write(&path, r#"{"magnifier":{"size":"bogus"}}"#).unwrap();
        assert_eq!(Settings::load(&path).magnifier.size, MagnifierSize::Medium);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hud_settings_are_imported_and_clamped() {
        let path = temp_path("hud");
        std::fs::write(&path, r#"{"hud":{"mode":"strip","opacity":0.45}}"#).unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.hud.mode, HudMode::Strip);
        assert!((settings.hud.opacity - 0.45).abs() < f32::EPSILON);

        std::fs::write(&path, r#"{"hud":{"mode":"watermark","opacity":9}}"#).unwrap();
        assert!((Settings::load(&path).hud.opacity - HUD_OPACITY_MAX).abs() < f32::EPSILON);
        std::fs::write(&path, r#"{"hud":{"opacity":0.01}}"#).unwrap();
        assert!((Settings::load(&path).hud.opacity - HUD_OPACITY_MIN).abs() < f32::EPSILON);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_missing_file_loads_defaults_without_writing() {
        let path = temp_path("missing");
        let settings = Settings::load(&path);
        assert_eq!(settings, Settings::default());
        assert!(!path.exists());
    }

    #[test]
    fn load_or_create_writes_defaults_once() {
        let path = temp_path("create");
        let settings = Settings::load_or_create(&path);
        assert!(path.exists());
        assert_eq!(settings, Settings::default());
        let reloaded = Settings::load(&path);
        assert_eq!(reloaded, settings);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn round_trip_preserves_unknown_keys() {
        let path = temp_path("roundtrip");
        std::fs::write(
            &path,
            r#"{"insert_mode":"type","send_mode":"manual","max_records":7,
                "show_clear_button":false,"show_quick_bar":true,"resend_confirm":false,
                "quick_actions":[{"keys":"ctrl+a, delete","label":"清空"}],
                "hud_font_size":18}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.insert_mode, InsertMode::Type);
        assert_eq!(settings.send_mode, SendMode::Manual);
        assert_eq!(settings.max_records, 7);
        assert_eq!(settings.quick_actions[0].label.as_deref(), Some("清空"));
        assert_eq!(settings.extra["hud_font_size"], 18);

        settings.save(&path).unwrap();
        let reloaded = Settings::load(&path);
        assert_eq!(reloaded, settings);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn invalid_file_falls_back_to_defaults() {
        let path = temp_path("invalid");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn out_of_range_values_are_clamped_not_reset() {
        let path = temp_path("clamp");
        std::fs::write(&path, r#"{"max_records":999}"#).unwrap();
        assert_eq!(Settings::load(&path).max_records, MOBILE_MAX_RECORDS_MAX);
        std::fs::write(&path, r#"{"max_records":1}"#).unwrap();
        assert_eq!(Settings::load(&path).max_records, MOBILE_MAX_RECORDS_MIN);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn quick_actions_are_sanitized() {
        let actions = vec![
            QuickAction {
                keys: "ctrl+a".into(),
                label: Some("  ".into()),
            },
            QuickAction {
                keys: "".into(),
                label: None,
            },
            QuickAction {
                keys: "ctrl+b".into(),
                label: Some("这个标签名字实在太长了一点".into()),
            },
        ];
        let cleaned = sanitize_quick_actions(&actions);
        assert_eq!(cleaned.len(), 2);
        assert_eq!(cleaned[0].label, None, "blank label means default name");
        assert_eq!(cleaned[1].label, None, "overlong label is dropped");
    }

    #[test]
    fn at_most_six_quick_actions_survive() {
        let actions: Vec<QuickAction> = (0..9)
            .map(|index| QuickAction {
                keys: format!("f{index}"),
                label: None,
            })
            .collect();
        assert_eq!(sanitize_quick_actions(&actions).len(), QUICK_ACTION_MAX);
    }

    #[test]
    fn insert_and_send_modes_parse_legacy_spellings() {
        assert_eq!(InsertMode::parse("paste"), InsertMode::Paste);
        assert_eq!(InsertMode::parse("type"), InsertMode::Type);
        assert_eq!(InsertMode::parse("direct"), InsertMode::Direct);
        assert_eq!(InsertMode::parse("nonsense"), InsertMode::Paste);
        assert_eq!(SendMode::parse(""), SendMode::Auto);
        assert_eq!(SendMode::parse("auto"), SendMode::Auto);
        assert_eq!(SendMode::parse("manual"), SendMode::Manual);
        assert_eq!(SendMode::parse("nonsense"), SendMode::Auto);
    }

    fn shortcut(id: &str, key: &str) -> ShortcutBinding {
        ShortcutBinding {
            id: id.into(),
            label: None,
            key: key.into(),
            mods: ShortcutMods::default(),
        }
    }

    const ALL_VALID_KEYS: &[&str] = &[
        "a",
        "b",
        "c",
        "d",
        "e",
        "f",
        "g",
        "h",
        "i",
        "j",
        "k",
        "l",
        "m",
        "n",
        "o",
        "p",
        "q",
        "r",
        "s",
        "t",
        "u",
        "v",
        "w",
        "x",
        "y",
        "z",
        "digit0",
        "digit1",
        "digit2",
        "digit3",
        "digit4",
        "digit5",
        "digit6",
        "digit7",
        "digit8",
        "digit9",
        "enter",
        "escape",
        "tab",
        "space",
        "backspace",
        "delete",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "page_up",
        "page_down",
        "insert",
        "f1",
        "f2",
        "f3",
        "f4",
        "f5",
        "f6",
        "f7",
        "f8",
        "f9",
        "f10",
        "f11",
        "f12",
        "volume_up",
        "volume_down",
        "volume_mute",
        "print_screen",
        "comma",
        "period",
        "slash",
        "semicolon",
        "quote",
        "left_bracket",
        "right_bracket",
        "backslash",
        "minus",
        "equal",
        "backtick",
    ];

    #[test]
    fn shortcuts_default_to_empty() {
        assert!(Settings::default().shortcuts.is_empty());
        let path = temp_path("shortcuts-default");
        std::fs::write(&path, "{}").unwrap();
        assert!(Settings::load(&path).shortcuts.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shortcuts_round_trip_and_omit_empty_label() {
        let path = temp_path("shortcuts-roundtrip");
        let settings = Settings {
            shortcuts: vec![
                ShortcutBinding {
                    id: "orca".into(),
                    label: Some("Orca 语音".into()),
                    key: "e".into(),
                    mods: ShortcutMods {
                        ctrl: true,
                        alt: false,
                        shift: false,
                        meta: false,
                    },
                },
                shortcut("plain", "f11"),
            ],
            ..Default::default()
        };
        settings.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"Orca 语音\""));
        // Unlabelled entries omit the field entirely.
        let json: Value = serde_json::from_str(&text).unwrap();
        let items = json["shortcuts"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(items[1].get("label").is_none());
        assert_eq!(Settings::load(&path).shortcuts, settings.shortcuts);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn invalid_shortcut_keys_are_dropped() {
        let cleaned = sanitize_shortcuts(&[
            shortcut("a", "esc"),
            shortcut("b", "0"),
            shortcut("c", "pageup"),
            shortcut("d", "pagedown"),
            shortcut("e", "nope"),
            shortcut("f", "e"),
        ]);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].key, "e");
    }

    #[test]
    fn every_legal_serde_key_passes_validation() {
        assert_eq!(ALL_VALID_KEYS.len(), 78);
        for key in ALL_VALID_KEYS {
            assert!(
                serde_json::from_value::<palmpad_core::Key>(Value::String((*key).to_owned()))
                    .is_ok(),
                "{key} should decode as palmpad_core::Key"
            );
            let cleaned = sanitize_shortcuts(&[shortcut("id", key)]);
            assert_eq!(cleaned.len(), 1, "{key} should survive sanitize");
            assert_eq!(cleaned[0].key, *key);
        }
        for old in ["esc", "0", "9", "pageup", "pagedown", "Escape", ""] {
            assert!(
                serde_json::from_value::<palmpad_core::Key>(Value::String(old.into())).is_err()
            );
            assert!(sanitize_shortcuts(&[shortcut("id", old)]).is_empty());
        }
    }

    #[test]
    fn shortcut_ids_are_trimmed_and_regenerated_uniquely() {
        let cleaned = sanitize_shortcuts(&[
            shortcut("  ", "e"),
            shortcut("dup", "r"),
            shortcut("dup", "t"),
            shortcut("shortcut-1", "a"),
        ]);
        let ids: Vec<&str> = cleaned.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["shortcut-2", "dup", "shortcut-3", "shortcut-1"]);
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn shortcut_labels_are_cleaned_trimmed_and_truncated() {
        let cleaned = sanitize_shortcuts(&[
            ShortcutBinding {
                label: Some("  Orca 语音  ".into()),
                ..shortcut("a", "e")
            },
            ShortcutBinding {
                label: Some("\u{0}a\u{7f}b".into()),
                ..shortcut("b", "e")
            },
            ShortcutBinding {
                label: Some("   ".into()),
                ..shortcut("c", "e")
            },
            ShortcutBinding {
                label: Some("12345678901234567890".into()),
                ..shortcut("d", "e")
            },
            ShortcutBinding {
                label: Some("  超长标签名字测试一二三四五六  ".into()),
                ..shortcut("e", "e")
            },
        ]);
        assert_eq!(cleaned[0].label.as_deref(), Some("Orca 语音"));
        assert_eq!(cleaned[1].label.as_deref(), Some("ab"));
        assert_eq!(cleaned[2].label, None);
        assert_eq!(cleaned[3].label.as_deref(), Some("123456789012"));
        assert_eq!(
            cleaned[4]
                .label
                .as_deref()
                .map(|label| label.chars().count()),
            Some(SHORTCUT_LABEL_MAX)
        );
    }

    #[test]
    fn shortcuts_are_capped_at_twelve() {
        let raw: Vec<ShortcutBinding> = (0..20)
            .map(|index| shortcut(&format!("id-{index}"), "e"))
            .collect();
        let cleaned = sanitize_shortcuts(&raw);
        assert_eq!(cleaned.len(), SHORTCUT_MAX);
        assert_eq!(cleaned[11].id, "id-11");
    }

    #[test]
    fn a_bad_shortcut_entry_does_not_reset_other_settings() {
        let path = temp_path("shortcuts-tolerant");
        std::fs::write(
            &path,
            r#"{"insert_mode":"type","send_mode":"manual","max_records":8,
                "shortcuts":[42,"nope",{"id":"bad","key":"esc"},
                {"id":"ok","label":"  Orca 语音  ","key":"e","mods":{"ctrl":true,"alt":1,"meta":true}},
                {"id":"wrong","key":7}]}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.insert_mode, InsertMode::Type);
        assert_eq!(settings.send_mode, SendMode::Manual);
        assert_eq!(settings.max_records, 8);
        assert_eq!(settings.shortcuts.len(), 1);
        let item = &settings.shortcuts[0];
        assert_eq!(item.id, "ok");
        assert_eq!(item.label.as_deref(), Some("Orca 语音"));
        assert_eq!(item.key, "e");
        assert_eq!(
            item.mods,
            ShortcutMods {
                ctrl: true,
                alt: false,
                shift: false,
                meta: true
            }
        );
        std::fs::write(&path, r#"{"insert_mode":"type","shortcuts":"nope"}"#).unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.insert_mode, InsertMode::Type);
        assert!(settings.shortcuts.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn shortcuts_json_matches_the_phone_contract() {
        let labeled = ShortcutBinding {
            id: "orca".into(),
            label: Some("Orca 语音".into()),
            key: "e".into(),
            mods: ShortcutMods {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
            },
        };
        let value = shortcuts_json(&[labeled, shortcut("f11", "f11")]);
        let items = value["shortcuts"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "orca");
        assert_eq!(items[0]["label"], "Orca 语音");
        assert_eq!(items[0]["key"], "e");
        assert_eq!(items[0]["mods"]["ctrl"], true);
        assert_eq!(items[0]["mods"]["alt"], false);
        assert_eq!(items[0]["mods"]["shift"], false);
        assert_eq!(items[0]["mods"]["meta"], false);
        assert!(items[1].get("label").is_none());
        assert_eq!(shortcuts_json(&[])["shortcuts"], serde_json::json!([]));
    }
}
