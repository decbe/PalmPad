#![cfg_attr(not(feature = "audio"), allow(dead_code, unused_imports))]
//! WebSocket media fallback integration: video ticket + first IDR, keyframe
//! requests, mic ticket + PCM write, and cleanup on stop/revoke.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    MicStart, MicStop, VideoError, VideoKeyframe, VideoStart, VideoStop, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_media::video::{SyntheticVideoBackend, VideoBackend, VideoConfig};
use palmpad_media::{AudioFormat, AudioSink, MediaError, VirtualMic};
use palmpad_protocol::{KIND_MIC_PCM16, KIND_VIDEO_H264, MEDIA_HEADER_LEN, VIDEO_HEADER_LEN};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
struct FakeSinkState {
    samples: Vec<i16>,
    writes: usize,
    stopped: bool,
}

#[derive(Clone, Default)]
struct FakeVirtualMic {
    sinks: Arc<Mutex<Vec<Arc<Mutex<FakeSinkState>>>>>,
    supported: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    active_epoch: Arc<Mutex<Option<u64>>>,
}

impl FakeVirtualMic {
    fn ready() -> Self {
        let mic = Self::default();
        mic.supported.store(true, Ordering::Relaxed);
        mic
    }

    fn sinks(&self) -> Vec<Arc<Mutex<FakeSinkState>>> {
        self.sinks.lock().unwrap().clone()
    }
}

