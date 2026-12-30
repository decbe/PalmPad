//! Media lane: authenticated, ticket-authorized PC → phone audio streaming.
//!
//! The phone asks for `audio_start` on the control lane; the server answers
//! with a one-time `audio_ticket`. The ticket is then used once to upgrade
//! `/ws/media?ticket=…`. Frames are `MediaFrame` kind `0x10` with an Opus
//! payload, 20 ms per packet, sealed with the `media` lane keys derived from
//! the same Noise transcript as the control lane, so no second handshake and
//! no long-lived secret in a URL.
//!
//! One stream per socket: the loop captures, encodes, and stops when the client
//! goes away, the device is revoked, or capture fails.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
#[cfg(feature = "audio")]
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::response::Response;
use palmpad_crypto::{Direction, LaneCipher};
#[cfg(feature = "audio")]
use palmpad_protocol::MediaFrame;

use crate::state::{AppState, MediaLease, MediaTicketKind, RedeemedMedia};

pub async fn ws_media(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let ticket = params.get("ticket").cloned();
    ws.on_upgrade(move |socket| handle_media(socket, state, ticket))
}

pub async fn handle_media(mut socket: WebSocket, state: Arc<AppState>, ticket: Option<String>) {
    let Some(ticket) = ticket else {
        reject(&mut socket, "missing media ticket").await;
        return;
    };
    let Some(redeemed) = state.redeem_media_ticket(&ticket) else {
        state.audit("media_denied", None, serde_json::json!({}));
        reject(&mut socket, "invalid, expired or reused media ticket").await;
        return;
    };
    let (tx, rx) = match LaneCipher::for_peer(
        &redeemed.handshake_hash,
        b"media",
        Direction::ResponderToInitiator,
    ) {
        Ok(lanes) => lanes,
        Err(error) => {
            tracing::warn!(%error, "media lane keys unavailable");
            reject(&mut socket, "media lane unavailable").await;
            return;
        }
    };

    match redeemed.kind.clone() {
        MediaTicketKind::Audio { bitrate, .. } => {
            let _ = rx;
            stream_audio(socket, state, redeemed, tx, bitrate).await;
        }
        MediaTicketKind::Video { .. } => {
            let _ = rx;
            stream_video(socket, state, redeemed, tx).await;
        }
        MediaTicketKind::Mic { .. } => {
            stream_mic(socket, state, redeemed, tx, rx).await;
        }
    }
}

