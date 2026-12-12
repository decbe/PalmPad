//! Live text mirroring: binding a concrete accessible field, mirroring
//! previews into it, pausing on focus/caret changes, and finalizing with a
//! clear-then-insert commit.
//!
//! The mock backend owns a single field and applies the same primitive
//! operations the real backends emit (backspace / text at caret), so the
//! live worker's read-back loop is exercised for real.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use palmpad_core::{
    decode_control, encode_control, Auth, AuthChallenge, ClientRole, ControlMessage, Hello,
    TextBind, TextCancel, TextCommit, TextFieldListRequest, TextPreview, TextResult, TextStatus,
    TextSync, TextSyncState, TextTarget, TextTargetStatus, TextTargetValue, PROTOCOL_VERSION,
};
use palmpad_crypto::{Direction, Handshake, LaneCipher, StaticKeypair};
use palmpad_input::{
    FieldAccess, FieldInfo, FieldList, FieldSnapshot, FocusFingerprint, ForegroundApp,
    InputBackend, InputError, InputResult, TextMode,
};
use palmpad_server::pairing::AutoApprover;
use palmpad_server::{app, AppState, MemoryDeviceStore, RecordingTextSink};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use unicode_segmentation::UnicodeSegmentation;

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct FieldState {
    value: String,
    caret: u32,
    focused: bool,
    gone: bool,
    secure: bool,
    readable: bool,
    editable: bool,
    selection: Option<(u32, u32)>,
}

/// One simulated accessible entry plus the primitive injection operations.
struct MockField {
    state: Mutex<FieldState>,
    app: ForegroundApp,
}

impl MockField {
    fn new(value: &str) -> Self {
        Self {
            state: Mutex::new(FieldState {
                value: value.to_owned(),
                caret: value.chars().count() as u32,
                focused: true,
                gone: false,
                secure: false,
                readable: true,
                editable: true,
                selection: None,
            }),
            app: ForegroundApp {
                app: "zenity".into(),
                title: Some("PalmPad test".into()),
            },
        }
    }

    fn value(&self) -> String {
        self.state.lock().unwrap().value.clone()
    }

    fn set_caret(&self, caret: u32) {
        self.state.lock().unwrap().caret = caret;
    }

    fn lose_focus(&self) {
        self.state.lock().unwrap().focused = false;
    }

    /// Simulate the field disappearing (page navigation, dialog closed).
    fn vanish(&self) {
        self.state.lock().unwrap().gone = true;
    }

    /// Simulate the user typing in the target application.
    fn edit(&self, value: &str) {
        let mut state = self.state.lock().unwrap();
        state.value = value.to_owned();
        state.caret = value.chars().count() as u32;
        state.selection = None;
    }

    fn snapshot(&self) -> FieldSnapshot {
        let state = self.state.lock().unwrap();
        FieldSnapshot {
            info: FieldInfo {
                id: "field-1".into(),
                role: "entry".into(),
                label: Some("Message".into()),
                value: if state.secure {
                    None
                } else {
                    Some(state.value.clone())
                },
                secure: state.secure,
                editable: state.editable,
                focused: state.focused,
            },
            app: self.app.clone(),
            readable: state.readable && !state.secure,
            caret: Some(state.caret),
            selection: state.selection,
        }
    }

    fn insert(&self, text: &str) {
        let mut state = self.state.lock().unwrap();
        let caret = (state.caret as usize).min(state.value.chars().count());
        let mut chars: Vec<char> = state.value.chars().collect();
        for (offset, character) in text.chars().enumerate() {
            chars.insert(caret + offset, character);
        }
        state.value = chars.into_iter().collect();
        state.caret = (caret + text.chars().count()) as u32;
        state.selection = None;
    }

    fn backspace(&self) {
        let mut state = self.state.lock().unwrap();
        let mut graphemes: Vec<&str> = state.value.graphemes(true).collect();
        if graphemes.is_empty() {
            return;
        }
        graphemes.pop();
        let value = graphemes.concat();
        state.value = value;
        state.caret = state.value.chars().count() as u32;
        state.selection = None;
    }
}

impl FieldAccess for MockField {
    fn focused(&self) -> InputResult<FieldSnapshot> {
        let snapshot = self.snapshot();
        if !snapshot.info.focused {
            return Err(InputError::Focus("nothing focused".into()));
        }
        if !snapshot.info.editable {
            return Err(InputError::Focus("not an editable field".into()));
        }
        Ok(snapshot)
    }

    fn list(&self) -> InputResult<FieldList> {
        Ok(FieldList {
            app: self.app.clone(),
            fields: vec![self.snapshot().info],
        })
    }

