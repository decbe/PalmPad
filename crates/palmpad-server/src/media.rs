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
#[cfg(feature = "audio")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::response::Response;
use palmpad_core::AudioCodec;
use palmpad_crypto::{Direction, LaneCipher};
#[cfg(feature = "audio")]
use palmpad_protocol::MediaFrame;

#[cfg(feature = "audio")]
use crate::state::MediaLease;
use crate::state::{AppState, MediaTicketKind, RedeemedMedia};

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
    let (tx, _rx) = match LaneCipher::for_peer(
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
        MediaTicketKind::Audio { bitrate, codec } => {
            stream_audio(socket, state, redeemed, tx, bitrate, codec).await;
        }
    }
}

/// Stream audio from the configured capture factory.
///
/// Without the `audio` cargo feature the encoder is unavailable, so the lane
/// explains that instead of sending silence. With it, each loop iteration
/// captures one 20 ms frame, encodes it (Opus) or packs it (PCM s16le), and
/// paces to real time.
async fn stream_audio(
    mut socket: WebSocket,
    state: Arc<AppState>,
    redeemed: RedeemedMedia,
    mut tx: LaneCipher,
    bitrate: u32,
    codec: AudioCodec,
) {
    let session_generation = redeemed.session_generation;
    let audio_epoch = redeemed.audio_epoch;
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
            codec,
            format,
            session_generation,
            audio_epoch,
            &mut tx,
            &mut socket,
        );
        state.audit("audio_denied", Some(&device), serde_json::json!({}));
        reject(
            &mut socket,
            "this build has no audio encoder (rebuild with --features audio)",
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
        let mut encoder = if codec == AudioCodec::Opus {
            match palmpad_media::OpusEncoder::new(format, bitrate) {
                Ok(encoder) => Some(encoder),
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
            }
        } else {
            None
        };

        state.audit(
            "audio_stream",
            Some(&device),
            serde_json::json!({ "bitrate": bitrate, "source": "system", "codec": codec }),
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
        loop {
            if state.is_revoked(&device.id) {
                reason = "revoked";
                break;
            }
            match state.media_lease(&device.id, session_generation, audio_epoch) {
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
            let packet: Option<Vec<u8>> = if codec == AudioCodec::Opus {
                let encoder = encoder.as_mut().expect("opus encoder initialized");
                match encoder.encode(&samples[..read]) {
                    Ok(packet) => Some(packet),
                    Err(error) => {
                        tracing::warn!(%error, "opus encode failed");
                        reason = "encode_error";
                        break;
                    }
                }
            } else {
                None
            };
            // The capture read and encode can take a while; check the lease
            // once more right before putting a frame on the wire so a stream
            // that was just superseded does not send another packet.
            if state.is_revoked(&device.id) {
                reason = "revoked";
                break;
            }
            match state.media_lease(&device.id, session_generation, audio_epoch) {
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
            let frame = match packet {
                Some(packet) => MediaFrame::audio(1, seq, unix_millis(), packet),
                None => MediaFrame::pcm(1, seq, unix_millis(), &samples[..read]),
            };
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
                incoming = socket.recv() => {
                    match incoming {
                        None | Some(Ok(Message::Close(_))) | Some(Err(_)) => break,
                        Some(Ok(_)) => {}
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
