#![cfg_attr(not(feature = "audio"), allow(dead_code))]
//! WebRTC media plane: signaling over the Noise control lane, host-only ICE,
//! DTLS-SRTP and real H.264 RTP output from the configured video backend.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    RtcOffer, RtcOptions, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_media::video::{
    synthetic_frame, EncodedVideoFrame, SyntheticVideoBackend, VideoBackend, VideoConfig,
    VideoCursor, VideoStatus,
};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use str0m::change::SdpAnswer;
use str0m::media::{Direction as MediaDirection, MediaKind, Mid};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct TestServer {
    control_url: String,
    state: Arc<AppState>,
    video: Arc<dyn VideoBackend>,
}

async fn start_with_video(video: Arc<dyn VideoBackend>) -> TestServer {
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
    state.configure_video(video.clone());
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
        video,
    }
}

async fn start() -> TestServer {
    let video = Arc::new(SyntheticVideoBackend::new(VideoConfig {
        max_width: 320,
        max_height: 240,
        max_fps: 20,
        bitrate_kbps: 500,
    }));
    start_with_video(video).await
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
            device_name: Some("RTC Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["video".into(), "audio".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => assert_eq!(server.protocol, PROTOCOL_VERSION),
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
    }
}

struct BrowserOffer {
    rtc: Rtc,
    video_mid: Option<Mid>,
    audio_mid: Option<Mid>,
    pending: Option<str0m::change::SdpPendingOffer>,
    socket: UdpSocket,
    last_audio_payload: Option<Vec<u8>>,
    audio_times: Vec<u64>,
}

impl BrowserOffer {
    async fn new() -> (Self, String) {
        Self::with_tracks(true, false).await
    }

    async fn new_audio() -> (Self, String) {
        Self::with_tracks(false, true).await
    }

    async fn new_av() -> (Self, String) {
        Self::with_tracks(true, true).await
    }

