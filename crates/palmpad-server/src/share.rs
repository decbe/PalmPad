//! PC → phone file sharing.
//!
//! The server exposes one folder (default `~/Downloads/PalmPad/share`). A
//! paired device with the `files` scope can list it and fetch a file; the file
//! is hashed with BLAKE3 up front, offered, streamed in acknowledged-sized
//! chunks over the control lane, and finished with `file_result`.
//!
//! Requests may name a subdirectory (`FileList.path` / `FileFetch.path`), but
//! only plain relative components are accepted: no `..`, no absolute paths, no
//! dotfiles, no symlinks. Every resolved path is canonicalized and must stay
//! inside the share root, so a phone cannot walk out of the shared folder.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use palmpad_core::FileEntry;

/// Refuse to stream anything larger than this.
pub const MAX_FETCH_SIZE: u64 = 512 * 1024 * 1024;
/// Chunk size for outbound transfers.
pub const FETCH_CHUNK_SIZE: usize = 128 * 1024;

pub struct ShareFolder {
    root: PathBuf,
}

impl ShareFolder {
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Files and subdirectories at the share root, directories first.
    pub fn list(&self) -> Result<Vec<FileEntry>, String> {
        self.list_in(None)
    }

    /// Files and subdirectories in `path` (root when `None` or empty),
    /// directories first, then newest first.
    pub fn list_in(&self, path: Option<&str>) -> Result<Vec<FileEntry>, String> {
        let directory = self.resolve_dir(path)?;
        let mut entries = Vec::new();
        for item in
            fs::read_dir(&directory).map_err(|error| format!("cannot read share: {error}"))?
        {
            let item = item.map_err(|error| format!("cannot read share: {error}"))?;
            // Do not follow symlinks: `resolve` rejects the ones that point out
            // of the share, so listing them would offer files that cannot be
            // fetched (and reveal their names).
            let file_type = match item.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            if file_type.is_symlink() {
                continue;
            }
            let metadata = match item.metadata() {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if !file_type.is_file() && !file_type.is_dir() {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs())
                .unwrap_or(0);
            let dir = file_type.is_dir();
            entries.push(FileEntry {
                name,
                size: if dir { 0 } else { metadata.len() },
                modified,
                dir,
            });
        }
        entries.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then(b.modified.cmp(&a.modified))
                .then(a.name.cmp(&b.name))
        });
        Ok(entries)
    }

    /// Resolve a client-supplied relative directory to a real directory inside
    /// the share. `None` (or an empty string) is the root.
    pub fn resolve_dir(&self, path: Option<&str>) -> Result<PathBuf, String> {
        let root = self.canonical_root()?;
        let mut target = root.clone();
        for part in relative_dir_parts(path)? {
            target.push(part);
        }
        let target = fs::canonicalize(&target).map_err(|_| "folder not found".to_string())?;
        if !target.starts_with(&root) {
            return Err("folder not found".into());
        }
        if !target.is_dir() {
            return Err("not a folder".into());
        }
        Ok(target)
    }

    fn canonical_root(&self) -> Result<PathBuf, String> {
        fs::canonicalize(&self.root).map_err(|error| format!("cannot read share: {error}"))
    }

    /// Resolve a requested name to a readable file inside the share.
    pub fn resolve(&self, name: &str) -> Result<(PathBuf, u64), String> {
        self.resolve_in(None, name)
    }

    /// Resolve `name` inside the subdirectory `path`.
    pub fn resolve_in(&self, path: Option<&str>, name: &str) -> Result<(PathBuf, u64), String> {
        let base = Path::new(name)
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| "invalid file name".to_string())?;
        if base.starts_with('.') {
            return Err("invalid file name".into());
        }
        let directory = self.resolve_dir(path)?;
        let target = directory.join(base);
        // The final component is not enough on its own: a symlink placed in the
        // share could point anywhere. Resolve it and require the target to stay
        // inside the share root.
        let root = self.canonical_root()?;
        let resolved = fs::canonicalize(&target).map_err(|_| "file not found".to_string())?;
        if !resolved.starts_with(&root) {
            return Err("file not found".into());
        }
        let metadata = fs::metadata(&resolved).map_err(|_| "file not found".to_string())?;
        if !metadata.is_file() {
            return Err("not a file".into());
        }
        if metadata.len() > MAX_FETCH_SIZE {
            return Err(format!("file is larger than {MAX_FETCH_SIZE} bytes"));
        }
        Ok((target, metadata.len()))
    }

    /// Hash a file so the offer can carry its BLAKE3 digest.
    pub fn prepare(&self, name: &str) -> Result<(u64, String), String> {
        self.prepare_in(None, name)
    }

    pub fn prepare_in(&self, path: Option<&str>, name: &str) -> Result<(u64, String), String> {
        let (path, size) = self.resolve_in(path, name)?;
        let mut file = File::open(&path).map_err(|error| format!("cannot open file: {error}"))?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = vec![0u8; 256 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| format!("cannot read file: {error}"))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok((size, hasher.finalize().to_hex().to_string()))
    }

    /// Read one chunk at `offset` for a download in progress.
    pub fn read_chunk(&self, name: &str, offset: u64, max: usize) -> Result<Vec<u8>, String> {
        self.read_chunk_in(None, name, offset, max)
    }

    pub fn read_chunk_in(
        &self,
        path: Option<&str>,
        name: &str,
        offset: u64,
        max: usize,
    ) -> Result<Vec<u8>, String> {
        use std::io::{Seek, SeekFrom};
        let (path, size) = self.resolve_in(path, name)?;
        if offset > size {
            return Err("offset is past the end of the file".into());
        }
        let mut file = File::open(&path).map_err(|error| format!("cannot open file: {error}"))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|error| format!("cannot seek file: {error}"))?;
        let want = max.min((size - offset) as usize);
        let mut buffer = vec![0u8; want];
        let mut filled = 0;
        while filled < want {
            let read = file
                .read(&mut buffer[filled..])
                .map_err(|error| format!("cannot read file: {error}"))?;
            if read == 0 {
                break;
            }
            filled += read;
        }
        buffer.truncate(filled);
        Ok(buffer)
    }
}

