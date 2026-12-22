//! Dictionary + command pipeline over a real session: the phone sends raw text,
//! the PC rewrites it with the dictionary, matches a locally configured command,
//! and runs the action instead of typing.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    TextCommit, TextResult, TextStatus, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::{FocusFingerprint, InputBackend, InputError, TextMode};
use palmpad_server::commands::{CommandPipeline, CommandRunner, CommandTextSink};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
struct MockInput {
    keys: Mutex<Vec<String>>,
    texts: Mutex<Vec<String>>,
}

impl InputBackend for MockInput {
    fn inject_text(&self, text: &str, _: TextMode) -> Result<(), InputError> {
        self.texts.lock().unwrap().push(text.to_owned());
        Ok(())
    }
    fn inject_key(&self, key: &str, modifiers: u8) -> Result<(), InputError> {
        self.keys.lock().unwrap().push(format!("{key}:{modifiers}"));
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
        Ok(())
    }
    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        Err(InputError::Unsupported)
    }
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    input: Arc<MockInput>,
    recorded: Arc<RecordingTextSink>,
}

async fn start(dictionary: &str, commands: &str) -> TestServer {
    let dir = std::env::temp_dir().join(format!(
        "palmpad-cmd-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("dictionary.json"), dictionary).unwrap();
    std::fs::write(dir.join("commands.json"), commands).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let input = Arc::new(MockInput::default());
    let recorded = Arc::new(RecordingTextSink::new());
    let pipeline = CommandPipeline::new(
        serde_json::from_str(dictionary).unwrap(),
        serde_json::from_str(commands).unwrap(),
    );
    let sink: Arc<dyn palmpad_server::TextSink> = Arc::new(CommandTextSink::new(
        Arc::new(Mutex::new(pipeline)),
        Arc::new(CommandRunner::new(input.clone())),
        recorded.clone(),
    ));
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        input.clone(),
        sink,
        Arc::new(AutoApprover),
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
        input,
        recorded,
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

async fn pair(server: &TestServer) -> (Ws, LaneCipher, LaneCipher) {
    let keys = StaticKeypair::generate().unwrap();
    let (ws, tx, rx, _) = pair_with_keys(server, &keys).await;
    (ws, tx, rx)
}

async fn pair_with_keys(
    server: &TestServer,
    keys: &StaticKeypair,
) -> (Ws, LaneCipher, LaneCipher, String) {
    let pairing = server.state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{}?token={}", server.url, pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Command Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into()],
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
    (ws, tx, rx, device_id)
}

/// Reconnect with the same identity after replacing the scopes; the new scopes
/// apply to this connection.
async fn reconnect_with_scopes(
    server: &TestServer,
    keys: &StaticKeypair,
    device_id: &str,
    scopes: &[&str],
) -> (Ws, LaneCipher, LaneCipher) {
    let scopes: Vec<String> = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    server.state.set_scopes(device_id, &scopes).unwrap();

    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: Some(device_id.to_owned()),
            device_name: Some("Command Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(server) => assert_eq!(server.protocol, PROTOCOL_VERSION),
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
    // auto_send then the initial control state.
    for _ in 0..2 {
        match recv_lane(&mut ws, &mut rx).await {
            ControlMessage::Config(_) => {}
            other => panic!("expected config, got {other:?}"),
        }
    }
    (ws, tx, rx)
}

async fn commit(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
    id: &str,
    text: &str,
) -> TextResult {
    send_lane(
        ws,
        tx,
        &ControlMessage::TextCommit(TextCommit {
            id: id.into(),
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

#[tokio::test]
async fn dictionary_rewrites_then_command_runs() {
    let server = start(
        r#"[{"id":"d1","name":"code","matchType":"literal","pattern":"扣的","replacement":"code","enabled":true}]"#,
        r#"[{"id":"c1","name":"open code","matchType":"exact","matchPattern":"code","actionType":"key","actionParams":"ctrl+o","enabled":true}]"#,
    )
    .await;
    let (mut ws, mut tx, mut rx) = pair(&server).await;

    let result = commit(&mut ws, &mut tx, &mut rx, "cmd-1", "扣的").await;
    assert_eq!(result.status, TextStatus::Command, "{result:?}");
    assert_eq!(server.input.keys.lock().unwrap().clone(), vec!["o:1"]);
    assert!(
        server.recorded.commits().is_empty(),
        "a command must not also type the text"
    );

    // Plain text still reaches the insertion sink, after dictionary rewriting.
    let result = commit(&mut ws, &mut tx, &mut rx, "cmd-2", "写扣的").await;
    assert_eq!(result.status, TextStatus::Inserted);
    assert_eq!(server.recorded.commits(), vec!["写code"]);
}

#[tokio::test]
async fn command_failure_is_reported_not_typed() {
    let server = start(
        "[]",
        r#"[{"id":"c1","name":"broken","matchType":"exact","matchPattern":"go","actionType":"exec","actionParams":"   ","enabled":true}]"#,
    )
    .await;
    let (mut ws, mut tx, mut rx) = pair(&server).await;

    let result = commit(&mut ws, &mut tx, &mut rx, "cmd-3", "go").await;
    assert_eq!(result.status, TextStatus::Failed, "{result:?}");
    assert!(result.detail.unwrap().contains("broken"));
    assert!(server.recorded.commits().is_empty());
}

/// A device that may type but not run commands gets the dictionary rewrite and
/// the text insertion, never the command action (which could press keys or
/// start a process).
#[tokio::test]
async fn commands_need_the_commands_scope() {
    let server = start(
        r#"[{"id":"d1","name":"code","matchType":"literal","pattern":"扣的","replacement":"code","enabled":true}]"#,
        r#"[{"id":"c1","name":"open code","matchType":"exact","matchPattern":"code","actionType":"key","actionParams":"ctrl+o","enabled":true}]"#,
    )
    .await;
    let keys = StaticKeypair::generate().unwrap();
    let (ws, _tx, _rx, device_id) = pair_with_keys(&server, &keys).await;
    drop(ws);

    let (mut ws, mut tx, mut rx) =
        reconnect_with_scopes(&server, &keys, &device_id, &["text"]).await;

    let result = commit(&mut ws, &mut tx, &mut rx, "cmd-scope", "扣的").await;
    assert_eq!(result.status, TextStatus::Inserted, "{result:?}");
    assert!(
        server.input.keys.lock().unwrap().is_empty(),
        "the command action must not run without the commands scope"
    );
    assert_eq!(
        server.recorded.commits(),
        vec!["code"],
        "the dictionary still rewrites the text"
    );
}
