use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::response::Response;
use palmpad_core::{
    decode_control, encode_control, AppList, AudioTicket, AuthChallenge, AuthOk, ClientRole,
    Config, ControlMessage, ErrorMessage, FileAccept, FileAck, FileListResult, FileResult,
    FileStatus, Hello, HistoryList, MouseAction, MouseButton, MouseEvent, Pong,
    TextFieldListResult, TextResult, TextStatus, TextTarget, TextTargetStatus, PROTOCOL_VERSION,
    TEXT_LIVE_CAPABILITY,
};
use palmpad_crypto::{CryptoError, Direction, Handshake, LaneCipher};
use palmpad_protocol::{FastPointer, KIND_FAST_POINTER};
use thiserror::Error;

use crate::devices::Device;
use crate::history::NewEntry;
use crate::live_text::{wire_field_list, LiveFinish};
use crate::share::FETCH_CHUNK_SIZE;
use crate::state::AppState;
use crate::text::TextOutcome;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("connection closed")]
    Closed,

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),

    #[error("rejected: {0}")]
    Rejected(String),

    #[error("io error: {0}")]
    Io(String),

    #[error("task error: {0}")]
    Task(String),
}

pub async fn ws_control(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let token = params.get("token").cloned();
    ws.on_upgrade(move |socket| handle_socket(socket, state, token))
}

pub async fn handle_socket(mut socket: WebSocket, state: Arc<AppState>, token: Option<String>) {
    let result = run(&mut socket, state.clone(), token).await;
    // A phone can vanish between a key-down and its key-up. Modifiers are
    // global to the seat, so release everything this session may have pressed
    // before the next session (or the user's own keyboard) sees a stuck Ctrl.
    state.input.release_all();
    if let Err(error) = result {
        tracing::warn!(%error, "control session ended");
        state.audit(
            "session_error",
            None,
            serde_json::json!({ "error": error.to_string() }),
        );
        let _ = socket.send(Message::Close(None)).await;
    }
}

async fn run(
    socket: &mut WebSocket,
    state: Arc<AppState>,
    token: Option<String>,
) -> Result<(), SessionError> {
    let hello = match recv_plain(socket).await? {
        ControlMessage::Hello(hello) => hello,
        other => {
            return Err(SessionError::Protocol(format!(
                "expected hello, got {other:?}"
            )))
        }
    };

    if hello.protocol != PROTOCOL_VERSION {
        send_plain(
            socket,
            &ControlMessage::Error(ErrorMessage {
                code: "unsupported".into(),
                message: format!(
                    "protocol {} is not supported (server {PROTOCOL_VERSION})",
                    hello.protocol
                ),
            }),
        )
        .await?;
        return Err(SessionError::Protocol("unsupported protocol".into()));
    }

    // Recorded for diagnostics; feature negotiation is still additive and
    // driven by the message types each side actually sends.
    tracing::info!(
        device = hello.device_name.as_deref().unwrap_or("?"),
        role = ?hello.role,
        capabilities = ?hello.capabilities,
        "client hello"
    );

    send_plain(
        socket,
        &ControlMessage::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            device_id: None,
            device_name: Some("PalmPad PC".into()),
            role: ClientRole::Desktop,
            capabilities: vec!["text".into(), "pointer".into(), TEXT_LIVE_CAPABILITY.into()],
        }),
    )
    .await?;

    let existing = hello
        .device_id
        .as_ref()
        .and_then(|id| state.devices.find_by_id(id));

    if hello.device_id.is_some() && existing.is_none() {
        return reject_plain(
            socket,
            "unknown_device",
            "unknown device; scan the current QR to pair again",
        )
        .await;
    }

    if let Some(device) = existing {
        if device.revoked {
            return reject_plain(socket, "device_revoked", "device revoked").await;
        }
        let handshake = Handshake::responder_ik(state.identity.keypair())?;
        let handshake = run_responder(socket, handshake).await?;
        let remote = handshake
            .remote_static()
            .ok_or_else(|| SessionError::Protocol("missing peer static key".into()))?;
        if remote != device.public_key {
            return reject_lane(socket, &handshake, "device_mismatch", "device key mismatch").await;
        }
        return finish_session(socket, &state, device, handshake).await;
    }

    // First pairing: XX + human SAS approval. The one-time token from the QR
    // is optional: a browser opened by scanning presents it, while a native
    // app that only knows the PC address has nothing to present. The SAS
    // comparison and the explicit approval on the PC are the real gate, so a
    // token is verified and burned when supplied but not required.
    if let Some(token) = token.as_deref() {
        if !state.verify_pairing_token(token) {
            return reject_plain(socket, "invalid_token", "invalid or expired pairing token").await;
        }
    }

    let handshake = Handshake::responder_xx(state.identity.keypair())?;
    let handshake = run_responder(socket, handshake).await?;
    let sas = handshake.sas()?;
    let name = hello.device_name.unwrap_or_else(|| "Phone".into());

    let approver = state.approver.clone();
    let sas_for_approval = sas.clone();
    let name_for_approval = name.clone();
    let approved = tokio::task::spawn_blocking(move || {
        approver.approve(&sas_for_approval, &name_for_approval)
    })
    .await
    .map_err(|e| SessionError::Task(e.to_string()))?;

    if !approved {
        return reject_lane(socket, &handshake, "pairing_rejected", "pairing rejected").await;
    }

    let remote = handshake
        .remote_static()
        .ok_or_else(|| SessionError::Protocol("missing peer static key".into()))?;
    let device = Device::new(&name, remote);
    state.devices.insert(device.clone());
    state.audit("pair", Some(&device), serde_json::json!({}));
    tracing::info!(device = %device.id, name = %device.name, sas, "device paired");

    finish_session(socket, &state, device, handshake).await
}

