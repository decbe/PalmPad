//! Append-only audit trail (JSON Lines).
//!
//! Every security-relevant action is recorded with a timestamp, the device id
//! and name (when known), and a small JSON detail object. The log never stores
//! text content, clipboard content or file bytes — only what happened, to whom
//! and to which id/path.
//!
//! The live log is `<data>/audit.jsonl`. With a [`RotationPolicy`] it is moved
//! aside to `audit.1.jsonl` before a write would grow it past `max_bytes`
//! (older segments shift to `audit.2.jsonl`, …); segments beyond `keep` are
//! deleted, so a long-running server cannot fill the disk. `export_to` writes
//! every segment, oldest first, as one file for a bug report or an archive.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

use crate::devices::Device;

/// Default size at which the live log is rotated (8 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 8 * 1024 * 1024;
/// Default number of rotated files kept beside the live log.
pub const DEFAULT_KEEP: usize = 5;
/// Upper bound on how many rotated segments are scanned.
const MAX_SEGMENTS: usize = 1000;

/// When the live log is moved aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationPolicy {
    /// Rotate before a write that would push the live file past this many
    /// bytes. `None` rotates only when `rotate_now` is called.
    pub max_bytes: Option<u64>,
    /// How many rotated files to keep; `audit.1.jsonl` is the newest.
    pub keep: usize,
}

impl RotationPolicy {
    /// Rotate only on request, keeping at most `keep` segments.
    pub fn manual(keep: usize) -> Self {
        Self {
            max_bytes: None,
            keep: keep.max(1),
        }
    }

    /// Rotate before the live file grows past `max_bytes`.
    pub fn size_based(max_bytes: u64, keep: usize) -> Self {
        Self {
            max_bytes: Some(max_bytes.max(1)),
            keep: keep.max(1),
        }
    }

    /// The policy a server uses by default, overridable with
    /// `PALMPAD_AUDIT_MAX_BYTES` (bytes; `0` turns size rotation off) and
    /// `PALMPAD_AUDIT_KEEP` (segments kept, at least 1).
    pub fn from_env() -> Self {
        Self::from_strings(
            std::env::var("PALMPAD_AUDIT_MAX_BYTES").ok().as_deref(),
            std::env::var("PALMPAD_AUDIT_KEEP").ok().as_deref(),
        )
    }

    fn from_strings(max_bytes: Option<&str>, keep: Option<&str>) -> Self {
        let mut policy = Self::default();
        if let Some(value) = max_bytes.and_then(|raw| raw.parse::<u64>().ok()) {
            policy.max_bytes = (value > 0).then_some(value);
        }
        if let Some(value) = keep.and_then(|raw| raw.parse::<usize>().ok()) {
            policy.keep = value.max(1);
        }
        policy
    }
}

impl Default for RotationPolicy {
    fn default() -> Self {
        Self {
            max_bytes: Some(DEFAULT_MAX_BYTES),
            keep: DEFAULT_KEEP,
        }
    }
}

/// What an export produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AuditExport {
    pub bytes: u64,
    pub lines: usize,
    /// Segment files read: the live log plus any rotated ones.
    pub files: usize,
}

pub struct AuditLog {
    path: RwLock<Option<PathBuf>>,
    policy: RwLock<Option<RotationPolicy>>,
}

impl AuditLog {
    pub fn disabled() -> Self {
        Self {
            path: RwLock::new(None),
            policy: RwLock::new(None),
        }
    }

    /// Enable the log at `path` with no automatic rotation.
    pub fn to_file(path: impl Into<PathBuf>) -> std::io::Result<Self> {
        Self::to_file_with_rotation(path, RotationPolicy::manual(DEFAULT_KEEP))
    }

    /// Enable the log at `path` with `policy`.
    pub fn to_file_with_rotation(
        path: impl Into<PathBuf>,
        policy: RotationPolicy,
    ) -> std::io::Result<Self> {
        let log = Self::disabled();
        log.enable_with_rotation(path, policy)?;
        Ok(log)
    }