    async fn with_tracks(video: bool, audio: bool) -> (Self, String) {
        let now = Instant::now();
        let mut rtc = Rtc::new(now);
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
        let mut change = rtc.sdp_api();
        let video_mid = video.then(|| {
            change.add_media(MediaKind::Video, MediaDirection::RecvOnly, None, None, None)
        });
        let audio_mid = audio.then(|| {
            change.add_media(MediaKind::Audio, MediaDirection::RecvOnly, None, None, None)
        });
        let (offer, pending) = change.apply().unwrap();
        (
            Self {
                rtc,
                video_mid,
                audio_mid,
                pending: Some(pending),
                socket,
                last_audio_payload: None,
                audio_times: Vec::new(),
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

    /// Pump the browser endpoint until the first video RTP packet arrives.
    async fn wait_for_video(&mut self, host_addr: SocketAddr, timeout: Duration) -> bool {
        self.wait_for_media(host_addr, timeout, false).await
    }

    /// Pump the browser endpoint until the first audio RTP packet arrives.
    async fn wait_for_audio(&mut self, host_addr: SocketAddr, timeout: Duration) -> bool {
        self.wait_for_media(host_addr, timeout, true).await
    }

    async fn wait_for_media(
        &mut self,
        host_addr: SocketAddr,
        timeout: Duration,
        want_audio: bool,
    ) -> bool {
        let local = self.socket.local_addr().unwrap();
        let deadline = Instant::now() + timeout;
        let mut buf = vec![0u8; 2048];
        let mut got_media = false;
        let target = if want_audio {
            self.audio_mid
        } else {
            self.video_mid
        };
        while Instant::now() < deadline && !got_media {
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
                        let _ = host_addr;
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
                            // Nothing special; connectivity is proven by media.
                        }
                    }
                    Ok(Output::Event(Event::MediaData(data))) => {
                        if Some(data.mid) == target && !data.data.is_empty() {
                            if want_audio {
                                self.last_audio_payload = Some(data.data.to_vec());
                                self.audio_times.push(data.time.numer());
                            }
                            got_media = true;
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if !got_media {
                let _ = self.rtc.handle_input(Input::Timeout(Instant::now()));
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        got_media
    }
}

fn host_loopback_candidate(sdp: &str) -> SocketAddr {
    for line in sdp.lines() {
        let Some(rest) = line.strip_prefix("a=candidate:") else {
            continue;
        };
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 6 && parts[4] == "127.0.0.1" {
            let port: u16 = parts[5].parse().unwrap();
            return SocketAddr::from(([127, 0, 0, 1], port));
        }
    }
    panic!("no 127.0.0.1 host candidate in answer:\n{sdp}");
}

/// A backend that answers the first keyframe request synchronously with an
/// IDR, like the portal backend's cached-frame wakeup. If that connect-time
/// IDR is consumed as the watch baseline, no later frame rescues the session.
struct OneShotIdrBackend {
    frames_tx: watch::Sender<Option<Arc<EncodedVideoFrame>>>,
    cursor_tx: watch::Sender<Option<VideoCursor>>,
    published: AtomicBool,
    requests: AtomicU64,
}

impl OneShotIdrBackend {
    fn new() -> Self {
        let (frames_tx, _rx) = watch::channel(None);
        let (cursor_tx, _cursor_rx) = watch::channel(Some(VideoCursor {
            x: 0.0,
            y: 0.0,
            visible: false,
        }));
        Self {
            frames_tx,
            cursor_tx,
            published: AtomicBool::new(false),
            requests: AtomicU64::new(0),
        }
    }

    fn requests(&self) -> u64 {
        self.requests.load(Ordering::Relaxed)
    }
}

impl VideoBackend for OneShotIdrBackend {
    fn status(&self) -> VideoStatus {
        VideoStatus {
            available: true,
            enabled: true,
            capturing: true,
            width: 320,
            height: 240,
            max_width: 320,
            max_height: 240,
            fps: 20,
            bitrate_kbps: 500,
            detail: None,
        }
    }

    fn set_enabled(&self, _enabled: bool) {}

    fn frames(&self) -> watch::Receiver<Option<Arc<EncodedVideoFrame>>> {
        self.frames_tx.subscribe()
    }

    fn cursor(&self) -> Option<watch::Receiver<Option<VideoCursor>>> {
        Some(self.cursor_tx.subscribe())
    }

    fn request_keyframe(&self) {
        self.requests.fetch_add(1, Ordering::Relaxed);
        if self.published.swap(true, Ordering::Relaxed) {
            return;
        }
        let frame = synthetic_frame(0, true, 320, 240);
        self.frames_tx.send_replace(Some(Arc::new(frame)));
    }

    fn set_bitrate(&self, _bitrate_kbps: u32) {}
}

#[tokio::test]
async fn rtc_connect_idr_is_not_swallowed_by_the_watch_baseline() {
    let backend = Arc::new(OneShotIdrBackend::new());
    let server = start_with_video(backend.clone()).await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "video".into()])
        .unwrap();

    let (mut browser, offer_sdp) = BrowserOffer::new().await;
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("baseline-idr".into()),
            sdp: offer_sdp,
            options: Some(RtcOptions {
                max_fps: Some(20),
                max_width: None,
                max_height: None,
                max_bitrate_kbps: Some(500),
            }),
        }),
    )
    .await;
    let answer = match recv_lane(&mut phone.ws, &mut phone.rx).await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer, got {other:?}"),
    };
    browser.accept_answer(&answer.sdp);
    let host_addr = host_loopback_candidate(&answer.sdp);
    let got = browser
        .wait_for_video(host_addr, Duration::from_secs(10))
        .await;
    assert!(
        got,
        "the connect-time IDR must be requested after consuming the watch baseline"
    );
    assert!(
        backend.requests() >= 1,
        "host must request a connect-time IDR"
    );
}