/// Stream Opus audio from the configured capture factory.
///
/// Without the `audio` cargo feature the encoder is unavailable, so the lane
/// explains that instead of sending silence. With it, each loop iteration
/// captures one 20 ms frame, encodes it, and paces to real time.
async fn stream_audio(
    mut socket: WebSocket,
    state: Arc<AppState>,
    redeemed: RedeemedMedia,
    mut tx: LaneCipher,
    bitrate: u32,
) {
    let session_generation = redeemed.session_generation;
    #[cfg(feature = "audio")]
    let kind = redeemed.kind.clone();
    #[cfg(feature = "audio")]
    let epoch = redeemed.epoch;
    #[cfg(not(feature = "audio"))]
    let _ = (redeemed.kind, redeemed.epoch);
    let device = redeemed.device;
    let format = redeemed.format;
    let Some(factory) = state.audio_factory() else {
        reject(&mut socket, "audio capture is not configured").await;
        return;
    };

    #[cfg(not(feature = "audio"))]
    {
        let _ = (
            factory,
            bitrate,
            format,
            session_generation,
            &mut tx,
            &mut socket,
        );
        state.audit("audio_denied", Some(&device), serde_json::json!({}));
        reject(
            &mut socket,
            "this build has no Opus encoder (rebuild with --features audio)",
        )
        .await;
    }

    #[cfg(feature = "audio")]
    {
        let opened = {
            let factory = factory.clone();
            tokio::task::spawn_blocking(move || factory.open(format)).await
        };
        let capture = match opened {
            Ok(Ok(capture)) => Arc::new(std::sync::Mutex::new(capture)),
            Ok(Err(error)) => {
                reject(&mut socket, &format!("audio capture failed: {error}")).await;
                return;
            }
            Err(error) => {
                reject(&mut socket, &format!("audio capture task failed: {error}")).await;
                return;
            }
        };
        let mut encoder = match palmpad_media::OpusEncoder::new(format, bitrate) {
            Ok(encoder) => encoder,
            Err(error) => {
                // The factory opened a real capture; a custom AudioSource is
                // not required to stop in Drop, so release it before returning.
                if let Ok(mut capture) = capture.lock() {
                    capture.stop();
                }
                state.audit(
                    "audio_denied",
                    Some(&device),
                    serde_json::json!({ "reason": "encoder_error", "detail": error.to_string() }),
                );
                reject(&mut socket, &format!("opus init failed: {error}")).await;
                return;
            }
        };

        state.audit(
            "audio_stream",
            Some(&device),
            serde_json::json!({ "bitrate": bitrate, "source": "system" }),
        );

        let frame_samples = format.samples_per_frame();
        let period = Duration::from_millis(u64::from(format.frame_ms));
        // Pace against an absolute deadline. Sleeping *after* the work made
        // every frame cost `20 ms + read/encode/send`, so the stream ran
        // ~9% slower than real time and the phone underran every few hundred
        // milliseconds.
        let mut deadline = tokio::time::Instant::now();
        let mut seq: u32 = 0;
        let mut sent: u64 = 0;
        let mut reason = "client_closed";
        let (ping_interval, idle_timeout) = state.ws_heartbeat();
        let mut ping =
            tokio::time::interval_at(tokio::time::Instant::now() + ping_interval, ping_interval);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_inbound = std::time::Instant::now();
        loop {
            if last_inbound.elapsed() >= idle_timeout {
                reason = "heartbeat_timeout";
                break;
            }
            if state.is_revoked(&device.id) {
                reason = "revoked";
                break;
            }
            match state.media_lease_kind(&device.id, session_generation, &kind, epoch) {
                MediaLease::Current => {}
                MediaLease::ControlClosed => {
                    reason = "control_closed";
                    break;
                }
                MediaLease::Superseded => {
                    reason = "superseded";
                    break;
                }
            }
            // `AudioSource` is `Send` but not `Sync`, so the read runs on a
            // blocking worker with the device behind a mutex. This keeps the
            // runtime free and works on both current-thread and multi-thread
            // executors.
            let reader = capture.clone();
            let read = tokio::task::spawn_blocking(move || {
                let mut source = reader
                    .lock()
                    .map_err(|_| palmpad_media::MediaError::Capture("audio poisoned".into()))?;
                let mut samples = vec![0i16; frame_samples];
                let read = source.read(&mut samples)?;
                Ok::<_, palmpad_media::MediaError>((read, samples))
            })
            .await;
            let (read, samples) = match read {
                Ok(Ok(frame)) if frame.0 > 0 => frame,
                Ok(Ok(_)) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
                Ok(Err(error)) => {
                    reason = "capture_error";
                    let _ = socket
                        .send(Message::Text(
                            format!("audio capture failed: {error}").into(),
                        ))
                        .await;
                    break;
                }
                Err(error) => {
                    reason = "capture_error";
                    let _ = socket
                        .send(Message::Text(
                            format!("audio capture task failed: {error}").into(),
                        ))
                        .await;
                    break;
                }
            };
            let packet = match encoder.encode(&samples[..read]) {
                Ok(packet) => packet,
                Err(error) => {
                    tracing::warn!(%error, "opus encode failed");
                    reason = "encode_error";
                    break;
                }
            };
            // The capture read and encode can take a while; check the lease
            // once more right before putting a frame on the wire so a stream
            // that was just superseded does not send another packet.
            if state.is_revoked(&device.id) {
                reason = "revoked";
                break;
            }
            match state.media_lease_kind(&device.id, session_generation, &kind, epoch) {
                MediaLease::Current => {}
                MediaLease::ControlClosed => {
                    reason = "control_closed";
                    break;
                }
                MediaLease::Superseded => {
                    reason = "superseded";
                    break;
                }
            }
            seq = seq.wrapping_add(1);
            let frame = MediaFrame::audio(1, seq, unix_millis(), packet);
            match tx.seal(&frame.encode()) {
                Ok(sealed) => {
                    if socket.send(Message::Binary(sealed.into())).await.is_err() {
                        break;
                    }
                    sent += 1;
                }
                Err(error) => {
                    tracing::warn!(%error, "media frame seal failed");
                    reason = "encode_error";
                    break;
                }
            }
            deadline += period;
            let now = tokio::time::Instant::now();
            // A small overrun is normal: the next frame is due already, so
            // send it immediately and catch up. A long stall (capture
            // underrun, swallowed task) must not replay a whole backlog, so
            // restart the cadence from now if we are far behind.
            if now.duration_since(deadline) > Duration::from_millis(200) {
                deadline = now + period;
            }
            let wait = deadline.saturating_duration_since(now);
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = ping.tick() => {
                    if last_inbound.elapsed() >= idle_timeout {
                        reason = "heartbeat_timeout";
                        break;
                    }
                    if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
                incoming = socket.recv() => {
                    match incoming {
                        None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                        Some(Ok(_)) => {
                            last_inbound = std::time::Instant::now();
                        }
                    }
                }
            }
        }
        if let Ok(mut capture) = capture.lock() {
            capture.stop();
        }
        state.audit(
            "audio_stop",
            Some(&device),
            serde_json::json!({ "frames": sent, "reason": reason }),
        );
        let _ = socket.send(Message::Close(None)).await;
    }
}