async fn run_responder(
    socket: &mut WebSocket,
    mut handshake: Handshake,
) -> Result<Handshake, SessionError> {
    loop {
        let message = recv_plain(socket).await?;
        let auth = match message {
            ControlMessage::Auth(auth) => auth,
            other => {
                return Err(SessionError::Protocol(format!(
                    "expected auth, got {other:?}"
                )))
            }
        };
        handshake.read(&auth.message)?;
        if handshake.is_finished() {
            return Ok(handshake);
        }
        let challenge = handshake.write(&[])?;
        send_plain(
            socket,
            &ControlMessage::AuthChallenge(AuthChallenge { message: challenge }),
        )
        .await?;
        if handshake.is_finished() {
            return Ok(handshake);
        }
    }
}

async fn finish_session(
    socket: &mut WebSocket,
    state: &Arc<AppState>,
    device: Device,
    handshake: Handshake,
) -> Result<(), SessionError> {
    let hash = handshake.handshake_hash()?;
    let (mut tx, mut rx) =
        LaneCipher::for_peer(&hash, b"control", Direction::ResponderToInitiator)?;
    state.devices.touch(&device.id);
    let (mut pushed, generation) = state.register_session(&device.id, &hash);
    let _lease = ControlGuard {
        state,
        device_id: &device.id,
        generation,
    };

    send_lane(
        socket,
        &mut tx,
        &ControlMessage::AuthOk(AuthOk {
            device_id: device.id.clone(),
            server_time: unix_seconds(),
        }),
    )
    .await?;
    // The PC's settings decide the phone's default send mode. The rest of the
    // settings are exposed on the loopback admin API rather than widening the
    // session handshake for every new preference.
    let settings = state.settings();
    send_lane(
        socket,
        &mut tx,
        &ControlMessage::Config(Config {
            key: "auto_send".into(),
            value: serde_json::json!(settings.send_mode == crate::settings::SendMode::Auto),
        }),
    )
    .await?;
    // A Wayland session without uinput access silently loses native-window
    // input; tell the phone instead of letting it show "已上屏" for a paste
    // that never reached the focused app.
    if let Some(warning) = state.input_warning() {
        send_lane(
            socket,
            &mut tx,
            &ControlMessage::Config(Config {
                key: "input_warning".into(),
                value: serde_json::json!(warning),
            }),
        )
        .await?;
    }

    loop {
        tokio::select! {
            frame = recv_lane(socket, &mut rx) => {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(SessionError::Closed) => return Ok(()),
                    Err(error) => return Err(error),
                };
                for response in handle_frame(&frame, state, &device, generation).await? {
                    send_lane(socket, &mut tx, &response).await?;
                }
            }
            message = pushed.recv() => {
                match message {
                    Some(message) => send_lane(socket, &mut tx, &message).await?,
                    None => return Ok(()),
                }
            }
        }
    }
}

