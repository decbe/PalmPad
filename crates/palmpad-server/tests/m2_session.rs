//! End-to-end M2 session: a resumable chunked file upload verified with BLAKE3
//! and scope enforcement over the encrypted control lane.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, Config, ControlMessage,
    FileAccept, FileAck, FileCancel, FileChunk, FileComplete, FileOffer, FileResult, FileStatus,
    Hello, Key, KeyAction, KeyEvent, Modifiers, MouseAction, MouseEvent, TextResult, TextStatus,
    PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::{
    AppControl, AppEntry, AppError, FocusFingerprint, InputBackend, InputError, TextMode,
};
use palmpad_server::pairing::{AutoApprover, PairingApprover};
use palmpad_server::{
    app, AppState, MemoryDeviceStore, RecordingTextSink, ShortcutBinding, ShortcutMods,
};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
struct MockInput {
    keys: Mutex<Vec<String>>,
    pointer_moves: Mutex<u32>,
    scrolls: Mutex<Vec<(i16, i16)>>,
}

impl InputBackend for MockInput {
    fn inject_text(&self, _: &str, _: TextMode) -> Result<(), InputError> {
        Ok(())
    }
    fn inject_key(&self, key: &str, _: u8) -> Result<(), InputError> {
        self.keys.lock().unwrap().push(key.to_owned());
        Ok(())
    }
    fn mouse_move(&self, _: i16, _: i16) -> Result<(), InputError> {
        *self.pointer_moves.lock().unwrap() += 1;
        Ok(())
    }
    fn mouse_button(&self, _: u8, _: bool) -> Result<(), InputError> {
        Ok(())
    }
    fn scroll(&self, delta: i16) -> Result<(), InputError> {
        self.scrolls.lock().unwrap().push((delta, 0));
        Ok(())
    }
    fn scroll_horizontal(&self, delta: i16) -> Result<(), InputError> {
        self.scrolls.lock().unwrap().push((0, delta));
        Ok(())
    }
    fn clipboard_get_text(&self) -> Result<String, InputError> {
        Err(InputError::Unsupported)
    }
    fn clipboard_set_text(&self, _: &str) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        Err(InputError::Unsupported)
    }
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    input: Arc<MockInput>,
    text: Arc<RecordingTextSink>,
    downloads: std::path::PathBuf,
    audit: std::path::PathBuf,
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-m2-{tag}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let input = Arc::new(MockInput::default());
    let downloads = temp_dir("downloads");
    let audit = temp_dir("audit").join("audit.jsonl");
    let approver: Arc<dyn PairingApprover> = Arc::new(AutoApprover);
    let text = Arc::new(RecordingTextSink::new());
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        input.clone(),
        text.clone(),
        approver,
    );
    state.configure_downloads(&downloads).unwrap();
    state.configure_audit(&audit).unwrap();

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
        input,
        text,
        downloads,
        audit,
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
            device_name: Some("M2 Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into(), "files".into(), "clipboard".into()],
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
    send_plain(
        ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let challenge = match recv_plain(ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    send_plain(
        ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let hash = handshake.handshake_hash().unwrap();
    LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap()
}

async fn ik_pair(
    ws: &mut Ws,
    keys: &StaticKeypair,
    server_public: &[u8],
) -> (LaneCipher, LaneCipher) {
    let mut handshake = Handshake::initiator_ik(keys, server_public).unwrap();
    send_plain(
        ws,
        &ControlMessage::Auth(Auth {
            message: handshake.write(&[]).unwrap(),
        }),
    )
    .await;
    let challenge = match recv_plain(ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    let hash = handshake.handshake_hash().unwrap();
    LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap()
}

async fn open_session(ws: &mut Ws, _tx: &mut LaneCipher, rx: &mut LaneCipher) -> String {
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
    device_id
}

async fn pair(server: &TestServer, keys: &StaticKeypair) -> (Ws, LaneCipher, LaneCipher, String) {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let (mut tx, mut rx) = xx_pair(&mut ws, keys).await;
    let device_id = open_session(&mut ws, &mut tx, &mut rx).await;
    (ws, tx, rx, device_id)
}

#[tokio::test]
async fn file_upload_is_chunked_and_verified() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;

    // Two chunks then complete; the server hashes and moves the file.
    let body = b"phone to pc payload".to_vec();
    let hash = blake3::hash(&body).to_hex().to_string();
    let id = "file-1";
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileOffer(FileOffer {
            id: id.into(),
            name: "report.txt".into(),
            size: body.len() as u64,
            mime: Some("text/plain".into()),
            hash: Some(hash.clone()),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileAccept(FileAccept { offset, .. }) => assert_eq!(offset, 0),
        other => panic!("expected file accept, got {other:?}"),
    }

    let split = 5;
    for (offset, data) in [
        (0usize, body[..split].to_vec()),
        (split, body[split..].to_vec()),
    ] {
        send_lane(
            &mut ws,
            &mut tx,
            &ControlMessage::FileChunk(FileChunk {
                id: id.into(),
                offset: offset as u64,
                data,
            }),
        )
        .await;
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::FileAck(FileAck { offset, .. }) => {
                assert!(offset > 0);
            }
            other => panic!("expected file ack, got {other:?}"),
        }
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileComplete(FileComplete {
            id: id.into(),
            hash: hash.clone(),
        }),
    )
    .await;
    let path = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileResult(FileResult {
            status: FileStatus::Done,
            path: Some(path),
            ..
        }) => path,
        other => panic!("expected completed file, got {other:?}"),
    };
    assert_eq!(std::fs::read(&path).unwrap(), body);
    assert!(std::path::Path::new(&path).starts_with(&server.downloads));
    let _ = std::fs::remove_dir_all(&server.downloads);
}

#[tokio::test]
async fn upload_resumes_after_reconnect() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    let body = b"0123456789abcdef".to_vec();
    let hash = blake3::hash(&body).to_hex().to_string();
    let id = "resume-1";
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileOffer(FileOffer {
            id: id.into(),
            name: "resume.bin".into(),
            size: body.len() as u64,
            mime: None,
            hash: Some(hash.clone()),
        }),
    )
    .await;
    assert!(matches!(
        recv_lane(&mut ws, &mut rx).await,
        ControlMessage::FileAccept(FileAccept { offset: 0, .. })
    ));
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileChunk(FileChunk {
            id: id.into(),
            offset: 0,
            data: body[..6].to_vec(),
        }),
    )
    .await;
    assert!(matches!(
        recv_lane(&mut ws, &mut rx).await,
        ControlMessage::FileAck(FileAck { offset: 6, .. })
    ));
    drop(ws);

    // Reconnect with IK (the token is burned) and continue the same file.
    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut ws, Some(device_id)).await;
    let (mut tx, mut rx) = ik_pair(&mut ws, &keys, server.state.identity.public_key()).await;
    open_session(&mut ws, &mut tx, &mut rx).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileOffer(FileOffer {
            id: "resume-2".into(),
            name: "resume.bin".into(),
            size: body.len() as u64,
            mime: None,
            hash: Some(hash.clone()),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileAccept(FileAccept { offset, .. }) => assert_eq!(offset, 6),
        other => panic!("expected resume offset, got {other:?}"),
    }
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileChunk(FileChunk {
            id: "resume-2".into(),
            offset: 6,
            data: body[6..].to_vec(),
        }),
    )
    .await;
    assert!(matches!(
        recv_lane(&mut ws, &mut rx).await,
        ControlMessage::FileAck(FileAck { offset: 16, .. })
    ));
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileComplete(FileComplete {
            id: "resume-2".into(),
            hash,
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::FileResult(FileResult {
            status: FileStatus::Done,
            path: Some(path),
            ..
        }) => assert_eq!(std::fs::read(path).unwrap(), body),
        other => panic!("expected completed file, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&server.downloads);
}

fn key(name: &str) -> ControlMessage {
    ControlMessage::Key(KeyEvent {
        key: match name {
            "a" => Key::A,
            "b" => Key::B,
            "c" => Key::C,
            other => panic!("unexpected key {other}"),
        },
        mods: Modifiers {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
        },
        action: KeyAction::Press,
    })
}

async fn wait_keys(server: &TestServer, expected: &[&str]) {
    for _ in 0..200 {
        if server.input.keys.lock().unwrap().len() >= expected.len() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        server.input.keys.lock().unwrap().clone(),
        expected
            .iter()
            .map(|key| (*key).to_owned())
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn wheel_carries_both_axes() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Mouse(MouseEvent {
            action: MouseAction::Wheel,
            dx: 0,
            dy: 0,
            button: None,
            delta: 2,
            hdelta: -3,
        }),
    )
    .await;
    // A ping round-trip orders the assertion after the wheel was handled.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Ping(palmpad_core::Ping { t: 7 }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Pong(pong) => assert_eq!(pong.t, 7),
        other => panic!("expected pong, got {other:?}"),
    }
    assert_eq!(*server.input.scrolls.lock().unwrap(), vec![(2, 0), (0, -3)]);

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn multiple_devices_control_concurrently_and_takeover_is_audited() {
    let server = start().await;
    let keys_a = StaticKeypair::generate().unwrap();
    let keys_b = StaticKeypair::generate().unwrap();

    let (mut ws_a, mut tx_a, _rx_a, _) = pair(&server, &keys_a).await;
    // The first token is burned; rotate to pair a second device.
    let (mut ws_b, mut tx_b, mut rx_b, _) = pair(&server, &keys_b).await;

    // Both paired devices can inject input without a takeover.
    send_lane(&mut ws_a, &mut tx_a, &key("a")).await;
    wait_keys(&server, &["a"]).await;
    send_lane(&mut ws_b, &mut tx_b, &key("b")).await;
    wait_keys(&server, &["a", "b"]).await;
    send_lane(&mut ws_a, &mut tx_a, &key("c")).await;
    wait_keys(&server, &["a", "b", "c"]).await;

    // Explicit takeover is still acknowledged and audited, but does not
    // exclude the other device afterwards.
    send_lane(
        &mut ws_b,
        &mut tx_b,
        &ControlMessage::Config(Config {
            key: "control".into(),
            value: serde_json::json!("take"),
        }),
    )
    .await;
    match recv_lane(&mut ws_b, &mut rx_b).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "control");
            assert_eq!(config.value, "taken");
        }
        other => panic!("expected takeover ack, got {other:?}"),
    }
    send_lane(&mut ws_b, &mut tx_b, &key("b")).await;
    wait_keys(&server, &["a", "b", "c", "b"]).await;

    // Dropping the latest sender's socket releases the owner label through
    // the session guard; the remaining device keeps controlling.
    drop(ws_b);
    let mut released = false;
    for _ in 0..100 {
        if server.state.control_owner().is_none() {
            released = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        released,
        "owner label must be released when the latest sender disconnects"
    );
    send_lane(&mut ws_a, &mut tx_a, &key("a")).await;
    wait_keys(&server, &["a", "b", "c", "b", "a"]).await;

    let log = std::fs::read_to_string(&server.audit).unwrap();
    let events: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let names: Vec<&str> = events
        .iter()
        .filter_map(|event| event["event"].as_str())
        .collect();
    assert!(names.contains(&"pair"));
    assert!(names.contains(&"control_taken"));
    assert!(!names.contains(&"denied"));
    assert!(names.contains(&"session_error") || names.contains(&"pair"));
    assert_eq!(
        events
            .iter()
            .filter(|event| event["event"] == "pair")
            .count(),
        2
    );

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

/// A phone that pairs while the desktop holds the control lease must learn that
/// on connect: otherwise its input is silently dropped with no hint on screen.
#[tokio::test]
async fn a_new_session_while_desktop_controls_receives_owner_desktop_first() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();

    // Reclaim control before the phone pairs, as the desktop UI does.
    server.state.reclaim_control_for_desktop();
    assert_eq!(
        server.state.control_config_json()["owner"],
        serde_json::json!("desktop")
    );

    // Pair manually so we inspect the very first control config the session
    // receives (the shared `pair` helper already consumes it).
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    hello(&mut ws, None).await;
    let (mut tx, mut rx) = xx_pair(&mut ws, &keys).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "auto_send"),
        other => panic!("expected config, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "control");
            assert_eq!(config.value["owner"], serde_json::json!("desktop"));
            assert_eq!(config.value["label"], serde_json::json!("桌面端"));
        }
        other => panic!("expected initial control config, got {other:?}"),
    }
    // 让 tx 被使用，避免未使用告警
    let _ = &mut tx;

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn a_reconnect_survives_the_previous_sockets_close() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, _tx, _rx, device_id) = pair(&server, &keys).await;

    // Open the replacement session before the old socket is closed, then close
    // the old one: the new session must keep its push channel.
    let (mut new_ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut new_ws, Some(device_id.clone())).await;
    let (mut new_tx, mut new_rx) =
        ik_pair(&mut new_ws, &keys, server.state.identity.public_key()).await;
    assert_eq!(
        open_session(&mut new_ws, &mut new_tx, &mut new_rx).await,
        device_id
    );

    let _ = ws.close(None).await;
    drop(ws);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    assert!(server.state.push_to_device(
        &device_id,
        ControlMessage::Pong(palmpad_core::Pong { t: 7 })
    ));
    match tokio::time::timeout(
        std::time::Duration::from_secs(2),
        recv_lane(&mut new_ws, &mut new_rx),
    )
    .await
    {
        Ok(ControlMessage::Pong(pong)) => assert_eq!(pong.t, 7),
        other => panic!("new session was dropped: {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn revoking_a_device_drops_its_open_session() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, _rx, device_id) = pair(&server, &keys).await;

    assert!(server.state.revoke_device(&device_id));
    send_lane(&mut ws, &mut tx, &key("a")).await;

    match ws.next().await {
        None | Some(Ok(Message::Close(_))) | Some(Err(_)) => {}
        Some(Ok(other)) => panic!("expected close after revoke, got {other:?}"),
    }
    assert!(server.input.keys.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn scope_edits_apply_on_the_next_connection() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (ws, _tx, _rx, device_id) = pair(&server, &keys).await;
    assert!(server
        .state
        .set_scopes(&device_id, &["pointer".into()])
        .is_some());
    drop(ws);

    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut ws, Some(device_id.clone())).await;
    let (mut tx, mut rx) = ik_pair(&mut ws, &keys, server.state.identity.public_key()).await;
    assert_eq!(open_session(&mut ws, &mut tx, &mut rx).await, device_id);

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCommit(palmpad_core::TextCommit {
            id: "after-scope-edit".into(),
            text: "should not insert".into(),
            auto_send: true,
            attachments: vec![],
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(result) => {
            assert_eq!(result.status, TextStatus::Failed, "{result:?}");
        }
        other => panic!("expected text result, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::FileOffer(FileOffer {
            id: "denied-offer".into(),
            name: "denied.txt".into(),
            size: 1,
            mime: None,
            hash: None,
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn scope_edits_apply_without_reconnect() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, id) = pair(&server, &keys).await;

    // The device page can remove a scope while the phone is connected.
    server.state.set_scopes(&id, &["pointer".into()]).unwrap();
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCommit(palmpad_core::TextCommit {
            id: "live-scope-denied".into(),
            text: "should not insert".into(),
            auto_send: true,
            attachments: vec![],
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(result) => {
            assert_eq!(result.status, TextStatus::Failed, "{result:?}");
            assert_eq!(result.detail.as_deref(), Some("permission"));
        }
        other => panic!("expected failed text result, got {other:?}"),
    }

    // Granting it back must take effect on the next frame, without a reconnect.
    server
        .state
        .set_scopes(&id, &["text".into(), "pointer".into()])
        .unwrap();
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCommit(palmpad_core::TextCommit {
            id: "live-scope-granted".into(),
            text: "inserted".into(),
            auto_send: true,
            attachments: vec![],
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::TextResult(result) => {
            assert_eq!(result.status, TextStatus::Inserted, "{result:?}");
        }
        other => panic!("expected inserted text result, got {other:?}"),
    }
}

/// `file_ack` and `file_cancel` refer to a transfer by a client-chosen id, so
/// they carry the same `files` requirement as `file_offer`; without the scope
/// the server must not even look the id up.
#[tokio::test]
async fn acks_and_cancels_need_the_files_scope() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (ws, _tx, _rx, device_id) = pair(&server, &keys).await;
    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();
    drop(ws);

    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    hello(&mut ws, Some(device_id.clone())).await;
    let (mut tx, mut rx) = ik_pair(&mut ws, &keys, server.state.identity.public_key()).await;
    assert_eq!(open_session(&mut ws, &mut tx, &mut rx).await, device_id);

    for message in [
        ControlMessage::FileAck(FileAck {
            id: "no-such-transfer".into(),
            offset: 0,
        }),
        ControlMessage::FileCancel(FileCancel {
            id: "no-such-transfer".into(),
        }),
    ] {
        send_lane(&mut ws, &mut tx, &message).await;
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::Error(error) => assert_eq!(error.code, "permission", "{error:?}"),
            other => panic!("expected permission error, got {other:?}"),
        }
    }

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

/// Both devices hold the `files` scope, but a transfer id is not a capability:
/// only the device that created it may write chunks, complete or cancel it.
#[tokio::test]
async fn a_second_device_cannot_steer_a_transfer_it_does_not_own() {
    let server = start().await;
    let owner_keys = StaticKeypair::generate().unwrap();
    let (mut owner_ws, mut owner_tx, mut owner_rx, _) = pair(&server, &owner_keys).await;
    let other_keys = StaticKeypair::generate().unwrap();
    let (mut other_ws, mut other_tx, mut other_rx, _) = pair(&server, &other_keys).await;

    let body = b"owned by the first device".to_vec();
    let hash = blake3::hash(&body).to_hex().to_string();
    let id = "guessed-transfer-id";
    send_lane(
        &mut owner_ws,
        &mut owner_tx,
        &ControlMessage::FileOffer(FileOffer {
            id: id.into(),
            name: "owned.txt".into(),
            size: body.len() as u64,
            mime: Some("text/plain".into()),
            hash: Some(hash.clone()),
        }),
    )
    .await;
    match recv_lane(&mut owner_ws, &mut owner_rx).await {
        ControlMessage::FileAccept(FileAccept { offset, .. }) => assert_eq!(offset, 0),
        other => panic!("expected file accept, got {other:?}"),
    }

    // The second device knows the id and tries to write, finish and delete.
    send_lane(
        &mut other_ws,
        &mut other_tx,
        &ControlMessage::FileChunk(FileChunk {
            id: id.into(),
            offset: 0,
            data: body.clone(),
        }),
    )
    .await;
    match recv_lane(&mut other_ws, &mut other_rx).await {
        ControlMessage::FileResult(result) => {
            assert_eq!(result.status, FileStatus::Failed, "{result:?}");
            assert!(
                result.detail.unwrap().contains("another device"),
                "the rejection should name the ownership check"
            );
        }
        other => panic!("expected a failed file result, got {other:?}"),
    }
    send_lane(
        &mut other_ws,
        &mut other_tx,
        &ControlMessage::FileComplete(FileComplete {
            id: id.into(),
            hash: hash.clone(),
        }),
    )
    .await;
    match recv_lane(&mut other_ws, &mut other_rx).await {
        ControlMessage::FileResult(result) => {
            assert_eq!(result.status, FileStatus::Failed, "{result:?}");
        }
        other => panic!("expected a failed file result, got {other:?}"),
    }
    // A cancel has no reply frame; the transfer must survive it (checked below).
    send_lane(
        &mut other_ws,
        &mut other_tx,
        &ControlMessage::FileCancel(FileCancel { id: id.into() }),
    )
    .await;

    // The owner still finishes normally, and the rejected chunk left no bytes.
    send_lane(
        &mut owner_ws,
        &mut owner_tx,
        &ControlMessage::FileChunk(FileChunk {
            id: id.into(),
            offset: 0,
            data: body.clone(),
        }),
    )
    .await;
    match recv_lane(&mut owner_ws, &mut owner_rx).await {
        ControlMessage::FileAck(FileAck { offset, .. }) => {
            assert_eq!(offset, body.len() as u64)
        }
        other => panic!("expected file ack, got {other:?}"),
    }
    send_lane(
        &mut owner_ws,
        &mut owner_tx,
        &ControlMessage::FileComplete(FileComplete {
            id: id.into(),
            hash: hash.clone(),
        }),
    )
    .await;
    let path = match recv_lane(&mut owner_ws, &mut owner_rx).await {
        ControlMessage::FileResult(FileResult {
            status: FileStatus::Done,
            path: Some(path),
            ..
        }) => path,
        other => panic!("expected completed file, got {other:?}"),
    };
    assert_eq!(std::fs::read(&path).unwrap(), body);

    let audit = std::fs::read_to_string(&server.audit).unwrap();
    assert!(
        audit.contains("not the transfer owner"),
        "ownership rejections must be audited: {audit}"
    );
    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

struct FakeApps;

impl AppControl for FakeApps {
    fn discover(&self) -> Vec<AppEntry> {
        vec![
            AppEntry {
                id: "editor".into(),
                name: "Editor".into(),
                icon: None,
            },
            AppEntry {
                id: "browser".into(),
                name: "Browser".into(),
                icon: None,
            },
        ]
    }

    fn activate(&self, id: &str) -> Result<(), AppError> {
        if id == "editor" {
            Ok(())
        } else {
            Err(AppError::NotFound(id.to_owned()))
        }
    }
}

#[tokio::test]
async fn app_shortcuts_follow_the_pc_selection() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, _) = pair(&server, &keys).await;
    server
        .state
        .configure_apps(palmpad_server::AppRegistry::new(
            Arc::new(FakeApps),
            &["editor".into()],
        ));

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Config(Config {
            key: "apps".into(),
            value: serde_json::json!("on"),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AppList(list) => {
            assert_eq!(list.apps.len(), 1);
            assert_eq!(list.apps[0].id, "editor");
            assert_eq!(list.apps[0].name, "Editor");
        }
        other => panic!("expected app list, got {other:?}"),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AppActivate(palmpad_core::AppActivate {
            id: "editor".into(),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "app");
            assert_eq!(config.value["id"], "editor");
            assert_eq!(config.value["status"], "launched");
        }
        other => panic!("expected app result, got {other:?}"),
    }

    // An unselected id is rejected by the registry, not launched.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::AppActivate(palmpad_core::AppActivate {
            id: "browser".into(),
        }),
    )
    .await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "app");
            assert_eq!(config.value["id"], "browser");
            assert!(
                config.value["status"]
                    .as_str()
                    .unwrap()
                    .contains("not registered"),
                "{:?}",
                config.value
            );
        }
        other => panic!("expected app result, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

/// Upload one small file through the real chunked path and return its saved
/// absolute path, exactly as the phone receives it in `file_result`.
async fn upload_file(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
    id: &str,
    name: &str,
    body: &[u8],
) -> String {
    let hash = blake3::hash(body).to_hex().to_string();
    send_lane(
        ws,
        tx,
        &ControlMessage::FileOffer(FileOffer {
            id: id.into(),
            name: name.into(),
            size: body.len() as u64,
            mime: Some("application/octet-stream".into()),
            hash: Some(hash.clone()),
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::FileAccept(FileAccept { offset, .. }) => assert_eq!(offset, 0),
        other => panic!("expected file accept, got {other:?}"),
    }
    send_lane(
        ws,
        tx,
        &ControlMessage::FileChunk(FileChunk {
            id: id.into(),
            offset: 0,
            data: body.to_vec(),
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::FileAck(FileAck { offset, .. }) => assert_eq!(offset, body.len() as u64),
        other => panic!("expected file ack, got {other:?}"),
    }
    send_lane(
        ws,
        tx,
        &ControlMessage::FileComplete(FileComplete {
            id: id.into(),
            hash,
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::FileResult(FileResult {
            status: FileStatus::Done,
            path: Some(path),
            ..
        }) => path,
        other => panic!("expected completed file, got {other:?}"),
    }
}

async fn attachment_config(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
) -> serde_json::Value {
    send_lane(
        ws,
        tx,
        &ControlMessage::Config(Config {
            key: "attachments".into(),
            value: serde_json::json!("on"),
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "attachments");
            config.value
        }
        other => panic!("expected attachments config, got {other:?}"),
    }
}

async fn commit(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
    id: &str,
    text: &str,
    attachments: Vec<String>,
) -> TextResult {
    send_lane(
        ws,
        tx,
        &ControlMessage::TextCommit(palmpad_core::TextCommit {
            id: id.into(),
            text: text.into(),
            auto_send: false,
            attachments,
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::TextResult(result) => result,
        other => panic!("expected text result, got {other:?}"),
    }
}

#[tokio::test]
async fn attachment_config_reports_limits_and_permission_reasons() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    let value = attachment_config(&mut ws, &mut tx, &mut rx).await;
    assert_eq!(value["available"], serde_json::json!(true));
    assert_eq!(value["max_files"], serde_json::json!(3));
    assert_eq!(value["max_bytes"], serde_json::json!(1024u64 * 1024 * 1024));
    assert!(value["detail"].is_null());

    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();
    let value = attachment_config(&mut ws, &mut tx, &mut rx).await;
    assert_eq!(value["available"], serde_json::json!(false));
    assert_eq!(value["detail"], serde_json::json!("电脑未授予文件权限"));

    server
        .state
        .set_scopes(&device_id, &["files".into()])
        .unwrap();
    let value = attachment_config(&mut ws, &mut tx, &mut rx).await;
    assert_eq!(value["available"], serde_json::json!(false));
    assert_eq!(value["detail"], serde_json::json!("电脑未授予文本权限"));

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn commit_inserts_the_typed_text_and_uploaded_absolute_paths() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    let path = upload_file(&mut ws, &mut tx, &mut rx, "a1", "photo.png", b"png-bytes").await;
    assert!(
        std::path::Path::new(&path).is_absolute(),
        "the phone inserts this path verbatim: {path}"
    );

    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "attach-1",
        "看看这个",
        vec![path.clone()],
    )
    .await;
    assert_eq!(result.status, TextStatus::Inserted, "{result:?}");
    assert_eq!(
        server.text.commits(),
        vec![format!("看看这个\n{path}")],
        "the typed text comes first, then one absolute path per line"
    );

    // Media without text is valid: the composed message is just the path.
    let empty_text = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "attach-2",
        "",
        vec![path.clone()],
    )
    .await;
    assert_eq!(empty_text.status, TextStatus::Inserted, "{empty_text:?}");
    assert_eq!(server.text.commits().last(), Some(&path));

    // Paths are client input: outside the transfer root, relative, and more
    // than the advertised count are refused without inserting anything.
    for (id, attachments) in [
        ("bad-outside", vec!["/etc/passwd".to_owned()]),
        ("bad-relative", vec!["Downloads/PalmPad/a.png".to_owned()]),
        (
            "bad-count",
            vec![path.clone(), path.clone(), path.clone(), path.clone()],
        ),
    ] {
        let result = commit(&mut ws, &mut tx, &mut rx, id, "nope", attachments).await;
        assert_eq!(result.status, TextStatus::Failed, "{id}: {result:?}");
        assert!(
            result.detail.as_deref().unwrap_or("").contains("附件"),
            "{id}: {result:?}"
        );
    }
    assert_eq!(
        server.text.commits().len(),
        2,
        "rejected attachments must not reach the sink"
    );

    // Revoking the files scope is re-read on the next frame.
    server
        .state
        .set_scopes(&device_id, &["text".into()])
        .unwrap();
    let denied = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "attach-denied",
        "nope",
        vec![path.clone()],
    )
    .await;
    assert_eq!(denied.status, TextStatus::Failed, "{denied:?}");
    assert!(denied.detail.unwrap().contains("文件权限"));

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}

#[tokio::test]
async fn shortcut_config_returns_the_pc_list_without_extra_scopes() {
    let server = start().await;
    let keys = StaticKeypair::generate().unwrap();
    let (mut ws, mut tx, mut rx, device_id) = pair(&server, &keys).await;

    // Reading the shortcut list carries only labels/keys and needs no scope.
    server.state.set_scopes(&device_id, &[]).unwrap();
    let ask = |key: &str| {
        ControlMessage::Config(Config {
            key: key.into(),
            value: serde_json::json!("on"),
        })
    };
    send_lane(&mut ws, &mut tx, &ask("shortcuts")).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "shortcuts");
            assert_eq!(config.value, serde_json::json!({ "shortcuts": [] }));
        }
        other => panic!("expected shortcuts config, got {other:?}"),
    }

    let mut settings = server.state.settings();
    settings.shortcuts = vec![ShortcutBinding {
        id: "orca".into(),
        label: Some("Orca 语音".into()),
        key: "e".into(),
        mods: ShortcutMods {
            ctrl: true,
            alt: false,
            shift: false,
            meta: false,
        },
    }];
    server.state.configure_settings(settings);
    send_lane(&mut ws, &mut tx, &ask("shortcuts")).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "shortcuts");
            let item = &config.value["shortcuts"][0];
            assert_eq!(item["id"], "orca");
            assert_eq!(item["label"], "Orca 语音");
            assert_eq!(item["key"], "e");
            assert_eq!(
                item["mods"],
                serde_json::json!({
                    "ctrl": true,
                    "alt": false,
                    "shift": false,
                    "meta": false,
                })
            );
        }
        other => panic!("expected shortcuts config, got {other:?}"),
    }

    // Clearing the PC list still sends the explicit empty array.
    let mut settings = server.state.settings();
    settings.shortcuts.clear();
    server.state.configure_settings(settings);
    send_lane(&mut ws, &mut tx, &ask("shortcuts")).await;
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "shortcuts");
            assert_eq!(config.value, serde_json::json!({ "shortcuts": [] }));
        }
        other => panic!("expected shortcuts config, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&server.downloads);
    let _ = std::fs::remove_dir_all(server.audit.parent().unwrap());
}