    /// Enable (or move) the log after construction, keeping any policy already
    /// in place.
    pub fn enable(&self, path: impl Into<PathBuf>) -> std::io::Result<()> {
        let path = path.into();
        self.prepare(&path)?;
        *self.path.write().unwrap() = Some(path);
        Ok(())
    }

    /// Enable (or move) the log and replace the rotation policy.
    pub fn enable_with_rotation(
        &self,
        path: impl Into<PathBuf>,
        policy: RotationPolicy,
    ) -> std::io::Result<()> {
        let path = path.into();
        self.prepare(&path)?;
        *self.path.write().unwrap() = Some(path);
        *self.policy.write().unwrap() = Some(policy);
        Ok(())
    }

    /// Point the log at `path` without creating anything.
    ///
    /// Read-only commands (`audit status`, `audit export`) must not leave an
    /// empty `audit.jsonl` behind on a fresh install, so they use this instead
    /// of [`enable`](Self::enable).
    pub fn open_existing(&self, path: impl Into<PathBuf>, policy: RotationPolicy) {
        *self.path.write().unwrap() = Some(path.into());
        *self.policy.write().unwrap() = Some(policy);
    }

    /// Set the policy on an already enabled log (`None` disables rotation).
    pub fn set_rotation(&self, policy: Option<RotationPolicy>) {
        *self.policy.write().unwrap() = policy;
    }

    pub fn policy(&self) -> Option<RotationPolicy> {
        *self.policy.read().unwrap()
    }

    pub fn path(&self) -> Option<PathBuf> {
        self.path.read().unwrap().clone()
    }

    /// Create the parent directory and fail early on an unwritable path instead
    /// of on the first event.
    fn prepare(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        OpenOptions::new().create(true).append(true).open(path)?;
        Ok(())
    }

    pub fn record(&self, event: &str, device: Option<&Device>, detail: Value) {
        let Some(path) = self.path() else {
            return;
        };
        let entry = serde_json::json!({
            "ts": unix_seconds(),
            "event": event,
            "device_id": device.map(|d| d.id.as_str()),
            "device_name": device.map(|d| d.name.as_str()),
            "detail": detail,
        });
        let line = match serde_json::to_string(&entry) {
            Ok(line) => line,
            Err(error) => {
                tracing::error!(%error, "audit entry could not be encoded");
                return;
            }
        };

        if let Some(policy) = self.policy() {
            if let Some(max_bytes) = policy.max_bytes {
                let current = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
                if current > 0 && current + line.len() as u64 + 1 > max_bytes {
                    if let Err(error) = self.rotate_now() {
                        tracing::error!(%error, "audit log could not be rotated");
                    }
                }
            }
        }

        let result = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| writeln!(file, "{line}"));
        if let Err(error) = result {
            tracing::error!(%error, "audit entry could not be written");
        }
    }

    /// Move the live log to `audit.1.jsonl`, shift older segments up, delete
    /// the ones beyond `keep`, and start an empty live log.
    ///
    /// Returns the path the live log was moved to, or `None` when there was
    /// nothing to rotate (no log configured, or it is empty).
    pub fn rotate_now(&self) -> std::io::Result<Option<PathBuf>> {
        let Some(path) = self.path() else {
            return Ok(None);
        };
        let len = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if len == 0 {
            return Ok(None);
        }
        let keep = self
            .policy()
            .map(|policy| policy.keep)
            .unwrap_or(DEFAULT_KEEP)
            .max(1);

        // Free the last slot first, then shift 1..keep upwards so the rename
        // targets never collide.
        let _ = fs::remove_file(rotated_path(&path, keep));
        for index in (1..keep).rev() {
            let from = rotated_path(&path, index);
            if from.is_file() {
                fs::rename(&from, rotated_path(&path, index + 1))?;
            }
        }
        let target = rotated_path(&path, 1);
        fs::rename(&path, &target)?;
        // A fresh live log, so the next `record` does not have to create it.
        OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Some(target))
    }

    /// The live log plus rotated segments, oldest first.
    pub fn segments(&self) -> Vec<PathBuf> {
        let Some(path) = self.path() else {
            return Vec::new();
        };
        let mut indices: Vec<usize> = Vec::new();
        let mut index = 1;
        while index <= MAX_SEGMENTS {
            if !rotated_path(&path, index).is_file() {
                break;
            }
            indices.push(index);
            index += 1;
        }
        let mut files: Vec<PathBuf> = indices
            .into_iter()
            .rev()
            .map(|index| rotated_path(&path, index))
            .collect();
        if path.is_file() {
            files.push(path);
        }
        files
    }

    /// Every audit line, oldest first, with segment boundaries repaired so a
    /// crash-truncated segment cannot glue two entries together.
    pub fn read_all(&self) -> std::io::Result<String> {
        let (text, _) = self.read_segments()?;
        Ok(text)
    }

    /// Write every segment, oldest first, to `target` (creating its parent).
    pub fn export_to(&self, target: &Path) -> std::io::Result<AuditExport> {
        let (text, files) = self.read_segments()?;
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(target, &text)?;
        Ok(AuditExport {
            bytes: text.len() as u64,
            lines: text.lines().filter(|line| !line.trim().is_empty()).count(),
            files,
        })
    }

    fn read_segments(&self) -> std::io::Result<(String, usize)> {
        if self.path().is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "audit log is disabled",
            ));
        }
        let segments = self.segments();
        let mut text = String::new();
        for segment in &segments {
            let part = fs::read_to_string(segment)?;
            if part.is_empty() {
                continue;
            }
            text.push_str(&part);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
        Ok((text, segments.len()))
    }
}

