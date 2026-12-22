//! End-to-end M1 session: optional QR token -> Noise XX -> 6-digit SAS
//! approval -> encrypted control lane -> idempotent text commit. Then
//! reconnect with IK.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    TextCommit, TextPreview, TextResult, TextStatus, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::UnsupportedBackend;
use palmpad_server::pairing::PairingApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
struct CapturingApprover {
    seen: Mutex<Vec<String>>,
}

impl PairingApprover for CapturingApprover {
    fn approve(&self, sas: &str, _device_name: &str) -> bool {
        self.seen.lock().unwrap().push(sas.to_owned());
        true
    }
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    sink: Arc<RecordingTextSink>,
    approver: Arc<CapturingApprover>,
}

async fn start() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sink = Arc::new(RecordingTextSink::new());
    let approver = Arc::new(CapturingApprover::default());
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(UnsupportedBackend),
        sink.clone(),
        approver.clone(),
    );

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
        url: format!("ws://{addr}/ws/control"),
        state,
        sink,
        approver,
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

async fn hello(ws: &mut Ws, device_id: Option<String>) {
    send_plain(
        ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id,
            device_name: Some("Test Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into()],
        }),
    )
    .await;
    match recv_plain(ws).await {
        ControlMessage::Hello(server) => assert_eq!(server.protocol, PROTOCOL_VERSION),
        other => panic!("expected server hello, got {other:?}"),
    }
}

async fn xx_pair(ws: &mut Ws, keys: &StaticKeypair) -> (LaneCipher, LaneCipher) {
    let mut handshake = Handshake::initiator_xx(keys).unwrap();

    let m1 = handshake.write(&[]).unwrap();
    send_plain(ws, &ControlMessage::Auth(Auth { message: m1 })).await;

    let challenge = match recv_plain(ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    assert!(
        !handshake.is_finished(),
        "XX needs the initiator's third message"
    );

    let m3 = handshake.write(&[]).unwrap();
    send_plain(ws, &ControlMessage::Auth(Auth { message: m3 })).await;
    assert!(handshake.is_finished());

    let hash = handshake.handshake_hash().unwrap();
    LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap()
}

async fn ik_pair(
    ws: &mut Ws,
    keys: &StaticKeypair,
    server_public: &[u8],
) -> (LaneCipher, LaneCipher) {
    let mut handshake = Handshake::initiator_ik(keys, server_public).unwrap();
    let m1 = handshake.write(&[]).unwrap();
    send_plain(ws, &ControlMessage::Auth(Auth { message: m1 })).await;

    let challenge = match recv_plain(ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    assert!(handshake.is_finished());

    let hash = handshake.handshake_hash().unwrap();
    LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap()
}

async fn open_session(ws: &mut Ws, tx: &mut LaneCipher, rx: &mut LaneCipher) -> String {
    let device_id = match recv_lane(ws, rx).await {
        ControlMessage::AuthOk(ok) => ok.device_id,
        other => panic!("expected auth ok, got {other:?}"),
    };
    match recv_lane(ws, rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "auto_send"),
        other => panic!("expected config, got {other:?}"),
    }
    match recv_lane(ws, rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "control"),
        other => panic!("expected initial control config, got {other:?}"),
    }
    send_lane(ws, tx, &ControlMessage::Ping(palmpad_core::Ping { t: 42 })).await;
    match recv_lane(ws, rx).await {
        ControlMessage::Pong(pong) => assert_eq!(pong.t, 42),
        other => panic!("expected pong, got {other:?}"),
    }
    device_id
}

#[tokio::test]
async fn first_pairing_then_text_commit_is_idempotent() {
    let server = start().await;
    let pairing = server.state.rotate_pairing_token();

    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;

    let client_keys = StaticKeypair::generate().unwrap();
    let (mut tx, mut rx) = xx_pair(&mut ws, &client_keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;

    let seen = server.approver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "approver must see exactly one SAS");
    assert_eq!(seen[0].len(), 6);
    assert!(seen[0].chars().all(|c| c.is_ascii_digit()));

    let commit = TextCommit {
        id: "commit-1".into(),
        text: "你好，电脑".into(),
        auto_send: true,
        attachments: vec![],
    };
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextPreview(TextPreview {
            id: "commit-1".into(),
            text: "你好".into(),
        }),
    )
    .await;
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCommit(commit.clone()),
    )
    .await;

    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(TextResult { id, status, .. }) => {
            assert_eq!(id, "commit-1");
            assert_eq!(status, TextStatus::Inserted);
        }
        other => panic!("expected text result, got {other:?}"),
    }
    assert_eq!(server.sink.commits(), vec!["你好，电脑"]);
    assert_eq!(server.sink.previews().len(), 1);
    assert_eq!(server.state.devices.all().len(), 1);

    // A retry with the same id must return the remembered result and must not
    // insert a second time.
    send_lane(&mut ws, &mut tx, &ControlMessage::TextCommit(commit)).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(TextResult { status, .. }) => {
            assert_eq!(status, TextStatus::Inserted);
        }
        other => panic!("expected cached text result, got {other:?}"),
    }
    assert_eq!(server.sink.commits(), vec!["你好，电脑"]);
    assert_eq!(device_id.len(), 16);
}

#[tokio::test]
async fn first_pairing_without_token_uses_sas_approval() {
    let server = start().await;

    // A native app only knows the address: no QR, no token. The SAS approval
    // on the PC must still gate the device.
    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut ws, None).await;

    let client_keys = StaticKeypair::generate().unwrap();
    let (mut tx, mut rx) = xx_pair(&mut ws, &client_keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;

    let seen = server.approver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "approver must see exactly one SAS");
    assert_eq!(seen[0].len(), 6);
    assert!(seen[0].chars().all(|c| c.is_ascii_digit()));
    assert_eq!(server.state.devices.all().len(), 1);
    assert_eq!(device_id.len(), 16);
}

