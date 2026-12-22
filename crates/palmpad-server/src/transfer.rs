//! Incoming file transfers (phone → PC).
//!
//! Files are written to a `.part` file under `<root>/.incoming`, acknowledged
//! per chunk, and verified with BLAKE3 before being renamed into `<root>`.
//! Re-offering the same name/size resumes from the existing `.part` instead of
//! starting over, which is what makes a dropped Wi-Fi link cheap.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use palmpad_core::{FileOffer, FileResult, FileStatus};

/// Refuse absurd sizes before writing anything to disk.
pub const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024 * 1024;
/// A chunk larger than this is a protocol bug, not a big file.
pub const MAX_CHUNK_SIZE: usize = 4 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 120;

pub struct TransferManager {
    root: PathBuf,
    active: Mutex<HashMap<String, Receive>>,
}

struct Receive {
    id: String,
    /// Device that offered the file. Every later `chunk`/`complete`/`cancel`
    /// must come from the same device: transfer ids are chosen by the client,
    /// so without this a second paired phone could append to, finish or delete
    /// another phone's upload.
    owner: String,
    name: String,
    size: u64,
    expected_hash: Option<String>,
    part: PathBuf,
    meta: PathBuf,
    received: u64,
    file: File,
}

impl TransferManager {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        // The phone echoes `file_result.path` back as an attachment reference,
        // so the root has to be absolute even when PALMPAD_DOWNLOAD_DIR is
        // relative. `absolute` does not touch the filesystem or resolve links.
        let root = std::path::absolute(&root).unwrap_or(root);
        Self {
            root,
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Which device offered `id`, if the transfer is still in flight.
    fn owner_of(&self, id: &str) -> Option<String> {
        self.active
            .lock()
            .ok()?
            .get(id)
            .map(|receive| receive.owner.clone())
    }

    /// Register an offer from `owner` and return the offset the sender must
    /// start at.
    pub fn offer(&self, offer: &FileOffer, owner: &str) -> Result<u64, String> {
        if offer.size > MAX_FILE_SIZE {
            return Err(format!("file is larger than {MAX_FILE_SIZE} bytes"));
        }
        let name = sanitize_name(&offer.name).ok_or_else(|| "invalid file name".to_string())?;
        let expected_hash = offer
            .hash
            .as_deref()
            .map(normalize_hash)
            .transpose()?
            .flatten();

        let incoming = self.root.join(".incoming");
        fs::create_dir_all(&incoming).map_err(|e| format!("cannot create download dir: {e}"))?;

        let key = format!("{}.{}", part_stem(&name), offer.size);
        let part = incoming.join(format!("{key}.part"));
        let meta = incoming.join(format!("{key}.json"));

        let mut active = self.active.lock().map_err(|_| "transfer state poisoned")?;
        // A new offer for the same file takes over its partial data.
        active.retain(|_, receive| receive.part != part && receive.id != offer.id);
        drop(active);

        let previous_hash = read_meta_hash(&meta);
        let mut offset = partial_len(&part).min(offer.size);
        if let Some(previous) = &previous_hash {
            if Some(previous) != expected_hash.as_ref() {
                // The partial belongs to a different file version.
                let _ = fs::remove_file(&part);
                offset = 0;
            }
        }
        if offset > 0 {
            write_meta(&meta, &name, expected_hash.as_deref())
                .map_err(|e| format!("cannot write transfer metadata: {e}"))?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&part)
            .map_err(|e| format!("cannot open partial file: {e}"))?;
        file.set_len(offset)
            .map_err(|e| format!("cannot size partial file: {e}"))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("cannot seek partial file: {e}"))?;

        if offset == 0 {
            write_meta(&meta, &name, expected_hash.as_deref())
                .map_err(|e| format!("cannot write transfer metadata: {e}"))?;
        }

        self.active
            .lock()
            .map_err(|_| "transfer state poisoned")?
            .insert(
                offer.id.clone(),
                Receive {
                    id: offer.id.clone(),
                    owner: owner.to_owned(),
                    name,
                    size: offer.size,
                    expected_hash,
                    part,
                    meta,
                    received: offset,
                    file,
                },
            );
        Ok(offset)
    }