async fn wait_for_sinks(mic: &FakeVirtualMic, expected: usize) -> Vec<Arc<Mutex<FakeSinkState>>> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let sinks = mic.sinks();
        if sinks.len() >= expected || Instant::now() >= deadline {
            assert_eq!(sinks.len(), expected, "virtual mic sink count");
            return sinks;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

impl VirtualMic for FakeVirtualMic {
    fn name(&self) -> &'static str {
        "fake virtual mic"
    }

    fn supported(&self) -> bool {
        self.supported.load(Ordering::Relaxed)
    }

    fn available(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    fn node_state(&self) -> palmpad_media::VirtualMicNodeState {
        use palmpad_media::VirtualMicNodeState as State;
        if !self.supported() {
            State::Unsupported
        } else if self.running.load(Ordering::Relaxed) {
            State::Running
        } else {
            State::Stopped
        }
    }

    fn ensure_started(&self) -> Result<(), MediaError> {
        if !self.supported() {
            return Err(MediaError::Unsupported);
        }
        self.running.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn stop(&self) {
        self.running.store(false, Ordering::Relaxed);
    }

    fn set_active_epoch(&self, epoch: Option<u64>) {
        *self.active_epoch.lock().unwrap() = epoch;
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
        let epoch = self.active_epoch.lock().unwrap().unwrap_or(0);
        self.open_writer(format, epoch)
    }

    fn open_writer(
        &self,
        format: AudioFormat,
        epoch: u64,
    ) -> Result<Box<dyn AudioSink>, MediaError> {
        if !self.running.load(Ordering::Relaxed) {
            return Err(MediaError::Device("fake virtual mic stopped".into()));
        }
        let state = Arc::new(Mutex::new(FakeSinkState::default()));
        self.sinks.lock().unwrap().push(state.clone());
        Ok(Box::new(FakeSink {
            format,
            epoch,
            active_epoch: self.active_epoch.clone(),
            state,
        }))
    }
}

struct FakeSink {
    format: AudioFormat,
    epoch: u64,
    active_epoch: Arc<Mutex<Option<u64>>>,
    state: Arc<Mutex<FakeSinkState>>,
}

impl AudioSink for FakeSink {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        let active = *self.active_epoch.lock().unwrap();
        if active != Some(self.epoch) {
            return Ok(());
        }
        let mut state = self.state.lock().unwrap();
        if state.stopped {
            return Err(MediaError::Device("fake sink stopped".into()));
        }
        state.samples.extend_from_slice(samples);
        state.writes += 1;
        Ok(())
    }

    fn stop(&mut self) {
        self.state.lock().unwrap().stopped = true;
    }
}

struct TestServer {
    control_url: String,
    state: Arc<AppState>,
    audit_dir: PathBuf,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.audit_dir);
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-ws-media-{tag}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start_server(
    video: Option<Arc<dyn VideoBackend>>,
    mic: Option<Arc<dyn VirtualMic>>,
) -> TestServer {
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
    if let Some(video) = video {
        state.configure_video(video);
    }
    if let Some(mic) = mic {
        state.configure_virtual_mic(mic);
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

struct Paired {
    ws: Ws,
    tx: LaneCipher,
    rx: LaneCipher,
    device_id: String,
    hash: Vec<u8>,
}

async fn pair(server: &TestServer, keys: &StaticKeypair) -> Paired {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.control_url, pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("WS Fallback".into()),
            role: ClientRole::Phone,
            capabilities: vec!["audio".into(), "video".into(), "mic".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => {
            assert_eq!(server.protocol, PROTOCOL_VERSION);
            assert!(server.capabilities.iter().any(|cap| cap == "ws_media"));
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
    Paired {
        ws,
        tx,
        rx,
        device_id,
        hash,
    }
}

/// Expect a ticket message or skip config pushes until the ticket/error arrives.
async fn recv_video_ticket(ws: &mut Ws, rx: &mut LaneCipher) -> ControlMessage {
    loop {
        match recv_lane(ws, rx).await {
            ControlMessage::Config(_) | ControlMessage::Ping(_) | ControlMessage::Pong(_) => {
                continue
            }
            other => return other,
        }
    }
}

fn media_url(control_url: &str, ticket: &str) -> String {
    format!(
        "{}?ticket={ticket}",
        control_url.replace("/ws/control", "/ws/media")
    )
}

#[tokio::test]
async fn ws_video_ticket_streams_keyframe_and_requests_keyframe() {
    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: Some("v-1".into()),
            options: None,
        }),
    )
    .await;
    backend.set_enabled(true);
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(ticket) => ticket,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    assert_eq!(ticket.request_id.as_deref(), Some("v-1"));
    assert!(!ticket.ticket.is_empty());

    // Server seals with r2i; phone opens with the matching i2r rx.
    let (mut media, _) = connect_async(media_url(&server.control_url, &ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&paired.hash, b"media", Direction::InitiatorToResponder).unwrap();

    let first = tokio::time::timeout(Duration::from_secs(3), media.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Message::Binary(bytes) = first else {
        panic!("expected binary video frame")
    };
    let plain = media_rx.open(&bytes).unwrap();
    assert_eq!(plain[0], KIND_VIDEO_H264);
    assert_ne!(plain[14] & 0x01, 0, "first frame must be a keyframe");
    assert!(plain.len() > MEDIA_HEADER_LEN + VIDEO_HEADER_LEN);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoKeyframe(VideoKeyframe { request_id: None }),
    )
    .await;
    let second = tokio::time::timeout(Duration::from_secs(3), media.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Message::Binary(bytes) = second else {
        panic!("expected binary video frame")
    };
    let plain = media_rx.open(&bytes).unwrap();
    assert_eq!(plain[0], KIND_VIDEO_H264);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStop(VideoStop { request_id: None }),
    )
    .await;
    media.close(None).await.unwrap();
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn ws_mic_ticket_writes_pcm_to_virtual_source() {
    let fake = FakeVirtualMic::ready();
    let server = start_server(None, Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "mic".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart {
            request_id: Some("m-1".into()),
        }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicTicket(ticket) => ticket,
        other => panic!("expected mic_ticket, got {other:?}"),
    };
    assert_eq!(ticket.request_id.as_deref(), Some("m-1"));
    assert_eq!(ticket.sample_rate, 48_000);
    assert_eq!(ticket.channels, 1);
    assert_eq!(ticket.frame_ms, 20);

    // Mic frames flow i2r: phone seals with the i2r tx.
    let (mut media, _) = connect_async(media_url(&server.control_url, &ticket.ticket))
        .await
        .unwrap();
    let (mut tx, _) =
        LaneCipher::for_peer(&paired.hash, b"media", Direction::InitiatorToResponder).unwrap();

    let mut pcm = vec![0u8; 1920];
    for i in 0..960 {
        pcm[i * 2..i * 2 + 2].copy_from_slice(&(i as i16).to_le_bytes());
    }
    let mut frame = vec![0u8; MEDIA_HEADER_LEN];
    frame[0] = KIND_MIC_PCM16;
    frame[1] = 1;
    frame[2..6].copy_from_slice(&1u32.to_be_bytes());
    frame[6..14].fill(0);
    frame[14] = 0;
    frame.extend_from_slice(&pcm);
    media
        .send(Message::Binary(tx.seal(&frame).unwrap().into()))
        .await
        .unwrap();

    let sinks = wait_for_sinks(&fake, 1).await;
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut samples = Vec::new();
    while Instant::now() < deadline {
        samples = sinks[0].lock().unwrap().samples.clone();
        if samples.len() >= 960 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        samples.len(),
        960,
        "PCM samples should reach the virtual mic"
    );
    assert_eq!(samples[0], 0);
    assert_eq!(samples[959], 959);

    let config = server.state.rtc_config_json();
    assert!(config["mic_packets_received"].as_u64().unwrap_or(0) >= 1);
    assert!(config["mic_bytes_received"].as_u64().unwrap_or(0) >= 1920);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStop(MicStop { request_id: None }),
    )
    .await;
    // The media socket closing also ends the stream; wait for the sink to stop.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !sinks[0].lock().unwrap().stopped {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().stopped,
        "stop must close the mic sink"
    );
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"ws_mic_stop\""), "{audit}");
    assert!(audit.contains("\"packets\":1"), "{audit}");
}

