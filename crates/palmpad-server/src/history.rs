//! Host-side send history.
//!
//! `audit.jsonl` deliberately records no content: it answers "who did what".
//! This store is the opposite trade the user asked for — it keeps the text the
//! phone committed so it can be read back on the phone in a chat-like list.
//!
//! Bounds and guards:
//! - one row per successful commit, trimmed to `settings.history_limit`
//!   (`0` turns the feature off and writes nothing);
//! - device name and foreground app travel with the row, never a path or pid;
//! - reads require the `text` scope over the encrypted control lane;
//! - the desktop console can wipe the whole table in one click.

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use palmpad_core::{HistoryEntry, TextStatus};
use rusqlite::{params, Connection};

/// A commit about to be stored.
pub struct NewEntry<'a> {
    pub device_id: &'a str,
    pub device_name: &'a str,
    /// Foreground app name, empty when the platform could not tell.
    pub app: &'a str,
    pub title: Option<&'a str>,
    pub text: &'a str,
    pub status: TextStatus,
}

pub trait HistoryStore: Send + Sync {
    /// Store one commit and trim to the current limit. `None` when history is
    /// disabled or the write failed; a failed write must never fail the commit.
    fn record(&self, entry: NewEntry<'_>) -> Option<HistoryEntry>;
    /// Newest first.
    fn list(&self, limit: usize) -> Vec<HistoryEntry>;
    fn clear(&self);
    /// Current retention limit; `0` means disabled.
    fn limit(&self) -> i64;
    /// Change retention live and trim immediately.
    fn set_limit(&self, limit: i64);
}

pub struct SqliteHistoryStore {
    conn: Mutex<Connection>,
    limit: AtomicI64,
}

impl SqliteHistoryStore {
    pub fn open(path: impl AsRef<Path>, limit: i64) -> rusqlite::Result<Self> {
        Self::init(Connection::open(path)?, limit)
    }

    pub fn in_memory(limit: i64) -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?, limit)
    }

    fn init(conn: Connection, limit: i64) -> rusqlite::Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS send_history (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id   TEXT NOT NULL,
                device_name TEXT NOT NULL DEFAULT '',
                app         TEXT NOT NULL DEFAULT '',
                title       TEXT NOT NULL DEFAULT '',
                text        TEXT NOT NULL,
                status      TEXT NOT NULL,
                created_at  INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS send_history_created
                ON send_history (created_at DESC);",
        )?;
        let store = Self {
            conn: Mutex::new(conn),
            limit: AtomicI64::new(limit.max(0)),
        };
        store.trim_to(store.limit());
        Ok(store)
    }

    fn trim_to(&self, limit: i64) {
        if limit <= 0 {
            return;
        }
        let Ok(conn) = self.conn.lock() else {
            return;
        };
        let _ = conn.execute(
            "DELETE FROM send_history WHERE id NOT IN (
                SELECT id FROM send_history ORDER BY id DESC LIMIT ?1
            )",
            params![limit],
        );
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn status_code(status: TextStatus) -> &'static str {
    match status {
        TextStatus::Inserted => "inserted",
        TextStatus::Command => "command",
        TextStatus::Failed => "failed",
    }
}

fn status_from_str(value: &str) -> TextStatus {
    match value {
        "command" => TextStatus::Command,
        "failed" => TextStatus::Failed,
        _ => TextStatus::Inserted,
    }
}

impl HistoryStore for SqliteHistoryStore {
    fn record(&self, entry: NewEntry<'_>) -> Option<HistoryEntry> {
        let limit = self.limit();
        if limit <= 0 {
            return None;
        }
        let at = now_ms();
        let title = entry.title.unwrap_or("");
        let id = {
            let conn = self.conn.lock().ok()?;
            conn.execute(
                "INSERT INTO send_history
                    (device_id, device_name, app, title, text, status, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    entry.device_id,
                    entry.device_name,
                    entry.app,
                    title,
                    entry.text,
                    status_code(entry.status),
                    at as i64
                ],
            )
            .ok()?;
            conn.last_insert_rowid()
        };
        self.trim_to(limit);
        Some(HistoryEntry {
            id,
            app: entry.app.to_owned(),
            title: (!title.is_empty()).then(|| title.to_owned()),
            text: entry.text.to_owned(),
            status: entry.status,
            at,
            device: (!entry.device_name.is_empty()).then(|| entry.device_name.to_owned()),
        })
    }

    fn list(&self, limit: usize) -> Vec<HistoryEntry> {
        let Ok(conn) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut statement) = conn.prepare(
            "SELECT id, app, title, text, status, created_at, device_name
             FROM send_history ORDER BY id DESC LIMIT ?1",
        ) else {
            return Vec::new();
        };
        let rows = statement.query_map(params![limit as i64], |row| {
            let title: String = row.get(2)?;
            let device: String = row.get(6)?;
            let status: String = row.get(4)?;
            let created_at: i64 = row.get(5)?;
            Ok(HistoryEntry {
                id: row.get(0)?,
                app: row.get(1)?,
                title: (!title.is_empty()).then_some(title),
                text: row.get(3)?,
                status: status_from_str(&status),
                at: created_at.max(0) as u64,
                device: (!device.is_empty()).then_some(device),
            })
        });
        let Ok(rows) = rows else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    fn clear(&self) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM send_history", []);
        }
    }

    fn limit(&self) -> i64 {
        self.limit.load(Ordering::Relaxed)
    }

    fn set_limit(&self, limit: i64) {
        let limit = limit.max(0);
        self.limit.store(limit, Ordering::Relaxed);
        self.trim_to(limit);
    }
}

