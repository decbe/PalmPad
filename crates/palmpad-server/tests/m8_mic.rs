#![cfg_attr(not(feature = "audio"), allow(dead_code, unused_imports))]
//! Phone microphone RTC path: scope gate, virtual-mic availability, Opus
//! receive/decode into the virtual source, and cleanup on stop/replace/revoke.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    RtcOffer, RtcStop, PROTOCOL_VERSION,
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
    available: Arc<AtomicBool>,
}

impl FakeVirtualMic {
    fn ready() -> Self {
        let mic = Self::default();
        mic.available.store(true, Ordering::Relaxed);
        mic
    }

    fn sinks(&self) -> Vec<Arc<Mutex<FakeSinkState>>> {
        self.sinks.lock().unwrap().clone()
    }
}

struct FakeSink {
    format: AudioFormat,
    state: Arc<Mutex<FakeSinkState>>,
}

impl AudioSink for FakeSink {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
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

    fn available(&self) -> bool {
        self.available.load(Ordering::Relaxed)
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
        if !self.available() {
            return Err(MediaError::Device("fake virtual mic stopped".into()));
        }
        let state = Arc::new(Mutex::new(FakeSinkState::default()));
        self.sinks.lock().unwrap().push(state.clone());
        Ok(Box::new(FakeSink { format, state }))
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
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-mic-session-{tag}-{}-{nanos}",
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
        axum::serve(listener, app(server_state)).await.unwrap();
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
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(_) => {}
        other => panic!("expected config, got {other:?}"),
    }
    Paired {
        ws,
        tx,
        rx,
        device_id,
    }
}

struct BrowserOffer {
    rtc: Rtc,
    mic_mid: Mid,
    pending: Option<str0m::change::SdpPendingOffer>,
    socket: UdpSocket,
    connected: bool,
}

impl BrowserOffer {
    async fn new_mic() -> (Self, String) {
        let now = Instant::now();
        let mut rtc = Rtc::new(now);
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
        let mut change = rtc.sdp_api();
        let mic_mid =
            change.add_media(MediaKind::Audio, MediaDirection::SendOnly, None, None, None);
        let (offer, pending) = change.apply().unwrap();
        (
            Self {
                rtc,
                mic_mid,
                pending: Some(pending),
                socket,
                connected: false,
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
                Ok(_) => {}
                Err(_) => break,
            }
        }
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
        let pt = self
            .rtc
            .writer(self.mic_mid)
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
                .writer(self.mic_mid)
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

    // Default scopes exclude `mic`.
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
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn mic_only_session_does_not_need_audio_or_video_backends() {
    let fake = FakeVirtualMic::ready();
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
    assert_eq!(
        fake.sinks().len(),
        1,
        "opening a mic session opens one feed"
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
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "mic".into()])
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
    assert_eq!(fake.sinks().len(), 2);

    // Removing `mic` while the second session runs ends it with `permission`.
    server
        .state
        .set_scopes(&phone.device_id, &["text".into()])
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        let sinks = fake.sinks();
        if sinks[1].lock().unwrap().stopped
            && server.state.rtc_config_json()["active"] == serde_json::json!(false)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let sinks = fake.sinks();
    assert!(
        sinks[1].lock().unwrap().stopped,
        "scope removal must stop the feed"
    );
    assert_eq!(server.state.rtc_config_json()["active"], false);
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