/// Stream H.264 Annex-B frames from the configured video backend.
///
/// The watch channel may coalesce frames, so a gap in the backend's monotonic
/// `seq` means the decoder's reference chain is broken: drop frames until an
/// IDR arrives and re-request one. No `pts_ms` is consulted here — the media
/// frame carries this stream's own monotonic clock.
async fn stream_video(
    mut socket: WebSocket,
    state: Arc<AppState>,
    redeemed: RedeemedMedia,
    mut tx: LaneCipher,
) {
    let device = redeemed.device;
    let kind = redeemed.kind.clone();
    let generation = redeemed.session_generation;
    let epoch = redeemed.epoch;
    let MediaTicketKind::Video {
        max_fps: _,
        max_width: _,
        max_height: _,
        bitrate_kbps,
    } = kind
    else {
        unreachable!()
    };
    let Some(backend) = state.video_backend() else {
        reject(&mut socket, "video capture is not configured").await;
        return;
    };
    let frames_rx = backend.frames();
    let cursor_rx = backend.cursor();
    let (cancel, metrics) = state.begin_ws_media(&device.id, kind.clone(), generation, epoch);
    metrics
        .connected
        .store(true, std::sync::atomic::Ordering::Relaxed);
    state.audit(
        "ws_video_start",
        Some(&device),
        serde_json::json!({ "bitrate_kbps": bitrate_kbps }),
    );
    backend.set_bitrate(bitrate_kbps);
    // Watch the pre-connect frame as a baseline: only frames produced after
    // the socket opened are sent, and the first one must be an IDR.
    let mut frames_rx = frames_rx;
    let _ = frames_rx.borrow_and_update();
    backend.request_keyframe();

    if let Some(rx) = cursor_rx.as_ref() {
        let value = match rx.borrow().as_ref() {
            Some(cursor) => serde_json::json!({
                "available": true,
                "x": cursor.x,
                "y": cursor.y,
                "visible": cursor.visible,
            }),
            None => serde_json::json!({
                "available": true, "x": 0.0, "y": 0.0, "visible": false,
            }),
        };
        state.push_to_device(
            &device.id,
            palmpad_core::ControlMessage::Config(palmpad_core::Config {
                key: "cursor".into(),
                value,
            }),
        );
    } else {
        state.push_to_device(
            &device.id,
            palmpad_core::ControlMessage::Config(palmpad_core::Config {
                key: "cursor".into(),
                value: serde_json::json!({ "available": false }),
            }),
        );
    }

    let started = std::time::Instant::now();
    state.broadcast_rtc_config();
    let mut seq: u32 = 0;
    let mut sent: u64 = 0;
    let mut bytes_sent: u64 = 0;
    let mut last_backend_seq: Option<u64> = None;
    let mut need_keyframe = true;
    let mut last_cursor: Option<(f32, f32, bool)> = None;
    let mut last_cursor_at = std::time::Instant::now();
    let mut reason: String = "client_closed".into();
    let mut cancel = cancel;
    let mut check = tokio::time::interval(std::time::Duration::from_millis(250));
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_keyframe_request = std::time::Instant::now() - Duration::from_millis(1_000);
    // Server-side liveness: a static screen produces no frames and a half-open
    // Wi-Fi socket produces no Close, so ping every interval and drop after
    // the idle timeout without any inbound traffic (Pong/requests).
    let (ping_interval, idle_timeout) = state.ws_heartbeat();
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + ping_interval, ping_interval);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_inbound = std::time::Instant::now();

    // Cheap per-frame lease check: revoked, stale session or a removed scope
    // must stop the stream even between the 250 ms check ticks.
    let video_lease_ok = || {
        !state.is_revoked(&device.id)
            && matches!(
                state.media_lease_kind(&device.id, generation, &kind, epoch),
                MediaLease::Current
            )
            && state
                .devices
                .find_by_id(&device.id)
                .is_some_and(|d| d.has_scope("video"))
    };

    // Cursor moves at pointer speed; piggyback on the frame path (~33 ms at
    // 30 fps) and also run from the check tick so a paused capture still
    // follows the pointer.
    let push_cursor = |last_cursor: &mut Option<(f32, f32, bool)>,
                       last_at: &mut std::time::Instant| {
        let Some(rx) = cursor_rx.as_ref() else { return };
        let Some(cursor) = *rx.borrow() else { return };
        let now = std::time::Instant::now();
        let triple = (cursor.x, cursor.y, cursor.visible);
        if now.duration_since(*last_at) < Duration::from_millis(33) || *last_cursor == Some(triple)
        {
            return;
        }
        state.push_to_device(
            &device.id,
            palmpad_core::ControlMessage::Config(palmpad_core::Config {
                key: "cursor".into(),
                value: serde_json::json!({
                    "available": true,
                    "x": cursor.x,
                    "y": cursor.y,
                    "visible": cursor.visible,
                }),
            }),
        );
        *last_cursor = Some(triple);
        *last_at = now;
    };

    'stream: loop {
        tokio::select! {
            Some(why) = cancel.recv() => {
                reason = why;
                break 'stream;
            }
            changed = frames_rx.changed() => {
                if changed.is_err() {
                    reason = "sharing_stopped".into();
                    break 'stream;
                }
                if !video_lease_ok() {
                    reason = "permission".into();
                    break 'stream;
                }
                let Some(frame) = frames_rx.borrow_and_update().clone() else {
                    continue;
                };
                if let Some(previous) = last_backend_seq {
                    if frame.seq != previous.wrapping_add(1) && !frame.keyframe {
                        // Reference chain broken by a coalesced frame or a
                        // backend restart; wait for the next IDR. An IDR itself
                        // is always safe to send even after a gap.
                        need_keyframe = true;
                        last_backend_seq = Some(frame.seq);
                        if last_keyframe_request.elapsed() >= Duration::from_millis(500) {
                            backend.request_keyframe();
                            last_keyframe_request = std::time::Instant::now();
                        }
                        continue;
                    }
                }
                last_backend_seq = Some(frame.seq);
                if need_keyframe && !frame.keyframe {
                    if last_keyframe_request.elapsed() >= Duration::from_millis(500) {
                        backend.request_keyframe();
                        last_keyframe_request = std::time::Instant::now();
                    }
                    continue;
                }
                need_keyframe = false;
                let payload = palmpad_protocol::MediaFrame::video(
                    1,
                    seq,
                    started.elapsed().as_millis() as u64,
                    frame.keyframe,
                    frame.width,
                    frame.height,
                    frame.data.clone(),
                );
                let sealed = match tx.seal(&payload.encode()) {
                    Ok(sealed) => sealed,
                    Err(error) => {
                        tracing::warn!(%error, "video media frame seal failed");
                        reason = "encode_error".into();
                        break 'stream;
                    }
                };
                if socket.send(Message::Binary(sealed.into())).await.is_err() {
                    break 'stream;
                }
                seq = seq.wrapping_add(1);
                sent += 1;
                bytes_sent += frame.data.len() as u64;
                metrics.frames_sent.store(sent, std::sync::atomic::Ordering::Relaxed);
                metrics.bytes_sent.store(bytes_sent, std::sync::atomic::Ordering::Relaxed);
                if frame.keyframe {
                    metrics.keyframes_sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                push_cursor(&mut last_cursor, &mut last_cursor_at);
            }
            incoming = socket.recv() => {
                match incoming {
                    None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break 'stream,
                    Some(Ok(Message::Binary(bytes))) => {
                        last_inbound = std::time::Instant::now();
                        // A phone may request an IDR on this socket too. Only
                        // a real H.264 frame counts, and the host-wide
                        // throttle coalesces it with the control lane so a
                        // broken client cannot force a full-frame re-encode
                        // per message.
                        let is_video = palmpad_protocol::MediaFrame::decode(&bytes)
                            .is_ok_and(|frame| frame.kind == palmpad_protocol::KIND_VIDEO_H264);
                        if is_video && state.request_video_keyframe() {
                            last_keyframe_request = std::time::Instant::now();
                        }
                    }
                    Some(Ok(_)) => {
                        last_inbound = std::time::Instant::now();
                    }
                }
            }
            _ = ping.tick() => {
                if last_inbound.elapsed() >= idle_timeout {
                    reason = "heartbeat_timeout".into();
                    break 'stream;
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break 'stream;
                }
            }
            _ = check.tick() => {
                if last_inbound.elapsed() >= idle_timeout {
                    reason = "heartbeat_timeout".into();
                    break 'stream;
                }
                if state.is_revoked(&device.id) {
                    reason = "revoked".into();
                    break 'stream;
                }
                match state.media_lease_kind(&device.id, generation, &kind, epoch) {
                    MediaLease::Current => {}
                    MediaLease::ControlClosed => {
                        reason = "control_closed".into();
                        break 'stream;
                    }
                    MediaLease::Superseded => {
                        reason = "superseded".into();
                        break 'stream;
                    }
                }
                if !state.video_status().enabled {
                    reason = "sharing_stopped".into();
                    break 'stream;
                }
                push_cursor(&mut last_cursor, &mut last_cursor_at);
            }
        }
    }
    metrics
        .connected
        .store(false, std::sync::atomic::Ordering::Relaxed);
    state.finish_ws_media(&device.id, &kind, generation, epoch);
    state.broadcast_rtc_config();
    state.audit(
        "ws_video_stop",
        Some(&device),
        serde_json::json!({ "frames": sent, "reason": &reason }),
    );
    let _ = socket.send(Message::Close(None)).await;
}