/// Shared, in-process history for tests and for hosts with no data directory.
pub struct MemoryHistoryStore {
    entries: Mutex<Vec<HistoryEntry>>,
    limit: AtomicI64,
    next_id: AtomicI64,
}

impl MemoryHistoryStore {
    pub fn new(limit: i64) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            limit: AtomicI64::new(limit.max(0)),
            next_id: AtomicI64::new(1),
        }
    }

    pub fn entries(&self) -> Vec<HistoryEntry> {
        self.list(self.limit().max(1) as usize)
    }
}

impl Default for MemoryHistoryStore {
    fn default() -> Self {
        Self::new(crate::settings::HISTORY_LIMIT_DEFAULT)
    }
}

impl HistoryStore for MemoryHistoryStore {
    fn record(&self, entry: NewEntry<'_>) -> Option<HistoryEntry> {
        let limit = self.limit();
        if limit <= 0 {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let stored = HistoryEntry {
            id,
            app: entry.app.to_owned(),
            title: entry
                .title
                .filter(|title| !title.is_empty())
                .map(str::to_owned),
            text: entry.text.to_owned(),
            status: entry.status,
            at: now_ms(),
            device: (!entry.device_name.is_empty()).then(|| entry.device_name.to_owned()),
        };
        if let Ok(mut entries) = self.entries.lock() {
            entries.push(stored.clone());
            if entries.len() > limit as usize {
                let drop = entries.len() - limit as usize;
                entries.drain(..drop);
            }
        }
        Some(stored)
    }

    fn list(&self, limit: usize) -> Vec<HistoryEntry> {
        let Ok(entries) = self.entries.lock() else {
            return Vec::new();
        };
        entries.iter().rev().take(limit).cloned().collect()
    }

    fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    fn limit(&self) -> i64 {
        self.limit.load(Ordering::Relaxed)
    }

    fn set_limit(&self, limit: i64) {
        let limit = limit.max(0);
        self.limit.store(limit, Ordering::Relaxed);
        if let Ok(mut entries) = self.entries.lock() {
            if limit == 0 {
                entries.clear();
            } else if entries.len() > limit as usize {
                let drop = entries.len() - limit as usize;
                entries.drain(..drop);
            }
        }
    }
}

/// Read-only convenience for diagnostics: the newest entry id, or `None`.
pub fn newest_id(store: &dyn HistoryStore) -> Option<i64> {
    store.list(1).first().map(|entry| entry.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_entry<'a>(text: &'a str, app: &'a str) -> NewEntry<'a> {
        NewEntry {
            device_id: "phone",
            device_name: "Pixel",
            app,
            title: Some("窗口"),
            text,
            status: TextStatus::Inserted,
        }
    }

    #[test]
    fn memory_store_is_newest_first_and_bounded() {
        let store = MemoryHistoryStore::new(20);
        for index in 0..30 {
            store.record(new_entry(&format!("line {index}"), "kitty"));
        }
        let entries = store.list(50);
        assert_eq!(entries.len(), 20);
        assert_eq!(entries[0].text, "line 29");
        assert_eq!(entries.last().unwrap().text, "line 10");
        assert_eq!(entries[0].app, "kitty");
        assert_eq!(entries[0].device.as_deref(), Some("Pixel"));
    }

    #[test]
    fn limit_zero_disables_writes_and_clears() {
        let store = MemoryHistoryStore::new(50);
        assert!(store.record(new_entry("kept", "app")).is_some());
        store.set_limit(0);
        assert!(store.list(10).is_empty());
        assert!(store.record(new_entry("dropped", "app")).is_none());
    }

    #[test]
    fn clear_empties_the_history() {
        let store = MemoryHistoryStore::new(50);
        store.record(new_entry("one", "app"));
        store.clear();
        assert!(store.list(10).is_empty());
    }

    #[test]
    fn sqlite_store_round_trips_and_trims() {
        let store = SqliteHistoryStore::in_memory(20).unwrap();
        for index in 0..25 {
            store.record(new_entry(&format!("sql {index}"), "code"));
        }
        let entries = store.list(100);
        assert_eq!(entries.len(), 20);
        assert_eq!(entries[0].text, "sql 24");
        assert_eq!(entries[0].status, TextStatus::Inserted);
        assert_eq!(entries[0].title.as_deref(), Some("窗口"));
        assert_eq!(newest_id(&store), Some(entries[0].id));
        store.clear();
        assert!(store.list(10).is_empty());
    }
}