async fn handle_frame(
    frame: &[u8],
    state: &Arc<AppState>,
    device: &Device,
    session_generation: u64,
) -> Result<Vec<ControlMessage>, SessionError> {
    // Scope edits in the desktop device page take effect on the next frame,
    // not only after a reconnect: reload the record so a checkbox change
    // immediately grants or removes audio/files access.
    let current = state
        .devices
        .find_by_id(&device.id)
        .unwrap_or_else(|| device.clone());
    let device = &current;

    if state.is_revoked(&device.id) {
        return Err(SessionError::Rejected("device revoked".into()));
    }

    if frame.first() == Some(&KIND_FAST_POINTER) {
        let pointer = FastPointer::decode(frame)
            .map_err(|e| SessionError::Protocol(format!("fast pointer: {e}")))?;
        if !device.has_scope("pointer") {
            return Ok(denied(state, device, "pointer"));
        }
        if !state.claim_control(&device.id) {
            return Ok(lease_denied(state, device));
        }
        let injected = state.input.mouse_move(pointer.dx, pointer.dy).is_ok();
        state.record_pointer_frame(injected);
        if injected {
            let total = state.pointer_frames();
            // The first frames plus a periodic sample carry the raw deltas, so
            // "events arrive but nothing moves" can be told apart from "the
            // deltas are all zero".
            if total <= 10 || total % 200 == 0 {
                tracing::info!(
                    total,
                    dx = pointer.dx,
                    dy = pointer.dy,
                    "fast pointer frame"
                );
            }
        } else {
            tracing::warn!(dx = pointer.dx, dy = pointer.dy, "pointer injection failed");
        }
        return Ok(Vec::new());
    }

    let message = decode_control(frame)
        .map_err(|e| SessionError::Protocol(format!("control decode: {e}")))?;

    match message {
        ControlMessage::TextPreview(preview) => {
            if !device.has_scope("text") {
                return Ok(denied(state, device, "text"));
            }
            // A late preview for a draft that already committed must not
            // re-light the HUD or reach a live worker.
            if state.result_for(&device.id, &preview.id).is_some() {
                return Ok(Vec::new());
            }
            state.text.preview(device, &preview.id, &preview.text);
            if let Some(live_id) = &preview.live_id {
                state.live.preview(
                    device,
                    live_id,
                    preview.seq,
                    &preview.text,
                    preview.composing,
                );
            }
            Ok(Vec::new())
        }
        ControlMessage::TextBind(bind) => {
            if !device.has_scope("text") || !device.has_scope("fields") {
                state.audit(
                    "denied",
                    Some(device),
                    serde_json::json!({ "scope": "fields" }),
                );
                return Ok(vec![ControlMessage::TextTarget(TextTarget {
                    request: bind.request,
                    draft: bind.draft,
                    status: TextTargetStatus::Unsupported,
                    live_id: None,
                    target: None,
                    detail: Some("permission: the PC has not granted the fields scope".into()),
                })]);
            }
            let manager = state.live.clone();
            let push_state = state.clone();
            let device = device.clone();
            let request = bind.request;
            let draft = bind.draft;
            let field = bind.field;
            // Accessibility lookups can take a second on a cold tree. Keep
            // them off the control lane and answer with a push.
            tokio::spawn(async move {
                let bind_device = device.clone();
                let bind_draft = draft.clone();
                let result = tokio::task::spawn_blocking(move || {
                    manager.bind(&bind_device, &bind_draft, field.as_deref())
                })
                .await;
                let (status, live_id, target, detail) = match result {
                    Ok(bind) => (bind.status, bind.live_id, bind.target, bind.detail),
                    Err(error) => (
                        TextTargetStatus::Failed,
                        None,
                        None,
                        Some(format!("bind task failed: {error}")),
                    ),
                };
                if status == TextTargetStatus::Bound {
                    if let Some(target) = &target {
                        let mode = if target.live {
                            "实时同步"
                        } else {
                            "仅发送时插入"
                        };
                        // Audit the binding shape, never the field value.
                        push_state.audit(
                            "text_bind",
                            Some(&device),
                            serde_json::json!({
                                "live": target.live,
                                "role": &target.role,
                                "chars": target
                                    .value
                                    .as_deref()
                                    .map(|value| value.chars().count())
                                    .unwrap_or(0),
                            }),
                        );
                        push_state
                            .text
                            .live_meta(&device.id, &format!("{mode} → {}", target.app));
                    }
                }
                let _ = push_state.push_to_device(
                    &device.id,
                    ControlMessage::TextTarget(TextTarget {
                        request,
                        draft,
                        status,
                        live_id,
                        target,
                        detail,
                    }),
                );
            });
            Ok(Vec::new())
        }
        ControlMessage::TextFieldList(request) => {
            let request_id = request.request;
            if !device.has_scope("text") || !device.has_scope("fields") {
                state.audit(
                    "denied",
                    Some(device),
                    serde_json::json!({ "scope": "fields" }),
                );
                return Ok(vec![ControlMessage::TextFieldListResult(
                    TextFieldListResult {
                        request: request_id,
                        app: String::new(),
                        title: None,
                        fields: Vec::new(),
                        detail: Some("permission: the PC has not granted the fields scope".into()),
                    },
                )]);
            }
            let manager = state.live.clone();
            let push_state = state.clone();
            let device = device.clone();
            tokio::spawn(async move {
                let result = tokio::task::spawn_blocking(move || manager.fields()).await;
                let (app, title, fields, detail) = match result {
                    Ok(Ok(list)) => {
                        let (app, title, fields) = wire_field_list(list);
                        (app, title, fields, None)
                    }
                    Ok(Err(error)) => (String::new(), None, Vec::new(), Some(error)),
                    Err(error) => (
                        String::new(),
                        None,
                        Vec::new(),
                        Some(format!("field list task failed: {error}")),
                    ),
                };
                let _ = push_state.push_to_device(
                    &device.id,
                    ControlMessage::TextFieldListResult(TextFieldListResult {
                        request: request_id,
                        app,
                        title,
                        fields,
                        detail,
                    }),
                );
            });
            Ok(Vec::new())
        }
        ControlMessage::TextCommit(commit) => {
            if !device.has_scope("text") {
                let result = failed_result(&commit.id, "permission");
                state.audit(
                    "denied",
                    Some(device),
                    serde_json::json!({ "scope": "text" }),
                );
                return Ok(vec![ControlMessage::TextResult(result)]);
            }
            if let Some(result) = state.result_for(&device.id, &commit.id) {
                return Ok(vec![ControlMessage::TextResult(result)]);
            }
            // Two frames with the same id must not both insert. The guard
            // releases the id on every exit path, including failures, so a
            // failed commit can be retried.
            if !state.begin_commit(&device.id, &commit.id) {
                return Ok(vec![ControlMessage::TextResult(failed_result(
                    &commit.id,
                    "commit is already in progress",
                ))]);
            }
            let _commit_guard = CommitGuard {
                state,
                device_id: device.id.clone(),
                id: commit.id.clone(),
            };
            // If a live session is active it must be finalized before the
            // normal insertion; otherwise the mirrored text would be inserted
            // twice, or a stale id would write into a different field.
            let active = state.live.active_for(&device.id);
            if let Some(active) = &active {
                if commit.live_id.as_deref() != Some(active.as_str()) {
                    return Ok(vec![ControlMessage::TextResult(failed_result(
                        &commit.id,
                        "live session changed; rebind before sending",
                    ))]);
                }
            }
            // A live id with no active session (already finalized, or lost on
            // disconnect) falls through to the plain commit path so a retry is
            // still possible.
            let finishing = commit
                .live_id
                .clone()
                .filter(|id| active.as_deref() == Some(id.as_str()));
            if let Some(live_id) = finishing {
                let finish_state = state.clone();
                let finish_device = device.clone();
                let force = commit.force;
                let finished = tokio::task::spawn_blocking(move || {
                    finish_state
                        .live
                        .finish(&finish_device, &live_id, LiveFinish::Clear { force })
                })
                .await
                .map_err(|e| SessionError::Task(e.to_string()))?;
                match finished {
                    Ok(cleared) => {
                        if cleared {
                            state.text.reset_live_memory(device);
                        }
                    }
                    Err(reason) => {
                        let result = failed_result(&commit.id, &reason);
                        state.audit(
                            "text_commit",
                            Some(device),
                            serde_json::json!({
                                "chars": commit.text.chars().count(),
                                "status": "failed",
                            }),
                        );
                        return Ok(vec![ControlMessage::TextResult(result)]);
                    }
                }
            }
            let sink = state.text.clone();
            let device_for_commit = device.clone();
            let text = commit.text.clone();
            // Resolve the foreground app before injection: the commit may move
            // focus (paste + Enter), and the label must describe the window the
            // text went to. A missing answer stays empty, never guessed.
            let input = state.input.clone();
            let focus = tokio::task::spawn_blocking(move || input.foreground())
                .await
                .ok()
                .flatten();
            let outcome =
                tokio::task::spawn_blocking(move || sink.commit(&device_for_commit, &text))
                    .await
                    .map_err(|e| SessionError::Task(e.to_string()))?;
            let failed = matches!(outcome, TextOutcome::Failed(_));
            let (status, detail) = match outcome {
                TextOutcome::Inserted => (TextStatus::Inserted, None),
                TextOutcome::Command => (TextStatus::Command, None),
                TextOutcome::Failed(reason) => (TextStatus::Failed, Some(reason)),
            };
            // A failed commit inserted nothing, so it must not appear in the
            // history as if it had been sent.
            let entry = match (failed, state.history()) {
                (true, _) | (_, None) => None,
                (false, Some(store)) => store.record(NewEntry {
                    device_id: &device.id,
                    device_name: &device.name,
                    app: focus.as_ref().map(|app| app.app.as_str()).unwrap_or(""),
                    title: focus.as_ref().and_then(|app| app.title.as_deref()),
                    text: &commit.text,
                    status,
                }),
            };
            let result = TextResult {
                id: commit.id.clone(),
                status,
                detail,
                app: focus.map(|app| app.app),
                entry_id: entry.as_ref().map(|entry| entry.id),
                at: entry.as_ref().map(|entry| entry.at),
            };
            // Cache only successful commits: retrying a failed id must be able
            // to run again (nothing was inserted), while a retried success must
            // not insert twice.
            if !failed {
                state.remember_result(&device.id, &commit.id, result.clone());
            }
            state.audit(
                "text_commit",
                Some(device),
                serde_json::json!({
                    "chars": commit.text.chars().count(),
                    "status": format!("{status:?}").to_lowercase(),
                }),
            );
            Ok(vec![ControlMessage::TextResult(result)])
        }
        ControlMessage::TextCancel(cancel) => {
            state.text.live_meta(&device.id, "");
            if let Some(live_id) = cancel.live_id {
                let manager = state.live.clone();
                let device = device.clone();
                let restore = cancel.restore;
                // Restore/Keep may need to read and rewrite the field; keep it
                // off the control lane. The phone does not wait for a reply.
                tokio::task::spawn_blocking(move || {
                    let _ = manager.cancel(&device, &live_id, restore);
                });
            }
            Ok(Vec::new())
        }
        ControlMessage::AppActivate(request) => {
            if !device.has_scope("apps") {
                return Ok(denied(state, device, "apps"));
            }
            let Some(registry) = state.apps() else {
                return Ok(vec![ControlMessage::Config(Config {
                    key: "app".into(),
                    value: serde_json::json!({
                        "id": request.id,
                        "status": "unavailable",
                    }),
                })]);
            };
            let id = request.id.clone();
            let outcome = tokio::task::spawn_blocking(move || registry.activate(&id)).await;
            let status = match outcome {
                Ok(Ok(())) => "launched".to_owned(),
                Ok(Err(error)) => error.to_string(),
                Err(error) => error.to_string(),
            };
            state.audit(
                "app_activate",
                Some(device),
                serde_json::json!({ "app": request.id, "status": status }),
            );
            Ok(vec![ControlMessage::Config(Config {
                key: "app".into(),
                value: serde_json::json!({ "id": request.id, "status": status }),
            })])
        }
        ControlMessage::Key(key) => {
            if !device.has_scope("pointer") {
                return Ok(denied(state, device, "pointer"));
            }
            if !state.claim_control(&device.id) {
                return Ok(lease_denied(state, device));
            }
            let mods = modifiers_bits(key.mods);
            match state.input.inject_key(key.key.wire_name(), mods) {
                Ok(()) => Ok(Vec::new()),
                Err(error) => Ok(vec![input_error(error.to_string())]),
            }
        }
        ControlMessage::Mouse(mouse) => Ok(handle_mouse(state, device, mouse)),
        ControlMessage::AudioStart(start) => {
            if !device.has_scope("audio") {
                return Ok(denied(state, device, "audio"));
            }
            let Some(ticket) =
                state.issue_audio_ticket(&device.id, session_generation, start.bitrate)
            else {
                let (code, message) = if state.audio_factory().is_none() {
                    (
                        "audio_unavailable",
                        "audio capture is not configured on this host".to_string(),
                    )
                } else {
                    (
                        "audio_not_ready",
                        "audio session is not ready; reconnect the phone".to_string(),
                    )
                };
                return Ok(vec![ControlMessage::Error(ErrorMessage {
                    code: code.into(),
                    message,
                })]);
            };
            state.audit(
                "audio_start",
                Some(device),
                serde_json::json!({ "bitrate": start.bitrate }),
            );
            Ok(vec![ControlMessage::AudioTicket(AudioTicket {
                ticket,
                sample_rate: 48_000,
                channels: 1,
                frame_ms: 20,
                bitrate: start.bitrate,
                expires_ms: crate::state::MEDIA_TICKET_TTL.as_millis() as u64,
            })])
        }
        ControlMessage::AudioStop(_) => Ok(Vec::new()),
        ControlMessage::FileOffer(offer) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            state.audit(
                "file_offer",
                Some(device),
                serde_json::json!({ "name": offer.name, "size": offer.size }),
            );
            let Some(transfers) = state.transfers() else {
                return Ok(vec![file_failed(
                    &offer.id,
                    "file transfer is disabled on this host",
                )]);
            };
            let id = offer.id.clone();
            let owner = device.id.clone();
            let outcome = tokio::task::spawn_blocking(move || transfers.offer(&offer, &owner))
                .await
                .map_err(|e| SessionError::Task(e.to_string()))?;
            Ok(vec![match outcome {
                Ok(offset) => ControlMessage::FileAccept(FileAccept { id, offset }),
                Err(detail) => file_failed(&id, &detail),
            }])
        }
        ControlMessage::FileChunk(chunk) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            let Some(transfers) = state.transfers() else {
                return Ok(vec![file_failed(
                    &chunk.id,
                    "file transfer is disabled on this host",
                )]);
            };
            let id = chunk.id.clone();
            let offset = chunk.offset;
            let data = chunk.data;
            let owner = device.id.clone();
            let outcome =
                tokio::task::spawn_blocking(move || transfers.chunk(&id, &owner, offset, &data))
                    .await
                    .map_err(|e| SessionError::Task(e.to_string()))?;
            Ok(vec![match outcome {
                Ok(offset) => ControlMessage::FileAck(FileAck {
                    id: chunk.id.clone(),
                    offset,
                }),
                Err(detail) => file_failed(&chunk.id, &detail),
            }])
        }
        ControlMessage::FileComplete(done) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            let Some(transfers) = state.transfers() else {
                return Ok(vec![file_failed(
                    &done.id,
                    "file transfer is disabled on this host",
                )]);
            };
            let id = done.id.clone();
            let hash = done.hash.clone();
            let owner = device.id.clone();
            let result =
                tokio::task::spawn_blocking(move || transfers.complete(&id, &owner, &hash))
                    .await
                    .map_err(|e| SessionError::Task(e.to_string()))?;
            state.audit(
                "file_result",
                Some(device),
                serde_json::json!({
                    "id": result.id,
                    "status": format!("{:?}", result.status).to_lowercase(),
                    "path": result.path,
                }),
            );
            Ok(vec![ControlMessage::FileResult(result)])
        }
        ControlMessage::FileList(list) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            let Some(share) = state.share() else {
                return Ok(vec![ControlMessage::FileListResult(FileListResult {
                    entries: Vec::new(),
                    detail: Some("file sharing is disabled on this host".into()),
                })]);
            };
            let path = list.path.clone();
            let outcome = tokio::task::spawn_blocking(move || share.list_in(path.as_deref()))
                .await
                .map_err(|e| SessionError::Task(e.to_string()))?;
            Ok(vec![match outcome {
                Ok(entries) => ControlMessage::FileListResult(FileListResult {
                    entries,
                    detail: None,
                }),
                Err(detail) => ControlMessage::FileListResult(FileListResult {
                    entries: Vec::new(),
                    detail: Some(detail),
                }),
            }])
        }
        ControlMessage::FileFetch(fetch) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            let Some(share) = state.share() else {
                return Ok(vec![file_failed(&fetch.id, "file sharing is disabled")]);
            };
            let name = fetch.name.clone();
            let path = fetch.path.clone();
            let id = fetch.id.clone();
            let prepared =
                tokio::task::spawn_blocking(move || share.prepare_in(path.as_deref(), &name))
                    .await
                    .map_err(|e| SessionError::Task(e.to_string()))?;
            let (size, hash) = match prepared {
                Ok(prepared) => prepared,
                Err(detail) => return Ok(vec![file_failed(&id, &detail)]),
            };
            state.audit(
                "file_fetch",
                Some(device),
                serde_json::json!({ "name": fetch.name, "path": fetch.path, "size": size }),
            );
            let device_id = device.id.clone();
            let state_for_task = state.clone();
            let request = DownloadRequest {
                id,
                path: fetch.path,
                name: fetch.name,
                size,
                hash,
            };
            let acks = state.register_fetch_ack(&request.id, &device.id);
            tokio::spawn(async move {
                stream_download(state_for_task, device_id, request, acks).await;
            });
            // The offer is sent by the streaming task once it is ready; return
            // nothing here so the offer and chunks stay ordered.
            Ok(Vec::new())
        }
        // Acks and cancels touch state created by `file_fetch` and `file_offer`,
        // so they need the same scope and an ownership check: transfer ids are
        // chosen by the client, and a second phone must not be able to speed up,
        // finish or delete a transfer it does not own.
        ControlMessage::FileAck(ack) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            if !state.ack_fetch(&ack.id, &device.id, ack.offset) {
                state.audit(
                    "denied",
                    Some(device),
                    serde_json::json!({ "scope": "files", "reason": "not the transfer owner" }),
                );
            }
            Ok(Vec::new())
        }
        ControlMessage::FileCancel(cancel) => {
            if !device.has_scope("files") {
                return Ok(denied(state, device, "files"));
            }
            if let Some(transfers) = state.transfers() {
                let id = cancel.id.clone();
                let owner = device.id.clone();
                let cancelled =
                    tokio::task::spawn_blocking(move || transfers.cancel(&id, &owner)).await;
                if !matches!(cancelled, Ok(true)) {
                    state.audit(
                        "denied",
                        Some(device),
                        serde_json::json!({ "scope": "files", "reason": "not the transfer owner" }),
                    );
                }
            }
            Ok(Vec::new())
        }
        ControlMessage::Ping(ping) => Ok(vec![ControlMessage::Pong(Pong { t: ping.t })]),
        ControlMessage::Pong(_) => Ok(Vec::new()),
        ControlMessage::Config(config) => {
            // The phone asks once for the read-only HUD facts. Keeping it a
            // request means a session starts with the same two configs as
            // before (auto_send, optional input_warning) and older clients are
            // unaffected.
            if config.key == "telemetry" {
                let settings = state.settings();
                let mut replies = vec![ControlMessage::Config(Config {
                    key: "input".into(),
                    value: serde_json::json!({
                        "backend": state.input.name(),
                        "detail": state.input.detail(),
                    }),
                })];
                if let Some(backend) = state.audio_backend_name() {
                    replies.push(ControlMessage::Config(Config {
                        key: "audio".into(),
                        value: serde_json::json!(backend),
                    }));
                }
                replies.push(ControlMessage::Config(Config {
                    key: "hud".into(),
                    value: serde_json::json!({
                        "mode": settings.hud.mode,
                        "opacity": settings.hud.opacity,
                    }),
                }));
                replies.push(ControlMessage::Config(Config {
                    key: "pointer".into(),
                    value: serde_json::json!({
                        "sensitivity": settings.pointer.sensitivity,
                        "acceleration": settings.pointer.acceleration,
                        "inertia": settings.pointer.inertia,
                        "gestures": settings.pointer.gestures,
                    }),
                }));
                return Ok(replies);
            }
            if config.key == "apps" {
                return Ok(vec![ControlMessage::AppList(AppList {
                    apps: state.app_list(),
                })]);
            }
            if config.key == "history" {
                if !device.has_scope("text") {
                    return Ok(denied(state, device, "text"));
                }
                let limit = config
                    .value
                    .get("limit")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(40)
                    .clamp(1, 200) as usize;
                let entries = state
                    .history()
                    .map(|store| store.list(limit))
                    .unwrap_or_default();
                state.audit(
                    "history_read",
                    Some(device),
                    serde_json::json!({ "limit": limit, "entries": entries.len() }),
                );
                return Ok(vec![ControlMessage::HistoryList(HistoryList { entries })]);
            }
            if config.key == "control" {
                match config.value.as_str() {
                    Some("take") => {
                        let previous = state.control_owner();
                        state.take_control(&device.id);
                        state.audit(
                            "control_taken",
                            Some(device),
                            serde_json::json!({ "previous": previous }),
                        );
                        return Ok(vec![ControlMessage::Config(Config {
                            key: "control".into(),
                            value: serde_json::json!("taken"),
                        })]);
                    }
                    Some("release") => {
                        state.release_control(&device.id);
                        return Ok(vec![ControlMessage::Config(Config {
                            key: "control".into(),
                            value: serde_json::json!("released"),
                        })]);
                    }
                    _ => {}
                }
            }
            Ok(vec![ControlMessage::Config(config)])
        }
        other => Ok(vec![ControlMessage::Error(ErrorMessage {
            code: "malformed".into(),
            message: format!("unsupported after auth: {other:?}"),
        })]),
    }
}

