//! Audio lane: a control-lane `audio_start` yields a one-time ticket that
//! upgrades `/ws/media`, and the server streams Opus frames (kind 0x10).
//!
//! Runs against the synthetic tone so it needs no capture device. When the
//! `audio` feature is off, the lane must refuse with a clear message instead of
//! sending silence.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, AudioCodec, AudioStart, Auth, AuthChallenge, ClientRole,
    ControlMessage, Hello, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_media::{AudioFormat, SyntheticAudioFactory};
use palmpad_protocol::{MediaFrame, KIND_AUDIO_OPUS, KIND_PCM_S16LE};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct TestServer {
    control_url: String,
    state: Arc<AppState>,
}

async fn start() -> TestServer {
    start_with(Arc::new(SyntheticAudioFactory)).await
}

async fn start_with(factory: Arc<dyn palmpad_media::AudioSourceFactory>) -> TestServer {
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
    state.configure_audio(factory);
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(listener, app(server_state)).await.unwrap();
    });
    TestServer {
        control_url: format!("ws://{addr}/ws/control"),
        state,
    }
}

impl TestServer {
    fn media_url(&self, ticket: &str) -> String {
        format!(
            "{}?ticket={ticket}",
            self.control_url.replace("/ws/control", "/ws/media")
        )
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

async fn pair(server: &TestServer, keys: &StaticKeypair) -> (Ws, LaneCipher, LaneCipher, Vec<u8>) {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.control_url, pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Audio Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["audio".into()],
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
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(_) => {}
        other => panic!("expected config, got {other:?}"),
    }
    (ws, tx, rx, hash)
}

async fn next_media(ws: &mut Ws, rx: &mut LaneCipher) -> MediaFrame {
    let message = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out waiting for a media frame")
        .expect("media socket closed")
        .expect("media socket error");
    match message {
        Message::Binary(bytes) => MediaFrame::decode(&rx.open(&bytes).unwrap()).unwrap(),
        other => panic!("expected a binary media frame, got {other:?}"),
    }
}

async fn request_ticket(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
) -> palmpad_core::AudioTicket {
    send_lane(
        ws,
        tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 48_000,
            codec: None,
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::AudioTicket(ticket) => ticket,
        other => panic!("expected an audio ticket, got {other:?}"),
    }
}

/// Drain frames until the server closes the media socket. Returns false on
/// timeout so a regression fails instead of hanging.
async fn media_closed_within(ws: &mut Ws, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        match tokio::time::timeout(remaining, ws.next()).await {
            Err(_) => return false,
            Ok(None) => return true,
            Ok(Some(Ok(Message::Close(_)))) => return true,
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_))) => return true,
        }
    }
}

/// Open a second control session for the same device with IK.
async fn reconnect_ik(
    server: &TestServer,
    keys: &StaticKeypair,
    device_id: &str,
) -> (Ws, LaneCipher, LaneCipher, Vec<u8>) {
    let (mut ws, _) = connect_async(server.control_url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: Some(device_id.to_owned()),
            device_name: Some("Audio Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["audio".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(_) => {}
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_ik(keys, server.state.identity.public_key()).unwrap();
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
    let hash = handshake.handshake_hash().unwrap();
    let (tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(_) => {}
        other => panic!("expected config, got {other:?}"),
    }
    (ws, tx, rx, hash)
}

/// Read the replaced session's lane until the superseded error appears.
async fn saw_superseded(ws: &mut Ws, rx: &mut LaneCipher) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        match tokio::time::timeout(remaining, ws.next()).await {
            Ok(Some(Ok(Message::Binary(bytes)))) => {
                if let Ok(ControlMessage::Error(error)) =
                    decode_control(&rx.open(&bytes).unwrap_or_default())
                {
                    if error.code == "superseded" {
                        return true;
                    }
                }
            }
            Ok(Some(Ok(_))) => continue,
            _ => return false,
        }
    }
}

#[tokio::test]
async fn audio_start_returns_a_ticket_and_metadata() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 48_000,
            codec: None,
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AudioTicket(ticket) => {
            assert!(ticket.ticket.len() > 10);
            assert_eq!(ticket.sample_rate, 48_000);
            assert_eq!(ticket.channels, 1);
            assert_eq!(ticket.frame_ms, 20);
            assert_eq!(ticket.bitrate, 48_000);
            assert_eq!(ticket.codec, AudioCodec::Opus);
            assert!(ticket.expires_ms > 0);

            let url = server.media_url(&ticket.ticket);
            let (mut media, _) = connect_async(url).await.unwrap();
            let (_, mut media_rx) =
                LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
            // Without the audio feature the lane explains itself; with it, a
            // stream of Opus frames follows.
            let first = tokio::time::timeout(Duration::from_secs(5), media.next())
                .await
                .expect("timed out")
                .expect("closed")
                .expect("error");
            match first {
                Message::Text(text) => {
                    if cfg!(feature = "audio") {
                        panic!("audio feature must stream frames, got: {text}");
                    }
                    assert!(text.contains("audio encoder"), "{text}");
                }
                Message::Binary(bytes) => {
                    if !cfg!(feature = "audio") {
                        panic!("a build without the audio feature must not send frames");
                    }
                    let frame = MediaFrame::decode(&media_rx.open(&bytes).unwrap()).unwrap();
                    assert_eq!(frame.kind, KIND_AUDIO_OPUS);
                    assert!(frame.seq >= 1);
                    assert!(!frame.payload.is_empty());
                    let second = next_media(&mut media, &mut media_rx).await;
                    assert_eq!(second.kind, KIND_AUDIO_OPUS);
                    assert!(second.seq > frame.seq);
                    assert_eq!(second.stream, 1);
                }
                other => panic!("unexpected first media frame: {other:?}"),
            }
        }
        other => panic!("expected an audio ticket, got {other:?}"),
    }
}

