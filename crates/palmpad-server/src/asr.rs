//! Speech recognition for the phone's dictation lane.
//!
//! The phone sends 16 kHz mono s16le PCM over the encrypted control lane
//! (`asr_start` / `asr_chunk` / `asr_stop`). The server buffers one utterance
//! per device and hands it to an [`AsrEngine`].
//!
//! The production engine is [`ApiAsr`], an OpenAI-compatible
//! `POST {base_url}/audio/transcriptions` client (`multipart/form-data`, WAV
//! upload, `Authorization: Bearer`). Its configuration lives beside
//! `settings.json` in `<data>/asr.json` (created 0600 on Unix) and is edited
//! from the desktop console; the key is never sent to phones or audit logs.
//! Without a complete configuration the lane is [`DisabledAsr`].

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Sample rate the phone resamples to and the engine expects.
pub const ASR_SAMPLE_RATE: u32 = 16_000;
/// Maximum length of one utterance; the server rejects longer recordings.
pub const MAX_ASR_AUDIO_MS: u64 = 60_000;
/// `MAX_ASR_AUDIO_MS` of 16 kHz mono s16le.
pub const MAX_ASR_PCM_BYTES: usize =
    (MAX_ASR_AUDIO_MS as usize / 1000) * (ASR_SAMPLE_RATE as usize) * 2;
/// Below ~0.2 s there is nothing to recognise.
pub const MIN_ASR_PCM_BYTES: usize = (ASR_SAMPLE_RATE as usize / 5) * 2;
/// A whole-job ceiling so a wedged engine cannot hold the task forever.
pub const ASR_JOB_TIMEOUT: Duration = Duration::from_secs(60);
/// Per-request HTTP timeout, comfortably inside [`ASR_JOB_TIMEOUT`].
pub const ASR_API_TIMEOUT: Duration = Duration::from_secs(45);
/// Shown to the phone when the desktop has not configured an API endpoint.
pub const ASR_UNCONFIGURED_DETAIL: &str =
    "电脑端未配置语音识别 API，请在电脑端「触控与显示」页填写";

const MAX_RESPONSE_BYTES: u64 = 128 * 1024;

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

/// A pluggable transcription backend. Tests use stubs; production uses
/// [`ApiAsr`], falling back to [`DisabledAsr`] when nothing is configured.
pub trait AsrEngine: Send + Sync {
    fn status(&self) -> AsrStatus;
    /// Transcribe 16 kHz mono s16le PCM bytes.
    fn transcribe(&self, request_id: &str, pcm: &[u8]) -> Result<AsrTranscript, AsrError>;
    /// Best-effort cancellation of a queued/running request.
    fn cancel(&self, request_id: &str) {
        let _ = request_id;
    }
}

/// An explicitly disabled engine.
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

/// Settings for the OpenAI-compatible transcription API. All four fields are
/// trimmed; an all-empty config means "disabled". The key is never printed by
/// `Debug` and only lives in `<data>/asr.json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AsrApiConfig {
    /// Either the API root (`https://api.openai.com/v1`) or the full
    /// `/audio/transcriptions` endpoint.
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// Optional ISO-639-1 language hint (`zh`, `en`, …); empty = auto.
    pub language: String,
}

impl std::fmt::Debug for AsrApiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let key = if self.api_key.is_empty() {
            "<empty>"
        } else {
            "<redacted>"
        };
        f.debug_struct("AsrApiConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &key)
            .field("model", &self.model)
            .field("language", &self.language)
            .finish()
    }
}

impl AsrApiConfig {
    /// File name under `<data>/`.
    pub const FILE_NAME: &'static str = "asr.json";

    pub fn sanitized(mut self) -> Self {
        self.base_url = self.base_url.trim().to_owned();
        self.api_key = self.api_key.trim().to_owned();
        self.model = self.model.trim().to_owned();
        self.language = self.language.trim().to_owned();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.base_url.is_empty()
            && self.api_key.is_empty()
            && self.model.is_empty()
            && self.language.is_empty()
    }

