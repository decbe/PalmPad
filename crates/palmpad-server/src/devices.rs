use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Scopes the server understands. Anything else is rejected by the admin API.
pub const ALLOWED_SCOPES: &[&str] = &[
    "text", "pointer", "files", "audio", "mic", "asr", "video", "apps", "commands",
];

/// Scopes a newly paired phone gets: everything is open by default (the
/// desktop's device page can tighten per device at any time). The file scope
/// is retained for the hidden file-transfer feature; the phone UI does not
/// expose it yet.
pub const DEFAULT_SCOPES: &[&str] = ALLOWED_SCOPES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public_key: Vec<u8>,
    pub scopes: Vec<String>,
    pub revoked: bool,
    /// Unix seconds when the device was revoked. `None` for active records and
    /// for legacy rows until the store's migration backfills them.
    pub revoked_at: Option<u64>,
    pub created_at: u64,
    pub last_seen: u64,
}

impl Device {
    pub fn new(name: &str, public_key: Vec<u8>) -> Self {
        let mut id_bytes = [0u8; 8];
        getrandom::getrandom(&mut id_bytes).expect("OS random source");
        let name = sanitize_name(name);
        let now = unix_seconds();
        Self {
            id: hex::encode(id_bytes),
            name,
            public_key,
            scopes: DEFAULT_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            revoked: false,
            revoked_at: None,
            created_at: now,
            last_seen: now,
        }
    }

    pub fn has_scope(&self, scope: &str) -> bool {
        !self.revoked && self.scopes.iter().any(|s| s == scope)
    }

    /// Add a scope to this device record (idempotent).
    pub fn grant(&mut self, scope: &str) {
        if !self.scopes.iter().any(|s| s == scope) {
            self.scopes.push(scope.to_owned());
        }
    }
}

pub trait DeviceStore: Send + Sync {
    fn find_by_public_key(&self, public_key: &[u8]) -> Option<Device>;
    fn find_by_id(&self, id: &str) -> Option<Device>;
    fn insert(&self, device: Device);
    fn touch(&self, id: &str);
    fn revoke(&self, id: &str) -> bool;
    fn all(&self) -> Vec<Device>;
    /// Delete revoked records whose revoke time is older than `cutoff`
    /// (Unix seconds); returns how many rows disappeared.
    fn purge_revoked(&self, cutoff: u64) -> usize;
    /// Replace the device's scope list; returns the updated record.
    fn update_scopes(&self, id: &str, scopes: &[String]) -> Option<Device>;
}

#[derive(Default)]
pub struct MemoryDeviceStore {
    devices: Mutex<Vec<Device>>,
}

impl MemoryDeviceStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl DeviceStore for MemoryDeviceStore {
    fn all(&self) -> Vec<Device> {
        self.devices.lock().unwrap().clone()
    }
    fn find_by_public_key(&self, public_key: &[u8]) -> Option<Device> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.public_key == public_key)
            .cloned()
    }

    fn find_by_id(&self, id: &str) -> Option<Device> {
        self.devices
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
    }

    fn insert(&self, device: Device) {
        let mut devices = self.devices.lock().unwrap();
        devices.retain(|d| d.id != device.id && d.public_key != device.public_key);
        devices.push(device);
    }

    fn touch(&self, id: &str) {
        if let Some(device) = self.devices.lock().unwrap().iter_mut().find(|d| d.id == id) {
            device.last_seen = unix_seconds();
        }
    }

    fn revoke(&self, id: &str) -> bool {
        if let Some(device) = self.devices.lock().unwrap().iter_mut().find(|d| d.id == id) {
            device.revoked = true;
            if device.revoked_at.is_none() {
                device.revoked_at = Some(unix_seconds());
            }
            true
        } else {
            false
        }
    }

    fn purge_revoked(&self, cutoff: u64) -> usize {
        let mut devices = self.devices.lock().unwrap();
        let before = devices.len();
        devices.retain(|device| {
            !device.revoked || device.revoked_at.unwrap_or(device.last_seen) >= cutoff
        });
        before - devices.len()
    }

    fn update_scopes(&self, id: &str, scopes: &[String]) -> Option<Device> {
        let mut devices = self.devices.lock().unwrap();
        let device = devices.iter_mut().find(|d| d.id == id)?;
        device.scopes = scopes.to_vec();
        Some(device.clone())
    }
}

