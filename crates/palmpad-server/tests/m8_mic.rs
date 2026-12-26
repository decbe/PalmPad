#![cfg_attr(not(feature = "audio"), allow(dead_code, unused_imports))]
//! Phone microphone RTC path: scope gate, virtual-mic availability, Opus
//! receive/decode into the virtual source, and cleanup on stop/replace/revoke.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    MicStart, RtcOffer, RtcStop, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_media::{AudioFormat, AudioSink, MediaError, VirtualMic};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use str0m::change::SdpAnswer;
use str0m::media::{Direction as MediaDirection, MediaKind, Mid};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::{TcpListener, UdpSocket};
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
    fail_writes: Arc<AtomicBool>,
}

impl FakeVirtualMic {
    fn ready() -> Self {
        let mic = Self::default();
        mic.supported.store(true, Ordering::Relaxed);
        mic
    }

    fn fail_writes(&self) {
        self.fail_writes.store(true, Ordering::Relaxed);
    }

    fn sinks(&self) -> Vec<Arc<Mutex<FakeSinkState>>> {
        self.sinks.lock().unwrap().clone()
    }
}

struct FakeSink {
    format: AudioFormat,
    epoch: u64,
    active_epoch: Arc<Mutex<Option<u64>>>,
    state: Arc<Mutex<FakeSinkState>>,
    fail_writes: Arc<AtomicBool>,
}

impl AudioSink for FakeSink {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        if self.fail_writes.load(Ordering::Relaxed) {
            return Err(MediaError::Device("fake sink write failed".into()));
        }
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
            fail_writes: self.fail_writes.clone(),
        }))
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
        "palmpad-mic-session-{tag}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start(mic: Option<Arc<dyn VirtualMic>>) -> TestServer {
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