    fn focus(&self, id: &str) -> InputResult<FieldSnapshot> {
        if id != "field-1" {
            return Err(InputError::Focus(format!("unknown field {id}")));
        }
        self.state.lock().unwrap().focused = true;
        self.focused()
    }

    fn read(&self, id: &str) -> InputResult<Option<String>> {
        if id != "field-1" {
            return Err(InputError::Focus(format!("unknown field {id}")));
        }
        Ok(self.snapshot().info.value)
    }

    fn snapshot(&self, id: &str) -> InputResult<FieldSnapshot> {
        if id != "field-1" {
            return Err(InputError::Focus(format!("unknown field {id}")));
        }
        if self.state.lock().unwrap().gone {
            return Err(InputError::Focus("the field is gone".into()));
        }
        Ok(self.snapshot())
    }
}

impl InputBackend for MockField {
    fn inject_text(&self, text: &str, _: TextMode) -> Result<(), InputError> {
        self.insert(text);
        Ok(())
    }
    fn inject_key(&self, key: &str, _: u8) -> Result<(), InputError> {
        if key == "backspace" {
            self.backspace();
        }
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
    fn foreground(&self) -> Option<ForegroundApp> {
        Some(self.app.clone())
    }
    fn field_access(&self) -> Option<&dyn FieldAccess> {
        Some(self)
    }
}

struct TestServer {
    url: String,
    state: Arc<AppState>,
    field: Arc<MockField>,
    sink: Arc<RecordingTextSink>,
}

async fn start(field: MockField) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let field = Arc::new(field);
    let sink = Arc::new(RecordingTextSink::new());
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        field.clone(),
        sink.clone(),
        Arc::new(AutoApprover),
    );
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(listener, app(server_state)).await.unwrap();
    });
    TestServer {
        url: format!("ws://{addr}/ws/control"),
        state,
        field,
        sink,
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

async fn recv_until(
    ws: &mut Ws,
    rx: &mut LaneCipher,
    mut predicate: impl FnMut(&ControlMessage) -> bool,
) -> ControlMessage {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let message = tokio::time::timeout_at(deadline, async {
            match ws.next().await.unwrap().unwrap() {
                Message::Binary(bytes) => decode_control(&rx.open(&bytes).unwrap()).unwrap(),
                other => panic!("expected binary frame, got {other:?}"),
            }
        })
        .await
        .expect("timed out waiting for a control message");
        if predicate(&message) {
            return message;
        }
    }
}

async fn wait_value(field: &MockField, expected: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let value = field.value();
        if value == expected {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "field stayed {value:?}, expected {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn connect(server: &TestServer, scopes: &[&str]) -> (Ws, LaneCipher, LaneCipher, String) {
    let (mut ws, _) = connect_async(server.url.clone()).await.unwrap();
    send_plain(
        &mut ws,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("Test Phone".into()),
            role: ClientRole::Phone,
            capabilities: vec!["text".into(), "text_live_v1".into()],
        }),
    )
    .await;
    match recv_plain(&mut ws).await {
        ControlMessage::Hello(hello) => {
            assert_eq!(hello.protocol, PROTOCOL_VERSION);
            assert!(hello.capabilities.iter().any(|c| c == "text_live_v1"));
        }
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

    let device_id = match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::AuthOk(_))
    })
    .await
    {
        ControlMessage::AuthOk(ok) => ok.device_id,
        _ => unreachable!(),
    };
    recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::Config(_))
    })
    .await;

    let scopes: Vec<String> = scopes.iter().map(|scope| (*scope).to_owned()).collect();
    server.state.set_scopes(&device_id, &scopes).unwrap();
    (ws, tx, rx, device_id)
}

async fn bind(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
    draft: &str,
) -> (String, palmpad_core::TextTargetInfo) {
    send_lane(
        ws,
        tx,
        &ControlMessage::TextBind(TextBind {
            request: "bind-1".into(),
            draft: draft.into(),
            field: None,
        }),
    )
    .await;
    match recv_until(ws, rx, |message| {
        matches!(message, ControlMessage::TextTarget(_))
    })
    .await
    {
        ControlMessage::TextTarget(TextTarget {
            status,
            live_id,
            target,
            detail,
            ..
        }) => {
            assert_eq!(status, TextTargetStatus::Bound, "bind failed: {detail:?}");
            (
                live_id.expect("bound target has a live id"),
                target.expect("bound target has a description"),
            )
        }
        _ => unreachable!(),
    }
}