#[tokio::test]
async fn ws_video_requires_scope_and_backend() {
    let server = start_server(None, None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into()])
        .unwrap();

    // No video scope -> permission error.
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: Some("no-scope".into()),
            options: None,
        }),
    )
    .await;
    match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoError(error) => {
            assert_eq!(error.request_id.as_deref(), Some("no-scope"));
            assert_eq!(error.code, "permission");
        }
        other => panic!("expected VideoError permission, got {other:?}"),
    }

    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();
    // No video backend -> rtc_unavailable.
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: Some("no-backend".into()),
            options: None,
        }),
    )
    .await;
    match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoError(VideoError {
            request_id, code, ..
        }) => {
            assert_eq!(request_id.as_deref(), Some("no-backend"));
            assert_eq!(code, "rtc_unavailable");
        }
        other => panic!("expected rtc_unavailable, got {other:?}"),
    }
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn ws_mic_requires_scope_and_available_backend() {
    let server = start_server(None, None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart {
            request_id: Some("no-scope".into()),
        }),
    )
    .await;
    match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicError(error) => {
            assert_eq!(error.request_id.as_deref(), Some("no-scope"));
            assert_eq!(error.code, "permission");
        }
        other => panic!("expected MicError permission, got {other:?}"),
    }

    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "mic".into()])
        .unwrap();
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart {
            request_id: Some("no-backend".into()),
        }),
    )
    .await;
    match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicError(error) => {
            assert_eq!(error.request_id.as_deref(), Some("no-backend"));
            assert_eq!(error.code, "mic_unavailable");
        }
        other => panic!("expected mic_unavailable, got {other:?}"),
    }
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn ws_mic_stream_stops_on_revoke() {
    let fake = FakeVirtualMic::ready();
    let server = start_server(None, Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "mic".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart { request_id: None }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicTicket(ticket) => ticket,
        other => panic!("expected mic_ticket, got {other:?}"),
    };
    let (_media, _) = connect_async(media_url(&server.control_url, &ticket.ticket))
        .await
        .unwrap();
    let sinks = wait_for_sinks(&fake, 1).await;

    assert!(server.state.revoke_device(&paired.device_id));
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !sinks[0].lock().unwrap().stopped {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().stopped,
        "revoke must stop the mic sink"
    );
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn removing_mic_scope_stops_stream_without_deadlock() {
    let fake = FakeVirtualMic::ready();
    let server = start_server(None, Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "mic".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart { request_id: None }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicTicket(ticket) => ticket,
        other => panic!("expected mic_ticket, got {other:?}"),
    };
    let (_media, _) = connect_async(media_url(&server.control_url, &ticket.ticket))
        .await
        .unwrap();
    let sinks = wait_for_sinks(&fake, 1).await;

    // Removing the scope must not deadlock in set_scopes (the ws_media lock
    // must be released before cancel_ws_media_device is called).
    let result = tokio::time::timeout(Duration::from_secs(3), async {
        server
            .state
            .set_scopes(&paired.device_id, &["text".into()])
            .unwrap();
    })
    .await;
    assert!(
        result.is_ok(),
        "set_scopes deadlocked with an active WS mic stream"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !sinks[0].lock().unwrap().stopped {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().stopped,
        "removing scope must stop the mic sink"
    );
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn video_stop_does_not_cancel_mic_stream() {
    let fake = FakeVirtualMic::ready();
    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(
            &paired.device_id,
            &["text".into(), "video".into(), "mic".into()],
        )
        .unwrap();
    backend.set_enabled(true);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: None,
            options: None,
        }),
    )
    .await;
    let vt = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(t) => t,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    let (_vmedia, _) = connect_async(media_url(&server.control_url, &vt.ticket))
        .await
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::MicStart(MicStart { request_id: None }),
    )
    .await;
    let mt = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::MicTicket(t) => t,
        other => panic!("expected mic_ticket, got {other:?}"),
    };
    let (_mmedia, _) = connect_async(media_url(&server.control_url, &mt.ticket))
        .await
        .unwrap();
    let sinks = wait_for_sinks(&fake, 1).await;

    // Stopping video must not cancel the mic stream.
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStop(VideoStop { request_id: None }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !sinks[0].lock().unwrap().stopped,
        "video_stop must not stop the mic stream"
    );
}

#[tokio::test]
async fn video_stop_invalidates_its_ticket() {
    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();
    backend.set_enabled(true);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: None,
            options: None,
        }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(t) => t,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStop(VideoStop { request_id: None }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        server.state.redeem_media_ticket(&ticket.ticket).is_none(),
        "VideoStop must retire the issued video ticket"
    );
}

