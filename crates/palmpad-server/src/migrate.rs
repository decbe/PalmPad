//! Import configuration from the legacy Python PhoneMic app.
//!
//! The old app kept three JSON files in `<local-app-data>/PhoneMic/config/`:
//!
//! | File | Contents |
//! |---|---|
//! | `dictionary.json` | recognition-error rewrites (`literal`/`whole`/`regex`) |
//! | `commands.json` | voice commands (`exact`/`prefix`/`regex` → `key`/`exec`) |
//! | `settings.json` | HUD, tray, network, auth and phone preferences |
//!
//! The first two are almost identical to the new format, so importing them is
//! mostly validation and normalisation (ids, defaults, dropped-invalid rules).
//! `settings.json` needs a real mapping: most legacy keys (HUD, tray, network,
//! auth method, language) have no counterpart, and the phone-facing keys map
//! onto [`Settings`].
//!
//! Everything is reported: imported, rewritten, dropped, and rejected. A silent
//! importer is worse than no importer, because the user cannot tell whether
//! their commands came across.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::commands::{DictionaryEntry, VoiceCommand};
use crate::settings::{sanitize_quick_actions, InsertMode, QuickAction, SendMode, Settings};

/// What happened to one item (or one settings key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
    /// Copied unchanged.
    Imported,
    /// Copied after normalisation (id assigned, defaults filled).
    Rewritten,
    /// Not representable in the new format.
    Dropped,
    /// Invalid and refused (missing required field, bad type).
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportNote {
    pub kind: String,
    pub name: String,
    pub fate: Fate,
    pub detail: String,
}

impl ImportNote {
    fn new(kind: &str, name: impl Into<String>, fate: Fate, detail: impl Into<String>) -> Self {
        Self {
            kind: kind.to_owned(),
            name: name.into(),
            fate,
            detail: detail.into(),
        }
    }
}

/// The result of reading a legacy config directory.
#[derive(Debug, Clone, Default)]
pub struct Imported {
    pub dictionary: Vec<DictionaryEntry>,
    pub commands: Vec<VoiceCommand>,
    pub settings: Settings,
    pub notes: Vec<ImportNote>,
}

impl Imported {
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let count = |fate: Fate| self.notes.iter().filter(|note| note.fate == fate).count();
        (
            count(Fate::Imported),
            count(Fate::Rewritten),
            count(Fate::Dropped),
            count(Fate::Rejected),
        )
    }

    /// A human-readable report, one line per item.
    pub fn report(&self) -> String {
        let rewritten = |kind: &str| {
            self.notes
                .iter()
                .filter(|n| n.kind == kind && n.fate == Fate::Rewritten)
                .count()
        };
        let mut out = String::new();
        out.push_str(&format!(
            "dictionary: {} kept ({} rewritten)\n",
            self.dictionary.len(),
            rewritten("dictionary")
        ));
        out.push_str(&format!(
            "commands:   {} kept ({} rewritten)\n",
            self.commands.len(),
            rewritten("commands")
        ));
        let dropped = self
            .notes
            .iter()
            .filter(|n| n.fate == Fate::Dropped)
            .count();
        let rejected = self
            .notes
            .iter()
            .filter(|n| n.fate == Fate::Rejected)
            .count();
        out.push_str(&format!(
            "settings:   {} keys kept, {dropped} dropped, {rejected} rejected\n",
            self.settings_key_count()
        ));
        if !self.notes.is_empty() {
            out.push_str("\nnotes:\n");
            for note in &self.notes {
                out.push_str(&format!(
                    "  [{:?}] {} {}: {}\n",
                    note.fate, note.kind, note.name, note.detail
                ));
            }
        }
        out
    }

    fn settings_key_count(&self) -> usize {
        7 + self.settings.extra.len()
    }
}

/// Find the legacy config directory for the current user.
///
/// Mirrors `phonemic/utils/paths.py`: `%LOCALAPPDATA%` on Windows,
/// `$XDG_DATA_HOME` (or `~/.local/share`) elsewhere, then `PhoneMic/config`.
pub fn default_legacy_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(PathBuf::from)
                    .map(|home| home.join("AppData").join("Local"))
            })
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
    }?;
    Some(base.join("PhoneMic").join("config"))
}