/// Everything one `file_fetch` needs to stream, grouped so the task signature
/// stays readable.
struct DownloadRequest {
    id: String,
    path: Option<String>,
    name: String,
    size: u64,
    hash: String,
}

/// Stream a shared file to the phone: offer, then one chunk per ack, then the
/// result. Each chunk waits for the phone's `file_ack`, so a slow link cannot
/// build an unbounded queue.
async fn stream_download(
    state: Arc<AppState>,
    device_id: String,
    request: DownloadRequest,
    mut acks: tokio::sync::oneshot::Receiver<u64>,
) {
    let DownloadRequest {
        id,
        path,
        name,
        size,
        hash,
    } = request;
    let Some(share) = state.share() else {
        return;
    };
    let offer = ControlMessage::FileOffer(palmpad_core::FileOffer {
        id: id.clone(),
        name: name.clone(),
        size,
        mime: None,
        hash: Some(hash.clone()),
    });
    if !state.push_to_device(&device_id, offer) {
        state.unregister_fetch_ack(&id);
        return;
    }

    let mut offset = 0u64;
    while offset < size {
        if state.is_revoked(&device_id) {
            break;
        }
        let reader = share.clone();
        let requested = name.clone();
        let directory = path.clone();
        let chunk = tokio::task::spawn_blocking(move || {
            reader.read_chunk_in(directory.as_deref(), &requested, offset, FETCH_CHUNK_SIZE)
        })
        .await;
        let Ok(Ok(data)) = chunk else { break };
        if data.is_empty() {
            break;
        }
        let next = offset + data.len() as u64;
        if !state.push_to_device(
            &device_id,
            ControlMessage::FileChunk(palmpad_core::FileChunk {
                id: id.clone(),
                offset,
                data,
            }),
        ) {
            break;
        }
        match tokio::time::timeout(Duration::from_secs(30), acks).await {
            Ok(Ok(acked)) if acked >= next => {
                offset = next;
                let Some(receiver) = state.next_fetch_ack(&id, &device_id) else {
                    break;
                };
                acks = receiver;
            }
            _ => break,
        }
    }

    state.unregister_fetch_ack(&id);
    let done = offset >= size;
    state.push_to_device(
        &device_id,
        ControlMessage::FileResult(FileResult {
            id: id.clone(),
            status: if done {
                FileStatus::Done
            } else {
                FileStatus::Cancelled
            },
            path: None,
            detail: if done {
                None
            } else {
                Some(format!("sent {offset} of {size} bytes"))
            },
        }),
    );
    state.audit(
        "file_fetch_done",
        None,
        serde_json::json!({ "id": id, "bytes": offset, "complete": done }),
    );
}

