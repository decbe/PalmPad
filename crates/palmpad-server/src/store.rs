//! SQLite-backed device registry.
//!
//! Pairing must survive a restart, so the paired device list lives in a small
//! SQLite file. The store keeps the trait's infallible signatures: a failed
//! write is logged and the in-flight request still gets a response, but a
//! failure to read is reported as "device not found" (which forces a re-pair
//! rather than silently trusting a stale record).

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::devices::{Device, DeviceStore};

pub struct SqliteDeviceStore {
    conn: Mutex<Connection>,
}

impl SqliteDeviceStore {
    pub fn open(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    /// Open an existing registry without the schema bootstrap, for a read-only
    /// tool (`palmpad diagnose`). A missing file is an error, never a
    /// freshly created empty registry.
    pub fn open_read_only(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS devices (
                id          TEXT PRIMARY KEY,
                name        TEXT NOT NULL,
                public_key  BLOB NOT NULL UNIQUE,
                scopes      TEXT NOT NULL,
                revoked     INTEGER NOT NULL DEFAULT 0,
                created_at  INTEGER NOT NULL,
                last_seen   INTEGER NOT NULL
            );",
        )?;
        migrate_legacy_scopes(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Option<T> {
        let guard = self.conn.lock().ok()?;
        match f(&guard) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::error!(%error, "device store query failed");
                None
            }
        }
    }
}

impl DeviceStore for SqliteDeviceStore {
    fn find_by_public_key(&self, public_key: &[u8]) -> Option<Device> {
        self.with(|conn| {
            conn.query_row(
                "SELECT id, name, public_key, scopes, revoked, created_at, last_seen
                 FROM devices WHERE public_key = ?1",
                params![public_key],
                row_to_device,
            )
            .optional()
        })
        .flatten()
    }

    fn find_by_id(&self, id: &str) -> Option<Device> {
        self.with(|conn| {
            conn.query_row(
                "SELECT id, name, public_key, scopes, revoked, created_at, last_seen
                 FROM devices WHERE id = ?1",
                params![id],
                row_to_device,
            )
            .optional()
        })
        .flatten()
    }

    fn insert(&self, device: Device) {
        let scopes = serde_json::to_string(&device.scopes).unwrap_or_else(|_| "[]".into());
        let _ = self.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM devices WHERE public_key = ?1 OR id = ?2",
                params![device.public_key, device.id],
            )?;
            tx.execute(
                "INSERT INTO devices (id, name, public_key, scopes, revoked, created_at, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    device.id,
                    device.name,
                    device.public_key,
                    scopes,
                    i64::from(device.revoked),
                    device.created_at as i64,
                    device.last_seen as i64,
                ],
            )?;
            tx.commit()
        });
    }

    fn touch(&self, id: &str) {
        let now = unix_seconds() as i64;
        let _ = self.with(|conn| {
            conn.execute(
                "UPDATE devices SET last_seen = ?1 WHERE id = ?2",
                params![now, id],
            )
            .map(|_| ())
        });
    }

    fn revoke(&self, id: &str) -> bool {
        self.with(|conn| {
            conn.execute("UPDATE devices SET revoked = 1 WHERE id = ?1", params![id])
                .map(|changed| changed > 0)
        })
        .unwrap_or(false)
    }

    fn update_scopes(&self, id: &str, scopes: &[String]) -> Option<Device> {
        let encoded = serde_json::to_string(scopes).ok()?;
        self.with(|conn| {
            conn.execute(
                "UPDATE devices SET scopes = ?1 WHERE id = ?2",
                params![encoded, id],
            )
            .map(|_| ())
        })?;
        self.find_by_id(id)
    }

    fn all(&self) -> Vec<Device> {
        self.with(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, name, public_key, scopes, revoked, created_at, last_seen
                 FROM devices ORDER BY created_at ASC",
            )?;
            let rows = statement.query_map([], row_to_device)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default()
    }
}

fn row_to_device(row: &rusqlite::Row<'_>) -> rusqlite::Result<Device> {
    let scopes: String = row.get(3)?;
    Ok(Device {
        id: row.get(0)?,
        name: row.get(1)?,
        public_key: row.get(2)?,
        scopes: serde_json::from_str(&scopes).unwrap_or_default(),
        revoked: row.get::<_, i64>(4)? != 0,
        created_at: row.get::<_, i64>(5)? as u64,
        last_seen: row.get::<_, i64>(6)? as u64,
    })
}

