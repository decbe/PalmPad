//! Voice transcription on the control lane: `asr_start` / `asr_chunk` /
//! `asr_stop` / `asr_cancel` → `asr_result` / `asr_error`.
//!
//! Most tests use a stub [`AsrEngine`] so the protocol, scope check, length
//! cap, cancellation and audit trail are deterministic. One `#[ignore]`d test
//! runs the real local Node helper against the sample WAV on this PC.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, AsrCancel, AsrChunk, AsrStart, AsrStop, Auth, AuthChallenge,
    ClientRole, ControlMessage, Hello, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_server::asr::{
    AsrEngine, AsrError, AsrStatus, AsrTranscript, ASR_SAMPLE_RATE, MAX_ASR_AUDIO_MS,
};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Clone)]
struct StubAsr {
    status: AsrStatus,
    /// Text returned on success; empty means `empty_audio` path in server.
    text: String,
    delay: Duration,
    received: Arc<Mutex<Vec<u8>>>,
    cancelled: Arc<AtomicBool>,
}

impl StubAsr {
    fn ready(text: &str) -> Self {
        Self {
            status: AsrStatus {
                available: true,
                detail: None,
            },
            text: text.to_owned(),
            delay: Duration::ZERO,
            received: Arc::new(Mutex::new(Vec::new())),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn unavailable(detail: &str) -> Self {
        Self {
            status: AsrStatus {
                available: false,
                detail: Some(detail.to_owned()),
            },
            text: String::new(),
            delay: Duration::ZERO,
            received: Arc::new(Mutex::new(Vec::new())),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn slow(text: &str, delay: Duration) -> Self {
        let mut stub = Self::ready(text);
        stub.delay = delay;
        stub
    }
}

impl AsrEngine for StubAsr {
    fn status(&self) -> AsrStatus {
        self.status.clone()
    }

    fn transcribe(&self, _request_id: &str, pcm: &[u8]) -> Result<AsrTranscript, AsrError> {
        *self.received.lock().unwrap() = pcm.to_vec();
        let deadline = Instant::now() + self.delay;
        while Instant::now() < deadline {
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(AsrError::new("cancelled", "cancelled"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(AsrTranscript {
            text: self.text.clone(),
            language: Some("zh".into()),
        })
    }

    fn cancel(&self, _request_id: &str) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

struct TestServer {
    control_url: String,
    state: Arc<AppState>,
    audit_dir: PathBuf,
}

async fn start_with(engine: Option<Arc<dyn AsrEngine>>) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(UnsupportedBackend),
        Arc::new(RecordingTextSink::new()),
        Arc::new(AutoApprover),
    );
    if let Some(engine) = engine {
        state.configure_asr(engine);
    }
    let audit_dir = temp_dir("audit");
    state
        .configure_audit(audit_dir.join("audit.jsonl"))
        .unwrap();
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(server_state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    TestServer {
        control_url: format!("ws://{addr}/ws/control"),
        state,
        audit_dir,
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.audit_dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-asr-session-{tag}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn send_plain(ws: &mut Ws, message: &ControlMessage) {
    ws.send(Message::Binary(encode_control(message).unwrap().into()))
        .await
        .unwrap();
}

async fn recv_plain(ws: &mut Ws) -> ControlMessage {
    match ws.next().await.unwrap().unwrap() {
        Message::Binary(bytes) => decode_control(&bytes).unwrap(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

async fn send_lane(ws: &mut Ws, tx: &mut LaneCipher, message: &ControlMessage) {
    let bytes = encode_control(message).unwrap();
    ws.send(Message::Binary(tx.seal(&bytes).unwrap().into()))
        .await
        .unwrap();
}

async fn recv_lane(ws: &mut Ws, rx: &mut LaneCipher) -> ControlMessage {
    match ws.next().await.unwrap().unwrap() {
        Message::Binary(bytes) => decode_control(&rx.open(&bytes).unwrap()).unwrap(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

async fn pair(server: &TestServer, keys: &StaticKeypair) -> (Ws, LaneCipher, LaneCipher, String) {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.control_url, pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("ASR Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["asr".into(), "text".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => {
            assert_eq!(server.protocol, PROTOCOL_VERSION);
            assert!(server.capabilities.iter().any(|cap| cap == "asr"));
        }
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_xx(keys).unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let challenge = match recv_plain(&mut ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let hash = handshake.handshake_hash().unwrap();
    let (tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    let device_id = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(ok) => ok.device_id,
        other => panic!("expected auth ok, got {other:?}"),
    };
    // auto_send then the initial control state.
    for _ in 0..2 {
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::Config(_) => {}
            other => panic!("expected config, got {other:?}"),
        }
    }
    (ws, tx, rx, device_id)
}

/// 16 kHz mono s16le: a short non-silent burst (content does not matter for
/// the stub, only that it exceeds the server's minimum duration).
fn sample_pcm(ms: u32) -> Vec<u8> {
    let samples = (ASR_SAMPLE_RATE as usize * ms as usize) / 1000;
    let mut pcm = Vec::with_capacity(samples * 2);
    for index in 0..samples {
        let value = if index % 2 == 0 { 1200i16 } else { -1200i16 };
        pcm.extend_from_slice(&value.to_le_bytes());
    }
    pcm
}

async fn send_start(ws: &mut Ws, tx: &mut LaneCipher, id: &str) {
    send_lane(
        ws,
        tx,
        &ControlMessage::AsrStart(AsrStart { id: id.into() }),
    )
    .await;
}

async fn send_pcm(ws: &mut Ws, tx: &mut LaneCipher, id: &str, pcm: &[u8]) {
    for chunk in pcm.chunks(4096) {
        send_lane(
            ws,
            tx,
            &ControlMessage::AsrChunk(AsrChunk {
                id: id.into(),
                data: chunk.to_vec(),
            }),
        )
        .await;
    }
}

async fn send_stop(ws: &mut Ws, tx: &mut LaneCipher, id: &str) {
    send_lane(ws, tx, &ControlMessage::AsrStop(AsrStop { id: id.into() })).await;
}

#[tokio::test]
async fn transcribes_streamed_pcm_and_audits_without_text() {
    let stub = StubAsr::ready("你好，电脑");
    let server = start_with(Some(Arc::new(stub.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    // The composer asks for host ASR capability like attachments.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Config(palmpad_core::Config {
            key: "asr".into(),
            value: serde_json::json!("on"),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "asr");
            assert_eq!(config.value["available"], true);
            assert!(config.value["detail"].is_null());
        }
        other => panic!("expected asr config, got {other:?}"),
    }

    let pcm = sample_pcm(600);
    send_start(&mut ws, &mut tx, "req-1").await;
    send_pcm(&mut ws, &mut tx, "req-1", &pcm).await;
    send_stop(&mut ws, &mut tx, "req-1").await;

    let message = tokio::time::timeout(Duration::from_secs(5), recv_lane(&mut ws, &mut rx))
        .await
        .expect("asr_result timed out");
    match message {
        ControlMessage::AsrResult(result) => {
            assert_eq!(result.id, "req-1");
            assert_eq!(result.text, "你好，电脑");
            assert_eq!(result.language.as_deref(), Some("zh"));
        }
        other => panic!("expected asr_result, got {other:?}"),
    }
    assert_eq!(*stub.received.lock().unwrap(), pcm);

    // Audit records the events and the character count, never the text.
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"asr_start\""), "{audit}");
    assert!(audit.contains("\"event\":\"asr_stop\""), "{audit}");
    assert!(audit.contains("\"event\":\"asr_result\""), "{audit}");
    assert!(audit.contains("\"chars\":5"), "{audit}");
    assert!(!audit.contains("你好，电脑"), "audit must not store text");
    assert!(audit.contains(&device_id) || audit.contains("ASR Phone"));
}

#[tokio::test]
async fn missing_asr_scope_is_the_existing_permission_error() {
    let server = start_with(Some(Arc::new(StubAsr::ready("x")))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    // Remove the asr scope on the PC; the next frame must see it live.
    server
        .state
        .set_scopes(&device_id, &["text".into(), "pointer".into()])
        .unwrap();
    send_start(&mut ws, &mut tx, "denied-1").await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AsrChunk(AsrChunk {
            id: "denied-1".into(),
            data: sample_pcm(300),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error for chunk, got {other:?}"),
    }

    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"denied\""), "{audit}");
    assert!(audit.contains("\"scope\":\"asr\""), "{audit}");
}

#[tokio::test]
async fn unavailable_engine_and_device_config_are_explicit() {
    let server = start_with(None).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;
    send_start(&mut ws, &mut tx, "no-engine").await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AsrError(error) => {
            assert_eq!(error.id, "no-engine");
            assert_eq!(error.code, "asr_unavailable");
            assert!(!error.message.is_empty());
        }
        other => panic!("expected asr_error, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Config(palmpad_core::Config {
            key: "asr".into(),
            value: serde_json::json!("on"),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "asr");
            assert_eq!(config.value["available"], false);
            assert!(config.value["detail"].as_str().is_some());
        }
        other => panic!("expected asr config, got {other:?}"),
    }

    let configured = start_with(Some(Arc::new(StubAsr::unavailable("缺少模型")))).await;
    let (mut ws, mut tx, mut rx, _) = pair(&configured, &keys).await;
    send_start(&mut ws, &mut tx, "no-model").await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AsrError(error) => {
            assert_eq!(error.code, "asr_unavailable");
            assert_eq!(error.message, "缺少模型");
        }
        other => panic!("expected asr_error, got {other:?}"),
    }
}

#[tokio::test]
async fn short_audio_is_rejected_as_empty() {
    let server = start_with(Some(Arc::new(StubAsr::ready("不应用")))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;
    send_start(&mut ws, &mut tx, "short-1").await;
    send_stop(&mut ws, &mut tx, "short-1").await;
    match tokio::time::timeout(Duration::from_secs(2), recv_lane(&mut ws, &mut rx)).await {
        Ok(ControlMessage::AsrError(error)) => {
            assert_eq!(error.id, "short-1");
            assert_eq!(error.code, "empty_audio");
        }
        Ok(other) => panic!("expected empty_audio, got {other:?}"),
        Err(_) => panic!("timed out waiting for empty_audio"),
    }
}

#[tokio::test]
async fn oversized_recording_is_rejected_with_too_long() {
    let server = start_with(Some(Arc::new(StubAsr::ready("x")))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;
    send_start(&mut ws, &mut tx, "long-1").await;
    // Fill just under the cap via the protocol; the next chunk tips it over.
    let mut first = vec![0u8; palmpad_server::MAX_ASR_PCM_BYTES / 2];
    for (index, byte) in first.iter_mut().enumerate() {
        *byte = (index % 251) as u8;
    }
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AsrChunk(AsrChunk {
            id: "long-1".into(),
            data: first.clone(),
        }),
    )
    .await;
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AsrChunk(AsrChunk {
            id: "long-1".into(),
            data: first,
        }),
    )
    .await;
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AsrChunk(AsrChunk {
            id: "long-1".into(),
            data: vec![0u8; MAX_ASR_AUDIO_MS as usize],
        }),
    )
    .await;
    match tokio::time::timeout(Duration::from_secs(5), recv_lane(&mut ws, &mut rx)).await {
        Ok(ControlMessage::AsrError(error)) => {
            assert_eq!(error.id, "long-1");
            assert_eq!(error.code, "too_long");
            assert!(error.message.contains("60"));
        }
        Ok(other) => panic!("expected too_long, got {other:?}"),
        Err(_) => panic!("timed out waiting for too_long"),
    }
}

#[tokio::test]
async fn cancel_stops_a_transcription_job() {
    let stub = StubAsr::slow("迟到的结果", Duration::from_millis(800));
    let server = start_with(Some(Arc::new(stub.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;

    send_start(&mut ws, &mut tx, "cancel-1").await;
    send_pcm(&mut ws, &mut tx, "cancel-1", &sample_pcm(500)).await;
    send_stop(&mut ws, &mut tx, "cancel-1").await;
    // Give the job a moment to enter transcribe, then cancel it.
    tokio::time::sleep(Duration::from_millis(80)).await;
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AsrCancel(AsrCancel {
            id: "cancel-1".into(),
        }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(
        stub.cancelled.load(Ordering::Relaxed),
        "cancel must reach the engine"
    );
    // No asr_result should arrive for the cancelled request.
    if let Ok(message) =
        tokio::time::timeout(Duration::from_millis(300), recv_lane(&mut ws, &mut rx)).await
    {
        panic!("cancelled request must not produce a message: {message:?}");
    }
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"asr_cancel\""), "{audit}");
    assert!(audit.contains("\"reason\":\"client\""), "{audit}");
    assert!(!audit.contains("\"event\":\"asr_result\""));
}

#[tokio::test]
async fn closing_the_session_cancels_the_job() {
    let stub = StubAsr::slow("迟到的结果", Duration::from_millis(800));
    let server = start_with(Some(Arc::new(stub.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, _rx, _) = pair(&server, &keys).await;

    send_start(&mut ws, &mut tx, "drop-1").await;
    send_pcm(&mut ws, &mut tx, "drop-1", &sample_pcm(500)).await;
    send_stop(&mut ws, &mut tx, "drop-1").await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    drop(ws);

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !stub.cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        stub.cancelled.load(Ordering::Relaxed),
        "disconnect must cancel the job"
    );
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("\"reason\":\"control_closed\""),
        "audit should explain the close cancellation: {audit}"
    );
}

#[tokio::test]
async fn removing_the_scope_cancels_the_job() {
    let stub = StubAsr::slow("迟到的结果", Duration::from_millis(800));
    let server = start_with(Some(Arc::new(stub.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    send_start(&mut ws, &mut tx, "scope-1").await;
    send_pcm(&mut ws, &mut tx, "scope-1", &sample_pcm(500)).await;
    send_stop(&mut ws, &mut tx, "scope-1").await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert!(stub.cancelled.load(Ordering::Relaxed));
    if let Ok(message) =
        tokio::time::timeout(Duration::from_millis(300), recv_lane(&mut ws, &mut rx)).await
    {
        panic!("removed scope must not deliver a result: {message:?}");
    }
}

/// Full path through the real Node helper + transcribe-cpp + SenseVoice model
/// using the sample WAV on this PC. Run with:
/// `cargo test -p palmpad-server --test m6_asr -- --ignored real_speech`.
#[tokio::test]
#[ignore = "needs Orca's transcribe-cpp engine, SenseVoice model and the sample WAV"]
async fn real_speech_round_trip_over_control_lane() {
    let wav_path = std::env::var("PALMPAD_ASR_TEST_WAV")
        .unwrap_or_else(|_| "/home/bbc/.omnivoice/outputs/2e42f81a.wav".into());
    let wav = std::fs::read(&wav_path).expect("sample wav");
    let pcm = wav_to_16k_s16le(&wav).expect("24k/24-bit mono wav");
    let engine = palmpad_server::LocalAsr::from_env();
    let status = engine.status();
    assert!(
        status.available,
        "local ASR unavailable: {:?}",
        status.detail
    );
    let server = start_with(Some(Arc::new(engine))).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;

    send_start(&mut ws, &mut tx, "real-1").await;
    send_pcm(&mut ws, &mut tx, "real-1", &pcm).await;
    send_stop(&mut ws, &mut tx, "real-1").await;
    let message = tokio::time::timeout(Duration::from_secs(30), recv_lane(&mut ws, &mut rx))
        .await
        .expect("real transcription timed out");
    match message {
        ControlMessage::AsrResult(result) => {
            assert_eq!(result.id, "real-1");
            eprintln!("recognized: {}", result.text);
            assert!(
                result.text.contains("欢迎使用"),
                "unexpected transcript: {}",
                result.text
            );
            assert!(
                result.text.contains("声音"),
                "unexpected transcript: {}",
                result.text
            );
            assert_eq!(result.language.as_deref(), Some("zh"));
        }
        other => panic!("expected asr_result, got {other:?}"),
    }
}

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
        let value = ((bytes[0] as i32) | ((bytes[1] as i32) << 8) | ((bytes[2] as i8 as i32) << 16))
            as f32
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