/// `audit.jsonl` → `audit.<index>.jsonl`.
fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("audit");
    let name = match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => format!("{stem}.{index}.{ext}"),
        None => format!("{stem}.{index}"),
    };
    path.with_file_name(name)
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-audit-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn events_in(path: &Path) -> Vec<String> {
        fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let value: Value = serde_json::from_str(line).unwrap();
                value["event"].as_str().unwrap().to_string()
            })
            .collect()
    }

    #[test]
    fn writes_one_json_object_per_line() {
        let dir = temp_dir("lines");
        let path = dir.join("audit.jsonl");
        let log = AuditLog::to_file(&path).unwrap();
        let device = Device::new("Pixel", vec![4u8; 32]);
        log.record(
            "text_commit",
            Some(&device),
            serde_json::json!({"chars": 3}),
        );
        log.record("session_error", None, serde_json::json!({"error": "nope"}));

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        let first: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(first["event"], "text_commit");
        assert_eq!(first["device_name"], "Pixel");
        assert_eq!(first["detail"]["chars"], 3);
        let second: Value = serde_json::from_str(lines[1]).unwrap();
        assert_eq!(second["event"], "session_error");
        assert!(second["device_id"].is_null());
        assert!(second["ts"].as_u64().unwrap() > 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_log_is_a_no_op() {
        let log = AuditLog::disabled();
        log.record("x", None, Value::Null);
        assert!(log.path().is_none());
        assert!(log.rotate_now().unwrap().is_none());
        assert!(log.segments().is_empty());
        assert!(log.read_all().is_err());
        assert!(log.export_to(Path::new("/tmp/unused.jsonl")).is_err());
    }

    #[test]
    fn unwritable_path_is_reported_at_configuration() {
        let dir = temp_dir("unwritable");
        let blocker = dir.join("not-a-directory");
        fs::write(&blocker, b"x").unwrap();
        let result = AuditLog::to_file(blocker.join("audit.jsonl"));
        assert!(result.is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_rotation_policy_can_be_overridden_from_strings() {
        let default = RotationPolicy::from_strings(None, None);
        assert_eq!(default, RotationPolicy::default());

        let smaller = RotationPolicy::from_strings(Some("1024"), Some("2"));
        assert_eq!(smaller.max_bytes, Some(1024));
        assert_eq!(smaller.keep, 2);

        // `0` turns size rotation off (manual rotation only), and keep cannot
        // drop to zero (that would delete the file it just moved).
        let manual = RotationPolicy::from_strings(Some("0"), Some("0"));
        assert_eq!(manual.max_bytes, None);
        assert_eq!(manual.keep, 1);

        // Unparseable values keep the defaults instead of failing to start.
        let bogus = RotationPolicy::from_strings(Some("lots"), Some("many"));
        assert_eq!(bogus, RotationPolicy::default());
    }

    #[test]
    fn a_size_based_policy_rotates_and_bounds_the_segments() {
        // Every entry is ~60 bytes, so 200 bytes leaves at most three per file.
        let dir = temp_dir("rotate");
        let path = dir.join("audit.jsonl");
        let log =
            AuditLog::to_file_with_rotation(&path, RotationPolicy::size_based(200, 2)).unwrap();
        for index in 0..6 {
            log.record("tick", None, serde_json::json!({ "n": index }));
        }

        let live = events_in(&path);
        let first = events_in(&rotated_path(&path, 1));
        let second = events_in(&rotated_path(&path, 2));
        assert!(
            !rotated_path(&path, 3).exists(),
            "keep=2 must not leave a third segment"
        );
        assert!(
            !live.is_empty(),
            "the live log must hold the newest entries"
        );
        assert!(
            !first.is_empty() && !second.is_empty(),
            "{first:?} {second:?}"
        );
        assert_eq!(
            live.len() + first.len() + second.len(),
            6,
            "every write must land in exactly one segment: {live:?} {first:?} {second:?}"
        );
        assert!(
            fs::metadata(&path).unwrap().len() <= 200,
            "the live file must stay under the policy size"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_moves_the_oldest_segment_away() {
        let dir = temp_dir("rotate-order");
        let path = dir.join("audit.jsonl");
        let log = AuditLog::to_file_with_rotation(&path, RotationPolicy::manual(3)).unwrap();
        log.record("one", None, serde_json::json!({}));
        let moved = log.rotate_now().unwrap().unwrap();
        assert_eq!(moved, rotated_path(&path, 1));
        log.record("two", None, serde_json::json!({}));
        log.rotate_now().unwrap().unwrap();
        log.record("three", None, serde_json::json!({}));

        assert_eq!(events_in(&rotated_path(&path, 2)), vec!["one"]);
        assert_eq!(events_in(&rotated_path(&path, 1)), vec!["two"]);
        assert_eq!(events_in(&path), vec!["three"]);
        assert_eq!(
            log.segments(),
            vec![rotated_path(&path, 2), rotated_path(&path, 1), path.clone()],
            "segments are oldest first"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotating_an_empty_log_does_nothing() {
        let dir = temp_dir("rotate-empty");
        let path = dir.join("audit.jsonl");
        let log = AuditLog::to_file(&path).unwrap();
        assert!(log.rotate_now().unwrap().is_none());
        assert!(!rotated_path(&path, 1).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_writes_every_segment_oldest_first() {
        let dir = temp_dir("export");
        let path = dir.join("audit.jsonl");
        let log = AuditLog::to_file_with_rotation(&path, RotationPolicy::manual(4)).unwrap();
        log.record("first", None, serde_json::json!({}));
        log.rotate_now().unwrap().unwrap();
        log.record("second", None, serde_json::json!({}));

        let target = dir.join("exports/audit-all.jsonl");
        let export = log.export_to(&target).unwrap();
        assert_eq!(export.files, 2);
        assert_eq!(export.lines, 2);
        assert_eq!(export.bytes, fs::metadata(&target).unwrap().len());
        assert_eq!(events_in(&target), vec!["first", "second"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_export_repairs_a_truncated_last_line() {
        // A crash can leave the final entry without its newline; exporting must
        // not glue it onto the next segment's first entry.
        let dir = temp_dir("export-newline");
        let path = dir.join("audit.jsonl");
        let log = AuditLog::to_file_with_rotation(&path, RotationPolicy::manual(4)).unwrap();
        log.record("whole", None, serde_json::json!({}));
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.trim_end()).unwrap();
        log.rotate_now().unwrap().unwrap();
        log.record("after", None, serde_json::json!({}));

        let export = log.export_to(&dir.join("all.jsonl")).unwrap();
        assert_eq!(export.lines, 2);
        assert_eq!(events_in(&dir.join("all.jsonl")), vec!["whole", "after"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