/// One-time migration for devices saved by a desktop build whose scope page
/// submitted `fields` (live text). Live text has been removed; such a record
/// also lost `apps`, because the old page rebuilt the whole scope table from
/// checkboxes that never included it. Dropping `fields` and restoring `apps`
/// undoes exactly that damage — and only that: records without `fields` are
/// left alone, so a deliberate revoke of `apps` (possible in the new UI)
/// survives a restart.
fn migrate_legacy_scopes(conn: &Connection) -> rusqlite::Result<()> {
    let mut statement = conn.prepare("SELECT id, scopes FROM devices")?;
    let mut rows = statement.query([])?;
    let mut updates: Vec<(String, String)> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let scopes: String = row.get(1)?;
        let Ok(mut list) = serde_json::from_str::<Vec<String>>(&scopes) else {
            continue;
        };
        if !list.iter().any(|scope| scope == "fields") {
            continue;
        }
        list.retain(|scope| scope != "fields");
        if !list.iter().any(|scope| scope == "apps") {
            list.push("apps".to_owned());
        }
        if let Ok(encoded) = serde_json::to_string(&list) {
            updates.push((id, encoded));
        }
    }
    drop(rows);
    drop(statement);
    for (id, scopes) in updates {
        conn.execute(
            "UPDATE devices SET scopes = ?1 WHERE id = ?2",
            params![scopes, id],
        )?;
        tracing::info!(device = %id, "migrated scopes: dropped fields, restored apps");
    }
    Ok(())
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

    fn temp_db() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("palmpad-test-{}-{nanos}.db", std::process::id()))
    }

    #[test]
    fn device_survives_reopen() {
        let path = temp_db();
        {
            let store = SqliteDeviceStore::open(&path).unwrap();
            store.insert(Device::new("Pixel", vec![7u8; 32]));
        }
        {
            let store = SqliteDeviceStore::open(&path).unwrap();
            let device = store.find_by_public_key(&[7u8; 32]).unwrap();
            assert_eq!(device.name, "Pixel");
            assert!(device.has_scope("text"));
            assert_eq!(store.all().len(), 1);
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn revoke_persists_and_blocks_scopes() {
        let path = temp_db();
        let id = {
            let store = SqliteDeviceStore::open(&path).unwrap();
            let device = Device::new("Phone", vec![9u8; 32]);
            let id = device.id.clone();
            store.insert(device);
            assert!(store.revoke(&id));
            id
        };
        let store = SqliteDeviceStore::open(&path).unwrap();
        let device = store.find_by_id(&id).unwrap();
        assert!(device.revoked);
        assert!(!device.has_scope("text"));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn same_key_replaces_record() {
        let store = SqliteDeviceStore::open_in_memory().unwrap();
        store.insert(Device::new("old", vec![3u8; 32]));
        store.insert(Device::new("new", vec![3u8; 32]));
        assert_eq!(store.all().len(), 1);
        assert_eq!(store.find_by_public_key(&[3u8; 32]).unwrap().name, "new");
    }

    #[test]
    fn scope_updates_persist() {
        let path = temp_db();
        let id = {
            let store = SqliteDeviceStore::open(&path).unwrap();
            let device = Device::new("Phone", vec![8u8; 32]);
            let id = device.id.clone();
            store.insert(device);
            let updated = store
                .update_scopes(&id, &["text".into(), "files".into()])
                .unwrap();
            assert_eq!(updated.scopes, vec!["text", "files"]);
            id
        };
        let store = SqliteDeviceStore::open(&path).unwrap();
        let device = store.find_by_id(&id).unwrap();
        assert_eq!(device.scopes, vec!["text", "files"]);
        assert!(store.update_scopes("nope", &[]).is_none());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_device_is_none() {
        let store = SqliteDeviceStore::open_in_memory().unwrap();
        assert!(store.find_by_id("nope").is_none());
        assert!(!store.revoke("nope"));
    }
}