fn handle_mouse(state: &AppState, device: &Device, mouse: MouseEvent) -> Vec<ControlMessage> {
    if !device.has_scope("pointer") {
        return denied(state, device, "pointer");
    }
    if !state.claim_control(&device.id) {
        return lease_denied(state, device);
    }
    let result = match mouse.action {
        MouseAction::Move => state.input.mouse_move(mouse.dx, mouse.dy),
        MouseAction::Click => {
            let button = button_code(mouse.button);
            state
                .input
                .mouse_button(button, true)
                .and_then(|_| state.input.mouse_button(button, false))
        }
        MouseAction::Double => {
            let button = button_code(mouse.button);
            state
                .input
                .mouse_button(button, true)
                .and_then(|_| state.input.mouse_button(button, false))
                .and_then(|_| state.input.mouse_button(button, true))
                .and_then(|_| state.input.mouse_button(button, false))
        }
        MouseAction::Down => state.input.mouse_button(button_code(mouse.button), true),
        MouseAction::Up => state.input.mouse_button(button_code(mouse.button), false),
        MouseAction::Wheel => {
            let vertical = state.input.scroll(mouse.delta);
            match vertical {
                Ok(()) if mouse.hdelta != 0 => state.input.scroll_horizontal(mouse.hdelta),
                other => other,
            }
        }
    };
    match result {
        Ok(()) => Vec::new(),
        Err(error) => vec![input_error(error.to_string())],
    }
}

