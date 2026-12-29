//! Diagnostics: what this install is, what it loaded, and what it has done.
//!
//! `palmpad diagnose` prints this, `--json` emits it for tooling, and
//! `--export FILE` writes the same report as a bundle for a bug report.
//!
//! The report is built to be safe to share. It never carries recognised text,
//! clipboard content, file bytes or a device's full public key, and audit
//! detail keys that could carry content (`text`, `content`, `clipboard`,
//! `payload`, `keys`, …) are blanked before they are printed.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

use crate::commands;
use crate::devices::Device;
use crate::settings::Settings;

/// How many audit lines `diagnose` shows by default.
pub const DEFAULT_AUDIT_TAIL: usize = 20;
/// Upper bound for `--audit-tail`, so a report stays readable.
pub const MAX_AUDIT_TAIL: usize = 500;
/// Bytes kept from a device's public key. Enough to tell two devices apart,
/// not enough to be a key.
pub const DEVICE_KEY_PREFIX_BYTES: usize = 4;

/// Audit detail keys blanked in a report. Matching is case-insensitive and by
/// substring, so `clipboard_text` is covered by `clipboard` and `text`.
pub const REDACTED_KEYS: &[&str] = &[
    "text",
    "content",
    "clipboard",
    "payload",
    "keys",
    "secret",
    "token",
    "password",
];