#[tokio::test]
async fn closing_control_socket_cancels_ws_media_tickets() {
    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();
    backend.set_enabled(true);

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: None,
            options: None,
        }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(t) => t,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    paired.ws.close(None).await.unwrap();
    // Wait for the server to notice the control lane closed.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        server.state.redeem_media_ticket(&ticket.ticket).is_none(),
        "a closed control session must retire its issued media tickets"
    );
}

#[tokio::test]
async fn idle_screen_capture_stops_when_the_last_viewer_leaves() {
    use palmpad_server::video_idle;
    use std::time::Instant;

    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();

    server
        .state
        .set_video_grace_period(Duration::from_millis(150));
    let supervisor = tokio::spawn(video_idle::run(server.state.clone()));

    // Phone passively enables capture via VideoStart (WS fallback).
    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: None,
            options: None,
        }),
    )
    .await;
    let _ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(t) => t,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    assert!(backend.status().enabled);
    assert!(server.state.video_grace_deadline().is_some());

    // With no /ws/media viewer attached, the supervisor stops capture after
    // the grace period.
    let deadline = Instant::now() + Duration::from_secs(3);
    while backend.status().enabled && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!backend.status().enabled, "idle capture should be stopped");
    assert!(server.state.video_grace_deadline().is_none());
    assert!(!server.state.video_active());

    supervisor.abort();
}

#[tokio::test]
async fn half_open_static_screen_idle_stops() {
    let backend = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    let server = start_server(Some(backend.clone()), None).await;
    server
        .state
        .set_ws_heartbeat(Duration::from_millis(40), Duration::from_millis(180));
    server
        .state
        .set_video_grace_periods(Duration::from_millis(50), Duration::from_millis(50));
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "video".into()])
        .unwrap();

    send_lane(
        &mut paired.ws,
        &mut paired.tx,
        &ControlMessage::VideoStart(VideoStart {
            request_id: None,
            options: None,
        }),
    )
    .await;
    let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
        ControlMessage::VideoTicket(t) => t,
        other => panic!("expected video_ticket, got {other:?}"),
    };
    assert!(backend.status().enabled);
    let _media = connect_async(media_url(&server.control_url, &ticket.ticket))
        .await
        .unwrap();
    assert!(server.state.video_active());
    let supervisor = tokio::spawn(palmpad_server::video_idle::run(server.state.clone()));

    // The browser stops reading both sockets (half-open Wi-Fi) while the
    // screen stays static. Neither Pong nor media arrives; the server must
    // expire the control session and idle-stop capture.
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline
        && (backend.status().enabled || !server.state.online_devices().is_empty())
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !backend.status().enabled,
        "half-open viewer must trigger idle capture stop"
    );
    assert!(!server.state.video_active());
    assert!(server.state.online_devices().is_empty());
    supervisor.abort();
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn ws_mic_stop_releases_lease_when_mic_epoch_differs_from_ticket_epoch() {
    let fake = FakeVirtualMic::ready();
    let server = start_server(None, Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut paired = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&paired.device_id, &["text".into(), "mic".into()])
        .unwrap();

    // Two sequential WS mic sessions ensure the global `mic_epoch` (incremented
    // on both acquire and release) diverges from the media ticket `epoch`.
    for round in 1..=2 {
        send_lane(
            &mut paired.ws,
            &mut paired.tx,
            &ControlMessage::MicStart(MicStart {
                request_id: Some(format!("m-epoch-{round}")),
            }),
        )
        .await;
        let ticket = match recv_video_ticket(&mut paired.ws, &mut paired.rx).await {
            ControlMessage::MicTicket(t) => t,
            other => panic!("round {round}: expected mic_ticket, got {other:?}"),
        };
        let (mut media, _) = connect_async(media_url(&server.control_url, &ticket.ticket))
            .await
            .unwrap();
        let sinks = wait_for_sinks(&fake, round).await;
        assert!(
            fake.active_epoch.lock().unwrap().is_some(),
            "round {round}: active_epoch should be set while streaming"
        );
        send_lane(
            &mut paired.ws,
            &mut paired.tx,
            &ControlMessage::MicStop(MicStop { request_id: None }),
        )
        .await;
        let _ = media.close(None).await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline
            && (!sinks[round - 1].lock().unwrap().stopped
                || fake.active_epoch.lock().unwrap().is_some())
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            sinks[round - 1].lock().unwrap().stopped,
            "round {round}: sink should stop"
        );
        assert_eq!(
            *fake.active_epoch.lock().unwrap(),
            None,
            "round {round}: release_mic must clear active_epoch using the ticket epoch"
        );
    }
}