fn button_code(button: Option<MouseButton>) -> u8 {
    match button.unwrap_or(MouseButton::Left) {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
        MouseButton::Middle => 2,
    }
}

fn modifiers_bits(mods: palmpad_core::Modifiers) -> u8 {
    (mods.ctrl as u8)
        | ((mods.alt as u8) << 1)
        | ((mods.shift as u8) << 2)
        | ((mods.meta as u8) << 3)
}

fn denied(state: &AppState, device: &Device, scope: &str) -> Vec<ControlMessage> {
    state.audit(
        "denied",
        Some(device),
        serde_json::json!({ "scope": scope }),
    );
    vec![ControlMessage::Error(ErrorMessage {
        code: "permission".into(),
        message: format!("device lacks scope: {scope}"),
    })]
}

fn lease_denied(state: &AppState, device: &Device) -> Vec<ControlMessage> {
    let owner = state
        .control_owner()
        .and_then(|id| state.devices.find_by_id(&id))
        .map(|owner| owner.name)
        .unwrap_or_else(|| "another device".into());
    state.audit(
        "denied",
        Some(device),
        serde_json::json!({ "scope": "control", "owner": owner }),
    );
    vec![ControlMessage::Error(ErrorMessage {
        code: "lease".into(),
        message: format!("{owner} is in control; send config control=take to take over"),
    })]
}