#[tokio::test]
async fn rtc_video_streams_frames_and_stops_when_sharing_disabled() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server.state.set_scopes(
        &phone.device_id,
        &[
            "text".into(),
            "pointer".into(),
            "audio".into(),
            "video".into(),
        ],
    );
    server.video.set_enabled(true);

    let (mut browser, offer_sdp) = BrowserOffer::new().await;
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("req-1".into()),
            sdp: offer_sdp,
            options: Some(RtcOptions {
                max_fps: Some(20),
                max_width: None,
                max_height: None,
                max_bitrate_kbps: Some(800),
            }),
        }),
    )
    .await;
    let answer = match recv_lane(&mut phone.ws, &mut phone.rx).await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer, got {other:?}"),
    };
    assert_eq!(answer.request_id.as_deref(), Some("req-1"));
    assert!(answer.sdp.contains("a=setup:passive"), "{}", answer.sdp);
    assert!(answer.sdp.contains("a=sendonly"), "{}", answer.sdp);
    assert!(answer.sdp.contains("a=candidate:"), "{}", answer.sdp);

    browser.accept_answer(&answer.sdp);
    let host_addr = host_loopback_candidate(&answer.sdp);
    let got = browser
        .wait_for_video(host_addr, Duration::from_secs(10))
        .await;
    assert!(got, "browser should receive H.264 RTP over DTLS-SRTP");

    // The synthetic backend exposes a moving cursor; the host advertises the
    // pointer-following capability and pushes normalized positions.
    let mut cursor_config = None;
    for _ in 0..20 {
        if let Some(ControlMessage::Config(config)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(1)).await
        {
            if config.key == "cursor" {
                cursor_config = Some(config.value);
                break;
            }
        }
    }
    let cursor_config = cursor_config.expect("cursor config should be pushed with video");
    assert_eq!(cursor_config["available"], serde_json::json!(true));

    // The desktop stops sharing: the host cancels the session and pushes
    // rtc_stop with a reason on the control lane.
    server.video.set_enabled(false);
    let mut stopped = None;
    for _ in 0..20 {
        if let Some(ControlMessage::RtcStop(stop)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(1)).await
        {
            stopped = Some(stop);
            break;
        }
    }
    let stopped = stopped.expect("host should push rtc_stop when sharing stops");
    assert_eq!(stopped.reason.as_deref(), Some("sharing_stopped"));

    // rtc config reflects sharing being off and no active session.
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::Config(palmpad_core::Config {
            key: "rtc".into(),
            value: serde_json::json!("status"),
        }),
    )
    .await;
    let mut status = None;
    for _ in 0..5 {
        if let Some(ControlMessage::Config(config)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(1)).await
        {
            if config.key == "rtc" {
                status = Some(config.value);
                break;
            }
        }
    }
    let status = status.expect("rtc status config");
    assert_eq!(status["sharing"], serde_json::json!(false));
    assert_eq!(status["active"], serde_json::json!(false));
}