/// Read every legacy file under `dir`. Missing files are not an error: an app
/// that never saved a dictionary simply has nothing to import.
pub fn read_legacy(dir: &Path) -> Imported {
    let mut imported = Imported {
        settings: Settings::default(),
        ..Imported::default()
    };

    match read_json(&dir.join("dictionary.json")) {
        Ok(Some(value)) => imported.dictionary = import_dictionary(value, &mut imported.notes),
        Ok(None) => imported.notes.push(ImportNote::new(
            "dictionary",
            "dictionary.json",
            Fate::Dropped,
            "file not found",
        )),
        Err(error) => imported.notes.push(ImportNote::new(
            "dictionary",
            "dictionary.json",
            Fate::Rejected,
            error,
        )),
    }

    match read_json(&dir.join("commands.json")) {
        Ok(Some(value)) => imported.commands = import_commands(value, &mut imported.notes),
        Ok(None) => imported.notes.push(ImportNote::new(
            "commands",
            "commands.json",
            Fate::Dropped,
            "file not found",
        )),
        Err(error) => imported.notes.push(ImportNote::new(
            "commands",
            "commands.json",
            Fate::Rejected,
            error,
        )),
    }

    match read_json(&dir.join("settings.json")) {
        Ok(Some(value)) => imported.settings = import_settings(value, &mut imported.notes),
        Ok(None) => imported.notes.push(ImportNote::new(
            "settings",
            "settings.json",
            Fate::Dropped,
            "file not found; new defaults are used",
        )),
        Err(error) => imported.notes.push(ImportNote::new(
            "settings",
            "settings.json",
            Fate::Rejected,
            error,
        )),
    }

    imported
}

fn read_json(path: &Path) -> Result<Option<Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("invalid JSON: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("cannot read: {error}")),
    }
}

/// Legacy dictionary entries.
///
/// The shape is `[{id, name, matchType, pattern, replacement, enabled}]`, which
/// is what the new format reads too. What differs is tolerance: the legacy app
/// filled in defaults and repaired duplicate ids, so the importer does the same
/// and says so.
pub fn import_dictionary(value: Value, notes: &mut Vec<ImportNote>) -> Vec<DictionaryEntry> {
    let Value::Array(items) = value else {
        notes.push(ImportNote::new(
            "dictionary",
            "dictionary.json",
            Fate::Rejected,
            "root element must be a list",
        ));
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let label = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("#{index}"));
        let Some(object) = item.as_object() else {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                "entry is not an object",
            ));
            continue;
        };
        let Some(match_type) = object.get("matchType").and_then(Value::as_str) else {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                "missing matchType",
            ));
            continue;
        };
        if !matches!(match_type, "literal" | "whole" | "regex") {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                format!("unknown matchType '{match_type}'"),
            ));
            continue;
        }
        let Some(pattern) = object.get("pattern").and_then(Value::as_str) else {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                "missing pattern",
            ));
            continue;
        };
        if pattern.is_empty() {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                "empty pattern would rewrite everything",
            ));
            continue;
        }
        if match_type == "regex" && regex::Regex::new(pattern).is_err() {
            notes.push(ImportNote::new(
                "dictionary",
                label,
                Fate::Rejected,
                "pattern is not a valid regex",
            ));
            continue;
        }
        let replacement = object
            .get("replacement")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let enabled = object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let mut id = object
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mut rewritten: Vec<String> = Vec::new();
        if id.is_empty() {
            id = fresh_id(&seen, pattern);
            rewritten.push("assigned an id".to_string());
        } else if !seen.insert(id.clone()) {
            let old = id.clone();
            id = fresh_id(&seen, pattern);
            rewritten.push(format!("duplicate id '{old}' replaced with '{id}'"));
        }
        seen.insert(id.clone());
        if !object.contains_key("replacement") {
            rewritten.push("no replacement (deletes the match)".to_string());
        }
        if !object.contains_key("enabled") {
            rewritten.push("enabled defaulted to true".to_string());
        }

        let fate = if rewritten.is_empty() {
            Fate::Imported
        } else {
            Fate::Rewritten
        };
        notes.push(ImportNote::new(
            "dictionary",
            label,
            fate,
            rewritten.join("; "),
        ));
        out.push(DictionaryEntry {
            id,
            name: object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            match_type: match_type.to_owned(),
            pattern: pattern.to_owned(),
            replacement,
            enabled,
        });
    }
    out
}