fn preview(live_id: &str, seq: u32, text: &str, composing: bool) -> ControlMessage {
    ControlMessage::TextPreview(TextPreview {
        id: "draft-1".into(),
        text: text.into(),
        seq,
        live_id: Some(live_id.into()),
        composing,
    })
}

async fn commit(
    ws: &mut Ws,
    tx: &mut LaneCipher,
    rx: &mut LaneCipher,
    id: &str,
    text: &str,
    live_id: Option<&str>,
    force: bool,
) -> TextResult {
    send_lane(
        ws,
        tx,
        &ControlMessage::TextCommit(TextCommit {
            id: id.into(),
            text: text.into(),
            auto_send: false,
            live_id: live_id.map(str::to_owned),
            force,
        }),
    )
    .await;
    match recv_until(ws, rx, |message| {
        matches!(message, ControlMessage::TextResult(_))
    })
    .await
    {
        ControlMessage::TextResult(result) => result,
        _ => unreachable!(),
    }
}

async fn wait_sync(ws: &mut Ws, rx: &mut LaneCipher, state: TextSyncState) -> TextSync {
    match recv_until(ws, rx, |message| {
        matches!(
            message,
            ControlMessage::TextSync(TextSync { state: current, .. }) if *current == state
        )
    })
    .await
    {
        ControlMessage::TextSync(sync) => sync,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn bind_seeds_the_focused_field_and_reports_live() {
    let server = start(MockField::new("你好")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;

    let (live_id, target) = bind(&mut ws, &mut tx, &mut rx, "").await;
    assert!(live_id.starts_with('L'));
    assert!(target.live);
    assert!(target.readable);
    assert!(target.caret_at_end);
    assert_eq!(target.app, "zenity");
    assert_eq!(target.value.as_deref(), Some("你好"));
}

#[tokio::test]
async fn bind_without_the_fields_scope_reports_permission() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text"]).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextBind(TextBind {
            request: "bind-1".into(),
            draft: "".into(),
            field: None,
        }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextTarget(_))
    })
    .await
    {
        ControlMessage::TextTarget(target) => {
            assert_eq!(target.status, TextTargetStatus::Unsupported);
            assert!(target.detail.unwrap_or_default().contains("fields"));
        }
        _ => unreachable!(),
    }

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextFieldList(TextFieldListRequest {
            request: "list-1".into(),
        }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextFieldListResult(_))
    })
    .await
    {
        ControlMessage::TextFieldListResult(list) => {
            assert!(list.detail.unwrap_or_default().contains("fields"));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn password_fields_are_never_bound() {
    let field = MockField::new("secret");
    field.state.lock().unwrap().secure = true;
    let server = start(field).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextBind(TextBind {
            request: "bind-1".into(),
            draft: "".into(),
            field: None,
        }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextTarget(_))
    })
    .await
    {
        ControlMessage::TextTarget(target) => {
            assert_eq!(target.status, TextTargetStatus::Unsupported);
            assert!(target.target.is_none());
            assert!(target.detail.unwrap_or_default().contains("password"));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn previews_mirror_appends_deletes_and_mid_text_corrections() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    for (seq, text) in [(1, "你好"), (2, "你好吗"), (3, "你好"), (4, "你很好")] {
        send_lane(&mut ws, &mut tx, &preview(&live_id, seq, text, false)).await;
        wait_value(&server.field, text).await;
    }
    assert_eq!(server.field.value(), "你很好");
}

#[tokio::test]
async fn grapheme_clusters_are_deleted_as_units() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    let family = "a👨‍👩‍👧‍👦";
    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, family, false)).await;
    wait_value(&server.field, family).await;
    send_lane(&mut ws, &mut tx, &preview(&live_id, 2, "a", false)).await;
    wait_value(&server.field, "a").await;
}

#[tokio::test]
async fn composing_previews_do_not_write_and_stale_sequences_are_ignored() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "nihao", true)).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(server.field.value(), "");

    send_lane(&mut ws, &mut tx, &preview(&live_id, 2, "你好", false)).await;
    wait_value(&server.field, "你好").await;

    // A late or out-of-order preview must not roll the field back.
    send_lane(&mut ws, &mut tx, &preview(&live_id, 2, "旧", false)).await;
    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "更旧", false)).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(server.field.value(), "你好");
}