    /// `Some(reason)` when a non-empty config is incomplete or malformed.
    pub fn validation_error(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut missing = Vec::new();
        if self.base_url.is_empty() {
            missing.push("接口地址");
        }
        if self.model.is_empty() {
            missing.push("模型");
        }
        if self.api_key.is_empty() {
            missing.push("API Key");
        }
        if !missing.is_empty() {
            return Some(format!("请填写{}", missing.join("、")));
        }
        let url = self.base_url.as_str();
        let scheme_ok = url.starts_with("https://") || url.starts_with("http://");
        let host = url
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(""))
            .unwrap_or("");
        if !scheme_ok || host.is_empty() || url.chars().any(char::is_whitespace) {
            return Some(
                "接口地址需以 https:// 或 http:// 开头，例如 https://api.openai.com/v1".into(),
            );
        }
        None
    }

    /// Resolve the multipart endpoint. Accepts both the API root and the full
    /// transcriptions URL so users can paste either.
    pub fn endpoint(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.ends_with("/audio/transcriptions") {
            trimmed.to_owned()
        } else {
            format!("{trimmed}/audio/transcriptions")
        }
    }

    /// Read `<data>/asr.json`. A missing file means "not configured"; a
    /// malformed one is logged without its content and treated as unset.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Self>(&text) {
                Ok(config) => config.sanitized(),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "asr.json is invalid; using unset config");
                    Self::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "asr.json could not be read");
                Self::default()
            }
        }
    }

    /// Write atomically. On Unix the file is created with mode 0600 because
    /// it holds the API key.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let temp = path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&temp);
        write_private(&temp, text.as_bytes())?;
        std::fs::rename(&temp, path)?;
        Ok(())
    }

    /// Remove the config file so no key remains on disk.
    pub fn delete(path: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all().ok();
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/// Build the engine for a saved config. An empty config is the normal
/// "disabled" state; any other error is a validation/build reason suitable
/// for the settings page.
pub fn engine_for_config(config: &AsrApiConfig) -> Result<Arc<dyn AsrEngine>, String> {
    let config = config.clone().sanitized();
    if config.is_empty() {
        return Err(ASR_UNCONFIGURED_DETAIL.to_owned());
    }
    let engine = ApiAsr::new(config)?;
    Ok(Arc::new(engine))
}

/// OpenAI-compatible `/audio/transcriptions` engine.
pub struct ApiAsr {
    config: AsrApiConfig,
    agent: ureq::Agent,
    in_flight: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl ApiAsr {
    pub fn new(config: AsrApiConfig) -> Result<Self, String> {
        Self::with_timeout(config, ASR_API_TIMEOUT)
    }

    pub fn with_timeout(config: AsrApiConfig, timeout: Duration) -> Result<Self, String> {
        let config = config.sanitized();
        if config.is_empty() {
            return Err(ASR_UNCONFIGURED_DETAIL.to_owned());
        }
        if let Some(error) = config.validation_error() {
            return Err(error);
        }
        let agent = ureq::AgentBuilder::new().timeout(timeout).build();
        Ok(Self {
            config,
            agent,
            in_flight: Mutex::new(HashMap::new()),
        })
    }

    pub fn config(&self) -> &AsrApiConfig {
        &self.config
    }

    fn transcribe_request(
        &self,
        _request_id: &str,
        pcm: &[u8],
        cancelled: &AtomicBool,
    ) -> Result<AsrTranscript, AsrError> {
        if cancelled.load(Ordering::Relaxed) {
            return Err(AsrError::new("cancelled", "cancelled"));
        }
        let wav = wav_bytes(pcm);
        let boundary = random_boundary();
        let body = multipart_body(&self.config, &wav, &boundary);
        let url = self.config.endpoint();
        let response = self
            .agent
            .post(&url)
            .set("Authorization", &format!("Bearer {}", self.config.api_key))
            .set(
                "Content-Type",
                &format!("multipart/form-data; boundary={boundary}"),
            )
            .set("Accept", "application/json")
            .send_bytes(&body);
        let response = match response {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _response)) => {
                return Err(status_error(status));
            }
            Err(ureq::Error::Transport(transport)) => {
                let reason = transport.to_string();
                let lowered = reason.to_lowercase();
                let timed_out = transport_timed_out(&transport)
                    || lowered.contains("timed out")
                    || lowered.contains("timeout")
                    || lowered.contains("would block");
                let message = if timed_out {
                    "语音识别 API 请求超时，请检查网络后重试".to_owned()
                } else {
                    format!("语音识别 API 请求失败：{}", truncate(&reason, 160))
                };
                return Err(AsrError::new(
                    if timed_out {
                        "engine_timeout"
                    } else {
                        "engine_error"
                    },
                    message,
                ));
            }
        };
        if cancelled.load(Ordering::Relaxed) {
            return Err(AsrError::new("cancelled", "cancelled"));
        }
        let mut raw = String::new();
        response
            .into_reader()
            .take(MAX_RESPONSE_BYTES)
            .read_to_string(&mut raw)
            .map_err(|error| {
                AsrError::new(
                    "engine_error",
                    format!(
                        "读取语音识别 API 响应失败：{}",
                        truncate(&error.to_string(), 120)
                    ),
                )
            })?;
        parse_transcription(&raw)
    }
}