/// Audit files up to this size are read whole so the total line count is exact.
const FULL_AUDIT_READ: u64 = 8 * 1024 * 1024;
/// For larger files only the end is read; the total line count is then unknown.
const TAIL_WINDOW: u64 = 256 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct AppSection {
    pub name: &'static str,
    pub version: &'static str,
    pub protocol: u16,
    /// Whether the Opus/PipeWire audio lane was compiled in.
    pub audio_feature: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlatformSection {
    pub os: &'static str,
    pub arch: &'static str,
    pub family: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathEntry {
    pub name: &'static str,
    pub path: PathBuf,
    pub exists: bool,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ConfigSection {
    pub dictionary: usize,
    pub commands: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SettingsSection {
    pub insert_mode: String,
    pub send_mode: String,
    pub max_records: i64,
    pub show_clear_button: bool,
    pub show_quick_bar: bool,
    pub resend_confirm: bool,
    pub quick_actions: usize,
    /// Sanitized audio processing summary (no device names or paths).
    pub audio_enabled: bool,
    pub audio_preset: String,
    /// Keys this build kept but does not interpret (`settings.json` `extra`).
    pub unknown_keys: Vec<String>,
    /// False when the file exists but could not be parsed (defaults are used).
    pub valid: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditSection {
    pub path: PathBuf,
    pub exists: bool,
    pub bytes: u64,
    /// `None` for a very large log where only the tail was read.
    pub total_lines: Option<usize>,
    /// The last events, oldest first, with sensitive detail values blanked.
    pub tail: Vec<Value>,
    /// Lines that were not valid JSON and were skipped.
    pub invalid_lines: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceSection {
    pub id: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub revoked: bool,
    pub created_at: u64,
    pub last_seen: u64,
    /// First 4 bytes of the public key, hex. Never the whole key.
    pub key_prefix: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticReport {
    pub generated_at: u64,
    pub app: AppSection,
    pub platform: PlatformSection,
    pub data_dir: PathBuf,
    pub files: Vec<PathEntry>,
    pub config: ConfigSection,
    pub settings: SettingsSection,
    pub audit: AuditSection,
    pub devices: Vec<DeviceSection>,
    /// `PALMPAD_*` switches in effect, so a report explains its own behaviour.
    pub environment: BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

impl DiagnosticReport {
    /// Collect a report from `data_dir`.
    ///
    /// `devices` comes from the caller because opening the store is the CLI's
    /// job (and must not create a database that does not exist). `warnings`
    /// are callers' own findings, merged with the ones gathered here.
    pub fn collect(
        data_dir: &Path,
        audit_tail: usize,
        devices: Vec<Device>,
        environment: BTreeMap<String, String>,
        mut warnings: Vec<String>,
    ) -> Self {
        let settings_path = data_dir.join("settings.json");
        let dictionary_path = data_dir.join("dictionary.json");
        let commands_path = data_dir.join("commands.json");
        let devices_path = data_dir.join("devices.db");
        let audit_path = data_dir.join("audit.jsonl");

        if !data_dir.is_dir() {
            warnings.push(format!(
                "data directory does not exist: {}",
                data_dir.display()
            ));
        }

        let files = vec![
            path_entry("settings", settings_path.clone()),
            path_entry("dictionary", dictionary_path.clone()),
            path_entry("commands", commands_path.clone()),
            path_entry("devices", devices_path.clone()),
            path_entry("audit", audit_path.clone()),
        ];

        for (path, label) in [
            (&dictionary_path, "dictionary.json"),
            (&commands_path, "commands.json"),
        ] {
            if let Some(warning) = json_array_warning(path, label) {
                warnings.push(warning);
            }
        }

        let pipeline = commands::load_from_dir(data_dir);
        let config = ConfigSection {
            dictionary: pipeline.dictionary_len(),
            commands: pipeline.command_len(),
        };

        let settings_valid = settings_warning(&settings_path).is_none();
        if let Some(warning) = settings_warning(&settings_path) {
            warnings.push(warning);
        }
        let settings = Settings::load(&settings_path);
        let mut unknown_keys: Vec<String> = settings.extra.keys().cloned().collect();
        unknown_keys.sort();
        let settings_section = SettingsSection {
            insert_mode: settings.insert_mode.as_str().to_string(),
            send_mode: settings.send_mode.as_str().to_string(),
            max_records: settings.max_records,
            show_clear_button: settings.show_clear_button,
            show_quick_bar: settings.show_quick_bar,
            resend_confirm: settings.resend_confirm,
            quick_actions: settings.quick_actions.len(),
            audio_enabled: settings.audio.enabled,
            audio_preset: serde_json::to_value(settings.audio.preset)
                .unwrap_or(serde_json::Value::Null)
                .as_str()
                .unwrap_or("unknown")
                .to_string(),
            unknown_keys,
            valid: settings_valid,
        };

        let (audit, audit_warnings) = read_audit_tail(&audit_path, audit_tail);
        warnings.extend(audit_warnings);
        if !audit.exists {
            warnings.push(format!(
                "no audit log at {} (start the server once to create it)",
                audit_path.display()
            ));
        }

        let devices: Vec<DeviceSection> = devices.iter().map(device_section).collect();

        Self {
            generated_at: unix_seconds(),
            app: AppSection {
                name: "palmpad",
                version: env!("CARGO_PKG_VERSION"),
                protocol: palmpad_core::PROTOCOL_VERSION,
                audio_feature: cfg!(feature = "audio"),
            },
            platform: PlatformSection {
                os: std::env::consts::OS,
                arch: std::env::consts::ARCH,
                family: std::env::consts::FAMILY,
            },
            data_dir: data_dir.to_path_buf(),
            files,
            config,
            settings: settings_section,
            audit,
            devices,
            environment,
            warnings,
        }
    }

    /// Write the report as pretty JSON, creating the parent directory.
    pub fn export(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        fs::write(path, text)
    }

    /// The human-readable form `diagnose` prints by default.
    pub fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();

        let _ = writeln!(
            out,
            "{} {} — protocol {}",
            self.app.name, self.app.version, self.app.protocol
        );
        let _ = writeln!(
            out,
            "platform   {} {} ({}); opus audio: {}",
            self.platform.os,
            self.platform.arch,
            self.platform.family,
            if self.app.audio_feature {
                "built in"
            } else {
                "not built"
            }
        );
        let _ = writeln!(
            out,
            "data dir   {} ({})",
            self.data_dir.display(),
            if self.data_dir.is_dir() {
                "present"
            } else {
                "missing"
            }
        );

        let _ = writeln!(out, "files");
        for entry in &self.files {
            let _ = match entry.bytes {
                Some(bytes) => writeln!(
                    out,
                    "  {:<10} {:<40} {}",
                    entry.name,
                    entry.path.display().to_string(),
                    human_bytes(bytes)
                ),
                None => writeln!(
                    out,
                    "  {:<10} {:<40} missing",
                    entry.name,
                    entry.path.display().to_string()
                ),
            };
        }

        let _ = writeln!(
            out,
            "config     {} dictionary, {} commands",
            self.config.dictionary, self.config.commands
        );
        let settings = &self.settings;
        let _ = writeln!(
            out,
            "settings   insert={} send={} max_records={} quick_actions={} audio={} audio_preset={}{}{}",
            settings.insert_mode,
            settings.send_mode,
            settings.max_records,
            settings.quick_actions,
            if settings.audio_enabled { "on" } else { "off" },
            settings.audio_preset,
            if settings.show_quick_bar {
                " quick_bar"
            } else {
                ""
            },
            if settings.valid {
                ""
            } else {
                " INVALID (defaults in use)"
            }
        );
        if !settings.unknown_keys.is_empty() {
            let _ = writeln!(
                out,
                "           unknown keys kept: {}",
                settings.unknown_keys.join(", ")
            );
        }

        let _ = match self.audit.total_lines {
            Some(lines) => writeln!(
                out,
                "audit      {} ({} lines, last {})",
                self.audit.path.display(),
                lines,
                self.audit.tail.len()
            ),
            None => writeln!(
                out,
                "audit      {} ({}, last {})",
                self.audit.path.display(),
                human_bytes(self.audit.bytes),
                self.audit.tail.len()
            ),
        };
        for entry in &self.audit.tail {
            let event = entry
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string();
            let ts = entry.get("ts").and_then(Value::as_u64).unwrap_or(0);
            let device = entry
                .get("device_name")
                .and_then(Value::as_str)
                .unwrap_or("-");
            let detail = entry.get("detail").cloned().unwrap_or(Value::Null);
            let detail = if detail == Value::Null || detail == serde_json::json!({}) {
                String::new()
            } else {
                format!(" {detail}")
            };
            let _ = writeln!(
                out,
                "  {} {:<16} {:<18}{detail}",
                format_timestamp(ts),
                event,
                device
            );
        }

        let _ = writeln!(out, "devices    {}", self.devices.len());
        for device in &self.devices {
            let _ = writeln!(
                out,
                "  {:<20} id={} key={}… scopes={}{} last_seen={}",
                device.name,
                device.id,
                device.key_prefix,
                if device.scopes.is_empty() {
                    "-".to_string()
                } else {
                    device.scopes.join(",")
                },
                if device.revoked { " REVOKED" } else { "" },
                format_timestamp(device.last_seen)
            );
        }

        if !self.environment.is_empty() {
            let _ = writeln!(out, "environment");
            for (key, value) in &self.environment {
                let _ = writeln!(out, "  {key}={value}");
            }
        }

        if !self.warnings.is_empty() {
            let _ = writeln!(out, "warnings");
            for warning in &self.warnings {
                let _ = writeln!(out, "  - {warning}");
            }
        }

        out
    }
}

fn path_entry(name: &'static str, path: PathBuf) -> PathEntry {
    let bytes = fs::metadata(&path).ok().map(|meta| meta.len());
    PathEntry {
        name,
        exists: path.exists(),
        path,
        bytes,
    }
}

fn device_section(device: &Device) -> DeviceSection {
    let prefix_len = device.public_key.len().min(DEVICE_KEY_PREFIX_BYTES);
    DeviceSection {
        id: device.id.clone(),
        name: device.name.clone(),
        scopes: device.scopes.clone(),
        revoked: device.revoked,
        created_at: device.created_at,
        last_seen: device.last_seen,
        key_prefix: hex::encode(&device.public_key[..prefix_len]),
    }
}

/// `dictionary.json` and friends must be a top-level array; a wrong shape means
/// the server silently runs with no rules, which is exactly what a report
/// should surface.
fn json_array_warning(path: &Path, label: &str) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(_)) => None,
        Ok(_) => Some(format!(
            "{label} is not a JSON array; the server ignores it"
        )),
        Err(_) => Some(format!("{label} is not valid JSON; the server ignores it")),
    }
}

fn settings_warning(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Settings>(&text) {
        Ok(_) => None,
        Err(_) => Some("settings.json is not valid; the server falls back to defaults".to_string()),
    }
}

struct AuditRead {
    exists: bool,
    bytes: u64,
    total_lines: Option<usize>,
    tail: Vec<Value>,
    invalid: usize,
}

fn read_audit_tail(path: &Path, max_lines: usize) -> (AuditSection, Vec<String>) {
    let max_lines = max_lines.min(MAX_AUDIT_TAIL);
    let mut warnings = Vec::new();
    let mut read = AuditRead {
        exists: false,
        bytes: 0,
        total_lines: None,
        tail: Vec::new(),
        invalid: 0,
    };

    if let Ok(meta) = fs::metadata(path) {
        read.exists = true;
        read.bytes = meta.len();
        let mut windowed = false;
        let text = if meta.len() <= FULL_AUDIT_READ {
            match fs::read_to_string(path) {
                Ok(text) => {
                    read.total_lines = Some(text.lines().count());
                    text
                }
                Err(error) => {
                    warnings.push(format!("cannot read {}: {error}", path.display()));
                    String::new()
                }
            }
        } else {
            windowed = true;
            match read_tail_window(path, meta.len()) {
                Ok(text) => text,
                Err(error) => {
                    warnings.push(format!("cannot read {}: {error}", path.display()));
                    String::new()
                }
            }
        };

        let mut lines: Vec<&str> = text.lines().collect();
        if windowed && !lines.is_empty() {
            // The first line of a mid-file window is probably cut in half.
            lines.remove(0);
        }
        for line in lines.iter().rev() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(value) => {
                    if read.tail.len() < max_lines {
                        read.tail.push(redact(&value));
                    }
                }
                Err(_) => read.invalid += 1,
            }
        }
        read.tail.reverse();
    }

    if read.invalid > 0 {
        warnings.push(format!(
            "{} audit line(s) were not valid JSON and were skipped",
            read.invalid
        ));
    }

    (
        AuditSection {
            path: path.to_path_buf(),
            exists: read.exists,
            bytes: read.bytes,
            total_lines: read.total_lines,
            tail: read.tail,
            invalid_lines: read.invalid,
        },
        warnings,
    )
}

fn read_tail_window(path: &Path, len: u64) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let start = len.saturating_sub(TAIL_WINDOW);
    file.seek(SeekFrom::Start(start))?;
    let mut buffer = Vec::new();
    file.read_to_end(&mut buffer)?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

/// Blank detail values whose key suggests content. Recurses so a nested
/// `{"file": {"path": …, "text": …}}` is covered too.
pub fn redact(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let lower = key.to_lowercase();
                    let sensitive = REDACTED_KEYS.iter().any(|deny| lower.contains(deny));
                    let value = if sensitive {
                        Value::String("[redacted]".to_string())
                    } else {
                        redact(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        other => other.clone(),
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// `unix` seconds → `YYYY-MM-DD HH:MM:SS UTC`.
///
/// A date dependency would be heavier than the problem; this is the standard
/// days-from-civil inverse and is unit-tested against known values.
pub fn format_timestamp(unix: u64) -> String {
    let days = unix / 86_400;
    let seconds = unix % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-diag-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_fixture(dir: &Path) {
        fs::write(
            dir.join("dictionary.json"),
            r#"[{"id":"d1","matchType":"literal","pattern":"a","replacement":"b","enabled":true}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("commands.json"),
            r#"[{"id":"c1","matchType":"exact","matchPattern":"x","actionType":"key","actionParams":"enter","enabled":true}]"#,
        )
        .unwrap();
        fs::write(
            dir.join("settings.json"),
            r#"{"insert_mode":"direct","send_mode":"manual","max_records":20,"hud_font_size":18}"#,
        )
        .unwrap();
        fs::write(
            dir.join("audit.jsonl"),
            concat!(
                r#"{"ts":1,"event":"pair","device_name":"Pixel","detail":{}}"#,
                "\n",
                r#"{"ts":2,"event":"text_commit","device_name":"Pixel","detail":{"text":"secret","keys":"ctrl+a"}}"#,
                "\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn report_summarises_config_audit_and_devices() {
        let dir = temp_dir("summary");
        write_fixture(&dir);
        let device = Device::new("Pixel", vec![0xab; 32]);
        let report = DiagnosticReport::collect(
            &dir,
            DEFAULT_AUDIT_TAIL,
            vec![device],
            BTreeMap::new(),
            Vec::new(),
        );

        assert_eq!(report.config.dictionary, 1);
        assert_eq!(report.config.commands, 1);
        assert_eq!(report.settings.insert_mode, "direct");
        assert_eq!(report.settings.send_mode, "manual");
        assert_eq!(report.settings.max_records, 20);
        assert!(!report.settings.audio_enabled);
        assert_eq!(report.settings.audio_preset, "meeting");
        assert_eq!(report.settings.unknown_keys, vec!["hud_font_size"]);
        assert!(report.settings.valid);

        assert_eq!(report.audit.total_lines, Some(2));
        assert_eq!(report.audit.tail.len(), 2);
        assert_eq!(report.audit.tail[1]["event"], "text_commit");
        assert_eq!(
            report.audit.tail[1]["detail"]["text"], "[redacted]",
            "recognised text must never leave the machine"
        );
        assert_eq!(report.audit.tail[1]["detail"]["keys"], "[redacted]");
        assert_eq!(report.audit.tail[0]["detail"], serde_json::json!({}));

        assert_eq!(report.devices.len(), 1);
        assert_eq!(report.devices[0].name, "Pixel");
        assert_eq!(report.devices[0].key_prefix, "abababab");
        assert!(report.devices[0].scopes.iter().any(|s| s == "text"));
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_audit_tail_is_bounded_and_counted() {
        let dir = temp_dir("tail");
        let mut text = String::new();
        for index in 1..=50u64 {
            text.push_str(&format!(
                "{{\"ts\":{index},\"event\":\"e{index}\",\"detail\":{{}}}}\n"
            ));
        }
        fs::write(dir.join("audit.jsonl"), text).unwrap();

        let report = DiagnosticReport::collect(&dir, 5, Vec::new(), BTreeMap::new(), Vec::new());
        assert_eq!(report.audit.total_lines, Some(50));
        assert_eq!(report.audit.tail.len(), 5);
        assert_eq!(report.audit.tail[0]["ts"], 46);
        assert_eq!(report.audit.tail[4]["ts"], 50);

        // The cap lives in the collector, so a caller cannot ask for 10,000.
        let report = DiagnosticReport::collect(
            &dir,
            MAX_AUDIT_TAIL + 1_000,
            Vec::new(),
            BTreeMap::new(),
            Vec::new(),
        );
        assert_eq!(report.audit.tail.len(), 50);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_audit_log_is_a_warning_not_a_failure() {
        let dir = temp_dir("no-audit");
        let report = DiagnosticReport::collect(&dir, 10, Vec::new(), BTreeMap::new(), Vec::new());
        assert!(!report.audit.exists);
        assert!(report.audit.tail.is_empty());
        assert!(
            report.warnings.iter().any(|w| w.contains("audit log")),
            "{:?}",
            report.warnings
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wrong_shaped_rule_file_is_reported() {
        let dir = temp_dir("bad-rules");
        fs::write(dir.join("dictionary.json"), r#"{"rules":[]}"#).unwrap();
        fs::write(dir.join("commands.json"), "{not json").unwrap();
        fs::write(dir.join("settings.json"), r#"["nope"]"#).unwrap();

        let report = DiagnosticReport::collect(&dir, 0, Vec::new(), BTreeMap::new(), Vec::new());
        let joined = report.warnings.join("\n");
        assert!(
            joined.contains("dictionary.json is not a JSON array"),
            "{joined}"
        );
        assert!(
            joined.contains("commands.json is not valid JSON"),
            "{joined}"
        );
        assert!(joined.contains("settings.json is not valid"), "{joined}");
        assert!(!report.settings.valid);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn redaction_recurses_into_arrays() {
        let value = serde_json::json!({
            "event": "file_offer",
            "detail": {
                "files": [{"path": "a.txt", "content": "bytes"}, {"path": "b.txt"}],
                "token": "abc"
            }
        });
        let redacted = redact(&value);
        assert_eq!(redacted["detail"]["files"][0]["content"], "[redacted]");
        assert_eq!(redacted["detail"]["files"][0]["path"], "a.txt");
        assert_eq!(redacted["detail"]["files"][1]["path"], "b.txt");
        assert_eq!(redacted["detail"]["token"], "[redacted]");
        assert_eq!(redacted["event"], "file_offer");
    }

    #[test]
    fn the_report_renders_the_sections_a_person_needs() {
        let dir = temp_dir("render");
        write_fixture(&dir);
        let report = DiagnosticReport::collect(
            &dir,
            DEFAULT_AUDIT_TAIL,
            vec![Device::new("Pixel", vec![1u8; 32])],
            BTreeMap::from([("PALMPAD_AUDIO".to_string(), "synthetic".to_string())]),
            Vec::new(),
        );
        let text = report.render();
        assert!(text.contains("palmpad"), "{text}");
        assert!(text.contains("platform"), "{text}");
        assert!(
            text.contains("config     1 dictionary, 1 commands"),
            "{text}"
        );
        assert!(
            text.contains("settings   insert=direct send=manual"),
            "{text}"
        );
        assert!(text.contains("audit"), "{text}");
        assert!(text.contains("text_commit"), "{text}");
        assert!(text.contains("[redacted]"), "{text}");
        assert!(text.contains("devices    1"), "{text}");
        assert!(text.contains("Pixel"), "{text}");
        assert!(text.contains("PALMPAD_AUDIO=synthetic"), "{text}");
        assert!(
            !text.contains("secret"),
            "the report must not leak text: {text}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_writes_parseable_json() {
        let dir = temp_dir("export");
        write_fixture(&dir);
        let report = DiagnosticReport::collect(&dir, 10, Vec::new(), BTreeMap::new(), Vec::new());
        let target = dir.join("out/bundle.json");
        report.export(&target).unwrap();
        let text = fs::read_to_string(&target).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["app"]["name"], "palmpad");
        assert_eq!(value["config"]["dictionary"], 1);
        assert_eq!(value["audit"]["tail"][1]["detail"]["text"], "[redacted]");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timestamps_match_known_dates() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00:00 UTC");
        // 2000-03-01T00:00:00Z, the leap-day edge the algorithm has to get right.
        assert_eq!(format_timestamp(951_868_800), "2000-03-01 00:00:00 UTC");
        assert_eq!(format_timestamp(1_765_324_800), "2025-12-10 00:00:00 UTC");
    }

    #[test]
    fn human_bytes_switch_units() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2.0 KiB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MiB");
    }
}