    /// Append `data` at `offset`; returns the new end offset for the ack.
    pub fn chunk(&self, id: &str, owner: &str, offset: u64, data: &[u8]) -> Result<u64, String> {
        if data.len() > MAX_CHUNK_SIZE {
            return Err(format!("chunk larger than {MAX_CHUNK_SIZE} bytes"));
        }
        let mut active = self.active.lock().map_err(|_| "transfer state poisoned")?;
        let receive = active
            .get_mut(id)
            .ok_or_else(|| "unknown transfer".to_string())?;
        if receive.owner != owner {
            return Err("transfer belongs to another device".into());
        }
        if offset != receive.received {
            return Err(format!(
                "offset mismatch: expected {}, got {offset}",
                receive.received
            ));
        }
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or_else(|| "chunk offset overflow".to_string())?;
        if end > receive.size {
            return Err("chunk exceeds the declared file size".into());
        }
        receive
            .file
            .seek(SeekFrom::Start(offset))
            .and_then(|_| receive.file.write_all(data))
            .map_err(|e| format!("cannot write chunk: {e}"))?;
        receive.received = end;
        Ok(end)
    }

    /// Verify and move the partial file into place.
    pub fn complete(&self, id: &str, owner: &str, hash: &str) -> FileResult {
        match self.owner_of(id) {
            Some(current) if current != owner => {
                return failed(id, "transfer belongs to another device")
            }
            None => return failed(id, "unknown transfer"),
            Some(_) => {}
        }
        let receive = self
            .active
            .lock()
            .ok()
            .and_then(|mut active| active.remove(id));
        match receive {
            Some(receive) => finish(&self.root, receive, hash),
            None => failed(id, "unknown transfer"),
        }
    }

    /// Drop an in-flight transfer (the partial file stays for a later resume).
    pub fn cancel(&self, id: &str, owner: &str) -> bool {
        if self.owner_of(id).as_deref() != Some(owner) {
            return false;
        }
        let receive = self.active.lock().ok().and_then(|mut a| a.remove(id));
        match receive {
            Some(mut receive) => {
                let _ = receive.file.flush();
                let _ = fs::remove_file(&receive.part);
                let _ = fs::remove_file(&receive.meta);
                true
            }
            None => false,
        }
    }
}

fn finish(root: &Path, mut receive: Receive, hash: &str) -> FileResult {
    let _ = receive.file.flush();
    if let Err(error) = receive.file.sync_all() {
        return failed(&receive.id, &format!("cannot flush file: {error}"));
    }
    if receive.received != receive.size {
        return failed(
            &receive.id,
            &format!(
                "incomplete: received {} of {} bytes",
                receive.received, receive.size
            ),
        );
    }
    let provided = match normalize_hash(hash) {
        Ok(Some(hash)) => Some(hash),
        Ok(None) => receive.expected_hash.clone(),
        Err(error) => return failed(&receive.id, &error),
    };
    let Some(expected) = provided else {
        return failed(&receive.id, "hash is required to complete a transfer");
    };

    match blake3_file(&receive.part) {
        Ok(actual) => {
            if actual != expected {
                let _ = fs::remove_file(&receive.part);
                let _ = fs::remove_file(&receive.meta);
                return failed(
                    &receive.id,
                    &format!("hash mismatch: expected {expected}, got {actual}"),
                );
            }
        }
        Err(error) => return failed(&receive.id, &format!("cannot hash file: {error}")),
    }

    let target = unique_path(root, &receive.name);
    if let Err(error) = fs::rename(&receive.part, &target) {
        return failed(
            &receive.id,
            &format!("cannot move file into place: {error}"),
        );
    }
    let _ = fs::remove_file(&receive.meta);
    if let Some(dir) = target.parent() {
        if let Ok(handle) = File::open(dir) {
            let _ = handle.sync_all();
        }
    }

    FileResult {
        id: receive.id,
        status: FileStatus::Done,
        path: Some(target.to_string_lossy().into_owned()),
        detail: None,
    }
}

fn failed(id: &str, detail: &str) -> FileResult {
    FileResult {
        id: id.to_owned(),
        status: FileStatus::Failed,
        path: None,
        detail: Some(detail.to_owned()),
    }
}

fn part_stem(name: &str) -> String {
    let mut stem: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if stem.len() > 80 {
        stem.truncate(80);
    }
    if stem.trim_matches('.').is_empty() {
        stem = "file".into();
    }
    stem
}

/// Keep only the final path component and remove characters that are illegal
/// or dangerous in file names. Returns `None` for names that carry no content.
pub fn sanitize_name(raw: &str) -> Option<String> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let mut out = String::new();
    for ch in base.chars() {
        if out.chars().count() >= MAX_NAME_CHARS {
            break;
        }
        let illegal =
            ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        out.push(if illegal { '_' } else { ch });
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn normalize_hash(hash: &str) -> Result<Option<String>, String> {
    let trimmed = hash.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("hash must be 64 hex characters (BLAKE3)".into());
    }
    Ok(Some(trimmed.to_ascii_lowercase()))
}