impl AsrEngine for ApiAsr {
    fn status(&self) -> AsrStatus {
        AsrStatus {
            available: true,
            detail: None,
        }
    }

    fn transcribe(&self, request_id: &str, pcm: &[u8]) -> Result<AsrTranscript, AsrError> {
        let cancelled = Arc::new(AtomicBool::new(false));
        self.in_flight
            .lock()
            .unwrap()
            .insert(request_id.to_owned(), cancelled.clone());
        let result = self.transcribe_request(request_id, pcm, &cancelled);
        self.in_flight.lock().unwrap().remove(request_id);
        if cancelled.load(Ordering::Relaxed) {
            return Err(AsrError::new("cancelled", "cancelled"));
        }
        result
    }

    fn cancel(&self, request_id: &str) {
        if let Some(flag) = self.in_flight.lock().unwrap().get(request_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

/// Transport errors wrap the underlying `std::io::Error`; on Windows the
/// timeout wording differs, so inspect the source chain for the typed kind.
fn transport_timed_out(transport: &ureq::Transport) -> bool {
    let mut source = std::error::Error::source(transport);
    while let Some(error) = source {
        if let Some(io_error) = error.downcast_ref::<std::io::Error>() {
            if matches!(
                io_error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) {
                return true;
            }
        }
        source = error.source();
    }
    false
}

fn status_error(status: u16) -> AsrError {
    let message = match status {
        401 | 403 => format!("语音识别 API 鉴权失败（HTTP {status}），请检查 API Key"),
        404 => "语音识别 API 地址无效（HTTP 404），请检查接口地址".to_owned(),
        413 => "录音文件过大，请缩短后重试".to_owned(),
        429 => "语音识别 API 请求过于频繁或额度不足（HTTP 429）".to_owned(),
        500..=599 => format!("语音识别 API 服务暂时不可用（HTTP {status}）"),
        _ => format!("语音识别 API 返回错误（HTTP {status}）"),
    };
    AsrError::new("engine_error", message)
}

fn parse_transcription(body: &str) -> Result<AsrTranscript, AsrError> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).map_err(|_| {
        AsrError::new(
            "engine_error",
            "语音识别 API 响应格式无效，请确认接口兼容 OpenAI /audio/transcriptions",
        )
    })?;
    let text = value
        .get("text")
        .and_then(|value| value.as_str())
        .ok_or_else(|| {
            AsrError::new(
                "engine_error",
                "语音识别 API 响应缺少 text 字段，请检查接口与模型",
            )
        })?;
    let language = value
        .get("language")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    Ok(AsrTranscript {
        text: text.to_owned(),
        language,
    })
}

/// Wrap 16 kHz mono s16le PCM in a canonical 44-byte WAV header.
fn wav_bytes(pcm: &[u8]) -> Vec<u8> {
    let data = if pcm.len() % 2 == 1 {
        &pcm[..pcm.len() - 1]
    } else {
        pcm
    };
    let data_len = data.len() as u32;
    let mut wav = Vec::with_capacity(44 + data.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&ASR_SAMPLE_RATE.to_le_bytes());
    wav.extend_from_slice(&(ASR_SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(data);
    wav
}

fn random_boundary() -> String {
    let mut bytes = [0u8; 12];
    if getrandom::getrandom(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let raw = nanos.to_le_bytes();
        bytes.copy_from_slice(&raw[..12]);
    }
    format!("----PalmPadBoundary{}", hex::encode(bytes))
}

fn push_text_field(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(value.as_bytes());
    body.extend_from_slice(b"\r\n");
}

fn multipart_body(config: &AsrApiConfig, wav: &[u8], boundary: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 512);
    push_text_field(&mut body, boundary, "model", &config.model);
    if !config.language.is_empty() {
        push_text_field(&mut body, boundary, "language", &config.language);
    }
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn truncate(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(limit).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::{Shutdown, TcpListener};
    use std::sync::mpsc;

    #[test]
    fn disabled_engine_is_explicit() {
        let engine = DisabledAsr::new("off");
        assert!(!engine.status().available);
        let error = engine.transcribe("x", &[]).unwrap_err();
        assert_eq!(error.code, "asr_unavailable");
    }

    #[test]
    fn config_validation_rejects_partial_and_bad_urls() {
        assert!(AsrApiConfig::default().validation_error().is_none());
        let partial = AsrApiConfig {
            base_url: "https://api.openai.com/v1".into(),
            ..Default::default()
        };
        let error = partial.validation_error().expect("partial config");
        assert!(error.contains("模型"), "{error}");
        assert!(error.contains("API Key"), "{error}");

        let mut config = valid_config("http://127.0.0.1:9/v1");
        config.base_url = "api.openai.com/v1".into();
        assert!(config.validation_error().unwrap().contains("https://"));

        config.base_url = "https://".into();
        assert!(config.validation_error().is_some());

        config.base_url = "https://api.openai.com/v1/".into();
        assert!(config.validation_error().is_none());
        assert_eq!(
            config.endpoint(),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        config.base_url = "https://api.openai.com/v1/audio/transcriptions".into();
        assert_eq!(
            config.endpoint(),
            "https://api.openai.com/v1/audio/transcriptions"
        );
    }

    #[test]
    fn config_debug_redacts_the_api_key() {
        let config = valid_config("https://api.openai.com/v1");
        let shown = format!("{config:?}");
        assert!(!shown.contains("test-key"), "{shown}");
        assert!(shown.contains("redacted"), "{shown}");
    }

    #[test]
    fn config_round_trips_and_is_private() {
        let dir = temp_dir("config");
        let path = dir.join(AsrApiConfig::FILE_NAME);
        let config = AsrApiConfig {
            base_url: "  https://api.openai.com/v1  ".into(),
            api_key: "  sk-test  ".into(),
            model: " whisper-1 ".into(),
            language: " zh ".into(),
        };
        config.clone().sanitized().save(&path).unwrap();
        assert_eq!(AsrApiConfig::load(&path), config.sanitized());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        AsrApiConfig::delete(&path).unwrap();
        assert!(!path.exists());
        assert!(AsrApiConfig::load(&path).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engine_for_config_reports_disabled_and_ready() {
        let error = engine_for_config(&AsrApiConfig::default())
            .err()
            .expect("disabled");
        assert!(error.contains("未配置语音识别 API"), "{error}");
        let engine = engine_for_config(&valid_config("https://api.openai.com/v1")).unwrap();
        assert!(engine.status().available);
    }

    #[test]
    fn wav_header_is_16k_mono_pcm16() {
        let pcm = [1u8, 2, 3, 4, 5, 6];
        let wav = wav_bytes(&pcm);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 6);
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[28..32].try_into().unwrap()), 32_000);
        assert_eq!(u16::from_le_bytes(wav[32..34].try_into().unwrap()), 2);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 6);
        assert_eq!(&wav[44..], &pcm);
    }

    #[test]
    fn api_engine_posts_openai_compatible_transcription() {
        let (base, captured) = spawn_mock(
            http_response("200 OK", r#"{"text":" 你好 ","language":"zh"}"#),
            Duration::ZERO,
        );
        let mut config = valid_config(&format!("{base}/v1"));
        config.language = "zh".into();
        let engine = ApiAsr::new(config).unwrap();
        let pcm: Vec<u8> = vec![0, 1, 2, 3, 4, 5, 6, 7];
        let transcript = engine.transcribe("req-1", &pcm).unwrap();
        assert_eq!(transcript.text, " 你好 ");
        assert_eq!(transcript.language.as_deref(), Some("zh"));

        let request = captured.lock().unwrap().take().expect("captured request");
        assert!(
            request
                .head
                .starts_with("POST /v1/audio/transcriptions HTTP/1.1"),
            "{}",
            request.head
        );
        let lower = request.head.to_lowercase();
        assert!(
            lower.contains("authorization: bearer test-key"),
            "{}",
            request.head
        );
        assert!(
            lower.contains("content-type: multipart/form-data; boundary=----palmpadboundary"),
            "{}",
            request.head
        );
        let prefix =
            String::from_utf8_lossy(&request.body[..request.body.len().min(600)]).to_string();
        assert!(
            prefix.contains("name=\"model\"\r\n\r\nwhisper-1"),
            "{prefix}"
        );
        assert!(prefix.contains("name=\"language\"\r\n\r\nzh"), "{prefix}");
        assert!(
            prefix.contains("name=\"file\"; filename=\"audio.wav\""),
            "{prefix}"
        );
        assert!(prefix.contains("Content-Type: audio/wav"), "{prefix}");
        assert!(request.body.windows(4).any(|window| window == b"RIFF"));
        assert!(request.body.windows(4).any(|window| window == b"WAVE"));
        assert!(
            request.body.windows(pcm.len()).any(|window| window == pcm),
            "WAV body must carry the PCM samples"
        );
        assert!(request.body.ends_with(b"--\r\n"));
    }

    #[test]
    fn api_http_status_maps_to_engine_errors() {
        let (base, _captured) = spawn_mock(http_response("401 Unauthorized", "no"), Duration::ZERO);
        let engine = ApiAsr::new(valid_config(&format!("{base}/v1"))).unwrap();
        let error = engine.transcribe("req-401", &[0u8; 64]).unwrap_err();
        assert_eq!(error.code, "engine_error");
        assert!(error.message.contains("鉴权失败"), "{}", error.message);
        assert!(error.message.contains("401"), "{}", error.message);

        let (base, _captured) = spawn_mock(http_response("200 OK", "not-json!"), Duration::ZERO);
        let engine = ApiAsr::new(valid_config(&format!("{base}/v1"))).unwrap();
        let error = engine.transcribe("req-bad", &[0u8; 64]).unwrap_err();
        assert_eq!(error.code, "engine_error");
        assert!(error.message.contains("响应格式无效"), "{}", error.message);
    }

    #[test]
    fn api_timeout_maps_to_engine_timeout() {
        let (base, _captured) = spawn_mock(
            http_response("200 OK", r#"{"text":"x"}"#),
            Duration::from_millis(700),
        );
        let engine = ApiAsr::with_timeout(
            valid_config(&format!("{base}/v1")),
            Duration::from_millis(120),
        )
        .unwrap();
        let error = engine.transcribe("req-slow", &[0u8; 64]).unwrap_err();
        assert_eq!(error.code, "engine_timeout", "{}", error.message);
    }

    #[test]
    fn cancel_marks_an_in_flight_request_cancelled() {
        let (base, _captured) = spawn_mock(
            http_response("200 OK", r#"{"text":"x"}"#),
            Duration::from_millis(300),
        );
        let engine = Arc::new(ApiAsr::new(valid_config(&format!("{base}/v1"))).unwrap());
        let worker = engine.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = worker.transcribe("req-cancel", &[0u8; 64]);
            let _ = tx.send(result);
        });
        // Let the worker register the in-flight request before cancelling it.
        let mut cancelled = false;
        for _ in 0..100 {
            if engine.in_flight.lock().unwrap().contains_key("req-cancel") {
                engine.cancel("req-cancel");
                cancelled = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(cancelled, "request never became in-flight");
        let result = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(result.unwrap_err().code, "cancelled");
    }

    fn valid_config(base_url: &str) -> AsrApiConfig {
        AsrApiConfig {
            base_url: base_url.to_owned(),
            api_key: "test-key".into(),
            model: "whisper-1".into(),
            language: String::new(),
        }
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("palmpad-asr-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct CapturedRequest {
        head: String,
        body: Vec<u8>,
    }

    fn http_response(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// Minimal one-shot HTTP server: captures the request and replies once
    /// after `delay` so timeouts and cancellation are deterministic.
    fn spawn_mock(
        response: Vec<u8>,
        delay: Duration,
    ) -> (String, Arc<Mutex<Option<CapturedRequest>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(None));
        let captured_thread = captured.clone();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let read = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(read) => read,
                };
                buffer.extend_from_slice(&chunk[..read]);
                if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
                    break position;
                }
            };
            let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
            let content_length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let total = header_end + 4 + content_length;
            while buffer.len() < total {
                let read = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                buffer.extend_from_slice(&chunk[..read]);
            }
            let body = buffer
                .get(header_end + 4..)
                .map(|bytes| bytes.to_vec())
                .unwrap_or_default();
            *captured_thread.lock().unwrap() = Some(CapturedRequest { head, body });
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            let _ = stream.write_all(&response);
            let _ = stream.flush();
            let _ = stream.shutdown(Shutdown::Both);
        });
        (format!("http://{addr}"), captured)
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }
}