/// Receive 48 kHz mono s16le PCM frames from the phone and write them into the
/// host's virtual microphone. Without the `audio` feature the lane explains
/// that the build cannot accept a microphone.
async fn stream_mic(
    mut socket: WebSocket,
    state: Arc<AppState>,
    redeemed: RedeemedMedia,
    #[cfg_attr(not(feature = "audio"), allow(unused_mut))] mut _tx: LaneCipher,
    #[cfg_attr(not(feature = "audio"), allow(unused_mut, unused_variables))] mut rx: LaneCipher,
) {
    let device = redeemed.device;
    let kind = redeemed.kind.clone();
    let generation = redeemed.session_generation;
    let epoch = redeemed.epoch;
    #[cfg(not(feature = "audio"))]
    {
        reject(
            &mut socket,
            "this build has no PCM decoder (rebuild with --features audio)",
        )
        .await;
        let _ = (device, kind, generation, epoch, &mut rx, &state);
        return;
    }
    #[cfg(feature = "audio")]
    {
        if !state.mic_supported() {
            reject(&mut socket, "virtual microphone is not available").await;
            return;
        }
        let (cancel, metrics) = state.begin_ws_media(&device.id, kind.clone(), generation, epoch);
        metrics
            .connected
            .store(true, std::sync::atomic::Ordering::Relaxed);
        state.audit("ws_mic_start", Some(&device), serde_json::json!({}));
        state.broadcast_rtc_config();

        #[cfg(feature = "audio")]
        let mut sink: Option<Box<dyn palmpad_media::AudioSink>>;
        #[cfg(not(feature = "audio"))]
        let mut sink: Option<Box<dyn palmpad_media::AudioSink>> = None;
        #[cfg(feature = "audio")]
        let mut owner_epoch: Option<u64> = None;

        #[cfg(feature = "audio")]
        {
            // The media ticket is an explicit user intent to capture; claim the
            // exclusive lease and open one lightweight writer bound to our epoch.
            // No PCM is written until the first valid frame arrives.
            let setup: Result<(u64, Box<dyn palmpad_media::AudioSink>), String> = async {
                let owner = state
                    .acquire_mic(
                        &device.id,
                        generation,
                        crate::state::MicTransport::Ws,
                        epoch,
                    )
                    .map_err(|code| format!("microphone lease refused: {code}"))?;
                owner_epoch = Some(owner);
                let mic = state
                    .virtual_mic()
                    .ok_or_else(|| "virtual microphone is not available".to_owned())?;
                let mic_for_start = mic.clone();
                match tokio::task::spawn_blocking(move || mic_for_start.ensure_started()).await {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => return Err(format!("virtual mic start failed: {error}")),
                    Err(error) => return Err(format!("virtual mic start task failed: {error}")),
                }
                match tokio::task::spawn_blocking(move || {
                    mic.open_writer(palmpad_media::AudioFormat::VOICE, owner)
                })
                .await
                {
                    Ok(Ok(writer)) => Ok((owner, writer)),
                    Ok(Err(error)) => Err(format!("virtual mic writer failed: {error}")),
                    Err(error) => Err(format!("virtual mic writer task failed: {error}")),
                }
            }
            .await;
            match setup {
                Ok((owner, writer)) => {
                    owner_epoch = Some(owner);
                    sink = Some(writer);
                }
                Err(error) => {
                    tracing::warn!(%error, "ws microphone setup failed");
                    if let Some(owner) = owner_epoch.take() {
                        state.release_mic(
                            &device.id,
                            generation,
                            crate::state::MicTransport::Ws,
                            owner,
                        );
                    }
                    metrics
                        .connected
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    state.finish_ws_media(&device.id, &kind, generation, epoch);
                    state.broadcast_rtc_config();
                    reject(&mut socket, &error).await;
                    return;
                }
            }
        }

        let mut cancel = cancel;
        let mut packets: u64 = 0;
        let mut bytes: u64 = 0;
        let mut reason: String = "client_closed".into();
        #[cfg(feature = "audio")]
        let mut pcm_buf: Vec<i16> = vec![0i16; 960];
        let mut check = tokio::time::interval(std::time::Duration::from_millis(250));
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let (ping_interval, idle_timeout) = state.ws_heartbeat();
        let mut ping =
            tokio::time::interval_at(tokio::time::Instant::now() + ping_interval, ping_interval);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_inbound = std::time::Instant::now();

        'stream: loop {
            tokio::select! {
                Some(why) = cancel.recv() => {
                    reason = why;
                    break 'stream;
                }
                incoming = socket.recv() => {
                    match incoming {
                        None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break 'stream,
                        Some(Ok(Message::Binary(data))) => {
                            last_inbound = std::time::Instant::now();
                            if state.is_revoked(&device.id)
                                || !matches!(
                                    state.media_lease_kind(&device.id, generation, &kind, epoch),
                                    MediaLease::Current
                                )
                                || !state.devices.find_by_id(&device.id).is_some_and(|d| d.has_scope("mic"))
                            {
                                reason = "permission".into();
                                break 'stream;
                            }
                            let opened = match rx.open(&data) {
                                Ok(opened) => opened,
                                Err(_) => continue,
                            };
                            let Ok(frame) = palmpad_protocol::MediaFrame::decode(&opened) else {
                                continue;
                            };
                            if frame.kind != palmpad_protocol::KIND_MIC_PCM16
                                || !palmpad_protocol::MediaFrame::mic_payload_valid(&frame.payload)
                            {
                                continue;
                            }
                            #[cfg(feature = "audio")]
                            {
                                if owner_epoch.is_some()
                                    && !state.mic_owner_matches(
                                        &device.id,
                                        generation,
                                        crate::state::MicTransport::Ws,
                                        epoch,
                                    )
                                {
                                    reason = "preempted".into();
                                    break 'stream;
                                }
                                if let Some(sink) = sink.as_mut() {
                                    let (pairs, _): (&[[u8; 2]], &[u8]) =
                                        frame.payload.as_chunks::<2>();
                                    if pcm_buf.len() < pairs.len() {
                                        pcm_buf.resize(pairs.len(), 0);
                                    }
                                    for (dst, pair) in pcm_buf.iter_mut().zip(pairs.iter()) {
                                        *dst = i16::from_le_bytes(*pair);
                                    }
                                    let count = pairs.len();
                                    let stream_epoch = owner_epoch.unwrap_or(0);
                                    state.audio_engine().process_phone_mic_i16_stream(
                                        &mut pcm_buf[..count],
                                        stream_epoch,
                                    );
                                    if let Err(error) = sink.write(&pcm_buf[..count]) {
                                        tracing::warn!(%error, "virtual mic write failed");
                                        reason = "mic_error".into();
                                        break 'stream;
                                    }
                                }
                            }
                            packets += 1;
                            bytes += frame.payload.len() as u64;
                            metrics
                                .mic_packets_received
                                .store(packets, std::sync::atomic::Ordering::Relaxed);
                            metrics
                                .mic_bytes_received
                                .store(bytes, std::sync::atomic::Ordering::Relaxed);
                        }
                        Some(Ok(_)) => {
                            last_inbound = std::time::Instant::now();
                        }
                    }
                }
                _ = ping.tick() => {
                    if last_inbound.elapsed() >= idle_timeout {
                        reason = "heartbeat_timeout".into();
                        break 'stream;
                    }
                    if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break 'stream;
                    }
                }
                _ = check.tick() => {
                    if last_inbound.elapsed() >= idle_timeout {
                        reason = "heartbeat_timeout".into();
                        break 'stream;
                    }
                    if state.is_revoked(&device.id) {
                        reason = "revoked".into();
                        break 'stream;
                    }
                    match state.media_lease_kind(&device.id, generation, &kind, epoch) {
                        MediaLease::Current => {}
                        MediaLease::ControlClosed => {
                            reason = "control_closed".into();
                            break 'stream;
                        }
                        MediaLease::Superseded => {
                            reason = "superseded".into();
                            break 'stream;
                        }
                    }
                    if !state.mic_supported() {
                        reason = "mic_unavailable".into();
                        break 'stream;
                    }
                    let has_scope = state
                        .devices
                        .find_by_id(&device.id)
                        .is_some_and(|d| d.has_scope("mic"));
                    if !has_scope {
                        reason = "permission".into();
                        break 'stream;
                    }
                    #[cfg(feature = "audio")]
                    if owner_epoch.is_some()
                        && !state.mic_owner_matches(
                            &device.id,
                            generation,
                            crate::state::MicTransport::Ws,
                            epoch,
                        )
                    {
                        reason = "preempted".into();
                        break 'stream;
                    }
                }
            }
        }
        if let Some(sink) = sink.as_mut() {
            sink.stop();
        }
        #[cfg(feature = "audio")]
        if let Some(owner) = owner_epoch.take() {
            state.release_mic(
                &device.id,
                generation,
                crate::state::MicTransport::Ws,
                owner,
            );
        }
        metrics
            .connected
            .store(false, std::sync::atomic::Ordering::Relaxed);
        state.finish_ws_media(&device.id, &kind, generation, epoch);
        state.broadcast_rtc_config();
        state.audit(
            "ws_mic_stop",
            Some(&device),
            serde_json::json!({ "packets": packets, "reason": &reason }),
        );
        let _ = socket.send(Message::Close(None)).await;
    }
}

async fn reject(socket: &mut WebSocket, reason: &str) {
    let _ = socket.send(Message::Text(reason.to_string().into())).await;
    let _ = socket.send(Message::Close(None)).await;
}

#[cfg(feature = "audio")]
fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}