#[tokio::test]
async fn caret_move_pauses_and_blocks_commit_until_fixed() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "abc", false)).await;
    wait_value(&server.field, "abc").await;

    server.field.set_caret(0);
    send_lane(&mut ws, &mut tx, &preview(&live_id, 2, "abcd", false)).await;
    let sync = wait_sync(&mut ws, &mut rx, TextSyncState::PausedCaret).await;
    assert!(sync.detail.unwrap_or_default().contains("caret"));
    assert_eq!(server.field.value(), "abc");

    // A plain commit must not clear or insert anything while paused.
    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-1",
        "abcd",
        Some(&live_id),
        false,
    )
    .await;
    assert_eq!(result.status, TextStatus::Failed);
    assert!(server.sink.commits().is_empty());
    assert_eq!(server.field.value(), "abc");

    // Force still requires a caret at the end.
    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-2",
        "abcd",
        Some(&live_id),
        true,
    )
    .await;
    assert_eq!(result.status, TextStatus::Failed);
    assert_eq!(server.field.value(), "abc");

    // Once the caret is back at the end, force clears the field and the normal
    // commit inserts exactly once.
    server.field.set_caret(3);
    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-2",
        "abcd",
        Some(&live_id),
        true,
    )
    .await;
    assert_eq!(result.status, TextStatus::Inserted, "{:?}", result.detail);
    assert_eq!(server.field.value(), "");
    assert_eq!(server.sink.commits(), vec!["abcd".to_string()]);
}

#[tokio::test]
async fn commit_clears_the_mirrored_text_then_inserts_once() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, device_id) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "你好，电脑", false)).await;
    wait_value(&server.field, "你好，电脑").await;

    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-1",
        "你好，电脑",
        Some(&live_id),
        false,
    )
    .await;
    assert_eq!(result.status, TextStatus::Inserted);
    assert_eq!(server.field.value(), "");
    assert_eq!(server.sink.commits(), vec!["你好，电脑".to_string()]);

    // Retrying the same commit id returns the cached result and never inserts
    // a second time.
    let again = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-1",
        "你好，电脑",
        Some(&live_id),
        false,
    )
    .await;
    assert_eq!(again.status, TextStatus::Inserted);
    assert_eq!(server.sink.commits(), vec!["你好，电脑".to_string()]);

    // A commit id whose live session is gone is treated as a plain commit only
    // when no session is active; here the session ended with the commit above.
    assert!(server.state.live.active_for(&device_id).is_none());
}

#[tokio::test]
async fn commit_without_the_active_live_id_is_rejected() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (_live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    let result = commit(&mut ws, &mut tx, &mut rx, "commit-1", "hello", None, false).await;
    assert_eq!(result.status, TextStatus::Failed);
    assert!(result.detail.unwrap_or_default().contains("live session"));
    assert!(server.sink.commits().is_empty());
}

#[tokio::test]
async fn external_edits_are_pushed_while_the_phone_is_idle() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    server.field.edit("电脑上写的");
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextTargetValue(_))
    })
    .await
    {
        ControlMessage::TextTargetValue(TextTargetValue {
            live_id: id, text, ..
        }) => {
            assert_eq!(id, live_id);
            assert_eq!(text, "电脑上写的");
        }
        _ => unreachable!(),
    }
    assert_eq!(server.field.value(), "电脑上写的");
}

#[tokio::test]
async fn a_dirty_phone_pauses_on_conflict_and_force_overwrites() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    // A composing preview makes the phone dirty without writing anything.
    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "手机草稿", true)).await;
    server.field.edit("电脑改的");
    let sync = wait_sync(&mut ws, &mut rx, TextSyncState::PausedConflict).await;
    assert!(sync.detail.unwrap_or_default().contains("computer"));
    assert_eq!(server.field.value(), "电脑改的");

    // The computer value is offered to the phone.
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextTargetValue(_))
    })
    .await
    {
        ControlMessage::TextTargetValue(value) => assert_eq!(value.text, "电脑改的"),
        _ => unreachable!(),
    }

    // A normal send fails while paused and keeps the computer text.
    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-1",
        "手机草稿",
        Some(&live_id),
        false,
    )
    .await;
    assert_eq!(result.status, TextStatus::Failed);
    assert_eq!(server.field.value(), "电脑改的");

    // The explicit force overwrite clears the field and inserts the draft.
    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-2",
        "手机草稿",
        Some(&live_id),
        true,
    )
    .await;
    assert_eq!(result.status, TextStatus::Inserted, "{:?}", result.detail);
    assert_eq!(server.field.value(), "");
    assert_eq!(server.sink.commits(), vec!["手机草稿".to_string()]);
}

