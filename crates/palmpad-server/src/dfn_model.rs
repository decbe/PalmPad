//! On-demand DeepFilterNet3 model download, SHA-256 verification, safe tarball
//! extraction, and removal (`feature = "dfn"`).
//!
//! No model weights are embedded in production binaries and no network request
//! is ever made until the user explicitly clicks download in the desktop UI.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use palmpad_audio::dfn::{self, MODEL_FILES, MODEL_SUBDIR};
use sha2::{Digest, Sha256};
use tar::Archive;

/// Official upstream DeepFilterNet3 ONNX archive (MIT OR Apache-2.0).
pub const DFN3_MODEL_URL: &str =
    "https://raw.githubusercontent.com/Rikorose/DeepFilterNet/v0.5.6/models/DeepFilterNet3_onnx.tar.gz";
/// SHA-256 digest of the upstream `v0.5.6/models/DeepFilterNet3_onnx.tar.gz`.
pub const DFN3_MODEL_SHA256: &str =
    "c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616";
/// Approximate archive size in bytes (~7.7 MiB) for UI progress fallbacks.
pub const DFN3_APPROX_SIZE_BYTES: u64 = 8_047_479;

const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
const MAX_TOTAL_EXTRACTED_BYTES: u64 = 32 * 1024 * 1024;
const CHUNK_SIZE: usize = 32 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DfnDownloadPhase {
    #[default]
    Idle,
    Downloading {
        downloaded: u64,
        total: Option<u64>,
    },
    Extracting,
    Completed,
    Failed(String),
}

struct Shared {
    active: AtomicBool,
    cancel: AtomicBool,
    phase: Mutex<DfnDownloadPhase>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            active: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            phase: Mutex::new(DfnDownloadPhase::Idle),
        }
    }
}

impl Shared {
    fn set_phase(&self, phase: DfnDownloadPhase) {
        if let Ok(mut slot) = self.phase.lock() {
            *slot = phase;
        }
    }
}

#[derive(Clone, Default)]
pub struct DfnModelDownloader {
    shared: Arc<Shared>,
}

impl DfnModelDownloader {
    pub fn snapshot(&self) -> DfnDownloadPhase {
        self.shared
            .phase
            .lock()
            .map(|p| p.clone())
            .unwrap_or_default()
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// Consume a completed download notification once and reset phase to `Idle`.
    pub fn take_completed(&self) -> bool {
        let Ok(mut slot) = self.shared.phase.lock() else {
            return false;
        };
        if matches!(*slot, DfnDownloadPhase::Completed) {
            *slot = DfnDownloadPhase::Idle;
            true
        } else {
            false
        }
    }

    pub fn clear_error(&self) {
        if !self.is_active() {
            if let Ok(mut slot) = self.shared.phase.lock() {
                if matches!(*slot, DfnDownloadPhase::Failed(_)) {
                    *slot = DfnDownloadPhase::Idle;
                }
            }
        }
    }

    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::Release);
    }

    /// Begin downloading, verifying, and extracting DeepFilterNet3 into
    /// `<models_dir>/DeepFilterNet3/`. No-op if a download is already running.
    pub fn start(&self, models_dir: PathBuf) {
        if self
            .shared
            .active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.shared.cancel.store(false, Ordering::Release);
        self.shared.set_phase(DfnDownloadPhase::Downloading {
            downloaded: 0,
            total: Some(DFN3_APPROX_SIZE_BYTES),
        });
        let shared = Arc::clone(&self.shared);
        let spawned = std::thread::Builder::new()
            .name("palmpad-dfn-dl".to_string())
            .spawn(move || {
                let result = download_and_install(&shared, &models_dir);
                if shared.cancel.load(Ordering::Acquire) {
                    shared.set_phase(DfnDownloadPhase::Idle);
                } else {
                    match result {
                        Ok(()) => shared.set_phase(DfnDownloadPhase::Completed),
                        Err(msg) => shared.set_phase(DfnDownloadPhase::Failed(msg)),
                    }
                }
                shared.active.store(false, Ordering::Release);
            });
        if let Err(err) = spawned {
            self.shared
                .set_phase(DfnDownloadPhase::Failed(format!("无法启动下载线程：{err}")));
            self.shared.active.store(false, Ordering::Release);
        }
    }
}

struct RemoveOnDrop {
    path: PathBuf,
    is_dir: bool,
    active: bool,
}

