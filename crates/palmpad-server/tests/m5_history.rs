//! Host-side send history: a commit is attributed to the foreground app, stored
//! with its text and served back only to devices that still hold the `text`
//! scope.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, Config, ControlMessage, Hello,
    HistoryList, TextCommit, TextResult, TextStatus, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::{FocusFingerprint, ForegroundApp, InputBackend, InputError, TextMode};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{
    app, AppState, HistoryStore, MemoryDeviceStore, MemoryHistoryStore, RecordingTextSink, Settings,
};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Reports a fixed foreground app and records injected text.
struct MockInput {
    foreground: Mutex<Option<ForegroundApp>>,
    text: Mutex<Vec<String>>,
}

impl MockInput {
    fn new(app: ForegroundApp) -> Self {
        Self {
            foreground: Mutex::new(Some(app)),
            text: Mutex::new(Vec::new()),
        }
    }
}

impl InputBackend for MockInput {
    fn inject_text(&self, text: &str, _: TextMode) -> Result<(), InputError> {
        self.text.lock().unwrap().push(text.to_owned());
        Ok(())
    }
    fn inject_key(&self, _: &str, _: u8) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_move(&self, _: i16, _: i16) -> Result<(), InputError> {
        Ok(())
    }
    fn mouse_button(&self, _: u8, _: bool) -> Result<(), InputError> {
        Ok(())
    }
    fn scroll(&self, _: i16) -> Result<(), InputError> {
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
    fn foreground(&self) -> Option<ForegroundApp> {
        self.foreground.lock().unwrap().clone()
    }
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    history: Arc<MemoryHistoryStore>,
}

async fn start(limit: i64) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let input = Arc::new(MockInput::new(ForegroundApp {
        app: "kitty".into(),
        title: Some("~ — kitty".into()),
    }));
    let history = Arc::new(MemoryHistoryStore::new(limit));
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        input,
        Arc::new(RecordingTextSink::new()),
        Arc::new(AutoApprover),
    );
    // Settings own the live retention limit; `configure_history` copies it.
    state.configure_settings(Settings {
        history_limit: limit,
        ..Settings::default()
    });
    state.configure_history(history.clone() as Arc<dyn HistoryStore>);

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
        history,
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

/// Pair with XX and return the open device id.
async fn connect(server: &TestServer) -> (Ws, LaneCipher, LaneCipher, String) {
    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Test Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(hello) => assert_eq!(hello.protocol, PROTOCOL_VERSION),
        other => panic!("expected server hello, got {other:?}"),
    }

    let keys = StaticKeypair::generate().unwrap();
    let mut handshake = Handshake::initiator_xx(&keys).unwrap();
    let m1 = handshake.write(&[]).unwrap();
    send_plain(&mut ws, &ControlMessage::Auth(Auth { message: m1 })).await;
    let challenge = match recv_plain(&mut ws).await {
        ControlMessage::AuthChallenge(AuthChallenge { message }) => message,
        other => panic!("expected auth challenge, got {other:?}"),
    };
    handshake.read(&challenge).unwrap();
    let m3 = handshake.write(&[]).unwrap();
    send_plain(&mut ws, &ControlMessage::Auth(Auth { message: m3 })).await;
    let hash = handshake.handshake_hash().unwrap();
    let (tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();

    let device_id = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(ok) => ok.device_id,
        other => panic!("expected auth ok, got {other:?}"),
    };
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "auto_send"),
        other => panic!("expected config, got {other:?}"),
    }
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "control"),
        other => panic!("expected initial control config, got {other:?}"),
    }
    (ws, tx, rx, device_id)
}

async fn commit(ws: &mut Ws, tx: &mut LaneCipher, rx: &mut LaneCipher, text: &str) -> TextResult {
    send_lane(
        ws,
        tx,
        &ControlMessage::TextCommit(TextCommit {
            id: "commit-1".into(),
            text: text.into(),
            auto_send: true,
            attachments: vec![],
        }),
    )
    .await;
    match recv_lane(ws, rx).await {
        ControlMessage::TextResult(result) => result,
        other => panic!("expected text result, got {other:?}"),
    }
}

async fn request_history(ws: &mut Ws, tx: &mut LaneCipher, rx: &mut LaneCipher) -> ControlMessage {
    send_lane(
        ws,
        tx,
        &ControlMessage::Config(Config {
            key: "history".into(),
            value: serde_json::json!({ "limit": 40 }),
        }),
    )
    .await;
    recv_lane(ws, rx).await
}

#[tokio::test]
async fn commit_is_attributed_to_the_foreground_app() {
    let server = start(200).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server).await;

    let result = commit(&mut ws, &mut tx, &mut rx, "你好，电脑").await;
    assert_eq!(result.status, TextStatus::Inserted);
    assert_eq!(result.app.as_deref(), Some("kitty"));
    assert!(result.entry_id.is_some());
    assert!(result.at.unwrap_or(0) > 0);

    match request_history(&mut ws, &mut tx, &mut rx).await {
        ControlMessage::HistoryList(HistoryList { entries }) => {
            assert_eq!(entries.len(), 1);
            let entry = &entries[0];
            assert_eq!(entry.text, "你好，电脑");
            assert_eq!(entry.app, "kitty");
            assert_eq!(entry.title.as_deref(), Some("~ — kitty"));
            assert_eq!(entry.device.as_deref(), Some("Test Phone"));
            assert_eq!(entry.id, result.entry_id.unwrap());
        }
        other => panic!("expected history list, got {other:?}"),
    }
}

#[tokio::test]
async fn history_requires_the_text_scope() {
    let server = start(200).await;
    let (mut ws, mut tx, mut rx, device_id) = connect(&server).await;
    commit(&mut ws, &mut tx, &mut rx, "secret").await;

    // A device that lost the text scope must not read the stored text back.
    server.state.set_scopes(&device_id, &[]).unwrap();
    match request_history(&mut ws, &mut tx, &mut rx).await {
        ControlMessage::Error(error) => assert_eq!(error.code, "permission"),
        other => panic!("expected permission error, got {other:?}"),
    }
    assert_eq!(server.history.list(10).len(), 1);
}

#[tokio::test]
async fn limit_zero_sends_text_but_stores_nothing() {
    let server = start(0).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server).await;

    let result = commit(&mut ws, &mut tx, &mut rx, "no trace").await;
    assert_eq!(result.status, TextStatus::Inserted);
    assert!(result.entry_id.is_none());
    assert!(server.history.list(10).is_empty());

    match request_history(&mut ws, &mut tx, &mut rx).await {
        ControlMessage::HistoryList(HistoryList { entries }) => assert!(entries.is_empty()),
        other => panic!("expected empty history list, got {other:?}"),
    }
}