struct ControlGuard<'a> {
    state: &'a AppState,
    device_id: &'a str,
    generation: u64,
}

impl Drop for ControlGuard<'_> {
    fn drop(&mut self) {
        // Only the current session may release the device-wide control lease
        // and live text mirror. A replaced session's late Drop shares the
        // device id and would otherwise clear the new session's state.
        if self
            .state
            .unregister_session(self.device_id, self.generation)
        {
            self.state.release_control(self.device_id);
            // A phone that disconnected cannot keep mirroring: end its live
            // text session but keep whatever was already written into the
            // field.
            self.state.live.end_device(self.device_id);
        }
    }
}

/// Releases a commit id even when the handler returns early or errors.
struct CommitGuard<'a> {
    state: &'a Arc<AppState>,
    device_id: String,
    id: String,
}

impl Drop for CommitGuard<'_> {
    fn drop(&mut self) {
        self.state.end_commit(&self.device_id, &self.id);
    }
}

fn input_error(message: String) -> ControlMessage {
    unsupported(&message)
}

fn unsupported(message: &str) -> ControlMessage {
    ControlMessage::Error(ErrorMessage {
        code: "unsupported".into(),
        message: message.to_owned(),
    })
}

fn file_failed(id: &str, detail: &str) -> ControlMessage {
    ControlMessage::FileResult(FileResult {
        id: id.to_owned(),
        status: FileStatus::Failed,
        path: None,
        detail: Some(detail.to_owned()),
    })
}