#[cfg(feature = "audio")]
#[tokio::test]
async fn rtc_audio_streams_without_screen_sharing_and_together_with_video() {
    use palmpad_media::SyntheticAudioFactory;

    let server = start().await;
    server
        .state
        .configure_audio(Arc::new(SyntheticAudioFactory));
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    // Audio-only scope: no `video` scope, screen sharing stays disabled.
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "audio".into()]);
    assert!(!server.video.status().enabled);

    let (mut browser, offer_sdp) = BrowserOffer::new_audio().await;
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("audio-only".into()),
            sdp: offer_sdp,
            options: None,
        }),
    )
    .await;
    let answer = match recv_lane(&mut phone.ws, &mut phone.rx).await {
        ControlMessage::RtcAnswer(answer) => answer,
        other => panic!("expected rtc_answer for audio-only offer, got {other:?}"),
    };
    assert!(answer.sdp.contains("a=sendonly"), "{}", answer.sdp);
    assert!(answer.sdp.contains("m=audio"), "{}", answer.sdp);
    browser.accept_answer(&answer.sdp);
    let host_addr = host_loopback_candidate(&answer.sdp);
    assert!(
        browser
            .wait_for_audio(host_addr, Duration::from_secs(10))
            .await,
        "browser should receive Opus RTP without screen sharing"
    );
    // Collect a few consecutive packets and verify the Opus RTP timestamps
    // advance by exactly one 20 ms frame (960 at 48 kHz). Jittered send-time
    // timestamps make Chrome's NetEq discard the stream.
    for _ in 0..3 {
        assert!(
            browser
                .wait_for_audio(host_addr, Duration::from_secs(2))
                .await,
            "browser should receive consecutive Opus packets"
        );
    }
    let times = browser.audio_times.clone();
    assert!(times.len() >= 4, "expected at least four audio packets");
    for pair in times.windows(2) {
        assert_eq!(
            pair[1].wrapping_sub(pair[0]),
            960,
            "audio RTP step: {times:?}"
        );
    }
    let payload = browser
        .last_audio_payload
        .clone()
        .expect("first audio RTP payload");
    let mut decoder = palmpad_media::OpusDecoder::new(palmpad_media::AudioFormat::VOICE).unwrap();
    let mut decoded = vec![0i16; palmpad_media::AudioFormat::VOICE.samples_per_frame() * 4];
    let samples = decoder.decode(&payload, &mut decoded).unwrap();
    let energy: i64 = decoded[..samples].iter().map(|s| i64::from(*s).abs()).sum();
    assert!(
        energy > 1_000,
        "synthetic Opus audio should decode to audible samples, got energy {energy}"
    );
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcStop(palmpad_core::RtcStop {
            request_id: Some("audio-only".into()),
            reason: None,
        }),
    )
    .await;

    // Both tracks on one RTCPeerConnection once video scope and sharing are on.
    server
        .state
        .set_scopes(&phone.device_id, &["audio".into(), "video".into()]);
    server.video.set_enabled(true);
    let (mut browser, offer_sdp) = BrowserOffer::new_av().await;
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("av".into()),
            sdp: offer_sdp,
            options: None,
        }),
    )
    .await;
    let mut answer_sdp = String::new();
    for _ in 0..10 {
        if let Some(ControlMessage::RtcAnswer(answer)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(2)).await
        {
            answer_sdp = answer.sdp;
            break;
        }
    }
    assert!(
        !answer_sdp.is_empty(),
        "audio+video offer should be answered"
    );
    let sendonly = answer_sdp.matches("a=sendonly").count();
    assert!(sendonly >= 2, "both tracks sendonly:\n{answer_sdp}");
    browser.accept_answer(&answer_sdp);
    let host_addr = host_loopback_candidate(&answer_sdp);
    assert!(
        browser
            .wait_for_video(host_addr, Duration::from_secs(10))
            .await,
        "video track should arrive alongside audio"
    );
    assert!(
        browser
            .wait_for_audio(host_addr, Duration::from_secs(10))
            .await,
        "audio track should arrive alongside video"
    );
}