/// Legacy voice commands.
pub fn import_commands(value: Value, notes: &mut Vec<ImportNote>) -> Vec<VoiceCommand> {
    let Value::Array(items) = value else {
        notes.push(ImportNote::new(
            "commands",
            "commands.json",
            Fate::Rejected,
            "root element must be a list",
        ));
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (index, item) in items.into_iter().enumerate() {
        let label = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("#{index}"));
        let Some(object) = item.as_object() else {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "entry is not an object",
            ));
            continue;
        };
        let Some(match_type) = object.get("matchType").and_then(Value::as_str) else {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "missing matchType",
            ));
            continue;
        };
        if !matches!(match_type, "exact" | "prefix" | "regex") {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                format!("unknown matchType '{match_type}'"),
            ));
            continue;
        }
        let Some(pattern) = object.get("matchPattern").and_then(Value::as_str) else {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "missing matchPattern",
            ));
            continue;
        };
        if pattern.is_empty() {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "empty matchPattern matches every phrase",
            ));
            continue;
        }
        if match_type == "regex" && regex::Regex::new(pattern).is_err() {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "matchPattern is not a valid regex",
            ));
            continue;
        }
        let Some(action_type) = object.get("actionType").and_then(Value::as_str) else {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                "missing actionType",
            ));
            continue;
        };
        if !matches!(action_type, "key" | "exec") {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                format!("unknown actionType '{action_type}'"),
            ));
            continue;
        }
        let action_params = object
            .get("actionParams")
            .and_then(Value::as_str)
            .unwrap_or("");
        if action_params.trim().is_empty() {
            notes.push(ImportNote::new(
                "commands",
                label,
                Fate::Rejected,
                format!("{action_type} action has no params"),
            ));
            continue;
        }
        let enabled = object
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let mut id = object
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let mut rewritten: Vec<String> = Vec::new();
        if id.is_empty() {
            id = fresh_id(&seen, pattern);
            rewritten.push("assigned an id".to_string());
        } else if !seen.insert(id.clone()) {
            let old = id.clone();
            id = fresh_id(&seen, pattern);
            rewritten.push(format!("duplicate id '{old}' replaced with '{id}'"));
        }
        seen.insert(id.clone());
        if !object.contains_key("enabled") {
            rewritten.push("enabled defaulted to true".to_string());
        }
        // `exec` in the legacy app could use a shell; the new runner does not.
        if action_type == "exec" && action_params.contains(['|', '>', '&']) {
            rewritten.push("shell metacharacters run as plain arguments (no shell)".to_string());
        }

        let fate = if rewritten.is_empty() {
            Fate::Imported
        } else {
            Fate::Rewritten
        };
        notes.push(ImportNote::new(
            "commands",
            label,
            fate,
            rewritten.join("; "),
        ));
        out.push(VoiceCommand {
            id,
            name: object
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            match_type: match_type.to_owned(),
            match_pattern: pattern.to_owned(),
            action_type: action_type.to_owned(),
            action_params: action_params.to_owned(),
            enabled,
        });
    }
    out
}