#[tokio::test]
async fn paired_device_reconnects_with_ik() {
    let server = start().await;
    let pairing = server.state.rotate_pairing_token();
    let client_keys = StaticKeypair::generate().unwrap();

    // First pairing (XX + SAS).
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let (mut tx, mut rx) = xx_pair(&mut ws, &client_keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;
    ws.close(None).await.unwrap();

    // The token is burned, and the device record now knows the client key.
    assert!(!server.state.check_pairing_token(&pairing.token));

    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, Some(device_id.clone())).await;
    let (mut tx, mut rx) = ik_pair(&mut ws, &client_keys, server.state.identity.public_key()).await;
    assert_eq!(open_session(&mut ws, &mut tx, &mut rx).await, device_id);

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCommit(TextCommit {
            id: "commit-2".into(),
            text: "reconnect works".into(),
            auto_send: false,
            attachments: vec![],
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(result) => assert_eq!(result.status, TextStatus::Inserted),
        other => panic!("expected text result, got {other:?}"),
    }
    assert_eq!(server.sink.commits(), vec!["reconnect works"]);
    assert_eq!(
        server.approver.seen.lock().unwrap().len(),
        1,
        "IK must not re-prompt"
    );
}

#[tokio::test]
async fn unknown_device_and_bad_token_are_rejected() {
    let server = start().await;
    async fn assert_error_close(ws: &mut Ws, code: &str) {
        match ws.next().await {
            Some(Ok(Message::Binary(bytes))) => {
                let decoded = decode_control(&bytes).expect("control message");
                match decoded {
                    ControlMessage::Error(error) => assert_eq!(error.code, code),
                    other => panic!("expected error {code}, got {other:?}"),
                }
            }
            other => panic!("expected error {code}, got {other:?}"),
        }
        match ws.next().await {
            None => {}
            Some(Ok(Message::Close(_))) => {}
            Some(other) => panic!("expected close, got {other:?}"),
        }
    }

    // Wrong token for a first pairing.
    let (mut ws, _) = connect_async(format!("{}?token=nope", server.url))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    assert_error_close(&mut ws, "invalid_token").await;

    // A device id the server has never seen.
    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut ws, Some("deadbeefdeadbeef".into())).await;
    assert_error_close(&mut ws, "unknown_device").await;
}

struct RejectApprover;

impl PairingApprover for RejectApprover {
    fn approve(&self, _sas: &str, _device_name: &str) -> bool {
        false
    }
}

#[tokio::test]
async fn rejected_pairing_reports_the_code() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(UnsupportedBackend),
        Arc::new(RecordingTextSink::new()),
        Arc::new(RejectApprover),
    );
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let (mut ws, _) = connect_async(format!("ws://{addr}/ws/control"))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let keys = StaticKeypair::generate().unwrap();
    let (_tx, mut rx) = xx_pair(&mut ws, &keys).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "pairing_rejected"),
        other => panic!("expected pairing_rejected, got {other:?}"),
    }
}

#[tokio::test]
async fn aborted_first_pairing_keeps_the_token_until_auth_ok() {
    let server = start().await;
    let pairing = server.state.rotate_pairing_token();
    let client_keys = StaticKeypair::generate().unwrap();

    // Start XX, receive the server's challenge, then drop before the third
    // auth message: no approval and no AuthOk, so the token must stay valid.
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let mut handshake = Handshake::initiator_xx(&client_keys).unwrap();
    let m1 = handshake.write(&[]).unwrap();
    send_plain(&mut ws, &ControlMessage::Auth(Auth { message: m1 })).await;
    match recv_plain(&mut ws).await {
        ControlMessage::AuthChallenge(_) => {}
        other => panic!("expected auth challenge, got {other:?}"),
    }
    drop(ws);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        server.state.check_pairing_token(&pairing.token),
        "dropping before AuthOk must not burn the token"
    );

    // Retry the same QR token and complete pairing.
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let (mut tx, mut rx) = xx_pair(&mut ws, &client_keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;
    assert_eq!(device_id.len(), 16);
    assert!(
        !server.state.check_pairing_token(&pairing.token),
        "the token is burned only after AuthOk was delivered"
    );

    // Once burned, the same token is rejected on a fresh connection.
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    match ws.next().await.unwrap().unwrap() {
        Message::Binary(bytes) => match decode_control(&bytes).unwrap() {
            ControlMessage::Error(error) => assert_eq!(error.code, "invalid_token"),
            other => panic!("expected invalid_token, got {other:?}"),
        },
        other => panic!("expected error frame, got {other:?}"),
    }
}

#[tokio::test]
async fn first_pairing_reuses_a_device_with_the_same_static_key() {
    let server = start().await;
    let client_keys = StaticKeypair::generate().unwrap();
    let existing = palmpad_server::devices::Device::new("Old Name", client_keys.public.clone());
    let existing_id = existing.id.clone();
    server.state.devices.insert(existing);
    let pairing = server.state.rotate_pairing_token();

    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let (mut tx, mut rx) = xx_pair(&mut ws, &client_keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;

    assert_eq!(device_id, existing_id);
    assert_eq!(server.state.devices.all().len(), 1);
    assert!(!server.state.check_pairing_token(&pairing.token));
}