#[tokio::test]
async fn rtc_offer_is_gated_by_scope_sharing_and_sdp_validation() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;

    let (mut _browser, offer_sdp) = BrowserOffer::new().await;
    let make_offer = |sdp: String| {
        ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("gate".into()),
            sdp,
            options: None,
        })
    };

    // 1. No `video` scope. Pairing now grants every scope by default, so the
    //    gate is exercised by narrowing the scopes explicitly.
    server.state.set_scopes(
        &phone.device_id,
        &["text".into(), "pointer".into(), "audio".into()],
    );
    send_lane(&mut phone.ws, &mut phone.tx, &make_offer(offer_sdp.clone())).await;
    match recv_lane(&mut phone.ws, &mut phone.rx).await {
        ControlMessage::RtcError(error) => {
            assert_eq!(error.code, "permission");
            assert_eq!(error.request_id.as_deref(), Some("gate"));
        }
        other => panic!("expected permission error, got {other:?}"),
    }

    // 2. Grant video scope while screen sharing is off. Opening the phone's
    //    screen viewer is the passive permission request: the host starts the
    //    share flow (the system portal prompt on Linux) and answers the offer
    //    instead of rejecting it with capture_denied.
    server.state.set_scopes(
        &phone.device_id,
        &[
            "text".into(),
            "pointer".into(),
            "audio".into(),
            "video".into(),
        ],
    );
    assert!(!server.video.status().enabled);
    send_lane(&mut phone.ws, &mut phone.tx, &make_offer(offer_sdp.clone())).await;
    let mut answer_sdp = String::new();
    let answer_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < answer_deadline {
        match recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(500)).await {
            Some(ControlMessage::RtcAnswer(answer)) => {
                answer_sdp = answer.sdp;
                break;
            }
            Some(_) => {}
            None => {}
        }
    }
    assert!(
        !answer_sdp.is_empty(),
        "the passive share request should answer the offer"
    );
    assert!(
        server.video.status().enabled,
        "the phone offer should turn screen sharing on"
    );

    // 3. Sharing is on, but an offer with an application m-line is rejected.
    let bad = format!("{offer_sdp}m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:9\r\n");
    send_lane(&mut phone.ws, &mut phone.tx, &make_offer(bad)).await;
    let bad_error = loop {
        match recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(2)).await {
            Some(ControlMessage::RtcError(error)) => break error,
            Some(_) => continue,
            None => panic!("expected bad_offer"),
        }
    };
    assert_eq!(bad_error.code, "bad_offer");

    // 4. Oversized SDP is rejected.
    let huge = format!("{offer_sdp}{}", "x".repeat(40 * 1024));
    send_lane(&mut phone.ws, &mut phone.tx, &make_offer(huge)).await;
    let huge_error = loop {
        match recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(2)).await {
            Some(ControlMessage::RtcError(error)) => break error,
            Some(_) => continue,
            None => panic!("expected bad_offer for oversized SDP"),
        }
    };
    assert_eq!(huge_error.code, "bad_offer");

    // 5. Phone closing the viewer cancels an active session.
    let (mut browser, good_offer) = BrowserOffer::new().await;
    send_lane(&mut phone.ws, &mut phone.tx, &make_offer(good_offer)).await;
    let mut answer_sdp = String::new();
    for _ in 0..5 {
        if let Some(ControlMessage::RtcAnswer(answer)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_secs(2)).await
        {
            answer_sdp = answer.sdp;
            break;
        }
    }
    assert!(
        !answer_sdp.is_empty(),
        "offer with valid video should be answered"
    );
    browser.accept_answer(&answer_sdp);
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcStop(palmpad_core::RtcStop {
            request_id: Some("gate".into()),
            reason: None,
        }),
    )
    .await;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let status = server.state.rtc_config_json();
        if status["active"] == serde_json::json!(false) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("rtc_stop should end the active session");
}

#[tokio::test]
async fn rtc_ice_new_checking_times_out_and_releases_video() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let mut phone = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&phone.device_id, &["text".into(), "video".into()])
        .unwrap();
    server
        .state
        .set_rtc_connect_timeout(Duration::from_millis(120));
    server
        .state
        .set_video_grace_periods(Duration::from_millis(80), Duration::from_millis(80));
    server.video.set_enabled(true);

    // Offer a video session but never pump ICE on the browser side: the host
    // stays in New/Checking and must time out on the connect deadline.
    let (_browser, offer_sdp) = BrowserOffer::new().await;
    send_lane(
        &mut phone.ws,
        &mut phone.tx,
        &ControlMessage::RtcOffer(RtcOffer {
            request_id: Some("ice-timeout".into()),
            sdp: offer_sdp,
            options: None,
        }),
    )
    .await;
    let mut answered = false;
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && !answered {
        if let Some(message) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(500)).await
        {
            if matches!(message, ControlMessage::RtcAnswer(_)) {
                answered = true;
            }
        }
    }
    assert!(answered, "host should answer the offer before timing out");
    assert!(server.state.video_active());

    let supervisor = tokio::spawn(palmpad_server::video_idle::run(server.state.clone()));
    let mut stop_reason = None;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        if let Some(ControlMessage::RtcStop(stop)) =
            recv_lane_timeout(&mut phone.ws, &mut phone.rx, Duration::from_millis(300)).await
        {
            stop_reason = stop.reason;
            break;
        }
    }
    assert_eq!(stop_reason.as_deref(), Some("ice_timeout"));
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && server.video.status().enabled {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !server.video.status().enabled,
        "idle supervisor should stop capture after the timed-out session"
    );
    assert!(!server.state.video_active());
    supervisor.abort();
}