/// The mini program asks for PCM and expects 960 mono i16 samples per 20 ms.
#[cfg(feature = "audio")]
#[tokio::test]
async fn pcm_ticket_streams_1920_byte_frames() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 48_000,
            codec: Some(AudioCodec::PcmS16Le),
        }),
    )
    .await;
    let ticket = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AudioTicket(ticket) => ticket,
        other => panic!("expected an audio ticket, got {other:?}"),
    };
    assert_eq!(ticket.codec, AudioCodec::PcmS16Le);

    let (mut media, _) = connect_async(server.media_url(&ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
    let mut non_zero = false;
    for _ in 0..8 {
        let frame = next_media(&mut media, &mut media_rx).await;
        assert_eq!(frame.kind, KIND_PCM_S16LE);
        assert_eq!(frame.stream, 1);
        assert_eq!(frame.payload.len(), 960 * 2);
        if frame.payload.iter().any(|byte| *byte != 0) {
            non_zero = true;
        }
    }
    assert!(non_zero, "the synthetic PCM source sent only silence");
}

/// The lane must deliver 20 ms frames at 20 ms intervals. Sleeping *after*
/// the read/encode/send work made each frame cost its work plus 20 ms, so the
/// stream ran ~9% slow and the phone underran every few hundred milliseconds.
#[cfg(feature = "audio")]
#[tokio::test]
async fn a_second_audio_ticket_supersedes_the_first_stream() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    let first = request_ticket(&mut ws, &mut tx, &mut rx).await;
    let (mut media1, _) = connect_async(server.media_url(&first.ticket))
        .await
        .unwrap();
    let (_, mut media1_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
    let frame = next_media(&mut media1, &mut media1_rx).await;
    assert_eq!(frame.kind, KIND_AUDIO_OPUS);

    // A second ticket for the same session bumps the audio epoch and must
    // retire the first stream.
    let second = request_ticket(&mut ws, &mut tx, &mut rx).await;
    let (mut media2, _) = connect_async(server.media_url(&second.ticket))
        .await
        .unwrap();
    let (_, mut media2_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
    let frame = next_media(&mut media2, &mut media2_rx).await;
    assert_eq!(frame.kind, KIND_AUDIO_OPUS);

    assert!(
        media_closed_within(&mut media1, Duration::from_secs(3)).await,
        "the superseded media socket must close"
    );
    let frame = next_media(&mut media2, &mut media2_rx).await;
    assert_eq!(frame.kind, KIND_AUDIO_OPUS);
}

/// Closing the control lane removes the session and its media lease.
#[cfg(feature = "audio")]
#[tokio::test]
async fn closing_the_control_session_stops_audio() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    let ticket = request_ticket(&mut ws, &mut tx, &mut rx).await;
    let (mut media, _) = connect_async(server.media_url(&ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
    let frame = next_media(&mut media, &mut media_rx).await;
    assert_eq!(frame.kind, KIND_AUDIO_OPUS);

    let _ = ws.close(None).await;
    drop(ws);
    assert!(
        media_closed_within(&mut media, Duration::from_secs(3)).await,
        "media must stop when the control session goes away"
    );
}

/// A reconnect supersedes the old control session, rejects its ticket and
/// tells the replaced page why it lost the lane.
#[tokio::test]
async fn a_reconnect_supersedes_the_old_session_and_its_ticket() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut old_ws, mut old_tx, mut old_rx, _hash) = pair(&server, &keys).await;
    let device_id = server.state.devices.all()[0].id.clone();
    let stale = request_ticket(&mut old_ws, &mut old_tx, &mut old_rx).await;

    let (mut new_ws, mut new_tx, mut new_rx, new_hash) =
        reconnect_ik(&server, &keys, &device_id).await;

    assert!(
        saw_superseded(&mut old_ws, &mut old_rx).await,
        "the replaced session must learn it was superseded"
    );

    // The old ticket was minted for the replaced session and must not open a
    // media stream after the reconnect.
    let (mut stale_media, _) = connect_async(server.media_url(&stale.ticket))
        .await
        .unwrap();
    let rejected = tokio::time::timeout(Duration::from_secs(5), stale_media.next())
        .await
        .expect("timed out")
        .expect("closed")
        .expect("error");
    match rejected {
        Message::Text(text) => assert!(text.contains("invalid"), "{text}"),
        other => panic!("expected a ticket rejection, got {other:?}"),
    }

    // The current session can still mint a fresh ticket.
    let ticket = request_ticket(&mut new_ws, &mut new_tx, &mut new_rx).await;
    let (mut media, _) = connect_async(server.media_url(&ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&new_hash, b"media", Direction::InitiatorToResponder).unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(5), media.next())
        .await
        .expect("timed out")
        .expect("closed")
        .expect("error");
    match frame {
        Message::Binary(bytes) => {
            let frame = MediaFrame::decode(&media_rx.open(&bytes).unwrap()).unwrap();
            assert_eq!(frame.kind, KIND_AUDIO_OPUS);
        }
        Message::Text(text) => {
            // Without the audio feature the current session is still allowed
            // to open the lane; it only lacks the encoder.
            assert!(text.contains("audio encoder"), "{text}");
        }
        other => panic!("unexpected media frame: {other:?}"),
    }
}

/// The lane must deliver 20 ms frames at 20 ms intervals. Sleeping *after*
/// the read/encode/send work made each frame cost its work plus 20 ms, so the
/// stream ran ~9% slow and the phone underran every few hundred milliseconds.
#[cfg(feature = "audio")]
#[tokio::test]
async fn the_audio_lane_keeps_real_time_pace() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 48_000,
            codec: None,
        }),
    )
    .await;
    let ticket = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AudioTicket(ticket) => ticket,
        other => panic!("expected an audio ticket, got {other:?}"),
    };
    let (mut media, _) = connect_async(server.media_url(&ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();

    // Ignore the first frame: it covers ticket/setup latency.
    let _ = next_media(&mut media, &mut media_rx).await;
    let started = tokio::time::Instant::now();
    for _ in 0..40 {
        let frame = next_media(&mut media, &mut media_rx).await;
        assert_eq!(frame.kind, KIND_AUDIO_OPUS);
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(600),
        "40 frames arrived too fast ({elapsed:?}); pacing is broken"
    );
    assert!(
        elapsed <= Duration::from_millis(1150),
        "40 frames took {elapsed:?}; the lane is slower than real time"
    );
}

#[tokio::test]
async fn audio_requires_the_scope() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, _tx, _rx, _hash) = pair(&server, &keys).await;
    let device_id = server.state.devices.all()[0].id.clone();
    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();

    // Scope edits apply on the next connection.
    let _ = ws.close(None).await;
    drop(ws);
    let (mut ws, _) = connect_async(server.control_url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: Some(device_id),
            device_name: Some("Audio Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["audio".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(_) => {}
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_ik(&keys, server.state.identity.public_key()).unwrap();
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
    let hash = handshake.handshake_hash().unwrap();
    let (mut tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(_) => {}
        other => panic!("expected config, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 32_000,
            codec: None,
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error, got {other:?}"),
    }
}

#[test]
fn synthetic_format_is_voice() {
    assert_eq!(AudioFormat::VOICE.samples_per_frame(), 960);
}

/// End-to-end check against the host's real sink. Run it with a tone on the
/// default output:
///
/// `pw-play --target @DEFAULT_AUDIO_SINK@ tone.wav &`
/// `cargo test -p palmpad-server --features audio --test m3_audio -- --ignored`
#[cfg(all(feature = "audio", target_os = "linux"))]
#[tokio::test]
#[ignore = "needs a live PipeWire/PulseAudio session with audio playing on the default sink"]
async fn live_system_audio_reaches_the_media_lane() {
    let server = start_with(palmpad_media::platform_audio()).await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, hash) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AudioStart(AudioStart {
            sample_rate: 48_000,
            channels: 1,
            frame_ms: 20,
            bitrate: 48_000,
            codec: None,
        }),
    )
    .await;
    let ticket = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AudioTicket(ticket) => ticket,
        other => panic!("expected an audio ticket, got {other:?}"),
    };

    let (mut media, _) = connect_async(server.media_url(&ticket.ticket))
        .await
        .unwrap();
    let (_, mut media_rx) =
        LaneCipher::for_peer(&hash, b"media", Direction::InitiatorToResponder).unwrap();
    let mut decoder = palmpad_media::OpusDecoder::new(AudioFormat::VOICE).unwrap();
    let mut peak = 0i32;
    let mut frames = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline && peak <= 200 {
        let frame = next_media(&mut media, &mut media_rx).await;
        assert_eq!(frame.kind, KIND_AUDIO_OPUS);
        let mut samples = vec![0i16; 960 * 3];
        let decoded = decoder.decode(&frame.payload, &mut samples).unwrap();
        for sample in &samples[..decoded] {
            peak = peak.max(i32::from(*sample).abs());
        }
        frames += 1;
    }
    assert!(frames > 0, "the media lane sent no audio frames");
    assert!(
        peak > 200,
        "decoded {frames} frames but they were silent; is audio playing on the default sink?"
    );
}