fn failed_result(id: &str, detail: &str) -> TextResult {
    TextResult {
        id: id.to_owned(),
        status: TextStatus::Failed,
        detail: Some(detail.to_owned()),
        app: None,
        entry_id: None,
        at: None,
    }
}

async fn recv_plain(socket: &mut WebSocket) -> Result<ControlMessage, SessionError> {
    let bytes = recv_binary(socket).await?;
    decode_control(&bytes).map_err(|e| SessionError::Protocol(format!("decode: {e}")))
}

async fn recv_lane(
    socket: &mut WebSocket,
    cipher: &mut LaneCipher,
) -> Result<Vec<u8>, SessionError> {
    let bytes = recv_binary(socket).await?;
    Ok(cipher.open(&bytes)?)
}

async fn recv_binary(socket: &mut WebSocket) -> Result<Vec<u8>, SessionError> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bytes))) => return Ok(bytes.to_vec()),
            Some(Ok(Message::Close(_))) | None => return Err(SessionError::Closed),
            Some(Ok(Message::Text(_))) => {
                return Err(SessionError::Protocol("text frame is not supported".into()))
            }
            Some(Ok(_)) => continue,
            Some(Err(error)) => return Err(SessionError::Io(error.to_string())),
        }
    }
}

async fn send_plain(socket: &mut WebSocket, message: &ControlMessage) -> Result<(), SessionError> {
    let bytes =
        encode_control(message).map_err(|e| SessionError::Protocol(format!("encode: {e}")))?;
    socket
        .send(Message::Binary(bytes.into()))
        .await
        .map_err(|e| SessionError::Io(e.to_string()))
}

async fn send_lane(
    socket: &mut WebSocket,
    cipher: &mut LaneCipher,
    message: &ControlMessage,
) -> Result<(), SessionError> {
    let bytes =
        encode_control(message).map_err(|e| SessionError::Protocol(format!("encode: {e}")))?;
    let sealed = cipher.seal(&bytes)?;
    socket
        .send(Message::Binary(sealed.into()))
        .await
        .map_err(|e| SessionError::Io(e.to_string()))
}

/// Reject before the Noise handshake: the client reads this as plaintext and
/// can show the real reason instead of a generic "connection closed".
async fn reject_plain(
    socket: &mut WebSocket,
    code: &str,
    message: &str,
) -> Result<(), SessionError> {
    send_plain(
        socket,
        &ControlMessage::Error(ErrorMessage {
            code: code.into(),
            message: message.into(),
        }),
    )
    .await?;
    Err(SessionError::Rejected(message.into()))
}

/// Reject after the handshake but before `finish_session`: the control lane
/// keys already exist, so the error travels encrypted and keeps its code.
async fn reject_lane(
    socket: &mut WebSocket,
    handshake: &Handshake,
    code: &str,
    message: &str,
) -> Result<(), SessionError> {
    let hash = handshake.handshake_hash()?;
    let (mut tx, _rx) = LaneCipher::for_peer(&hash, b"control", Direction::ResponderToInitiator)?;
    send_lane(
        socket,
        &mut tx,
        &ControlMessage::Error(ErrorMessage {
            code: code.into(),
            message: message.into(),
        }),
    )
    .await?;
    Err(SessionError::Rejected(message.into()))
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