async fn recv_lane_timeout(
    ws: &mut Ws,
    rx: &mut LaneCipher,
    timeout: Duration,
) -> Option<ControlMessage> {
    match tokio::time::timeout(timeout, ws.next()).await {
        Ok(Some(Ok(Message::Binary(bytes)))) => {
            Some(decode_control(&rx.open(&bytes).unwrap()).unwrap())
        }
        _ => None,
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
            device_name: Some("Mic Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["mic".into(), "audio".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => {
            assert_eq!(server.protocol, PROTOCOL_VERSION);
            assert!(server.capabilities.iter().any(|cap| cap == "mic"));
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
        hash: hash.to_vec(),
    }
}

struct BrowserOffer {
    rtc: Rtc,
    audio_mid: Option<Mid>,
    mic_mid: Option<Mid>,
    pending: Option<str0m::change::SdpPendingOffer>,
    socket: UdpSocket,
    connected: bool,
    audio_packets_received: usize,
}

impl BrowserOffer {
    async fn new_mic() -> (Self, String) {
        Self::with_tracks(false, true).await
    }

    async fn new_audio() -> (Self, String) {
        Self::with_tracks(true, false).await
    }

    async fn new_audio_mic() -> (Self, String) {
        Self::with_tracks(true, true).await
    }

    async fn with_tracks(audio: bool, mic: bool) -> (Self, String) {
        let now = Instant::now();
        let mut rtc = Rtc::new(now);
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
        let mut change = rtc.sdp_api();
        let audio_mid = audio.then(|| {
            change.add_media(MediaKind::Audio, MediaDirection::RecvOnly, None, None, None)
        });
        let mic_mid = mic.then(|| {
            change.add_media(MediaKind::Audio, MediaDirection::SendOnly, None, None, None)
        });
        let (offer, pending) = change.apply().unwrap();
        (
            Self {
                rtc,
                audio_mid,
                mic_mid,
                pending: Some(pending),
                socket,
                connected: false,
                audio_packets_received: 0,
            },
            offer.to_sdp_string(),
        )
    }

    fn accept_answer(&mut self, sdp: &str) {
        let answer = SdpAnswer::from_sdp_string(sdp).unwrap();
        self.rtc
            .sdp_api()
            .accept_answer(self.pending.take().unwrap(), answer)
            .unwrap();
    }

    async fn pump_once(&mut self) {
        let local = self.socket.local_addr().unwrap();
        let mut buf = vec![0u8; 2048];
        while let Ok((len, source)) = self.socket.try_recv_from(&mut buf) {
            let now = Instant::now();
            let input = Input::Receive(
                now,
                str0m::net::Receive {
                    proto: str0m::net::Protocol::Udp,
                    source,
                    destination: local,
                    contents: buf[..len].try_into().unwrap(),
                },
            );
            if self.rtc.accepts(&input) {
                let _ = self.rtc.handle_input(input);
            }
        }
        loop {
            match self.rtc.poll_output() {
                Ok(Output::Transmit(transmit)) => {
                    let _ = self
                        .socket
                        .send_to(&transmit.contents, transmit.destination)
                        .await;
                }
                Ok(Output::Timeout(next)) => {
                    if next <= Instant::now() {
                        let _ = self.rtc.handle_input(Input::Timeout(Instant::now()));
                    }
                    break;
                }
                Ok(Output::Event(Event::IceConnectionStateChange(state))) => {
                    if matches!(
                        state,
                        IceConnectionState::Connected | IceConnectionState::Completed
                    ) {
                        self.connected = true;
                    }
                }
                Ok(Output::Event(Event::MediaData(data))) => {
                    if Some(data.mid) == self.audio_mid && !data.data.is_empty() {
                        self.audio_packets_received += 1;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }

    #[cfg(feature = "audio")]
    async fn wait_for_pc_audio(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.pump_once().await;
            if self.audio_packets_received > 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.audio_packets_received > 0
    }

    #[cfg(feature = "audio")]
    async fn send_mic_packets(&mut self, server: &TestServer, count: usize) -> bool {
        use palmpad_media::OpusEncoder;
        use str0m::format::Codec;
        use str0m::media::MediaTime;

        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            self.pump_once().await;
            let config = server.state.rtc_config_json();
            if self.connected && config["connected"] == serde_json::json!(true) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        if !self.connected {
            return false;
        }
        let format = AudioFormat::VOICE;
        let frame_samples = format.samples_per_frame();
        let mut encoder = OpusEncoder::new(format, 32_000).unwrap();
        let Some(mic_mid) = self.mic_mid else {
            return false;
        };
        let pt = self
            .rtc
            .writer(mic_mid)
            .unwrap()
            .payload_params()
            .find(|params| params.spec().codec == Codec::Opus)
            .map(|params| params.pt())
            .unwrap();
        let mut phase = 0.0f32;
        let step = 440.0 * 2.0 * std::f32::consts::PI / format.sample_rate as f32;
        for index in 0..count {
            let samples: Vec<i16> = (0..frame_samples)
                .map(|_| {
                    let value = (phase.sin() * 12_000.0) as i16;
                    phase = (phase + step) % (2.0 * std::f32::consts::PI);
                    value
                })
                .collect();
            let packet = encoder.encode(&samples).unwrap();
            self.rtc
                .writer(mic_mid)
                .unwrap()
                .write(
                    pt,
                    Instant::now(),
                    MediaTime::from_micros(index as u64 * 20_000),
                    packet,
                )
                .unwrap();
            self.pump_once().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }
}

async fn wait_sink_stopped(sink: &Arc<Mutex<FakeSinkState>>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if sink.lock().unwrap().stopped {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sink.lock().unwrap().stopped
}

async fn wait_session_inactive(server: &TestServer, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if server.state.rtc_config_json()["active"] == serde_json::json!(false) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.state.rtc_config_json()["active"] == serde_json::json!(false)
}

async fn offer_mic(phone: &mut Paired, offer_sdp: &str, request_id: &str) -> ControlMessage {
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some(request_id.into()),
            sdp: offer_sdp.into(),
            options: None,
        }),
    )
    .await;
    loop {
        match recv_lane(&mut phone.ws, &mut phone.rx).await {
            ControlMessage::Config(_) => continue,
            other => return other,
        }
    }
}

#[tokio::test]
async fn mic_offer_requires_scope_and_available_virtual_mic() {
    let server = start(None).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    let (_browser, offer_sdp) = BrowserOffer::new_mic().await;

    // New devices start with every scope; narrow it so this test still
    // exercises the permission gate for `mic`.
    server.state.set_scopes(&phone.device_id, &["text".into()]);
    match offer_mic(&mut phone, &offer_sdp, "mic-denied").await {
        ControlMessage::RtcError(error) => {
            assert_eq!(error.code, "permission");
            assert_eq!(error.request_id.as_deref(), Some("mic-denied"));
            assert!(error.message.contains("mic"), "{}", error.message);
        }
        other => panic!("expected permission error, got {other:?}"),
    }
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"rtc_denied\""), "{audit}");
    assert!(audit.contains("\"scope\":\"mic\""), "{audit}");

    // Granting the scope without a virtual-mic backend gives the dedicated
    // `mic_unavailable` code (not audio/video backend errors).
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
        .unwrap();
    match offer_mic(&mut phone, &offer_sdp, "mic-missing-backend").await {
        ControlMessage::RtcError(error) => {
            assert_eq!(error.code, "mic_unavailable");
            assert_eq!(error.request_id.as_deref(), Some("mic-missing-backend"));
        }
        other => panic!("expected mic_unavailable, got {other:?}"),
    }
    assert_eq!(server.state.rtc_config_json()["mic"], false);
    assert_eq!(server.state.rtc_config_json()["mic_active"], false);
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("\"reason\":\"mic_unavailable\""),
        "missing precheck audit: {audit}"
    );
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn mic_only_session_does_not_need_audio_or_video_backends() {
    let fake = FakeVirtualMic::ready();
    assert!(
        !fake.is_running(),
        "capability probe must not spawn the lazy virtual mic node"
    );
    let server = start(Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
        .unwrap();
    assert_eq!(server.state.rtc_config_json()["mic"], true);
    assert_eq!(server.state.rtc_config_json()["audio"], false);
    assert_eq!(server.state.rtc_config_json()["video"], false);

    let (_browser, offer_sdp) = BrowserOffer::new_mic().await;
    let answer = match offer_mic(&mut phone, &offer_sdp, "mic-only").await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer for a mic-only offer, got {other:?}"),
    };
    assert!(answer.sdp.contains("m=audio"), "{}", answer.sdp);
    assert!(answer.sdp.contains("a=recvonly"), "{}", answer.sdp);
    assert!(!answer.sdp.contains("m=video"), "{}", answer.sdp);

    let config = server.state.rtc_config_json();
    assert_eq!(config["mic_active"], true);
    assert_eq!(config["video_active"], false);
    assert_eq!(config["active"], true);
    assert!(
        fake.is_running(),
        "a qualified mic offer starts the lazy node"
    );
    assert_eq!(
        fake.sinks().len(),
        1,
        "opening a mic session opens one logical writer"
    );

    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("\"event\":\"rtc_start\"") && audit.contains("\"mic\":true"),
        "{audit}"
    );

    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcStop(RtcStop {
            request_id: Some("mic-only".into()),
            reason: None,
        }),
    )
    .await;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if server.state.rtc_config_json()["active"] == serde_json::json!(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(server.state.rtc_config_json()["active"], false);
    assert_eq!(server.state.rtc_config_json()["mic_active"], false);
    let sinks = fake.sinks();
    assert!(
        sinks[0].lock().unwrap().stopped,
        "stop must close the mic feed"
    );
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn receives_opus_and_writes_pcm_to_the_virtual_mic_sink() {
    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
        .unwrap();

    let (mut browser, offer_sdp) = BrowserOffer::new_mic().await;
    let answer = match offer_mic(&mut phone, &offer_sdp, "mic-stream").await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer, got {other:?}"),
    };
    browser.accept_answer(&answer.sdp);
    let sent = browser.send_mic_packets(&server, 25).await;
    assert!(sent, "browser should connect and write Opus packets");

    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut samples = Vec::new();
    while Instant::now() < deadline {
        samples = sinks[0].lock().unwrap().samples.clone();
        if samples.len() >= 960 * 10 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        samples.len() >= 960 * 10,
        "expected decoded PCM from phone mic, got {} samples",
        samples.len()
    );
    assert!(samples.iter().any(|&sample| sample != 0), "PCM is silent");
    let peak = samples
        .iter()
        .map(|&s| i32::from(s).abs())
        .max()
        .unwrap_or(0);
    assert!(peak > 1_000, "decoded tone peak too low: {peak}");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut config = server.state.rtc_config_json();
    while Instant::now() < deadline && config["mic_packets_received"].as_u64().unwrap_or(0) < 20 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        config = server.state.rtc_config_json();
    }
    assert!(
        config["mic_packets_received"].as_u64().unwrap_or(0) >= 20,
        "server should count received mic packets: {config}"
    );
    assert!(config["mic_bytes_received"].as_u64().unwrap_or(0) > 0);

    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcStop(RtcStop {
            request_id: Some("mic-stream".into()),
            reason: None,
        }),
    )
    .await;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !sinks[0].lock().unwrap().stopped {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().stopped,
        "feed must stop on session end"
    );
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("\"event\":\"rtc_stop\""), "{audit}");
    assert!(audit.contains("\"mic_packets\":"), "{audit}");
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn replacing_a_session_or_removing_mic_scope_stops_the_feed() {
    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    // Keep `video` granted so removing `mic` exercises the mic-specific
    // cancellation path (not the old "no video scope" fallback).
    server
        .state
        .set_scopes(
            &phone.device_id,
            &["text".into(), "video".into(), "mic".into()],
        )
        .unwrap();

    let (_browser1, offer1) = BrowserOffer::new_mic().await;
    match offer_mic(&mut phone, &offer1, "first").await {
        ControlMessage::RtcAnswer(_) => {}
        other => panic!("expected first rtc_answer, got {other:?}"),
    }
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);

    // A second offer replaces the first RTC session and closes its feed.
    let (_browser2, offer2) = BrowserOffer::new_mic().await;
    match offer_mic(&mut phone, &offer2, "second").await {
        ControlMessage::RtcAnswer(_) => {}
        other => panic!("expected second rtc_answer, got {other:?}"),
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !sinks[0].lock().unwrap().stopped {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().stopped,
        "replaced session must stop its feed"
    );
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 2);

    // Removing `mic` while the second session runs ends it immediately with
    // `permission` even though `video` remains granted.
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "video".into()])
        .unwrap();
    // Immediate cancellation is much faster than the 500 ms lease bump.
    assert!(
        wait_sink_stopped(&sinks[1], Duration::from_millis(300)).await,
        "removing mic must stop the feed immediately"
    );
    assert!(
        wait_session_inactive(&server, Duration::from_millis(300)).await,
        "removing mic must end the RTC session immediately"
    );
    let mut stopped_reason = None;
    for _ in 0..20 {
        if let Some(ControlMessage::RtcStop(stop)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(200)).await
        {
            stopped_reason = stop.reason;
            break;
        }
    }
    assert_eq!(stopped_reason.as_deref(), Some("permission"));
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn unrelated_scope_change_keeps_a_mic_only_session_alive() {
    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
        .unwrap();
    let (_browser, offer_sdp) = BrowserOffer::new_mic().await;
    match offer_mic(&mut phone, &offer_sdp, "mic-unrelated-scope").await {
        ControlMessage::RtcAnswer(_) => {}
        other => panic!("expected rtc_answer, got {other:?}"),
    }
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    assert_eq!(server.state.rtc_config_json()["active"], true);

    // Editing an unrelated scope must not cancel a mic-only session.
    server
        .state
        .set_scopes(
            &phone.device_id,
            &["text".into(), "pointer".into(), "mic".into()],
        )
        .unwrap();
    assert_eq!(server.state.rtc_config_json()["active"], true);
    assert_eq!(server.state.rtc_config_json()["mic_active"], true);
    assert!(
        fake.is_running(),
        "unrelated scope edit must not stop the lazy node"
    );
    assert!(server
        .state
        .mic_owner()
        .device_id()
        .is_some_and(|id| id == phone.device_id));
    tokio::time::sleep(Duration::from_millis(650)).await;
    assert_eq!(server.state.rtc_config_json()["active"], true);
    assert_eq!(server.state.rtc_config_json()["mic_active"], true);
    assert!(
        fake.is_running(),
        "unrelated scope edit must keep the lazy node running"
    );
    assert!(server
        .state
        .mic_owner()
        .device_id()
        .is_some_and(|id| id == phone.device_id));
    assert!(!sinks[0].lock().unwrap().stopped);

    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcStop(RtcStop {
            request_id: Some("mic-unrelated-scope".into()),
            reason: None,
        }),
    )
    .await;
    assert!(wait_sink_stopped(&sinks[0], Duration::from_secs(3)).await);
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn audio_receive_and_mic_send_coexist_and_audio_scope_removal_is_immediate() {
    use palmpad_media::SyntheticAudioFactory;

    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;
    server
        .state
        .configure_audio(Arc::new(SyntheticAudioFactory));
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    // `video` remains granted while `audio` is removed.
    server
        .state
        .set_scopes(
            &phone.device_id,
            &["text".into(), "audio".into(), "video".into(), "mic".into()],
        )
        .unwrap();

    let (mut browser, offer_sdp) = BrowserOffer::new_audio_mic().await;
    let answer = match offer_mic(&mut phone, &offer_sdp, "audio-mic").await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer for audio+mic offer, got {other:?}"),
    };
    assert!(answer.sdp.contains("m=audio"), "{}", answer.sdp);
    assert!(answer.sdp.contains("a=sendonly"), "{}", answer.sdp);
    assert!(answer.sdp.contains("a=recvonly"), "{}", answer.sdp);
    browser.accept_answer(&answer.sdp);
    let sent = browser.send_mic_packets(&server, 20).await;
    assert!(sent, "browser should connect and write mic packets");
    assert!(
        browser.wait_for_pc_audio(Duration::from_secs(5)).await,
        "browser should receive PC system audio while sending mic"
    );
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && sinks[0].lock().unwrap().samples.len() < 960 * 5 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        sinks[0].lock().unwrap().samples.len() >= 960 * 5,
        "mic PCM should reach the virtual sink alongside PC audio"
    );
    let config = server.state.rtc_config_json();
    assert!(config["mic_packets_received"].as_u64().unwrap_or(0) >= 5);
    assert!(config["mic_bytes_received"].as_u64().unwrap_or(0) > 0);

    // Removing `audio` while `video`/`mic` are still granted must cancel
    // immediately (not wait for the 500 ms lease bump).
    server
        .state
        .set_scopes(
            &phone.device_id,
            &["text".into(), "video".into(), "mic".into()],
        )
        .unwrap();
    assert!(
        wait_sink_stopped(&sinks[0], Duration::from_millis(300)).await,
        "audio scope removal should stop the shared mic feed immediately"
    );
    assert!(wait_session_inactive(&server, Duration::from_millis(300)).await);
    let mut stopped_reason = None;
    for _ in 0..20 {
        if let Some(ControlMessage::RtcStop(stop)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(200)).await
        {
            stopped_reason = stop.reason;
            break;
        }
    }
    assert_eq!(stopped_reason.as_deref(), Some("permission"));
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn mic_feed_cleans_up_on_failed_write() {
    let fake = FakeVirtualMic::ready();
    fake.fail_writes();
    let server = start(Some(Arc::new(fake.clone()))).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
        .unwrap();
    let (mut browser, offer_sdp) = BrowserOffer::new_mic().await;
    let answer = match offer_mic(&mut phone, &offer_sdp, "mic-failed").await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer, got {other:?}"),
    };
    browser.accept_answer(&answer.sdp);
    let sent = browser.send_mic_packets(&server, 10).await;
    assert!(sent, "browser should connect and trigger a write");
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    assert!(wait_sink_stopped(&sinks[0], Duration::from_secs(4)).await);
    assert!(wait_session_inactive(&server, Duration::from_secs(4)).await);
    let mut stopped_reason = None;
    for _ in 0..20 {
        if let Some(ControlMessage::RtcStop(stop)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(200)).await
        {
            stopped_reason = stop.reason;
            break;
        }
    }
    assert_eq!(stopped_reason.as_deref(), Some("mic_failed"));
    let audit = std::fs::read_to_string(server.audit_dir.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("\"event\":\"rtc_stop\"") && audit.contains("\"reason\":\"mic_failed\""),
        "{audit}"
    );
    assert!(audit.contains("\"mic_packets\":"), "{audit}");
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn mic_feed_is_cleaned_up_on_revoke_control_close_and_miceless_offer() {
    use palmpad_media::SyntheticAudioFactory;

    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;
    server
        .state
        .configure_audio(Arc::new(SyntheticAudioFactory));

    // 1. Device revocation stops the feed.
    let keys1 = StaticKeypair::generate().unwrap();
    let mut phone1 = pair(&server, &keys1).await;
    server
        .state
        .set_scopes(&phone1.device_id, &["text".into(), "mic".into()])
        .unwrap();
    let (_browser1, offer1) = BrowserOffer::new_mic().await;
    assert!(matches!(
        offer_mic(&mut phone1, &offer1, "revoke").await,
        ControlMessage::RtcAnswer(_)
    ));
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    assert!(server.state.revoke_device(&phone1.device_id));
    assert!(wait_sink_stopped(&sinks[0], Duration::from_secs(3)).await);
    assert!(wait_session_inactive(&server, Duration::from_secs(3)).await);

    // 2. Closing the control session stops the feed.
    let keys2 = StaticKeypair::generate().unwrap();
    let mut phone2 = pair(&server, &keys2).await;
    server
        .state
        .set_scopes(&phone2.device_id, &["text".into(), "mic".into()])
        .unwrap();
    let (_browser2, offer2) = BrowserOffer::new_mic().await;
    assert!(matches!(
        offer_mic(&mut phone2, &offer2, "control-close").await,
        ControlMessage::RtcAnswer(_)
    ));
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 2);
    phone2.ws.close(None).await.unwrap();
    assert!(wait_sink_stopped(&sinks[1], Duration::from_secs(3)).await);
    assert!(wait_session_inactive(&server, Duration::from_secs(3)).await);

    // 3. A mic-less offer replaces the session and closes its feed without
    //    opening a new mic feed.
    let keys3 = StaticKeypair::generate().unwrap();
    let mut phone3 = pair(&server, &keys3).await;
    server
        .state
        .set_scopes(
            &phone3.device_id,
            &["text".into(), "audio".into(), "mic".into()],
        )
        .unwrap();
    let (_browser3, offer3) = BrowserOffer::new_mic().await;
    assert!(matches!(
        offer_mic(&mut phone3, &offer3, "with-mic").await,
        ControlMessage::RtcAnswer(_)
    ));
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 3);
    let (_browser4, offer4) = BrowserOffer::new_audio().await;
    assert!(matches!(
        offer_mic(&mut phone3, &offer4, "without-mic").await,
        ControlMessage::RtcAnswer(_)
    ));
    assert!(wait_sink_stopped(&sinks[2], Duration::from_secs(3)).await);
    let config = server.state.rtc_config_json();
    assert_eq!(config["active"], true);
    assert_eq!(config["mic_active"], false);
    assert_eq!(
        server.state.mic_owner(),
        palmpad_server::state::MicOwner::Free
    );
    assert!(
        fake.is_running(),
        "mic-less offer releases MicOwner but keeps the authorized client's node"
    );
    assert_eq!(
        fake.sinks().len(),
        3,
        "mic-less offer must not open a mic feed"
    );
    send_lane(
        &mut phone3.ws,
        &mut phone3.tx,
        &ControlMessage::RtcStop(RtcStop {
            request_id: Some("without-mic".into()),
            reason: None,
        }),
    )
    .await;
    assert!(wait_session_inactive(&server, Duration::from_secs(3)).await);
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn two_clients_rtc_plus_ws_never_mix_audio() {
    let fake = FakeVirtualMic::ready();
    let server = start(Some(Arc::new(fake.clone()))).await;

    // Phone A sends the microphone over WebRTC.
    let keys_a = StaticKeypair::generate().unwrap();
    let mut phone_a = pair(&server, &keys_a).await;
    server
        .state
        .set_scopes(&phone_a.device_id, &["text".into(), "mic".into()])
        .unwrap();
    let (mut browser, offer_sdp) = BrowserOffer::new_mic().await;
    let answer = match offer_mic(&mut phone_a, &offer_sdp, "a-rtc").await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer, got {other:?}"),
    };
    browser.accept_answer(&answer.sdp);
    assert!(
        browser.send_mic_packets(&server, 10).await,
        "phone A should connect and send Opus packets"
    );
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && sinks[0].lock().unwrap().samples.len() < 960 * 3 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(sinks[0].lock().unwrap().samples.len() >= 960 * 3);

    // Phone B explicitly starts the WS fallback mic and takes over.
    let keys_b = StaticKeypair::generate().unwrap();
    let mut phone_b = pair(&server, &keys_b).await;
    server
        .state
        .set_scopes(&phone_b.device_id, &["text".into(), "mic".into()])
        .unwrap();
    send_lane(
        &mut phone_b.ws,
        &mut phone_b.tx,
        &ControlMessage::MicStart(MicStart {
            request_id: Some("b-ws".into()),
        }),
    )
    .await;
    let ticket = loop {
        if let Some(message) =
            recv_lane_timeout(&mut phone_b.ws, &mut phone_b.rx, Duration::from_secs(2)).await
        {
            match message {
                ControlMessage::Config(_) | ControlMessage::Ping(_) => continue,
                ControlMessage::MicTicket(ticket) => break ticket,
                other => panic!("expected mic_ticket, got {other:?}"),
            }
        }
        panic!("timed out waiting for mic ticket");
    };
    let media_ws = server.control_url.replace("/ws/control", "/ws/media");
    let url = format!("{media_ws}?ticket={}", ticket.ticket);
    let (mut media, _) = connect_async(url).await.unwrap();
    let (mut media_tx, _) =
        LaneCipher::for_peer(&phone_b.hash, b"media", Direction::InitiatorToResponder).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && fake.sinks().len() < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let sinks = fake.sinks();
    assert_eq!(sinks.len(), 2, "B should open its own logical writer");
    assert!(server
        .state
        .mic_owner()
        .device_id()
        .is_some_and(|id| id == phone_b.device_id));

    // B sends a constant PCM frame; only the new owner epoch may write.
    let pcm: Vec<u8> = (0..960).flat_map(|_| 2222i16.to_le_bytes()).collect();
    let frame = palmpad_protocol::MediaFrame::mic(1, 1, 0, pcm).encode();
    media
        .send(Message::Binary(media_tx.seal(&frame).unwrap().into()))
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && sinks[1].lock().unwrap().samples.len() < 960 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    {
        let samples = sinks[1].lock().unwrap().samples.clone();
        assert_eq!(samples.len(), 960);
        assert!(
            samples.iter().all(|&sample| sample == 2222),
            "new owner's PCM must reach the sink untouched"
        );
    }

    // A gets mic_preempted and its old epoch writes are silently discarded.
    let mut preempted = None;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && preempted.is_none() {
        if let Some(ControlMessage::MicPreempted(event)) =
            recv_lane_timeout(&mut phone_a.ws, &mut phone_a.rx, Duration::from_millis(300)).await
        {
            preempted = Some(event);
        }
    }
    let preempted = preempted.expect("A must receive mic_preempted");
    assert_eq!(preempted.by_device_id, phone_b.device_id);
    assert!(!preempted.by_device_name.is_empty());

    tokio::time::sleep(Duration::from_millis(100)).await;
    let frozen_before = sinks[0].lock().unwrap().samples.len();
    assert!(browser.send_mic_packets(&server, 10).await);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        sinks[0].lock().unwrap().samples.len(),
        frozen_before,
        "preempted RTC writer must not add samples mixed with the new owner"
    );
}