/// Legacy `settings.json` → [`Settings`].
///
/// Only the phone-facing keys survive; everything else is reported as dropped
/// with a reason, so the user knows the HUD/tray/network settings did not move.
pub fn import_settings(value: Value, notes: &mut Vec<ImportNote>) -> Settings {
    let Value::Object(object) = value else {
        notes.push(ImportNote::new(
            "settings",
            "settings.json",
            Fate::Rejected,
            "root element must be an object",
        ));
        return Settings::default();
    };

    let mut settings = Settings::default();

    // ---- 上屏方式 ----
    if let Some(raw) = object.get("text_input_mode") {
        match raw.as_str() {
            Some(mode @ ("paste" | "type" | "direct")) => {
                settings.insert_mode = InsertMode::parse(mode);
                notes.push(ImportNote::new(
                    "settings",
                    "text_input_mode",
                    Fate::Imported,
                    format!("insert mode '{mode}'"),
                ));
            }
            Some(other) => {
                settings.insert_mode = InsertMode::Paste;
                notes.push(ImportNote::new(
                    "settings",
                    "text_input_mode",
                    Fate::Rewritten,
                    format!("unknown value '{other}', using paste"),
                ));
            }
            None => notes.push(ImportNote::new(
                "settings",
                "text_input_mode",
                Fate::Rejected,
                "not a string; using paste",
            )),
        }
    }

    // ---- 手机发送方式 ----
    if let Some(raw) = object.get("mobile_send_mode") {
        match raw.as_str() {
            Some("") => {
                settings.send_mode = SendMode::Auto;
                notes.push(ImportNote::new(
                    "settings",
                    "mobile_send_mode",
                    Fate::Imported,
                    "unset means auto",
                ));
            }
            Some(mode @ ("auto" | "manual")) => {
                settings.send_mode = SendMode::parse(mode);
                notes.push(ImportNote::new(
                    "settings",
                    "mobile_send_mode",
                    Fate::Imported,
                    format!("send mode '{mode}'"),
                ));
            }
            Some(other) => {
                notes.push(ImportNote::new(
                    "settings",
                    "mobile_send_mode",
                    Fate::Rewritten,
                    format!("unknown value '{other}', using auto"),
                ));
            }
            None => notes.push(ImportNote::new(
                "settings",
                "mobile_send_mode",
                Fate::Rejected,
                "not a string; using auto",
            )),
        }
    }

    // ---- 聊天记录上限 ----
    if let Some(raw) = object.get("mobile_max_records") {
        match raw.as_i64() {
            Some(value) if !raw.is_boolean() => {
                let clamped = value.clamp(
                    crate::settings::MOBILE_MAX_RECORDS_MIN,
                    crate::settings::MOBILE_MAX_RECORDS_MAX,
                );
                settings.max_records = clamped;
                let fate = if clamped == value {
                    Fate::Imported
                } else {
                    Fate::Rewritten
                };
                notes.push(ImportNote::new(
                    "settings",
                    "mobile_max_records",
                    fate,
                    format!("{clamped} (legacy range {value})"),
                ));
            }
            _ => notes.push(ImportNote::new(
                "settings",
                "mobile_max_records",
                Fate::Rejected,
                "not an integer; keeping the default 10",
            )),
        }
    }

    // ---- 手机界面偏好 ----
    for (legacy_key, target) in [
        ("mobile_show_clear_btn", "show_clear_button"),
        ("mobile_show_quick_bar", "show_quick_bar"),
        ("mobile_resend_confirm", "resend_confirm"),
    ] {
        if let Some(raw) = object.get(legacy_key) {
            match raw.as_bool() {
                Some(value) => {
                    match target {
                        "show_clear_button" => settings.show_clear_button = value,
                        "show_quick_bar" => settings.show_quick_bar = value,
                        _ => settings.resend_confirm = value,
                    }
                    notes.push(ImportNote::new(
                        "settings",
                        legacy_key,
                        Fate::Imported,
                        format!("{target} = {value}"),
                    ));
                }
                None => notes.push(ImportNote::new(
                    "settings",
                    legacy_key,
                    Fate::Rejected,
                    "not a boolean; keeping the default",
                )),
            }
        }
    }

    // ---- 快捷按钮行 ----
    if let Some(raw) = object.get("mobile_quick_actions") {
        match import_quick_actions(raw) {
            Some(actions) => {
                let cleaned = sanitize_quick_actions(&actions);
                let fate = if cleaned.len() == actions.len() {
                    Fate::Imported
                } else {
                    Fate::Rewritten
                };
                let dropped = actions.len().saturating_sub(cleaned.len());
                settings.quick_actions = cleaned;
                notes.push(ImportNote::new(
                    "settings",
                    "mobile_quick_actions",
                    fate,
                    if dropped == 0 {
                        format!("{} buttons", settings.quick_actions.len())
                    } else {
                        format!(
                            "{} buttons kept, {dropped} invalid or over the six-button limit",
                            settings.quick_actions.len()
                        )
                    },
                ));
            }
            None => notes.push(ImportNote::new(
                "settings",
                "mobile_quick_actions",
                Fate::Rejected,
                "not a list of {keys, label?}; keeping the default row",
            )),
        }
    }

    // ---- 其余键 ----
    for key in object.keys() {
        if matches!(
            key.as_str(),
            "text_input_mode"
                | "mobile_send_mode"
                | "mobile_max_records"
                | "mobile_show_clear_btn"
                | "mobile_show_quick_bar"
                | "mobile_resend_confirm"
                | "mobile_quick_actions"
        ) {
            continue;
        }
        let reason = match key.as_str() {
            "hud_timeout_sec" | "hud_font_size" | "hud_escape_enabled" => {
                "the HUD is not built in the Rust app yet"
            }
            "close_action" => "tray/close behaviour is part of the desktop shell, not settings",
            "network_selection_mode" | "last_network_mac" => {
                "network selection is automatic; the QR carries the address"
            }
            "auto_start_silent" => "autostart belongs to the installer",
            "auth_method" => {
                "the new protocol always uses Noise with a 6-digit code and a one-time token"
            }
            "language" => "the UI follows the system language",
            "e2ee_algorithm" => "encryption is fixed to Noise + XChaCha20-Poly1305",
            _ => "unknown to this build",
        };
        notes.push(ImportNote::new("settings", key, Fate::Dropped, reason));
    }

    settings
}