fn sanitize_name(name: &str) -> String {
    let trimmed = name.trim();
    let name: String = trimmed.chars().take(64).collect();
    if name.is_empty() {
        "Phone".to_owned()
    } else {
        name
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Unix-seconds threshold for the retention setting (`0` = keep forever).
pub fn revoked_cutoff(days: u64) -> Option<u64> {
    if days == 0 {
        return None;
    }
    Some(unix_seconds().saturating_sub(days.saturating_mul(86_400)))
}

/// Purge revoked records older than the configured retention window and log
/// the result. Shared by server startup and the desktop's periodic sweep.
pub fn purge_revoked(store: &dyn DeviceStore, days: u64) -> usize {
    let Some(cutoff) = revoked_cutoff(days) else {
        return 0;
    };
    let removed = store.purge_revoked(cutoff);
    if removed > 0 {
        tracing::info!(removed, days, "purged expired revoked devices");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_find_touch_revoke() {
        let store = MemoryDeviceStore::new();
        let key = vec![1u8; 32];
        let device = Device::new("  iPhone 15  ", key.clone());
        let id = device.id.clone();
        assert_eq!(device.name, "iPhone 15");
        assert!(device.has_scope("text"));
        assert!(!device.has_scope("clipboard_read"));

        store.insert(device);
        assert_eq!(store.find_by_public_key(&key).unwrap().id, id);
        assert_eq!(store.find_by_id(&id).unwrap().id, id);

        store.touch(&id);
        assert!(store.revoke(&id));
        assert!(!store.find_by_id(&id).unwrap().has_scope("text"));
    }

    #[test]
    fn same_public_key_replaces_old_record() {
        let store = MemoryDeviceStore::new();
        let key = vec![2u8; 32];
        store.insert(Device::new("old", key.clone()));
        store.insert(Device::new("new", key.clone()));

        assert_eq!(store.all().len(), 1);
        assert_eq!(store.find_by_public_key(&key).unwrap().name, "new");
    }

    #[test]
    fn scopes_can_be_replaced() {
        let store = MemoryDeviceStore::new();
        let device = Device::new("phone", vec![5u8; 32]);
        let id = device.id.clone();
        store.insert(device);
        let updated = store
            .update_scopes(&id, &["text".into(), "clipboard_read".into()])
            .unwrap();
        assert_eq!(updated.scopes, vec!["text", "clipboard_read"]);
        assert!(store.find_by_id(&id).unwrap().has_scope("clipboard_read"));
        assert!(!store.find_by_id(&id).unwrap().has_scope("pointer"));
        assert!(store.update_scopes("missing", &[]).is_none());
    }

    #[test]
    fn revoke_stamps_the_time_and_purge_respects_the_cutoff() {
        let store = MemoryDeviceStore::new();
        let old = Device::new("old", vec![1u8; 32]);
        let fresh = Device::new("fresh", vec![2u8; 32]);
        let old_id = old.id.clone();
        let fresh_id = fresh.id.clone();
        store.insert(old);
        store.insert(fresh);
        assert!(store.revoke(&old_id));
        assert!(store.revoke(&fresh_id));
        let revoked_at = store.find_by_id(&old_id).unwrap().revoked_at.unwrap();
        assert!(revoked_at > 0);

        // An older cutoff leaves both records alone.
        assert_eq!(store.purge_revoked(1), 0);
        // A cutoff after the revoke deletes both.
        assert_eq!(store.purge_revoked(revoked_at + 1), 2);
        assert!(store.find_by_id(&old_id).is_none());
        assert!(store.find_by_id(&fresh_id).is_none());
    }

    #[test]
    fn purging_never_deletes_an_active_device() {
        let store = MemoryDeviceStore::new();
        let active = Device::new("phone", vec![3u8; 32]);
        let id = active.id.clone();
        store.insert(active);
        assert_eq!(store.purge_revoked(u64::MAX), 0);
        assert!(store.find_by_id(&id).is_some());
    }

    #[test]
    fn a_second_revoke_keeps_the_original_timestamp() {
        let store = MemoryDeviceStore::new();
        let device = Device::new("phone", vec![4u8; 32]);
        let id = device.id.clone();
        store.insert(device);
        assert!(store.revoke(&id));
        let first = store.find_by_id(&id).unwrap().revoked_at;
        assert!(store.revoke(&id));
        assert_eq!(store.find_by_id(&id).unwrap().revoked_at, first);
    }

    #[test]
    fn new_devices_start_with_every_allowed_scope() {
        assert_eq!(DEFAULT_SCOPES.len(), ALLOWED_SCOPES.len());
        let device = Device::new("phone", vec![9u8; 32]);
        for scope in ALLOWED_SCOPES {
            assert!(device.has_scope(scope), "scope not default: {scope}");
        }
    }

    #[test]
    fn blank_name_falls_back() {
        let device = Device::new("   ", vec![3u8; 32]);
        assert_eq!(device.name, "Phone");
    }
}
