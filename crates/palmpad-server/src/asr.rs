//! Local speech recognition through the Node helper and the transcribe-cpp +
//! SenseVoice engine Orca already installs on this PC.
//!
//! The phone sends 16 kHz mono s16le PCM over the encrypted control lane
//! (`asr_start` / `asr_chunk` / `asr_stop`). The server buffers one utterance
//! per device, writes it to a private temporary file, and asks a persistent
//! Node helper ([`scripts/asr-helper.mjs`]) to transcribe it. The helper loads
//! the model once, splits long audio into <=29 s pieces at low-energy points
//! and reuses the loaded model across requests. Nothing leaves the PC and no
//! API key or cloud service is involved.
//!
//! Configuration comes from the environment:
//!
//! - `PALMPAD_ASR_NODE`: Node.js executable (otherwise `node` from `PATH`,
//!   then `ELECTRON_RUN_AS_NODE=1 /opt/Orca/orca-ide`)
//! - `PALMPAD_ASR_ENGINE_PATH`: transcribe-cpp `dist/index.js`
//! - `PALMPAD_ASR_MODEL`: SenseVoice GGUF model
//! - `PALMPAD_ASR_HELPER`: helper script (otherwise resolved from the
//!   installed resource dir or the checkout)
//! - `PALMPAD_ASR_BACKEND`: `cpu` by default (GPU was unreliable on Orca hosts)
//! - `PALMPAD_ASR=off`: disable the feature