/// Legacy quick actions are `[{keys, label?}]`. Return `None` when the shape is
/// unusable, so the caller keeps the default row.
pub fn import_quick_actions(value: &Value) -> Option<Vec<QuickAction>> {
    let Value::Array(items) = value else {
        return None;
    };
    let mut out = Vec::new();
    for item in items {
        let object = item.as_object()?;
        let keys = object.get("keys")?.as_str()?.to_owned();
        let label = match object.get("label") {
            Some(Value::String(text)) => Some(text.clone()),
            Some(Value::Null) | None => None,
            Some(_) => return None,
        };
        out.push(QuickAction { keys, label });
    }
    Some(out)
}

/// Deterministic-ish id from the pattern, with a counter for collisions.
fn fresh_id(seen: &HashSet<String>, pattern: &str) -> String {
    let slug: String = pattern
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .take(12)
        .collect::<String>()
        .to_lowercase();
    let base = if slug.is_empty() {
        "entry".to_string()
    } else {
        slug
    };
    let mut candidate = base.clone();
    let mut counter = 2;
    while seen.contains(&candidate) {
        candidate = format!("{base}-{counter}");
        counter += 1;
    }
    candidate
}

/// Write the imported config into `dir`, returning the files written.
///
/// `replace = false` refuses to overwrite an existing file and reports it
/// instead, so running the importer twice cannot destroy hand-edited rules.
pub fn write_imported(
    imported: &Imported,
    dir: &Path,
    replace: bool,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    let mut written = Vec::new();

    let targets: [(&str, String); 3] = [
        (
            "dictionary.json",
            serde_json::to_string_pretty(&imported.dictionary)
                .map_err(|error| error.to_string())?,
        ),
        (
            "commands.json",
            serde_json::to_string_pretty(&imported.commands).map_err(|error| error.to_string())?,
        ),
        (
            "settings.json",
            serde_json::to_string_pretty(&imported.settings).map_err(|error| error.to_string())?,
        ),
    ];

    for (name, body) in targets {
        let path = dir.join(name);
        if path.exists() && !replace {
            return Err(format!(
                "{} already exists; pass --replace to overwrite it",
                path.display()
            ));
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, body)
            .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
        std::fs::rename(&temp, &path)
            .map_err(|error| format!("cannot replace {}: {error}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

/// Serialise an import report as JSON for `--report`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ImportReport {
    pub dictionary: usize,
    pub commands: usize,
    pub settings: Settings,
    pub notes: Vec<ImportNote>,
}

impl From<&Imported> for ImportReport {
    fn from(imported: &Imported) -> Self {
        Self {
            dictionary: imported.dictionary.len(),
            commands: imported.commands.len(),
            settings: imported.settings.clone(),
            notes: imported.notes.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-migrate-{name}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn imports_a_legacy_dictionary() {
        let mut notes = Vec::new();
        let entries = import_dictionary(
            json!([
                {"id": "a1", "name": "你好", "matchType": "literal", "pattern": "泥号", "replacement": "你好", "enabled": true},
                {"id": "a2", "name": "整句", "matchType": "whole", "pattern": "打开", "replacement": "打开。", "enabled": false}
            ]),
            &mut notes,
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].pattern, "泥号");
        assert_eq!(entries[0].replacement, "你好");
        assert!(!entries[1].enabled);
        assert!(notes.iter().all(|note| note.fate == Fate::Imported));
    }

    #[test]
    fn fills_missing_dictionary_fields_and_reports_it() {
        let mut notes = Vec::new();
        let entries = import_dictionary(
            json!([{"name": "无 id", "matchType": "literal", "pattern": "abc"}]),
            &mut notes,
        );
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].id.is_empty());
        assert!(entries[0].enabled, "missing enabled defaults to true");
        assert_eq!(entries[0].replacement, "");
        assert!(notes.iter().any(|note| note.fate == Fate::Rewritten));
    }

    #[test]
    fn repairs_duplicate_dictionary_ids() {
        let mut notes = Vec::new();
        let entries = import_dictionary(
            json!([
                {"id": "same", "name": "一", "matchType": "literal", "pattern": "a", "replacement": "b"},
                {"id": "same", "name": "二", "matchType": "literal", "pattern": "c", "replacement": "d"}
            ]),
            &mut notes,
        );
        assert_eq!(entries.len(), 2);
        assert_ne!(entries[0].id, entries[1].id);
        assert!(notes
            .iter()
            .any(|note| note.detail.contains("duplicate id")));
    }

    #[test]
    fn rejects_invalid_dictionary_entries() {
        let mut notes = Vec::new();
        let entries = import_dictionary(
            json!([
                {"name": "缺类型", "pattern": "a"},
                {"name": "坏类型", "matchType": "fuzzy", "pattern": "a"},
                {"name": "空模式", "matchType": "literal", "pattern": ""},
                {"name": "坏正则", "matchType": "regex", "pattern": "(["},
                "not an object"
            ]),
            &mut notes,
        );
        assert!(entries.is_empty());
        assert_eq!(notes.iter().filter(|n| n.fate == Fate::Rejected).count(), 5);
    }

    #[test]
    fn imports_legacy_commands() {
        let mut notes = Vec::new();
        let commands = import_commands(
            json!([
                {"id": "c1", "name": "保存", "matchType": "exact", "matchPattern": "保存",
                 "actionType": "key", "actionParams": "ctrl+s", "enabled": true},
                {"id": "c2", "name": "打开浏览器", "matchType": "prefix", "matchPattern": "打开",
                 "actionType": "exec", "actionParams": "firefox", "enabled": true},
                {"id": "c3", "name": "时间", "matchType": "regex", "matchPattern": "几点了",
                 "actionType": "key", "actionParams": "\"{time}\", enter", "enabled": false}
            ]),
            &mut notes,
        );
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].action_params, "ctrl+s");
        assert_eq!(commands[1].action_type, "exec");
        assert!(!commands[2].enabled);
    }

    #[test]
    fn rejects_commands_without_a_usable_action() {
        let mut notes = Vec::new();
        let commands = import_commands(
            json!([
                {"name": "空动作", "matchType": "exact", "matchPattern": "x", "actionType": "key", "actionParams": ""},
                {"name": "坏动作", "matchType": "exact", "matchPattern": "x", "actionType": "shell", "actionParams": "ls"},
                {"name": "空模式", "matchType": "exact", "matchPattern": "", "actionType": "key", "actionParams": "enter"},
                {"name": "坏正则", "matchType": "regex", "matchPattern": "([", "actionType": "key", "actionParams": "enter"}
            ]),
            &mut notes,
        );
        assert!(commands.is_empty());
        assert_eq!(notes.iter().filter(|n| n.fate == Fate::Rejected).count(), 4);
    }

    #[test]
    fn flags_shell_metacharacters_in_exec_commands() {
        let mut notes = Vec::new();
        let commands = import_commands(
            json!([{"name": "管道", "matchType": "exact", "matchPattern": "列目录",
                    "actionType": "exec", "actionParams": "ls | head"}]),
            &mut notes,
        );
        assert_eq!(commands.len(), 1);
        assert!(notes
            .iter()
            .any(|note| note.detail.contains("no shell") && note.fate == Fate::Rewritten));
    }

    #[test]
    fn maps_the_settings_that_still_matter() {
        let mut notes = Vec::new();
        let settings = import_settings(
            json!({
                "text_input_mode": "direct",
                "mobile_send_mode": "manual",
                "mobile_max_records": 30,
                "mobile_show_clear_btn": false,
                "mobile_show_quick_bar": true,
                "mobile_resend_confirm": false,
                "mobile_quick_actions": [
                    {"keys": "ctrl+a, delete", "label": "清空"},
                    {"keys": "ctrl+z"}
                ]
            }),
            &mut notes,
        );
        assert_eq!(settings.insert_mode, InsertMode::Direct);
        assert_eq!(settings.send_mode, SendMode::Manual);
        assert_eq!(settings.max_records, 30);
        assert!(!settings.show_clear_button);
        assert!(settings.show_quick_bar);
        assert!(!settings.resend_confirm);
        assert_eq!(settings.quick_actions.len(), 2);
        assert_eq!(settings.quick_actions[0].label.as_deref(), Some("清空"));
        assert!(settings.extra.is_empty());
    }

    #[test]
    fn reports_legacy_only_settings_as_dropped_with_a_reason() {
        let mut notes = Vec::new();
        let settings = import_settings(
            json!({
                "hud_timeout_sec": 5,
                "hud_font_size": "system",
                "close_action": "tray",
                "network_selection_mode": "last",
                "last_network_mac": "aa:bb",
                "auto_start_silent": true,
                "auth_method": "url_fragment",
                "language": "zh_CN",
                "e2ee_algorithm": "xsalsa20"
            }),
            &mut notes,
        );
        assert_eq!(settings, Settings::default());
        let dropped: Vec<&str> = notes
            .iter()
            .filter(|note| note.fate == Fate::Dropped)
            .map(|note| note.name.as_str())
            .collect();
        assert_eq!(dropped.len(), 9);
        assert!(notes
            .iter()
            .any(|note| note.name == "hud_font_size" && note.detail.contains("HUD")));
        assert!(notes
            .iter()
            .any(|note| note.name == "auth_method" && note.detail.contains("Noise")));
    }

    #[test]
    fn rewrites_out_of_range_settings_values() {
        let mut notes = Vec::new();
        let settings = import_settings(
            json!({"text_input_mode": "telepathy", "mobile_send_mode": "sometimes", "mobile_max_records": 500}),
            &mut notes,
        );
        assert_eq!(settings.insert_mode, InsertMode::Paste);
        assert_eq!(settings.send_mode, SendMode::Auto);
        assert_eq!(settings.max_records, 50);
        assert_eq!(
            notes.iter().filter(|n| n.fate == Fate::Rewritten).count(),
            3
        );
    }

    #[test]
    fn rejects_wrong_types_without_failing_the_import() {
        let mut notes = Vec::new();
        let settings = import_settings(
            json!({"text_input_mode": 3, "mobile_send_mode": [], "mobile_max_records": true,
                   "mobile_show_quick_bar": "yes", "mobile_quick_actions": {"keys": "x"}}),
            &mut notes,
        );
        assert_eq!(settings, Settings::default());
        assert_eq!(notes.iter().filter(|n| n.fate == Fate::Rejected).count(), 5);
    }

    #[test]
    fn reads_a_legacy_directory_end_to_end() {
        let dir = temp_dir("dir");
        std::fs::write(
            dir.join("dictionary.json"),
            r#"[{"name":"错字","matchType":"literal","pattern":"泥号","replacement":"你好"}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("commands.json"),
            r#"[{"name":"保存","matchType":"exact","matchPattern":"保存","actionType":"key","actionParams":"ctrl+s"}]"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"text_input_mode":"type","hud_timeout_sec":5}"#,
        )
        .unwrap();

        let imported = read_legacy(&dir);
        assert_eq!(imported.dictionary.len(), 1);
        assert_eq!(imported.commands.len(), 1);
        assert_eq!(imported.settings.insert_mode, InsertMode::Type);
        assert!(imported
            .notes
            .iter()
            .any(|note| note.name == "hud_timeout_sec" && note.fate == Fate::Dropped));
        let report = imported.report();
        assert!(report.contains("dictionary: 1 kept"));
        assert!(report.contains("commands:   1 kept"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_legacy_directory_is_reported_not_fatal() {
        let dir = temp_dir("empty");
        let imported = read_legacy(&dir);
        assert!(imported.dictionary.is_empty());
        assert!(imported.commands.is_empty());
        assert_eq!(imported.settings, Settings::default());
        assert_eq!(imported.notes.len(), 3, "one note per missing file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_imported_refuses_to_clobber_without_replace() {
        let source = temp_dir("source");
        std::fs::write(
            source.join("dictionary.json"),
            r#"[{"name":"错字","matchType":"literal","pattern":"泥号","replacement":"你好"}]"#,
        )
        .unwrap();
        let imported = read_legacy(&source);

        let target = temp_dir("target");
        let written = write_imported(&imported, &target, false).unwrap();
        assert_eq!(written.len(), 3);
        assert!(target.join("settings.json").exists());

        let error = write_imported(&imported, &target, false).unwrap_err();
        assert!(error.contains("--replace"), "unexpected error: {error}");
        assert!(write_imported(&imported, &target, true).is_ok());

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn written_files_load_back_into_the_pipeline() {
        let source = temp_dir("roundtrip-src");
        std::fs::write(
            source.join("dictionary.json"),
            r#"[{"name":"错字","matchType":"literal","pattern":"泥号","replacement":"你好"}]"#,
        )
        .unwrap();
        std::fs::write(
            source.join("commands.json"),
            r#"[{"name":"保存","matchType":"exact","matchPattern":"保存","actionType":"key","actionParams":"ctrl+s"}]"#,
        )
        .unwrap();
        std::fs::write(
            source.join("settings.json"),
            r#"{"text_input_mode":"direct"}"#,
        )
        .unwrap();
        let imported = read_legacy(&source);

        let target = temp_dir("roundtrip-dst");
        write_imported(&imported, &target, false).unwrap();

        let pipeline = crate::commands::load_from_dir(&target);
        assert_eq!(pipeline.dictionary_len(), 1);
        assert_eq!(pipeline.command_len(), 1);
        assert_eq!(pipeline.apply_dictionary("泥号"), "你好");
        let settings = Settings::load(&target.join("settings.json"));
        assert_eq!(settings.insert_mode, InsertMode::Direct);

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn legacy_settings_without_audio_field_load_defaults_losslessly() {
        let dir = temp_dir("legacy-no-audio");
        let legacy = r#"{
            "insert_mode": "direct",
            "send_mode": "manual",
            "max_records": 42,
            "show_quick_bar": true,
            "hud_font_size": 18
        }"#;
        std::fs::write(dir.join("settings.json"), legacy).unwrap();
        let settings = Settings::load(&dir.join("settings.json"));
        assert_eq!(settings.insert_mode, InsertMode::Direct);
        assert_eq!(settings.send_mode, SendMode::Manual);
        assert_eq!(settings.max_records, 42);
        assert!(settings.show_quick_bar);
        assert_eq!(
            settings.extra.get("hud_font_size"),
            Some(&serde_json::json!(18))
        );
        assert_eq!(settings.audio, palmpad_audio::AudioSettings::default());
        assert!(!settings.audio.enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1_audio_settings_load_with_p2_defaults_and_keep_chain_order() {
        use palmpad_audio::stage::StageKind;

        let dir = temp_dir("p1-audio");
        let p1 = r#"{
            "audio": {
                "enabled": true,
                "preset": "stream",
                "chain": ["hpf", "denoise", "agc", "limiter"],
                "hpf": { "enabled": true, "cutoff_hz": 60.0 },
                "denoise": { "enabled": true, "strength": 0.65, "floor_preserve": 0.08 },
                "agc": {
                    "enabled": true,
                    "target_dbfs": -16.0,
                    "max_gain_db": 18.0,
                    "attack_ms": 20.0,
                    "release_ms": 300.0,
                    "silence_gate_dbfs": -50.0
                },
                "limiter": { "enabled": true, "ceiling_dbfs": -0.5, "release_ms": 50.0 }
            }
        }"#;
        std::fs::write(dir.join("settings.json"), p1).unwrap();
        let settings = Settings::load(&dir.join("settings.json"));
        assert!(settings.audio.enabled);
        assert_eq!(settings.audio.preset, palmpad_audio::AudioPreset::Stream);
        assert_eq!(settings.audio.hpf.cutoff_hz, 60.0);
        assert_eq!(settings.audio.denoise.strength, 0.65);
        // P2 stages load with neutral defaults and stay off.
        assert!(!settings.audio.polarity.enabled);
        assert!(!settings.audio.gate.enabled);
        assert!(!settings.audio.expander.enabled);
        assert!(!settings.audio.eq3.enabled);
        assert!(!settings.audio.eq31.enabled);
        assert_eq!(
            settings.audio.eq31.gains_db,
            [0.0; palmpad_audio::params::EQ31_BANDS]
        );
        assert!(!settings.audio.comp.enabled);
        assert!(!settings.audio.upward.enabled);
        assert!(!settings.audio.denoise.high_quality);
        // The saved P1 order is preserved and missing kinds are appended.
        assert_eq!(
            &settings.audio.chain[..4],
            &[
                StageKind::Hpf,
                StageKind::Denoise,
                StageKind::Agc,
                StageKind::Limiter
            ]
        );
        assert_eq!(settings.audio.chain.len(), StageKind::COUNT);
        for kind in StageKind::ALL {
            assert!(settings.audio.chain.contains(&kind), "missing {kind:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