fn partial_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn read_meta_hash(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("hash")?.as_str().map(|s| s.to_owned())
}

fn write_meta(path: &Path, name: &str, hash: Option<&str>) -> io::Result<()> {
    let value = serde_json::json!({ "name": name, "hash": hash });
    fs::write(path, value.to_string())
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_owned();
    let extension = path.extension().and_then(|s| s.to_str()).map(str::to_owned);
    for index in 1..10_000 {
        let candidate = match &extension {
            Some(extension) => dir.join(format!("{stem} ({index}).{extension}")),
            None => dir.join(format!("{stem} ({index})")),
        };
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{stem} (copy)"))
}

fn blake3_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Every transfer in these tests belongs to this device.
    const OWNER: &str = "device-a";

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-transfer-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn hash(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }

    fn offer(id: &str, name: &str, size: u64, hash: Option<&str>) -> FileOffer {
        FileOffer {
            id: id.into(),
            name: name.into(),
            size,
            mime: Some("application/octet-stream".into()),
            hash: hash.map(str::to_owned),
        }
    }

    #[test]
    fn root_is_absolute_even_when_configured_relative() {
        // A relative PALMPAD_DOWNLOAD_DIR must still produce absolute
        // `file_result.path` values: the phone inserts them into the target app.
        let manager = TransferManager::new("palmpad-relative-test");
        assert!(manager.root().is_absolute(), "{:?}", manager.root());
    }

    #[test]
    fn transfers_and_verifies_a_file() {
        let dir = temp_dir("ok");
        let manager = TransferManager::new(&dir);
        let body = b"hello phone".to_vec();

        let offset = manager
            .offer(
                &offer("t1", "note.txt", body.len() as u64, Some(&hash(&body))),
                OWNER,
            )
            .unwrap();
        assert_eq!(offset, 0);
        let end = manager.chunk("t1", OWNER, 0, &body[..5]).unwrap();
        assert_eq!(end, 5);
        let end = manager.chunk("t1", OWNER, end, &body[5..]).unwrap();
        assert_eq!(end, body.len() as u64);

        let result = manager.complete("t1", OWNER, &hash(&body));
        assert_eq!(result.status, FileStatus::Done, "{result:?}");
        let path = PathBuf::from(result.path.unwrap());
        assert_eq!(fs::read(&path).unwrap(), body);
        assert_eq!(path.parent().unwrap(), dir);
        assert!(!dir
            .join(".incoming")
            .read_dir()
            .unwrap()
            .any(|e| { e.unwrap().path().extension().and_then(|s| s.to_str()) == Some("part") }));

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn resumes_from_the_existing_partial_file() {
        let dir = temp_dir("resume");
        let body = b"0123456789".to_vec();
        let expected = hash(&body);
        {
            let manager = TransferManager::new(&dir);
            assert_eq!(
                manager
                    .offer(
                        &offer("a", "data.bin", body.len() as u64, Some(&expected)),
                        OWNER
                    )
                    .unwrap(),
                0
            );
            manager.chunk("a", OWNER, 0, &body[..4]).unwrap();
        }

        let manager = TransferManager::new(&dir);
        let offset = manager
            .offer(
                &offer("b", "data.bin", body.len() as u64, Some(&expected)),
                OWNER,
            )
            .unwrap();
        assert_eq!(offset, 4);
        manager.chunk("b", OWNER, offset, &body[4..]).unwrap();
        let result = manager.complete("b", OWNER, &expected);
        assert_eq!(result.status, FileStatus::Done, "{result:?}");
        assert_eq!(fs::read(result.path.unwrap()).unwrap(), body);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_out_of_order_chunks() {
        let dir = temp_dir("order");
        let manager = TransferManager::new(&dir);
        manager
            .offer(&offer("t", "a.bin", 10, None), OWNER)
            .unwrap();
        assert!(manager.chunk("t", OWNER, 1, b"xx").is_err());
        assert!(manager.chunk("t", OWNER, 0, b"0123456789").is_ok());
        assert!(manager.chunk("t", OWNER, 10, b"!").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_oversized_chunks_and_files() {
        let dir = temp_dir("limits");
        let manager = TransferManager::new(&dir);
        assert!(manager
            .offer(&offer("big", "big.bin", MAX_FILE_SIZE + 1, None), OWNER)
            .is_err());
        manager.offer(&offer("t", "a.bin", 4, None), OWNER).unwrap();
        assert!(manager
            .chunk("t", OWNER, 0, &vec![0u8; MAX_CHUNK_SIZE + 1])
            .is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hash_mismatch_removes_the_partial_file() {
        let dir = temp_dir("mismatch");
        let manager = TransferManager::new(&dir);
        let body = b"payload";
        manager
            .offer(
                &offer("t", "x.bin", body.len() as u64, Some(&hash(b"other"))),
                OWNER,
            )
            .unwrap();
        manager.chunk("t", OWNER, 0, body).unwrap();
        let result = manager.complete("t", OWNER, &hash(b"other"));
        assert_eq!(result.status, FileStatus::Failed);
        assert!(!dir.join("x.bin").exists());
        assert_eq!(fs::read_dir(dir.join(".incoming")).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn incomplete_transfer_fails_without_a_file() {
        let dir = temp_dir("incomplete");
        let manager = TransferManager::new(&dir);
        let expected = hash(b"abcdef");
        manager
            .offer(&offer("t", "y.bin", 6, Some(&expected)), OWNER)
            .unwrap();
        manager.chunk("t", OWNER, 0, b"abc").unwrap();
        let result = manager.complete("t", OWNER, &expected);
        assert_eq!(result.status, FileStatus::Failed);
        assert!(result.detail.unwrap().contains("incomplete"));
        assert!(!dir.join("y.bin").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sanitizes_names_and_never_escapes_the_download_dir() {
        assert_eq!(sanitize_name("../../etc/passwd"), Some("passwd".into()));
        assert_eq!(sanitize_name("a/b\\c.txt"), Some("c.txt".into()));
        assert_eq!(sanitize_name(".."), None);
        assert_eq!(sanitize_name("   "), None);
        assert_eq!(sanitize_name("a\u{0}b.txt"), Some("a_b.txt".into()));

        let dir = temp_dir("traversal");
        let manager = TransferManager::new(&dir);
        let body = b"x";
        manager
            .offer(&offer("t", "../../escape.txt", 1, Some(&hash(body))), OWNER)
            .unwrap();
        manager.chunk("t", OWNER, 0, body).unwrap();
        let result = manager.complete("t", OWNER, &hash(body));
        assert_eq!(result.status, FileStatus::Done, "{result:?}");
        assert_eq!(PathBuf::from(result.path.unwrap()).parent().unwrap(), dir);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn duplicate_names_get_a_suffix() {
        let dir = temp_dir("dupe");
        fs::write(dir.join("report.txt"), b"old").unwrap();
        let body = b"new";
        let manager = TransferManager::new(&dir);
        manager
            .offer(&offer("t", "report.txt", 3, Some(&hash(body))), OWNER)
            .unwrap();
        manager.chunk("t", OWNER, 0, body).unwrap();
        let result = manager.complete("t", OWNER, &hash(body));
        let path = PathBuf::from(result.path.unwrap());
        assert_eq!(path.file_name().unwrap(), "report (1).txt");
        assert_eq!(fs::read(path).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bad_hash_format_is_rejected() {
        let dir = temp_dir("hashfmt");
        let manager = TransferManager::new(&dir);
        assert!(manager
            .offer(&offer("t", "a.bin", 1, Some("zz")), OWNER)
            .is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn another_device_cannot_touch_an_in_flight_transfer() {
        // Transfer ids are chosen by the client, so ownership is a server-side
        // check: without it a second paired phone could append to, finish or
        // delete someone else's upload by guessing the id.
        let dir = temp_dir("owner");
        let manager = TransferManager::new(&dir);
        let body = b"owned".to_vec();
        manager
            .offer(
                &offer("t", "owned.txt", body.len() as u64, Some(&hash(&body))),
                "device-a",
            )
            .unwrap();

        assert!(manager.chunk("t", "device-b", 0, &body).is_err());
        let result = manager.complete("t", "device-b", &hash(&body));
        assert_eq!(result.status, FileStatus::Failed);
        assert!(
            result.detail.unwrap().contains("another device"),
            "a foreign complete must not be mistaken for a missing transfer"
        );
        assert!(!manager.cancel("t", "device-b"));
        assert!(!dir.join("owned.txt").exists());

        // The owner can still finish the same transfer afterwards.
        assert_eq!(manager.chunk("t", "device-a", 0, &body).unwrap(), 5);
        let done = manager.complete("t", "device-a", &hash(&body));
        assert_eq!(done.status, FileStatus::Done, "{done:?}");

        fs::remove_dir_all(&dir).unwrap();
    }
}