/// Split a client-supplied relative directory into safe components.
///
/// `None` or an empty string is the root. Components must be plain names: no
/// `..`, no `.`, no leading dots (dotfiles stay hidden), no absolute paths and
/// no backslashes.
fn relative_dir_parts(path: Option<&str>) -> Result<Vec<&str>, String> {
    let Some(path) = path.filter(|value| !value.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let mut parts = Vec::new();
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.starts_with('.')
            || part.contains('\\')
        {
            return Err("invalid folder path".into());
        }
        parts.push(part);
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_share(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-share-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn lists_visible_files_and_folders_only() {
        let dir = temp_share("list");
        fs::write(dir.join("report.pdf"), b"pdf").unwrap();
        fs::write(dir.join(".hidden"), b"x").unwrap();
        fs::create_dir_all(dir.join("folder")).unwrap();
        fs::create_dir_all(dir.join(".hidden-folder")).unwrap();
        let share = ShareFolder::open(&dir).unwrap();
        let entries = share.list().unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");

        // Directories come first so the phone can navigate before downloading.
        assert_eq!(entries[0].name, "folder");
        assert!(entries[0].dir);
        assert_eq!(entries[0].size, 0);

        assert_eq!(entries[1].name, "report.pdf");
        assert!(!entries[1].dir);
        assert_eq!(entries[1].size, 3);
        assert!(entries[1].modified > 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_and_resolves_a_subdirectory() {
        let dir = temp_share("subdir");
        fs::create_dir_all(dir.join("photos/2026")).unwrap();
        fs::write(dir.join("photos/2026/a.jpg"), b"jpeg").unwrap();
        fs::write(dir.join("photos/b.jpg"), b"jpeg2").unwrap();
        let share = ShareFolder::open(&dir).unwrap();

        let root = share.list().unwrap();
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].name, "photos");
        assert!(root[0].dir);

        let photos = share.list_in(Some("photos")).unwrap();
        let names: Vec<&str> = photos.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["2026", "b.jpg"]);
        assert!(photos[0].dir);
        assert!(!photos[1].dir);

        let nested = share.list_in(Some("photos/2026")).unwrap();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].name, "a.jpg");

        // Fetch works from a nested directory, not just the root.
        let (path, size) = share.resolve_in(Some("photos/2026"), "a.jpg").unwrap();
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(dir.join("photos/2026/a.jpg")).unwrap()
        );
        assert_eq!(size, 4);
        let (size, hash) = share.prepare_in(Some("photos/2026"), "a.jpg").unwrap();
        assert_eq!(size, 4);
        assert_eq!(hash, blake3::hash(b"jpeg").to_hex().to_string());
        let chunk = share
            .read_chunk_in(Some("photos/2026"), "a.jpg", 0, 1024)
            .unwrap();
        assert_eq!(chunk, b"jpeg");

        // The root wrappers still behave as before.
        assert!(share.resolve("a.jpg").is_err());
        assert!(
            share.resolve("photos/b.jpg").is_err(),
            "root fetch is a name, not a path"
        );

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn subdirectory_paths_cannot_escape() {
        let dir = temp_share("subdir-escape");
        let outside = temp_share("subdir-escape-outside");
        fs::create_dir_all(outside.join("secret")).unwrap();
        fs::write(outside.join("secret/x.txt"), b"secret").unwrap();
        fs::create_dir_all(dir.join("inside")).unwrap();
        fs::write(dir.join("inside/ok.txt"), b"ok").unwrap();
        let share = ShareFolder::open(&dir).unwrap();

        for path in [
            "..",
            "../",
            "inside/../..",
            "/etc",
            "inside/../../etc",
            ".hidden",
            "inside/.git",
        ] {
            assert!(
                share.list_in(Some(path)).is_err(),
                "listing {path:?} must be refused"
            );
        }
        // Absolute and traversal paths are refused for files too.
        for path in ["..", "/etc", "inside/.."] {
            assert!(
                share.resolve_in(Some(path), "ok.txt").is_err(),
                "resolving in {path:?} must be refused"
            );
        }
        assert!(share.resolve_in(Some("missing"), "x.txt").is_err());
        assert!(share.resolve_in(Some("inside"), "missing.txt").is_err());

        #[cfg(unix)]
        {
            // A symlinked directory that points outside the share is neither
            // listed nor usable as a path.
            std::os::unix::fs::symlink(&outside, dir.join("escape")).unwrap();
            let entries = share.list().unwrap();
            assert!(
                entries.iter().all(|entry| entry.name != "escape"),
                "an escaping symlink must not be listed: {entries:?}"
            );
            assert!(share.list_in(Some("escape")).is_err());
            assert!(share.resolve_in(Some("escape"), "x.txt").is_err());
        }

        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }

    #[test]
    fn resolves_only_inside_the_share() {
        let dir = temp_share("resolve");
        fs::write(dir.join("a.txt"), b"hello").unwrap();
        let share = ShareFolder::open(&dir).unwrap();
        let (path, size) = share.resolve("a.txt").unwrap();
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(dir.join("a.txt")).unwrap()
        );
        assert_eq!(size, 5);

        // Traversal is reduced to the final component, which is not in the
        // share, so the request fails instead of escaping.
        assert!(share.resolve("../../etc/passwd").is_err());
        fs::write(dir.join("passwd"), b"inside").unwrap();
        let (path, _) = share.resolve("../../etc/passwd").unwrap();
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(dir.join("passwd")).unwrap()
        );
        assert!(share.resolve(".hidden").is_err());
        assert!(share.resolve("missing.txt").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn prepare_hashes_the_whole_file() {
        let dir = temp_share("hash");
        let body = b"download me".to_vec();
        let mut file = File::create(dir.join("f.bin")).unwrap();
        file.write_all(&body).unwrap();
        drop(file);
        let share = ShareFolder::open(&dir).unwrap();
        let (size, hash) = share.prepare("f.bin").unwrap();
        assert_eq!(size, body.len() as u64);
        assert_eq!(hash, blake3::hash(&body).to_hex().to_string());

        let mut round_trip = Vec::new();
        let mut offset = 0;
        loop {
            let chunk = share.read_chunk("f.bin", offset, 4).unwrap();
            if chunk.is_empty() {
                break;
            }
            offset += chunk.len() as u64;
            round_trip.extend_from_slice(&chunk);
        }
        assert_eq!(round_trip, body);
        assert!(share.read_chunk("f.bin", 99, 4).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_escape_the_share() {
        let dir = temp_share("symlink");
        let outside = temp_share("symlink-outside");
        fs::write(outside.join("secret.txt"), b"secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), dir.join("link.txt")).unwrap();

        let share = ShareFolder::open(&dir).unwrap();
        assert!(share.resolve("link.txt").is_err());
        assert!(share.prepare("link.txt").is_err());
        assert!(
            share.list().unwrap().is_empty(),
            "an escaping symlink must not even be listed"
        );

        // A symlink that stays inside the share is still served.
        fs::write(dir.join("real.txt"), b"fine").unwrap();
        std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("inside.txt")).unwrap();
        assert_eq!(share.resolve("inside.txt").unwrap().1, 4);

        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&outside).unwrap();
    }
}
