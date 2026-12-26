//! M4 migration at the session level: the settings file the importer writes is
//! the one the server reads, and its `send_mode` actually reaches the phone.
//!
//! The CLI-driven file tests live in `palmpad-cli/tests/migrate_cli.rs`, where
//! Cargo provides the binary path; this file checks the server half.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::{FocusFingerprint, InputBackend, InputError, TextMode};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink, SendMode, Settings};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct NoopInput;

impl InputBackend for NoopInput {
    fn inject_text(&self, _: &str, _: TextMode) -> Result<(), InputError> {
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
        Ok(())
    }
    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        Err(InputError::Unsupported)
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "palmpad-m4-{name}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start(settings: Settings) -> (String, Arc<AppState>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(NoopInput),
        Arc::new(RecordingTextSink::new()),
        Arc::new(AutoApprover),
    );
    state.configure_settings(settings);
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app(server_state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (format!("ws://{addr}/ws/control"), state)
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

async fn recv_lane(ws: &mut Ws, rx: &mut LaneCipher) -> ControlMessage {
    match ws.next().await.unwrap().unwrap() {
        Message::Binary(bytes) => decode_control(&rx.open(&bytes).unwrap()).unwrap(),
        other => panic!("expected binary frame, got {other:?}"),
    }
}

/// Pair over XX and return the first lane message after AuthOk — the config
/// frame that carries the phone's send mode.
async fn pair_and_read_config(url: &str, state: &Arc<AppState>) -> serde_json::Value {
    let keys = StaticKeypair::generate().unwrap();
    let pairing = state.rotate_pairing_token();
    let (mut ws, _) = connect_async(format!("{url}?token={}", pairing.token))
        .await
        .unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Migrated Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(_) => {}
        other => panic!("expected hello, got {other:?}"),
    }
    let mut handshake = Handshake::initiator_xx(&keys).unwrap();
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
    let (_tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::InitiatorToResponder).unwrap();
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::AuthOk(_) => {}
        other => panic!("expected auth ok, got {other:?}"),
    }
    let auto_send = match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => {
            assert_eq!(config.key, "auto_send");
            config.value
        }
        other => panic!("expected config, got {other:?}"),
    };
    match recv_lane(&mut ws, &mut rx).await {
        ControlMessage::Config(config) => assert_eq!(config.key, "control"),
        other => panic!("expected initial control config, got {other:?}"),
    }
    auto_send
}

#[test]
fn the_server_loads_the_imported_settings() {
    // Library-level companion to the CLI test: whatever wrote the files, the
    // server reads the same values and clamps them the same way.
    let dir = temp_dir("server-load");
    std::fs::write(
        dir.join("settings.json"),
        r#"{"insert_mode":"type","send_mode":"manual","max_records":3,
            "show_quick_bar":true,"quick_actions":[{"keys":"ctrl+z"}]}"#,
    )
    .unwrap();
    let settings = Settings::load(&dir.join("settings.json"));
    assert_eq!(settings.insert_mode, palmpad_server::InsertMode::Type);
    assert_eq!(settings.send_mode, SendMode::Manual);
    assert_eq!(settings.max_records, 5, "3 is below the legacy minimum");
    assert_eq!(settings.quick_actions.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_imported_manual_send_mode_reaches_the_phone() {
    let dir = temp_dir("manual");
    std::fs::write(
        dir.join("settings.json"),
        r#"{"insert_mode":"paste","send_mode":"manual"}"#,
    )
    .unwrap();
    let settings = Settings::load(&dir.join("settings.json"));
    let (url, state) = start(settings).await;

    let auto_send = pair_and_read_config(&url, &state).await;
    assert_eq!(auto_send, serde_json::json!(false));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_default_send_mode_is_auto() {
    let (url, state) = start(Settings::default()).await;
    let auto_send = pair_and_read_config(&url, &state).await;
    assert_eq!(auto_send, serde_json::json!(true));
}

#[tokio::test]
async fn a_migrated_config_directory_drives_a_live_session() {
    // The full path a user takes: legacy files in, `read_legacy` +
    // `write_imported`, server reads them, phone sees the result.
    let legacy = temp_dir("legacy");
    std::fs::write(
        legacy.join("dictionary.json"),
        r#"[{"id":"d1","name":"泥号","matchType":"literal","pattern":"泥号","replacement":"你好","enabled":true}]"#,
    )
    .unwrap();
    std::fs::write(
        legacy.join("commands.json"),
        r#"[{"id":"c1","name":"保存","matchType":"exact","matchPattern":"保存","actionType":"key","actionParams":"ctrl+s","enabled":true}]"#,
    )
    .unwrap();
    std::fs::write(
        legacy.join("settings.json"),
        r#"{"text_input_mode":"direct","mobile_send_mode":"manual","mobile_max_records":20}"#,
    )
    .unwrap();

    let imported = palmpad_server::read_legacy(&legacy);
    let target = temp_dir("target");
    palmpad_server::write_imported(&imported, &target, false).unwrap();

    let pipeline = palmpad_server::commands::load_from_dir(&target);
    assert_eq!(pipeline.apply_dictionary("泥号"), "你好");
    assert_eq!(pipeline.command_len(), 1);

    let settings = Settings::load(&target.join("settings.json"));
    assert_eq!(settings.insert_mode, palmpad_server::InsertMode::Direct);
    assert_eq!(settings.send_mode, SendMode::Manual);
    assert_eq!(settings.max_records, 20);

    let (url, state) = start(settings).await;
    assert_eq!(
        pair_and_read_config(&url, &state).await,
        serde_json::json!(false),
        "an imported manual preference must reach the phone"
    );

    let _ = std::fs::remove_dir_all(&legacy);
    let _ = std::fs::remove_dir_all(&target);
}