#[tokio::test]
async fn monitor_only_fields_insert_once_at_commit() {
    let field = MockField::new("abc");
    field.set_caret(0);
    let server = start(field).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;

    let (live_id, target) = bind(&mut ws, &mut tx, &mut rx, "手机").await;
    assert!(!target.live);
    assert!(!target.caret_at_end);

    // Previews never rewrite a monitor-only field.
    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "手机输入", false)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.field.value(), "abc");

    let result = commit(
        &mut ws,
        &mut tx,
        &mut rx,
        "commit-1",
        "手机输入",
        Some(&live_id),
        false,
    )
    .await;
    assert_eq!(result.status, TextStatus::Inserted);
    assert_eq!(server.field.value(), "abc");
    assert_eq!(server.sink.commits(), vec!["手机输入".to_string()]);
}

async fn start_unsupported() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let sink = Arc::new(RecordingTextSink::new());
    let state = AppState::new(
        addr.ip().to_string(),
        addr.port(),
        Arc::new(MemoryDeviceStore::new()),
        Arc::new(palmpad_input::UnsupportedBackend),
        sink.clone(),
        Arc::new(AutoApprover),
    );
    let server_state = state.clone();
    tokio::spawn(async move {
        axum::serve(listener, app(server_state)).await.unwrap();
    });
    TestServer {
        url: format!("ws://{addr}/ws/control"),
        state,
        field: Arc::new(MockField::new("")),
        sink,
    }
}

#[tokio::test]
async fn a_backend_without_field_access_degrades_without_dropping() {
    let server = start_unsupported().await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextBind(TextBind {
            request: "bind-1".into(),
            draft: "".into(),
            field: None,
        }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextTarget(_))
    })
    .await
    {
        ControlMessage::TextTarget(target) => {
            assert_eq!(target.status, TextTargetStatus::Unsupported);
            assert!(target
                .detail
                .unwrap_or_default()
                .contains("identify input fields"));
        }
        _ => unreachable!(),
    }

    // The connection is still usable: ping gets a pong.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::Ping(palmpad_core::Ping { t: 7 }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::Pong(_))
    })
    .await
    {
        ControlMessage::Pong(pong) => assert_eq!(pong.t, 7),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn field_list_returns_the_windows_editable_fields() {
    let server = start(MockField::new("hi")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextFieldList(TextFieldListRequest {
            request: "list-1".into(),
        }),
    )
    .await;
    match recv_until(&mut ws, &mut rx, |message| {
        matches!(message, ControlMessage::TextFieldListResult(_))
    })
    .await
    {
        ControlMessage::TextFieldListResult(list) => {
            assert_eq!(list.app, "zenity");
            assert_eq!(list.title.as_deref(), Some("PalmPad test"));
            assert_eq!(list.fields.len(), 1);
            assert_eq!(list.fields[0].id, "field-1");
            assert!(list.fields[0].focused);
            assert!(!list.fields[0].secure);
            assert_eq!(list.fields[0].value.as_deref(), Some("hi"));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn a_vanished_field_ends_the_session_with_target_lost() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, _) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "你好", false)).await;
    wait_value(&server.field, "你好").await;

    server.field.vanish();
    wait_sync(&mut ws, &mut rx, TextSyncState::TargetLost).await;
}

#[tokio::test]
async fn cancel_restore_rewrites_the_bind_time_value() {
    let server = start(MockField::new("abc")).await;
    let (mut ws, mut tx, mut rx, device_id) = connect(&server, &["text", "fields"]).await;
    let (live_id, target) = bind(&mut ws, &mut tx, &mut rx, "").await;
    assert_eq!(target.value.as_deref(), Some("abc"));

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "abcd", false)).await;
    wait_value(&server.field, "abcd").await;

    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCancel(TextCancel {
            id: "draft-1".into(),
            live_id: Some(live_id),
            restore: true,
        }),
    )
    .await;
    wait_value(&server.field, "abc").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while server.state.live.active_for(&device_id).is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "session did not end"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn focus_loss_pauses_and_disconnect_keeps_the_text() {
    let server = start(MockField::new("")).await;
    let (mut ws, mut tx, mut rx, device_id) = connect(&server, &["text", "fields"]).await;
    let (live_id, _) = bind(&mut ws, &mut tx, &mut rx, "").await;

    send_lane(&mut ws, &mut tx, &preview(&live_id, 1, "保留", false)).await;
    wait_value(&server.field, "保留").await;

    server.field.lose_focus();
    wait_sync(&mut ws, &mut rx, TextSyncState::PausedFocus).await;

    // Cancel with keep: the field content survives and the session ends.
    send_lane(
        &mut ws,
        &mut tx,
        &ControlMessage::TextCancel(TextCancel {
            id: "draft-1".into(),
            live_id: Some(live_id),
            restore: false,
        }),
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while server.state.live.active_for(&device_id).is_some() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "session did not end"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(server.field.value(), "保留");
}