use std::collections::{HashSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Sample rate the phone resamples to and the model expects.
pub const ASR_SAMPLE_RATE: u32 = 16_000;
/// Maximum length of one utterance; the server rejects longer recordings.
pub const MAX_ASR_AUDIO_MS: u64 = 60_000;
/// `MAX_ASR_AUDIO_MS` of 16 kHz mono s16le.
pub const MAX_ASR_PCM_BYTES: usize =
    (MAX_ASR_AUDIO_MS as usize / 1000) * (ASR_SAMPLE_RATE as usize) * 2;
/// Below ~0.2 s there is nothing to recognise.
pub const MIN_ASR_PCM_BYTES: usize = (ASR_SAMPLE_RATE as usize / 5) * 2;
/// A whole-job ceiling so a wedged helper cannot hold the task forever.
pub const ASR_JOB_TIMEOUT: Duration = Duration::from_secs(60);

const DEFAULT_ORCA_DIR: &str = "/opt/Orca";
const ENGINE_SUFFIX: &str = "resources/node_modules/transcribe-cpp/dist/index.js";
const MODEL_SUFFIX: &str =
    "orca/speech-models/sense-voice-zh-en-ja-ko-yue/SenseVoiceSmall-Q8_0.gguf";
const DEFAULT_BACKEND: &str = "cpu";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrTranscript {
    pub text: String,
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrError {
    pub code: String,
    pub message: String,
}

impl AsrError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Reported by `config {key:"asr"}` so the phone can explain a missing engine
/// before the user records anything.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AsrStatus {
    pub available: bool,
    pub detail: Option<String>,
}

/// A pluggable transcription backend. The production implementation is
/// [`LocalAsr`]; tests use a stub.
pub trait AsrEngine: Send + Sync {
    fn status(&self) -> AsrStatus;
    /// Transcribe 16 kHz mono s16le PCM bytes.
    fn transcribe(&self, request_id: &str, pcm: &[u8]) -> Result<AsrTranscript, AsrError>;
    /// Best-effort cancellation of a queued/running request (kills the helper
    /// process for [`LocalAsr`]).
    fn cancel(&self, request_id: &str) {
        let _ = request_id;
    }
}

/// An explicitly disabled engine (`PALMPAD_ASR=off`).
pub struct DisabledAsr {
    detail: String,
}

impl DisabledAsr {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

impl AsrEngine for DisabledAsr {
    fn status(&self) -> AsrStatus {
        AsrStatus {
            available: false,
            detail: Some(self.detail.clone()),
        }
    }

    fn transcribe(&self, _request_id: &str, _pcm: &[u8]) -> Result<AsrTranscript, AsrError> {
        Err(AsrError::new("asr_unavailable", self.detail.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeRuntime {
    Node(PathBuf),
    /// `ELECTRON_RUN_AS_NODE=1 /opt/Orca/orca-ide script`
    Electron(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrConfig {
    pub helper: PathBuf,
    pub node: Option<NodeRuntime>,
    pub node_detail: Option<String>,
    pub engine: PathBuf,
    pub model: PathBuf,
    pub backend: String,
}

impl AsrConfig {
    /// Probe the environment, Orca install and speech-model directory.
    pub fn from_env() -> Self {
        let helper = resolve_helper();
        let engine = env_path("PALMPAD_ASR_ENGINE_PATH").unwrap_or_else(|| {
            let root =
                env_path("PALMPAD_ORCA_DIR").unwrap_or_else(|| PathBuf::from(DEFAULT_ORCA_DIR));
            root.join(ENGINE_SUFFIX)
        });
        let model = env_path("PALMPAD_ASR_MODEL").unwrap_or_else(default_model_path);
        let backend = std::env::var("PALMPAD_ASR_BACKEND")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_BACKEND.to_owned());
        let (node, node_detail) = resolve_node();
        Self {
            helper,
            node,
            node_detail,
            engine,
            model,
            backend,
        }
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn default_model_path() -> PathBuf {
    if let Some(config) = env_path("XDG_CONFIG_HOME") {
        return config.join(MODEL_SUFFIX);
    }
    if let Some(home) = env_path("HOME") {
        return home.join(".config").join(MODEL_SUFFIX);
    }
    PathBuf::from(".config").join(MODEL_SUFFIX)
}

fn resolve_helper() -> PathBuf {
    if let Some(value) = env_path("PALMPAD_ASR_HELPER") {
        return value;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // Installed layout: <prefix>/bin/palmpad-desktop and
            // <prefix>/lib/PalmPad/scripts/asr-helper.mjs.
            candidates.push(
                dir.join("../lib/PalmPad/scripts/asr-helper.mjs")
                    .components()
                    .collect::<PathBuf>(),
            );
            candidates.push(dir.join("scripts/asr-helper.mjs"));
            // Dev checkout: target/{debug,release}/palmpad-desktop.
            candidates.push(dir.join("../../scripts/asr-helper.mjs"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("scripts/asr-helper.mjs"));
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/asr-helper.mjs")
            .components()
            .collect::<PathBuf>(),
    );
    candidates
        .iter()
        .find(|path| path.is_file())
        .cloned()
        .unwrap_or_else(|| {
            candidates
                .into_iter()
                .next()
                .unwrap_or_else(|| PathBuf::from("scripts/asr-helper.mjs"))
        })
}

fn resolve_node() -> (Option<NodeRuntime>, Option<String>) {
    if let Some(value) = env_path("PALMPAD_ASR_NODE") {
        if is_executable(&value) {
            return (Some(NodeRuntime::Node(value)), None);
        }
        return (
            None,
            Some(format!(
                "PALMPAD_ASR_NODE 指向的 Node.js 不存在或不可执行：{}",
                value.display()
            )),
        );
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join("node");
            if is_executable(&candidate) {
                return (Some(NodeRuntime::Node(candidate)), None);
            }
        }
    }
    let orca_root = env_path("PALMPAD_ORCA_DIR").unwrap_or_else(|| PathBuf::from(DEFAULT_ORCA_DIR));
    let electron = orca_root.join("orca-ide");
    if is_executable(&electron) {
        return (Some(NodeRuntime::Electron(electron)), None);
    }
    (
        None,
        Some(
            "未找到 Node.js：请安装 node 或设置 PALMPAD_ASR_NODE（也找不到 /opt/Orca/orca-ide）"
                .into(),
        ),
    )
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        // Windows has no executable bit in the metadata; extension checks are
        // the platform idiom, but any readable file is accepted here so the
        // helper path works from the bundled layout too.
        true
    }
}

/// The persistent Node helper: one loaded model, serialized requests.
pub struct LocalAsr {
    config: AsrConfig,
    inner: Mutex<Option<HelperChild>>,
    active: Mutex<Option<ActiveRequest>>,
    cancelled: Mutex<HashSet<String>>,
    seq: AtomicU64,
}

struct ActiveRequest {
    request_id: String,
    child: Arc<Mutex<Child>>,
}

impl ActiveRequest {
    fn kill(&self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct HelperChild {
    stdin: ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    child: Arc<Mutex<Child>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    seq: u64,
}

impl Drop for HelperChild {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Removes the private PCM file on every exit path, including errors.
struct TempPcm {
    path: PathBuf,
}

impl TempPcm {
    fn write(bytes: &[u8], seq: u64) -> Result<Self, AsrError> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "palmpad-asr-{}-{seq}-{nanos}.s16le",
            std::process::id()
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|error| {
            AsrError::new("engine_error", format!("无法创建临时录音文件：{error}"))
        })?;
        if let Err(error) = file.write_all(bytes).and_then(|_| file.flush()) {
            let _ = std::fs::remove_file(&path);
            return Err(AsrError::new(
                "engine_error",
                format!("无法写入临时录音文件：{error}"),
            ));
        }
        Ok(Self { path })
    }
}

impl Drop for TempPcm {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl LocalAsr {
    pub fn new(config: AsrConfig) -> Self {
        Self {
            config,
            inner: Mutex::new(None),
            active: Mutex::new(None),
            cancelled: Mutex::new(HashSet::new()),
            seq: AtomicU64::new(1),
        }
    }

    pub fn from_env() -> Self {
        Self::new(AsrConfig::from_env())
    }

    pub fn config(&self) -> &AsrConfig {
        &self.config
    }

    fn spawn_child(&self) -> Result<HelperChild, AsrError> {
        let node = self.config.node.as_ref().ok_or_else(|| {
            AsrError::new(
                "asr_unavailable",
                self.config
                    .node_detail
                    .clone()
                    .unwrap_or_else(|| "未找到 Node.js".into()),
            )
        })?;
        let mut command = match node {
            NodeRuntime::Node(program) => {
                let mut command = Command::new(program);
                command.arg(&self.config.helper);
                command
            }
            NodeRuntime::Electron(program) => {
                let mut command = Command::new(program);
                command.env("ELECTRON_RUN_AS_NODE", "1");
                command.arg(&self.config.helper);
                command
            }
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            AsrError::new("engine_error", format!("无法启动语音识别辅助进程：{error}"))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AsrError::new("engine_error", "helper stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AsrError::new("engine_error", "helper stdout unavailable"))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| AsrError::new("engine_error", "helper stderr unavailable"))?;
        let stderr = Arc::new(Mutex::new(VecDeque::new()));
        let stderr_for_thread = stderr.clone();
        std::thread::Builder::new()
            .name("palmpad-asr-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr_pipe).lines().map_while(Result::ok) {
                    if let Ok(mut lines) = stderr_for_thread.lock() {
                        if lines.len() >= 20 {
                            lines.pop_front();
                        }
                        lines.push_back(line);
                    }
                }
            })
            .map_err(|error| AsrError::new("engine_error", format!("无法启动日志线程：{error}")))?;
        Ok(HelperChild {
            stdin,
            stdout: BufReader::new(stdout),
            child: Arc::new(Mutex::new(child)),
            stderr,
            seq: 0,
        })
    }

    fn stderr_tail(lines: &Arc<Mutex<VecDeque<String>>>) -> Option<String> {
        let lines = lines.lock().ok()?;
        let last = lines.back()?.trim();
        if last.is_empty() {
            None
        } else {
            Some(last.chars().take(300).collect())
        }
    }
}

impl AsrEngine for LocalAsr {
    fn status(&self) -> AsrStatus {
        let detail = if !self.config.helper.is_file() {
            Some(format!(
                "未找到语音识别辅助脚本：{}（可用 PALMPAD_ASR_HELPER 指定）",
                self.config.helper.display()
            ))
        } else if self.config.node.is_none() {
            Some(
                self.config
                    .node_detail
                    .clone()
                    .unwrap_or_else(|| "未找到 Node.js（可用 PALMPAD_ASR_NODE 指定）".into()),
            )
        } else if !self.config.engine.is_file() {
            Some(format!(
                "未找到本地语音识别引擎 transcribe-cpp：{}（可用 PALMPAD_ASR_ENGINE_PATH 指定）",
                self.config.engine.display()
            ))
        } else if !self.config.model.is_file() {
            Some(format!(
                "未找到本地语音识别模型 SenseVoice：{}（可用 PALMPAD_ASR_MODEL 指定）",
                self.config.model.display()
            ))
        } else {
            None
        };
        AsrStatus {
            available: detail.is_none(),
            detail,
        }
    }

    fn cancel(&self, request_id: &str) {
        if let Ok(mut cancelled) = self.cancelled.lock() {
            if cancelled.len() >= 64 {
                cancelled.clear();
            }
            cancelled.insert(request_id.to_owned());
        }
        if let Ok(active) = self.active.lock() {
            if let Some(active) = active.as_ref().filter(|a| a.request_id == request_id) {
                active.kill();
            }
        }
    }

    fn transcribe(&self, request_id: &str, pcm: &[u8]) -> Result<AsrTranscript, AsrError> {
        if self
            .cancelled
            .lock()
            .map(|mut cancelled| cancelled.remove(request_id))
            .unwrap_or(false)
        {
            return Err(AsrError::new("cancelled", "已取消"));
        }
        let status = self.status();
        if !status.available {
            return Err(AsrError::new(
                "asr_unavailable",
                status.detail.unwrap_or_else(|| "本地语音识别不可用".into()),
            ));
        }
        let mut slot = self
            .inner
            .lock()
            .map_err(|_| AsrError::new("engine_error", "语音识别状态锁异常"))?;
        if slot.is_none() {
            *slot = Some(self.spawn_child()?);
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let temp = TempPcm::write(pcm, seq)?;
        let (result, broken) = self.transcribe_locked(&mut slot, request_id, &temp.path);
        if broken {
            // Drop the helper process so the next request starts a fresh one.
            *slot = None;
        }
        if let Ok(mut cancelled) = self.cancelled.lock() {
            cancelled.remove(request_id);
        }
        result
    }
}

impl LocalAsr {
    fn transcribe_locked(
        &self,
        slot: &mut Option<HelperChild>,
        request_id: &str,
        pcm_path: &Path,
    ) -> (Result<AsrTranscript, AsrError>, bool) {
        let child = slot.as_mut().expect("helper child present");
        child.seq += 1;
        let request = serde_json::json!({
            "id": child.seq,
            "cmd": "transcribe",
            "pcm": pcm_path.to_string_lossy(),
            "engine": self.config.engine.to_string_lossy(),
            "model": self.config.model.to_string_lossy(),
            "backend": self.config.backend,
        });
        let line = match serde_json::to_string(&request) {
            Ok(line) => line,
            Err(error) => {
                return (
                    Err(AsrError::new(
                        "engine_error",
                        format!("无法编码辅助进程请求：{error}"),
                    )),
                    false,
                )
            }
        };
        if let Err(error) = writeln!(child.stdin, "{line}").and_then(|_| child.stdin.flush()) {
            return (
                Err(AsrError::new(
                    "engine_error",
                    format!("语音识别辅助进程不可用：{error}"),
                )),
                true,
            );
        }
        {
            let child_handle = child.child.clone();
            if let Ok(mut active) = self.active.lock() {
                *active = Some(ActiveRequest {
                    request_id: request_id.to_owned(),
                    child: child_handle,
                });
            }
        }
        let mut response = String::new();
        let read = child.stdout.read_line(&mut response);
        if let Ok(mut active) = self.active.lock() {
            if active
                .as_ref()
                .is_some_and(|entry| entry.request_id == request_id)
            {
                *active = None;
            }
        }
        let read = match read {
            Ok(0) => {
                let tail = Self::stderr_tail(&child.stderr)
                    .map(|line| format!("（{line}）"))
                    .unwrap_or_default();
                return (
                    Err(AsrError::new(
                        "engine_error",
                        format!("语音识别辅助进程意外退出{tail}"),
                    )),
                    true,
                );
            }
            Ok(_) => response,
            Err(error) => {
                return (
                    Err(AsrError::new(
                        "engine_error",
                        format!("读取语音识别结果失败：{error}"),
                    )),
                    true,
                );
            }
        };
        let value: serde_json::Value = match serde_json::from_str(read.trim()) {
            Ok(value) => value,
            Err(error) => {
                let tail = Self::stderr_tail(&child.stderr)
                    .map(|line| format!("（{line}）"))
                    .unwrap_or_default();
                return (
                    Err(AsrError::new(
                        "engine_error",
                        format!("语音识别辅助进程返回了无效内容：{error}{tail}"),
                    )),
                    true,
                );
            }
        };
        if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            let text = value
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let language = value
                .get("language")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            (Ok(AsrTranscript { text, language }), false)
        } else {
            let code = value
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("engine_error");
            let message = value
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("本地语音识别失败")
                .trim()
                .to_owned();
            let mapped = match code {
                "engine_missing" | "model_missing" => AsrError::new("asr_unavailable", message),
                "empty_audio" | "invalid_pcm" => AsrError::new("empty_audio", message),
                _ => AsrError::new("engine_error", format!("本地语音识别失败：{message}")),
            };
            // A load failure is not fatal to the helper process, but resetting
            // it on engine errors keeps a partially loaded model from sticking.
            let broken = code == "engine_load_failed" || code == "transcribe_failed";
            (Err(mapped), broken)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_explains_missing_pieces() {
        let dir = temp_dir("status");
        let missing = dir.join("nope");
        let config = AsrConfig {
            helper: missing.clone(),
            node: None,
            node_detail: Some("no node".into()),
            engine: missing.clone(),
            model: missing.clone(),
            backend: "cpu".into(),
        };
        let status = LocalAsr::new(config).status();
        assert!(!status.available);
        assert!(status.detail.unwrap().contains("辅助脚本"));

        let helper = dir.join("helper.mjs");
        std::fs::write(&helper, "// test").unwrap();
        let config = AsrConfig {
            helper: helper.clone(),
            node: None,
            node_detail: Some("no node here".into()),
            engine: missing.clone(),
            model: missing.clone(),
            backend: "cpu".into(),
        };
        let status = LocalAsr::new(config).status();
        assert!(!status.available);
        assert!(status.detail.unwrap().contains("no node here"));

        let config = AsrConfig {
            helper: helper.clone(),
            node: Some(NodeRuntime::Node(PathBuf::from("/bin/true"))),
            node_detail: None,
            engine: missing.clone(),
            model: missing.clone(),
            backend: "cpu".into(),
        };
        let status = LocalAsr::new(config).status();
        assert!(!status.available);
        assert!(status.detail.unwrap().contains("transcribe-cpp"));

        let engine = dir.join("index.js");
        std::fs::write(&engine, "export {}").unwrap();
        let config = AsrConfig {
            helper,
            node: Some(NodeRuntime::Node(PathBuf::from("/bin/true"))),
            node_detail: None,
            engine,
            model: missing,
            backend: "cpu".into(),
        };
        let status = LocalAsr::new(config).status();
        assert!(!status.available);
        assert!(status.detail.unwrap().contains("SenseVoice"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_engine_is_explicit() {
        let engine = DisabledAsr::new("off");
        assert!(!engine.status().available);
        let error = engine.transcribe("x", &[]).unwrap_err();
        assert_eq!(error.code, "asr_unavailable");
    }

    #[test]
    fn cancelling_before_start_does_not_spawn() {
        let dir = temp_dir("cancel");
        let helper = dir.join("helper.mjs");
        std::fs::write(&helper, "// test").unwrap();
        let engine = LocalAsr::new(AsrConfig {
            helper,
            node: Some(NodeRuntime::Node(PathBuf::from("/bin/true"))),
            node_detail: None,
            engine: PathBuf::from("/bin/true"),
            model: PathBuf::from("/bin/true"),
            backend: "cpu".into(),
        });
        engine.cancel("req-1");
        let error = engine.transcribe("req-1", &[0u8; 8]).unwrap_err();
        assert_eq!(error.code, "cancelled");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-asr-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Convert the 24 kHz/24-bit mono test WAV into 16 kHz mono s16le using
    /// linear downsampling. Kept in the test so no parser crate is needed.
    fn wav_to_16k_s16le(wav: &[u8]) -> Option<Vec<u8>> {
        if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
            return None;
        }
        let mut offset = 12;
        let mut channels = 0u16;
        let mut sample_rate = 0u32;
        let mut bits = 0u16;
        let mut data: Option<&[u8]> = None;
        while offset + 8 <= wav.len() {
            let id = &wav[offset..offset + 4];
            let size = u32::from_le_bytes(wav[offset + 4..offset + 8].try_into().ok()?) as usize;
            let body_start = offset + 8;
            let body_end = (body_start + size).min(wav.len());
            let body = &wav[body_start..body_end];
            match id {
                b"fmt " if body.len() >= 16 => {
                    channels = u16::from_le_bytes(body[2..4].try_into().ok()?);
                    sample_rate = u32::from_le_bytes(body[4..8].try_into().ok()?);
                    bits = u16::from_le_bytes(body[14..16].try_into().ok()?);
                }
                b"data" => data = Some(body),
                _ => {}
            }
            offset = body_start + size + (size & 1);
        }
        let data = data?;
        if channels != 1 || bits != 24 || sample_rate == 0 {
            return None;
        }
        let frames = data.len() / 3;
        let mut mono = Vec::with_capacity(frames);
        for index in 0..frames {
            let bytes = &data[index * 3..index * 3 + 3];
            let value = ((bytes[0] as i32)
                | ((bytes[1] as i32) << 8)
                | ((bytes[2] as i8 as i32) << 16)) as f32
                / 8_388_608.0;
            mono.push(value);
        }
        let target = (frames as u64 * 16_000 / sample_rate as u64) as usize;
        let mut pcm = Vec::with_capacity(target * 2);
        for out_index in 0..target {
            let position = out_index as f64 * sample_rate as f64 / 16_000.0;
            let left = position.floor() as usize;
            let frac = position - left as f64;
            let a = mono.get(left).copied().unwrap_or(0.0);
            let b = mono.get(left + 1).copied().unwrap_or(a);
            let sample = a + (b - a) * frac as f32;
            let quantized = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            pcm.extend_from_slice(&quantized.to_le_bytes());
        }
        Some(pcm)
    }

    #[test]
    #[ignore = "needs Orca's transcribe-cpp engine, SenseVoice model and the sample WAV"]
    fn real_speech_sample_transcribes_with_local_engine() {
        let wav_path = std::env::var("PALMPAD_ASR_TEST_WAV")
            .unwrap_or_else(|_| "/home/bbc/.omnivoice/outputs/2e42f81a.wav".into());
        let wav = std::fs::read(&wav_path).expect("sample wav");
        let pcm = wav_to_16k_s16le(&wav).expect("24k/24-bit mono wav");
        assert_eq!(pcm.len() % 2, 0);
        let engine = LocalAsr::from_env();
        let status = engine.status();
        assert!(
            status.available,
            "local ASR unavailable: {:?}",
            status.detail
        );
        let transcript = engine.transcribe("real-sample", &pcm).expect("transcribe");
        eprintln!(
            "language={:?} text={}",
            transcript.language, transcript.text
        );
        assert!(
            transcript.text.contains("欢迎使用"),
            "unexpected transcript: {}",
            transcript.text
        );
        assert!(
            transcript.text.contains("声音"),
            "unexpected transcript: {}",
            transcript.text
        );
    }

    #[test]
    #[ignore = "needs Orca's transcribe-cpp engine and SenseVoice model"]
    fn short_silence_returns_empty_text() {
        let engine = LocalAsr::from_env();
        if !engine.status().available {
            return;
        }
        let pcm = vec![0u8; 16_000 * 2]; // 1 s of silence
        let transcript = engine.transcribe("silence", &pcm).expect("transcribe");
        assert_eq!(transcript.text, "");
    }
}