impl RemoveOnDrop {
    fn file(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: false,
            active: true,
        }
    }

    fn dir(path: PathBuf) -> Self {
        Self {
            path,
            is_dir: true,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        if self.is_dir {
            let _ = fs::remove_dir_all(&self.path);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn download_and_install(shared: &Shared, models_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(models_dir).map_err(|e| format!("无法创建模型目录：{e}"))?;
    let archive_path = models_dir.join(format!(".{MODEL_SUBDIR}.dl.{}.tar.gz", unique_suffix()));
    let _archive_guard = RemoveOnDrop::file(archive_path.clone());

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .build();
    let response = agent
        .get(DFN3_MODEL_URL)
        .call()
        .map_err(|e| format!("下载失败：{e}"))?;
    let total = response
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&len| len > 0 && len <= MAX_ARCHIVE_BYTES)
        .or(Some(DFN3_APPROX_SIZE_BYTES));

    let mut reader = response.into_reader();
    let mut out = File::create(&archive_path).map_err(|e| format!("无法写入临时文件：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut downloaded = 0u64;
    let mut last_reported = 0u64;

    loop {
        if shared.cancel.load(Ordering::Acquire) {
            return Err("已取消下载".to_string());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("读取下载流失败：{e}"))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_ARCHIVE_BYTES {
            return Err("模型压缩包超过大小上限（32 MB）".to_string());
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("写入临时文件失败：{e}"))?;
        hasher.update(&buf[..n]);
        if downloaded.saturating_sub(last_reported) >= 64 * 1024 {
            last_reported = downloaded;
            shared.set_phase(DfnDownloadPhase::Downloading { downloaded, total });
        }
    }
    out.flush().map_err(|e| format!("刷新临时文件失败：{e}"))?;
    drop(out);
    shared.set_phase(DfnDownloadPhase::Extracting);

    let digest = hex::encode(hasher.finalize());
    if digest != DFN3_MODEL_SHA256 {
        return Err(format!(
            "SHA-256 校验失败（期望 {DFN3_MODEL_SHA256}，实际 {digest}）"
        ));
    }

    extract_model_archive(&archive_path, models_dir, true)
}

/// Safely extract the four whitelisted DeepFilterNet3 files from a `.tar.gz`
/// archive into `<models_dir>/DeepFilterNet3/`, validating before swapping.
pub fn extract_model_archive(
    archive_path: &Path,
    models_dir: &Path,
    validate_model: bool,
) -> Result<(), String> {
    fs::create_dir_all(models_dir).map_err(|e| format!("无法创建模型目录：{e}"))?;
    let suffix = unique_suffix();
    let staging_dir = models_dir.join(format!(".{MODEL_SUBDIR}.staging.{suffix}"));
    fs::create_dir_all(&staging_dir).map_err(|e| format!("无法创建解压临时目录：{e}"))?;
    let mut staging_guard = RemoveOnDrop::dir(staging_dir.clone());

    let file = File::open(archive_path).map_err(|e| format!("无法打开模型压缩包：{e}"))?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);
    let mut extracted = HashSet::new();
    let mut total_bytes = 0u64;

    let entries = archive
        .entries()
        .map_err(|e| format!("解析 tar.gz 失败：{e}"))?;
    for entry_result in entries {
        let mut entry = entry_result.map_err(|e| format!("读取压缩包条目失败：{e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("无效的压缩包路径：{e}"))?
            .into_owned();
        // Reject absolute paths and any parent-directory traversal (`..`).
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!("压缩包包含不安全路径：{}", path.display()));
        }
        if !entry.header().entry_type().is_file() {
            if entry.header().entry_type().is_symlink()
                || entry.header().entry_type().is_hard_link()
            {
                return Err(format!("压缩包包含不允许的链接：{}", path.display()));
            }
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !MODEL_FILES.contains(&name) {
            continue;
        }
        let size = entry.size();
        if size > MAX_ENTRY_BYTES {
            return Err(format!("模型文件 {name} 超过单文件上限"));
        }
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_TOTAL_EXTRACTED_BYTES {
            return Err("解压后模型总大小超过上限（32 MB）".to_string());
        }
        let dst = staging_dir.join(name);
        let mut writer = File::create(&dst).map_err(|e| format!("无法写入 {name}：{e}"))?;
        let copied = io::copy(&mut entry.by_ref().take(MAX_ENTRY_BYTES + 1), &mut writer)
            .map_err(|e| format!("解压 {name} 失败：{e}"))?;
        if copied > MAX_ENTRY_BYTES {
            return Err(format!("模型文件 {name} 实际解压大小超过上限"));
        }
        writer
            .flush()
            .map_err(|e| format!("刷新 {name} 失败：{e}"))?;
        extracted.insert(name.to_string());
    }

    for required in MODEL_FILES {
        if !extracted.contains(required) {
            return Err(format!("压缩包缺少必需文件：{required}"));
        }
    }

    if validate_model {
        dfn::DfnEngine::load(Some(&staging_dir)).map_err(|e| format!("模型加载校验失败：{e}"))?;
    }

    let target_dir = models_dir.join(MODEL_SUBDIR);
    let backup_dir = models_dir.join(format!(".{MODEL_SUBDIR}.old.{suffix}"));
    let had_existing = target_dir.exists();
    if had_existing {
        fs::rename(&target_dir, &backup_dir).map_err(|e| format!("备份旧模型目录失败：{e}"))?;
    }
    if let Err(err) = fs::rename(&staging_dir, &target_dir) {
        if had_existing {
            let _ = fs::rename(&backup_dir, &target_dir);
        }
        return Err(format!("替换模型目录失败：{err}"));
    }
    staging_guard.disarm();
    if had_existing {
        let _ = fs::remove_dir_all(&backup_dir);
    }
    Ok(())
}

/// Remove the local DeepFilterNet3 model files under `models_dir`.
/// Deletes `<models_dir>/DeepFilterNet3/` and any whitelisted model files
/// placed directly under `models_dir`, leaving all other files untouched.
pub fn remove_local_model(models_dir: &Path) -> Result<(), String> {
    let nested = models_dir.join(MODEL_SUBDIR);
    if nested.exists() {
        fs::remove_dir_all(&nested).map_err(|e| format!("删除模型目录失败：{e}"))?;
    }
    for name in MODEL_FILES {
        let direct = models_dir.join(name);
        if direct.is_file() {
            fs::remove_file(&direct).map_err(|e| format!("删除 {name} 失败：{e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tar::Builder;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("palmpad-dfn-model-{tag}-{}", unique_suffix()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_archive(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let gz = GzEncoder::new(file, Compression::fast());
        let mut builder = Builder::new(gz);
        for (name, data) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn extracts_flattens_upstream_prefix_and_removes_model() {
        let root = temp_dir("ok");
        let archive = root.join("dfn.tar.gz");
        let models_dir = root.join("models");
        write_archive(
            &archive,
            &[
                ("tmp/export/config.ini", b"[df]\n"),
                ("tmp/export/enc.onnx", b"enc"),
                ("tmp/export/erb_dec.onnx", b"erb"),
                ("tmp/export/df_dec.onnx", b"df"),
                ("tmp/export/ignored.txt", b"no"),
            ],
        );
        extract_model_archive(&archive, &models_dir, false).unwrap();
        let installed = models_dir.join(MODEL_SUBDIR);
        for name in MODEL_FILES {
            assert!(installed.join(name).is_file(), "missing {name}");
        }
        assert!(!installed.join("ignored.txt").exists());
        assert_eq!(dfn::resolve_model_dir(&models_dir), Some(installed));

        // Direct whitelisted files are also cleaned without touching unrelated files.
        fs::write(models_dir.join("enc.onnx"), b"x").unwrap();
        fs::write(models_dir.join("keep.txt"), b"keep").unwrap();
        remove_local_model(&models_dir).unwrap();
        assert_eq!(dfn::resolve_model_dir(&models_dir), None);
        assert!(!models_dir.join("enc.onnx").exists());
        assert!(models_dir.join("keep.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_parent_traversal_and_missing_files() {
        let root = temp_dir("bad");
        let models_dir = root.join("models");

        let traversal = root.join("traversal.tar.gz");
        let file = File::create(&traversal).unwrap();
        let gz = GzEncoder::new(file, Compression::fast());
        let mut builder = Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        // Set raw path bypassing Builder::append_data sanitization.
        let raw_name = b"../enc.onnx";
        let gnu = header.as_gnu_mut().unwrap();
        gnu.name[..raw_name.len()].copy_from_slice(raw_name);
        header.set_cksum();
        builder.append(&header, &b"evil"[..]).unwrap();
        builder.into_inner().unwrap().finish().unwrap();
        assert!(extract_model_archive(&traversal, &models_dir, false).is_err());
        assert_eq!(dfn::resolve_model_dir(&models_dir), None);

        let incomplete = root.join("incomplete.tar.gz");
        write_archive(&incomplete, &[("tmp/export/config.ini", b"x")]);
        assert!(extract_model_archive(&incomplete, &models_dir, false).is_err());
        assert_eq!(dfn::resolve_model_dir(&models_dir), None);
        let _ = fs::remove_dir_all(&root);
    }
}
