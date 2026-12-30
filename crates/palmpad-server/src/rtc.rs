//! WebRTC media-session manager.
//!
//! Signaling arrives on the Noise-encrypted control lane (`rtc_offer` /
//! `rtc_answer`). The host binds one ephemeral UDP socket per session, accepts
//! the browser's sendonly/recvonly SDP via `palmpad-webrtc`, and pumps encoded
//! H.264 frames from the configured [`VideoBackend`] into the RTC writer while
//! enforcing the control-session lease, device scope, and desktop share gate.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(feature = "audio")]
use std::sync::atomic::AtomicBool;
#[cfg(feature = "audio")]
use std::sync::Mutex;

use palmpad_core::{ControlMessage, RtcAnswer, RtcError, RtcOffer, RtcStop};
use palmpad_media::video::{EncodedVideoFrame, UnsupportedVideoBackend, VideoBackend, VideoCursor};
#[cfg(feature = "audio")]
use palmpad_media::{AudioFormat, AudioSourceFactory};
use palmpad_webrtc::{HostOutput, MediaSample, OfferSummary, RtcHost};
use tokio::net::UdpSocket;
use tokio::sync::watch;

use crate::devices::Device;
use crate::rtc_gate::{FrameDecision, KeyframeThrottle, RtcFrameGate};
use crate::state::{AppState, MicTransport, RtcMetrics};

/// Why an RTC session ended, for audit/UI.
struct SessionArgs {
    state: Arc<AppState>,
    device_id: String,
    generation: u64,
    rtc_id: u64,
    request_id: Option<String>,
    socket: UdpSocket,
    host: RtcHost,
    backend: Arc<dyn VideoBackend>,
    frames_rx: watch::Receiver<Option<Arc<EncodedVideoFrame>>>,
    cursor_rx: Option<watch::Receiver<Option<VideoCursor>>>,
    audio_feed: Option<AudioFeed>,
    mic_feed: Option<MicFeed>,
    bitrate_cap_kbps: u32,
    metrics: RtcMetrics,
    cancel_rx: tokio::sync::oneshot::Receiver<String>,
}

fn rtc_error(request_id: Option<String>, code: &str, message: impl Into<String>) -> ControlMessage {
    ControlMessage::RtcError(RtcError {
        request_id,
        code: code.to_owned(),
        message: message.into(),
    })
}

/// Handle one `rtc_offer` control message.
pub async fn handle_offer(
    state: Arc<AppState>,
    device: &Device,
    generation: u64,
    offer: RtcOffer,
    peer: Option<SocketAddr>,
) -> ControlMessage {
    let request_id = offer.request_id.clone();
    let summary: OfferSummary = match palmpad_webrtc::inspect_offer(&offer.sdp) {
        Ok(summary) => summary,
        Err(error) => return rtc_error(request_id, "bad_offer", error.to_string()),
    };
    if !summary.has_video && !summary.has_audio && !summary.has_mic {
        return rtc_error(
            request_id,
            "bad_offer",
            "offer has no video, audio or mic m-line",
        );
    }
    if summary.has_video && !device.has_scope("video") {
        state.audit(
            "rtc_denied",
            Some(device),
            serde_json::json!({ "scope": "video" }),
        );
        return rtc_error(request_id, "permission", "device lacks scope: video");
    }
    if summary.has_audio && !device.has_scope("audio") {
        state.audit(
            "rtc_denied",
            Some(device),
            serde_json::json!({ "scope": "audio" }),
        );
        return rtc_error(request_id, "permission", "device lacks scope: audio");
    }
    if summary.has_mic && !device.has_scope("mic") {
        state.audit(
            "rtc_denied",
            Some(device),
            serde_json::json!({ "scope": "mic" }),
        );
        return rtc_error(request_id, "permission", "device lacks scope: mic");
    }
    // Check audio/mic backends and the control session before the passive
    // screen-share request: a rejected mic/audio offer must not pop up the
    // system ScreenCast picker or turn sharing on.
    if summary.has_audio && !(cfg!(feature = "audio") && state.audio_factory().is_some()) {
        return rtc_error(
            request_id,
            "audio_unavailable",
            "audio capture is not configured on this host",
        );
    }
    if summary.has_mic && !state.mic_supported() {
        state.audit(
            "rtc_denied",
            Some(device),
            serde_json::json!({ "reason": "mic_unavailable" }),
        );
        return rtc_error(
            request_id,
            "mic_unavailable",
            "virtual microphone is not available on this host",
        );
    }
    if !state.session_current(&device.id, generation) {
        return rtc_error(
            request_id,
            "not_ready",
            "control session is not current; reconnect the phone",
        );
    }
    let backend = if summary.has_video {
        let Some(backend) = state.video_backend() else {
            return rtc_error(
                request_id,
                "rtc_unavailable",
                "the host has no video backend configured",
            );
        };
        let status = backend.status();
        if !status.available {
            return rtc_error(
                request_id,
                "rtc_unavailable",
                "screen capture is not available on this host",
            );
        }
        if !status.enabled {
            // Opening the screen viewer on the phone is the passive permission
            // request: start the desktop share flow now (on Linux this opens
            // the system ScreenCast picker) instead of rejecting the offer and
            // sending the user hunting for a switch on the PC. The offer is
            // answered below; frames begin as soon as the desktop user
            // approves, and the session ends with `capture_denied` if the
            // prompt is cancelled or fails.
            tracing::info!(device = %device.name, "phone requested screen sharing");
            if !state.ensure_video_sharing(device) {
                return rtc_error(
                    request_id,
                    "capture_denied",
                    "screen sharing could not be started on the host",
                );
            }
        }
        backend
    } else {
        // Audio/mic-only sessions do not need screen sharing to be enabled.
        state
            .video_backend()
            .unwrap_or_else(UnsupportedVideoBackend::shared)
    };
    let status = backend.status();

    // Bind the UDP socket to the local interface the phone reached on the
    // control connection (falling back to the advertised/routed host). A
    // multi-homed host like a VM with both a Wi-Fi LAN address and a virtual
    // bridge can have several addresses; advertising one the phone cannot
    // route to makes every ICE check fail. str0m also matches incoming STUN
    // destination addresses against the advertised candidate, so the socket
    // bind and advertised candidate must be the same concrete IP.
    let bind_ip = select_rtc_ip_for_peer(&state.host, peer);
    let socket = match UdpSocket::bind((bind_ip, 0)).await {
        Ok(socket) => socket,
        Err(error) => {
            tracing::warn!(%error, %bind_ip, "cannot bind RTC UDP socket");
            return rtc_error(request_id, "rtc_unavailable", "cannot bind a UDP socket");
        }
    };
    let port = match socket.local_addr() {
        Ok(addr) => addr.port(),
        Err(error) => {
            tracing::warn!(%error, "RTC socket has no local address");
            return rtc_error(request_id, "rtc_unavailable", "cannot read the UDP socket");
        }
    };
    let local_addrs = vec![SocketAddr::from((bind_ip, port))];
    // Advertise the level matching the host's configured capture cap. The
    // media encoder picks its SPS level from the same cap, so the answer and
    // bitstream stay consistent for 720p/1080p/2K.
    let profile_width = status.max_width.max(status.width);
    let profile_height = status.max_height.max(status.height);
    let h264_profile =
        palmpad_webrtc::h264_profile_level_id_for_size(profile_width, profile_height);
    let (host, answer, summary) =
        match RtcHost::accept_offer_with_h264_profile(&offer.sdp, &local_addrs, h264_profile) {
            Ok(accepted) => accepted,
            Err(error) => {
                state.audit(
                    "rtc_denied",
                    Some(device),
                    serde_json::json!({ "reason": error.to_string() }),
                );
                return rtc_error(request_id, "bad_offer", error.to_string());
            }
        };

    let bitrate_cap = offer
        .options
        .as_ref()
        .and_then(|options| options.max_bitrate_kbps)
        .map(|kbps| kbps.clamp(300, 12_000))
        .unwrap_or_else(|| status.bitrate_kbps.clamp(300, 12_000));
    let initial_bitrate = status.bitrate_kbps.clamp(300, bitrate_cap);
    backend.set_bitrate(initial_bitrate);

    let metrics = RtcMetrics::default();
    metrics
        .bitrate_kbps
        .store(initial_bitrate, Ordering::Relaxed);
    #[cfg(feature = "audio")]
    let mut audio_feed: Option<AudioFeed> = None;
    #[cfg(not(feature = "audio"))]
    let audio_feed: Option<AudioFeed> = None;
    #[cfg(feature = "audio")]
    if summary.has_audio {
        // Music-grade capture for the sink-monitor lane: stereo at 96 kbps
        // keeps music audible over WiFi; the mono VOICE fallback covers the
        // macOS backend, whose FFI only captures mono. In-band FEC (enabled
        // in `OpusEncoder::new` above 64 kbps) plus the browser's Opus PLC
        // absorb the burst loss that made the old 48 kbps mono feed brittle.
        audio_feed = match start_audio_feed(state.clone(), AudioFormat::MUSIC, 96_000).await {
            Ok(feed) => Some(feed),
            Err(stereo_error) => {
                match start_audio_feed(state.clone(), AudioFormat::VOICE, 64_000).await {
                    Ok(feed) => Some(feed),
                    Err(error) => {
                        state.audit(
                            "rtc_denied",
                            Some(device),
                            serde_json::json!({
                                "reason": "audio_capture_failed",
                                "detail": error,
                                "stereo_detail": stereo_error,
                            }),
                        );
                        return rtc_error(request_id, "audio_unavailable", error);
                    }
                }
            }
        };
    }
    let rtc_id = state.next_rtc_id();
    // A successful mic offer is an implicit client-grant for legacy clients
    // that do not report `mic_permission`; the node lifecycle will start the
    // virtual microphone before the first audio packet arrives.
    let mut mic_feed: Option<MicFeed> = None;
    #[cfg(feature = "audio")]
    if summary.has_mic {
        match MicFeed::new_decoder(
            state.clone(),
            device.id.clone(),
            generation,
            rtc_id,
            AudioFormat::VOICE,
        ) {
            Ok(feed) => mic_feed = Some(feed),
            Err(error) => {
                if let Some(feed) = audio_feed.as_ref() {
                    feed.stop();
                }
                state.audit(
                    "rtc_denied",
                    Some(device),
                    serde_json::json!({
                        "reason": "mic_unavailable",
                        "detail": error,
                    }),
                );
                return rtc_error(request_id, "mic_unavailable", error);
            }
        }
    }
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
    if !state.begin_rtc(
        &device.id,
        generation,
        rtc_id,
        summary.has_video,
        summary.has_audio,
        summary.has_mic,
        cancel_tx,
        metrics.clone(),
    ) {
        if let Some(feed) = audio_feed.as_ref() {
            feed.stop();
        }
        if let Some(mut feed) = mic_feed.take() {
            feed.stop();
        }
        return rtc_error(
            request_id,
            "not_ready",
            "control session is not current; reconnect the phone",
        );
    }
    #[cfg(feature = "audio")]
    if summary.has_mic {
        match state.acquire_mic(&device.id, generation, MicTransport::Rtc, rtc_id) {
            Ok(owner_epoch) => {
                let mic = state.virtual_mic();
                let started: Result<(), String> = match mic {
                    None => Err("virtual microphone is not available".into()),
                    Some(mic) => {
                        let mic_for_start = mic.clone();
                        match tokio::task::spawn_blocking(move || mic_for_start.ensure_started())
                            .await
                        {
                            Ok(Ok(())) => match mic.open_writer(AudioFormat::VOICE, owner_epoch) {
                                Ok(sink) => {
                                    if let Some(feed) = mic_feed.as_mut() {
                                        feed.owner_epoch = owner_epoch;
                                        feed.sink = Some(sink);
                                        Ok(())
                                    } else {
                                        drop(sink);
                                        Err("mic feed missing".into())
                                    }
                                }
                                Err(error) => Err(format!("virtual mic writer failed: {error}")),
                            },
                            Ok(Err(error)) => Err(error.to_string()),
                            Err(error) => Err(format!("virtual mic start task failed: {error}")),
                        }
                    }
                };
                if let Err(error) = started {
                    if let Some(feed) = audio_feed.as_ref() {
                        feed.stop();
                    }
                    if let Some(feed) = mic_feed.as_mut() {
                        feed.stop();
                    }
                    state.release_mic(&device.id, generation, MicTransport::Rtc, rtc_id);
                    state.finish_rtc(&device.id, rtc_id);
                    return rtc_error(request_id, "mic_unavailable", error);
                }
            }
            Err(reason) => {
                if let Some(feed) = audio_feed.as_ref() {
                    feed.stop();
                }
                if let Some(feed) = mic_feed.as_mut() {
                    feed.stop();
                }
                state.finish_rtc(&device.id, rtc_id);
                let code = if reason == "not_ready" {
                    "not_ready"
                } else {
                    "permission"
                };
                return rtc_error(request_id, code, "microphone ownership was refused");
            }
        }
    }

    let frames_rx = backend.frames();
    let cursor_rx = if summary.has_video {
        backend.cursor()
    } else {
        None
    };
    let device_id = device.id.clone();
    state.audit(
        "rtc_start",
        Some(device),
        serde_json::json!({
            "request_id": request_id,
            "video": summary.has_video,
            "audio": summary.has_audio,
            "mic": summary.has_mic,
            "max_bitrate_kbps": bitrate_cap,
        }),
    );
    tracing::info!(
        device = %device.name,
        port,
        bind_ip = %bind_ip,
        video = summary.has_video,
        audio = summary.has_audio,
        mic = summary.has_mic,
        "RTC session started"
    );

    let task_state = state.clone();
    let task_request_id = request_id.clone();
    tokio::spawn(async move {
        let args = SessionArgs {
            state: task_state,
            device_id,
            generation,
            rtc_id,
            request_id: task_request_id,
            socket,
            host,
            backend,
            frames_rx,
            cursor_rx,
            audio_feed,
            mic_feed,
            bitrate_cap_kbps: bitrate_cap,
            metrics,
            cancel_rx,
        };
        run_session(args).await;
    });
    state.broadcast_rtc_config();

    ControlMessage::RtcAnswer(RtcAnswer {
        request_id,
        sdp: answer.to_sdp_string(),
    })
}

/// Handle the phone closing its viewer.
pub fn handle_stop(state: &Arc<AppState>, device: &Device, stop: &RtcStop) -> ControlMessage {
    state.cancel_rtc(&device.id, "client");
    state.audit(
        "rtc_stop_request",
        Some(device),
        serde_json::json!({ "request_id": stop.request_id }),
    );
    state.broadcast_rtc_config();
    palmpad_core::ControlMessage::Config(palmpad_core::Config {
        key: "rtc".into(),
        value: state.rtc_config_json(),
    })
}

/// Cancel any active RTC session when the desktop side changes sharing.
pub fn on_sharing_changed(state: &Arc<AppState>, enabled: bool) {
    state.update_video_grace();
    if !enabled {
        state.cancel_rtc_video("sharing_stopped");
        state.cancel_ws_media_video("sharing_stopped");
    }
    state.broadcast_rtc_config();
}

async fn run_session(args: SessionArgs) {
    let SessionArgs {
        state,
        device_id,
        generation,
        rtc_id,
        request_id,
        socket,
        mut host,
        backend,
        mut frames_rx,
        mut cursor_rx,
        mut audio_feed,
        mut mic_feed,
        bitrate_cap_kbps,
        metrics,
        mut cancel_rx,
    } = args;

    let started = Instant::now();
    let mut next_timeout = started + Duration::from_millis(50);
    let mut disconnect_deadline: Option<Instant> = None;
    let mut connect_deadline: Option<Instant> = Some(started + state.rtc_connect_timeout());
    let mut video_gate = RtcFrameGate::new();
    let mut keyframe_throttle = KeyframeThrottle::new();
    // Set by `pump` when ICE transitions to connected. On that transition all
    // pre-connect frames are stale: a cached IDR may be followed by P-frames
    // referencing frames we never sent, so drop them and start fresh with an
    // IDR produced after the connect-time keyframe request.
    let mut ice_just_connected = false;
    let mut last_bitrate_kbps: Option<u32> = None;
    let mut last_cursor: Option<VideoCursor> = None;
    let mut last_cursor_at: Option<Instant> = None;
    let mut frames_sent: u64 = 0;
    let mut bytes_sent: u64 = 0;
    let mut audio_packets_sent: u64 = 0;
    let mut audio_bytes_sent: u64 = 0;
    let mut audio_pts_us: u64 = 0;
    let mut bump = tokio::time::interval(Duration::from_millis(500));
    bump.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut buf = vec![0u8; 2048];
    let local_addr = socket
        .local_addr()
        .unwrap_or_else(|_| SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)));

    if host.has_video() {
        let initial = cursor_rx.as_ref().and_then(|rx| *rx.borrow());
        let value = match initial {
            Some(cursor) => serde_json::json!({
                "available": true,
                "x": cursor.x,
                "y": cursor.y,
                "visible": cursor.visible,
            }),
            None if cursor_rx.is_some() => serde_json::json!({
                "available": true,
                "x": 0.0,
                "y": 0.0,
                "visible": false,
            }),
            None => serde_json::json!({ "available": false }),
        };
        state.push_to_device(
            &device_id,
            ControlMessage::Config(palmpad_core::Config {
                key: "cursor".into(),
                value,
            }),
        );
    }

    let reason = 'session: loop {
        if ice_just_connected {
            ice_just_connected = false;
            // Consume the pre-connect value of the watch channel as our
            // baseline. `changed()` will now only fire for frames produced
            // after this point, so the first keyframe we receive is genuinely
            // fresh — no dependence on `pts_ms`, which can wrap when the
            // encoder is rebuilt on a bitrate/resolution change.
            let _ = frames_rx.borrow_and_update();
            if host.has_video() {
                // Reset the reference chain and request the IDR *after*
                // consuming the baseline so a synchronous IDR produced by the
                // backend cannot be mistaken for a stale pre-connect frame.
                video_gate.reset_for_connect();
                let now = Instant::now();
                keyframe_throttle.force(now);
                backend.request_keyframe();
            }
        }
        tokio::select! {
            received = socket.recv_from(&mut buf) => {
                if let Ok((len, source)) = received {
                    let now = Instant::now();
                    if let Err(error) = host.handle_datagram(now, &buf[..len], source, local_addr) {
                        tracing::debug!(%error, "RTC datagram rejected");
                    }
                    if let Some(stop) = pump(
                        &mut host,
                        &socket,
                        &backend,
                        bitrate_cap_kbps,
                        &metrics,
                        &mut mic_feed,
                        &mut next_timeout,
                        &mut disconnect_deadline,
                        &mut last_bitrate_kbps,
                        &mut ice_just_connected,
                        &mut keyframe_throttle,
                    ).await {
                        break 'session stop;
                    }
                }
            }
            changed = frames_rx.changed() => {
                if changed.is_err() {
                    break 'session "video_stopped".to_owned();
                }
                let frame = frames_rx.borrow_and_update().clone();
                if let Some(frame) = frame {
                    if host.is_connected() {
                        if host.has_video() {
                            match video_gate.on_frame(frame.seq, frame.keyframe) {
                                FrameDecision::Send => {
                                    let pts_us = started.elapsed().as_micros() as u64;
                                    match send_video(&mut host, &frame, pts_us, &metrics) {
                                        Ok(()) => {
                                            video_gate.commit_sent(frame.seq);
                                            frames_sent += 1;
                                            bytes_sent += frame.data.len() as u64;
                                            if let Some(rx) = cursor_rx.as_mut() {
                                                let cursor = *rx.borrow_and_update();
                                                if let Some(cursor) = cursor {
                                                    let now = Instant::now();
                                                    let due = last_cursor_at
                                                        .map(|at| {
                                                            now.duration_since(at)
                                                                >= Duration::from_millis(33)
                                                        })
                                                        .unwrap_or(true);
                                                    if last_cursor != Some(cursor) && due {
                                                        state.push_to_device(
                                                            &device_id,
                                                            ControlMessage::Config(
                                                                palmpad_core::Config {
                                                                    key: "cursor".into(),
                                                                    value: serde_json::json!({
                                                                        "available": true,
                                                                        "x": cursor.x,
                                                                        "y": cursor.y,
                                                                        "visible": cursor.visible,
                                                                    }),
                                                                },
                                                            ),
                                                        );
                                                        last_cursor = Some(cursor);
                                                        last_cursor_at = Some(now);
                                                    }
                                                }
                                            }
                                        }
                                        Err(error) => {
                                            tracing::debug!(
                                                %error,
                                                seq = frame.seq,
                                                "RTC video frame write failed"
                                            );
                                            video_gate.on_send_failed();
                                            let now = Instant::now();
                                            if keyframe_throttle.request(now) {
                                                backend.request_keyframe();
                                            }
                                        }
                                    }
                                }
                                FrameDecision::Drop { request_keyframe } => {
                                    if request_keyframe {
                                        let now = Instant::now();
                                        if keyframe_throttle.request(now) {
                                            backend.request_keyframe();
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(stop) = pump(
                            &mut host,
                            &socket,
                            &backend,
                            bitrate_cap_kbps,
                            &metrics,
                            &mut mic_feed,
                            &mut next_timeout,
                            &mut disconnect_deadline,
                            &mut last_bitrate_kbps,
                            &mut ice_just_connected,
                            &mut keyframe_throttle,
                        ).await {
                            break 'session stop;
                        }
                    } else {
                        // ICE is still forming: do not forward frames to a
                        // decoder that is not ready. `frames_rx` keeps the
                        // newest frame; the connect-time keyframe request
                        // makes the backend emit a fresh IDR we can start from.
                    }
                }
            }
            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(next_timeout)) => {
                let now = Instant::now();
                if host.handle_timeout(now).is_err() {
                    break 'session "closed".to_owned();
                }
                if let Some(stop) = pump(
                    &mut host,
                    &socket,
                    &backend,
                    bitrate_cap_kbps,
                    &metrics,
                    &mut mic_feed,
                    &mut next_timeout,
                    &mut disconnect_deadline,
                    &mut last_bitrate_kbps,
                    &mut ice_just_connected,
                    &mut keyframe_throttle,
                ).await {
                    break 'session stop;
                }
                if let Some(deadline) = disconnect_deadline {
                    if Instant::now() >= deadline {
                        break 'session "ice_failed".to_owned();
                    }
                }
                if metrics.connected.load(Ordering::Relaxed) {
                    connect_deadline = None;
                }
                if let Some(deadline) = connect_deadline {
                    if Instant::now() >= deadline {
                        break 'session "ice_timeout".to_owned();
                    }
                }
            }
            packet = recv_audio(&mut audio_feed), if audio_feed.is_some() => {
                match packet {
                    Some(Ok(data)) => {
                        if host.is_connected() {
                            let sample = MediaSample {
                                data,
                                pts_us: audio_pts_us,
                                keyframe: true,
                            };
                            if host.write_audio(&sample).is_ok() {
                                audio_pts_us = audio_pts_us.saturating_add(20_000);
                                audio_packets_sent += 1;
                                audio_bytes_sent += sample.data.len() as u64;
                            }
                            if let Some(stop) = pump(
                                &mut host,
                                &socket,
                                &backend,
                                bitrate_cap_kbps,
                                &metrics,
                                &mut mic_feed,
                                &mut next_timeout,
                                &mut disconnect_deadline,
                                &mut last_bitrate_kbps,
                                &mut ice_just_connected,
                                &mut keyframe_throttle,
                            ).await {
                                break 'session stop;
                            }
                        }
                    }
                    Some(Err(error)) => {
                        break 'session format!("audio_failed: {error}");
                    }
                    None => break 'session "audio_stopped".to_owned(),
                }
            }
            result = &mut cancel_rx => {
                break 'session match result {
                    Ok(reason) => reason,
                    Err(_) => "cancelled".to_owned(),
                };
            }
            _ = bump.tick() => {
                if host.is_connected() && host.has_video() {
                    let now = Instant::now();
                    // Only request an IDR for the first frame, a broken
                    // reference chain, or a PLI/FIR. A static screen produces
                    // no frames and must not force a once-per-second encode.
                    let needs_keyframe =
                        !video_gate.sent_first_frame() || video_gate.needs_keyframe();
                    if needs_keyframe && keyframe_throttle.request(now) {
                        backend.request_keyframe();
                    }
                }
                if metrics.connected.load(Ordering::Relaxed) {
                    connect_deadline = None;
                }
                if let Some(deadline) = connect_deadline {
                    if Instant::now() >= deadline {
                        break 'session "ice_timeout".to_owned();
                    }
                }
                let Some(current_device) = state.devices.find_by_id(&device_id) else {
                    break 'session "revoked".to_owned();
                };
                if current_device.revoked || state.is_revoked(&device_id) {
                    break 'session "revoked".to_owned();
                }
                if host.has_video() && !current_device.has_scope("video") {
                    break 'session "permission".to_owned();
                }
                if host.has_audio() && !current_device.has_scope("audio") {
                    break 'session "permission".to_owned();
                }
                if host.has_mic() && !current_device.has_scope("mic") {
                    break 'session "permission".to_owned();
                }
                if !state.rtc_session_current(&device_id, generation, rtc_id) {
                    break 'session "replaced".to_owned();
                }
                if host.has_video() {
                    let status = backend.status();
                    if !status.enabled {
                        // A share prompt the user cancelled or a capture
                        // failure leaves a detail; turning the switch off
                        // manually clears it.
                        break 'session if status.detail.is_some() {
                            "capture_denied".to_owned()
                        } else {
                            "sharing_stopped".to_owned()
                        };
                    }
                }
                if let Some(stop) = pump(
                    &mut host,
                    &socket,
                    &backend,
                    bitrate_cap_kbps,
                    &metrics,
                    &mut mic_feed,
                    &mut next_timeout,
                    &mut disconnect_deadline,
                    &mut last_bitrate_kbps,
                    &mut ice_just_connected,
                    &mut keyframe_throttle,
                ).await {
                    break 'session stop;
                }
            }
        }
    };

    host.close();
    if let Some(feed) = audio_feed.take() {
        feed.stop();
    }
    if let Some(mut feed) = mic_feed.take() {
        feed.stop();
    }
    if host.has_mic() {
        state.release_mic(&device_id, generation, MicTransport::Rtc, rtc_id);
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    state.finish_rtc(&device_id, rtc_id);
    // `client` is our own `rtc_stop`; `replaced` is a new offer taking over;
    // `closed` means the browser closed the old peer. `superseded` and
    // `control_closed` are lifecycles of a replaced/removed control session:
    // pushing their stop would target the *new* session (push_to_device
    // resolves by device id) and tear down its just-started media.
    if !matches!(
        reason.as_str(),
        "client" | "replaced" | "closed" | "superseded" | "control_closed"
    ) {
        let _ = state.push_to_device(
            &device_id,
            ControlMessage::RtcStop(RtcStop {
                request_id,
                reason: Some(reason.clone()),
            }),
        );
    }
    let mic_packets_received = metrics.mic_packets_received.load(Ordering::Relaxed);
    let mic_bytes_received = metrics.mic_bytes_received.load(Ordering::Relaxed);
    if let Some(device) = state.devices.find_by_id(&device_id) {
        state.audit(
            "rtc_stop",
            Some(&device),
            serde_json::json!({
                "reason": reason,
                "frames": frames_sent,
                "bytes": bytes_sent,
                "audio_packets": audio_packets_sent,
                "audio_bytes": audio_bytes_sent,
                "mic_packets": mic_packets_received,
                "mic_bytes": mic_bytes_received,
                "elapsed_ms": elapsed_ms,
            }),
        );
    }
    tracing::info!(
        device = %device_id,
        reason = %reason,
        frames = frames_sent,
        bytes = bytes_sent,
        audio_packets = audio_packets_sent,
        audio_bytes = audio_bytes_sent,
        mic_packets = mic_packets_received,
        mic_bytes = mic_bytes_received,
        elapsed_ms,
        "RTC session ended"
    );
    state.broadcast_rtc_config();
}

/// Encoded Opus frames plus the stop flag for the capture task.
struct AudioFeed {
    #[cfg(feature = "audio")]
    rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, String>>,
    #[cfg(feature = "audio")]
    stop: Arc<AtomicBool>,
}

impl AudioFeed {
    fn stop(&self) {
        #[cfg(feature = "audio")]
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Wait for the next audio packet; never resolves when there is no audio
/// track (or the build lacks the `audio` feature).
async fn recv_audio(feed: &mut Option<AudioFeed>) -> Option<Result<Vec<u8>, String>> {
    #[cfg(feature = "audio")]
    {
        match feed {
            Some(feed) => feed.rx.recv().await,
            None => std::future::pending().await,
        }
    }
    #[cfg(not(feature = "audio"))]
    {
        let _ = feed;
        std::future::pending().await
    }
}

/// Phone microphone receive path: Opus decoder + lazily-bound virtual-mic
/// writer. No sink is opened until audio actually arrives for the current
/// `MicOwner` after ICE connects.
#[cfg(feature = "audio")]
struct MicFeed {
    state: Arc<AppState>,
    device_id: String,
    generation: u64,
    rtc_id: u64,
    owner_epoch: u64,
    decoder: palmpad_media::OpusDecoder,
    sink: Option<Box<dyn palmpad_media::AudioSink>>,
    pcm: Vec<i16>,
}

#[cfg(not(feature = "audio"))]
struct MicFeed;

impl MicFeed {
    fn stop(&mut self) {
        #[cfg(feature = "audio")]
        {
            if let Some(sink) = self.sink.as_mut() {
                let dropped = sink.dropped_frames();
                if dropped > 0 {
                    tracing::debug!(dropped, "virtual mic feed dropped queued frames");
                }
                sink.stop();
            }
            self.sink = None;
        }
    }
}

#[cfg(feature = "audio")]
impl MicFeed {
    fn new_decoder(
        state: Arc<AppState>,
        device_id: String,
        generation: u64,
        rtc_id: u64,
        format: AudioFormat,
    ) -> Result<MicFeed, String> {
        let decoder = palmpad_media::OpusDecoder::new(format)
            .map_err(|error| format!("opus init failed: {error}"))?;
        let pcm = vec![0i16; format.samples_per_frame() * 6];
        Ok(MicFeed {
            state,
            device_id,
            generation,
            rtc_id,
            owner_epoch: 0,
            decoder,
            sink: None,
            pcm,
        })
    }
}

#[cfg(feature = "audio")]
fn handle_mic_packet(mic_feed: &mut Option<MicFeed>, data: &[u8]) -> Result<(), String> {
    let Some(feed) = mic_feed.as_mut() else {
        return Ok(());
    };
    if !feed.state.mic_owner_matches(
        &feed.device_id,
        feed.generation,
        MicTransport::Rtc,
        feed.rtc_id,
    ) {
        // A stale/preempted session never writes into the singleton pump.
        return Ok(());
    }
    if feed.owner_epoch == 0 {
        feed.owner_epoch = feed.state.mic_owner_epoch();
    }
    if feed.sink.is_none() {
        let Some(mic) = feed.state.virtual_mic() else {
            return Ok(());
        };
        match mic.open_writer(AudioFormat::VOICE, feed.owner_epoch) {
            Ok(sink) => feed.sink = Some(sink),
            Err(error) => {
                tracing::debug!(%error, "virtual mic writer not ready; retrying on next packet");
                return Ok(());
            }
        }
    }
    let decoded = match feed.decoder.decode(data, &mut feed.pcm) {
        Ok(decoded) => decoded,
        Err(error) => {
            tracing::debug!(%error, "phone mic Opus decode failed");
            return Ok(());
        }
    };
    if decoded == 0 {
        return Ok(());
    }
    let stream_epoch = feed.owner_epoch;
    feed.state
        .audio_engine()
        .process_phone_mic_i16_stream(&mut feed.pcm[..decoded], stream_epoch);
    if let Some(sink) = feed.sink.as_mut() {
        sink.write(&feed.pcm[..decoded])
            .map_err(|error| format!("virtual mic write failed: {error}"))?;
    }
    Ok(())
}

#[cfg(not(feature = "audio"))]
fn handle_mic_packet(_mic_feed: &mut Option<MicFeed>, _data: &[u8]) -> Result<(), String> {
    Ok(())
}

/// Open the system-audio capture and start encoding 20 ms Opus packets.
#[cfg(feature = "audio")]
async fn start_audio_feed(
    state: Arc<AppState>,
    format: AudioFormat,
    bitrate: u32,
) -> Result<AudioFeed, String> {
    let factory: Arc<dyn AudioSourceFactory> = state
        .audio_factory()
        .ok_or_else(|| "audio capture is not configured on this host".to_owned())?;
    let opened = tokio::task::spawn_blocking(move || factory.open(format))
        .await
        .map_err(|error| format!("audio capture task failed: {error}"))?;
    let mut source = opened.map_err(|error| format!("audio capture failed: {error}"))?;
    let mut encoder = match palmpad_media::OpusEncoder::new(format, bitrate) {
        Ok(encoder) => encoder,
        Err(error) => {
            source.stop();
            return Err(format!("opus init failed: {error}"));
        }
    };
    let capture = Arc::new(Mutex::new(source));
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, String>>(16);
    let stop = Arc::new(AtomicBool::new(false));
    let task_capture = capture.clone();
    let task_stop = stop.clone();
    let frame_samples = format.samples_per_frame();
    let period = Duration::from_millis(u64::from(format.frame_ms));
    tokio::spawn(async move {
        let mut deadline = tokio::time::Instant::now();
        loop {
            if task_stop.load(Ordering::Relaxed) {
                break;
            }
            let reader = task_capture.clone();
            let read = tokio::task::spawn_blocking(move || {
                let mut source = reader
                    .lock()
                    .map_err(|_| "audio capture poisoned".to_owned())?;
                let mut samples = vec![0i16; frame_samples];
                let read = source
                    .read(&mut samples)
                    .map_err(|error| error.to_string())?;
                Ok::<(usize, Vec<i16>), String>((read, samples))
            })
            .await;
            match read {
                Ok(Ok((0, _))) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                }
                Ok(Ok((read, samples))) => {
                    if task_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    match encoder.encode(&samples[..read]) {
                        Ok(packet) => {
                            if tx.send(Ok(packet)).await.is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = tx.send(Err(format!("opus encode failed: {error}"))).await;
                            break;
                        }
                    }
                }
                Ok(Err(error)) => {
                    if !task_stop.load(Ordering::Relaxed) {
                        let _ = tx.send(Err(error)).await;
                    }
                    break;
                }
                Err(error) => {
                    let _ = tx
                        .send(Err(format!("audio capture task failed: {error}")))
                        .await;
                    break;
                }
            }
            deadline += period;
            let now = tokio::time::Instant::now();
            if now.duration_since(deadline) > Duration::from_millis(200) {
                deadline = now + period;
            }
            let wait = deadline.saturating_duration_since(now);
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        if let Ok(mut source) = task_capture.lock() {
            source.stop();
        }
    });
    Ok(AudioFeed { rx, stop })
}

fn send_video(
    host: &mut RtcHost,
    frame: &EncodedVideoFrame,
    pts_us: u64,
    metrics: &RtcMetrics,
) -> Result<(), palmpad_webrtc::RtcHostError> {
    let sample = MediaSample {
        data: frame.data.clone(),
        pts_us,
        keyframe: frame.keyframe,
    };
    host.write_video(&sample)?;
    metrics.frames_sent.fetch_add(1, Ordering::Relaxed);
    metrics
        .bytes_sent
        .fetch_add(frame.data.len() as u64, Ordering::Relaxed);
    if frame.keyframe {
        metrics.keyframes_sent.fetch_add(1, Ordering::Relaxed);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn pump(
    host: &mut RtcHost,
    socket: &UdpSocket,
    backend: &Arc<dyn VideoBackend>,
    bitrate_cap_kbps: u32,
    metrics: &RtcMetrics,
    mic_feed: &mut Option<MicFeed>,
    next_timeout: &mut Instant,
    disconnect_deadline: &mut Option<Instant>,
    last_bitrate_kbps: &mut Option<u32>,
    ice_just_connected: &mut bool,
    keyframe_throttle: &mut KeyframeThrottle,
) -> Option<String> {
    for _ in 0..64 {
        match host.poll_output() {
            HostOutput::Transmit {
                contents,
                destination,
            } => {
                if let Err(error) = socket.send_to(&contents, destination).await {
                    tracing::debug!(%error, %destination, "RTC send failed");
                }
            }
            HostOutput::Timeout(timeout) => {
                *next_timeout = timeout;
                return None;
            }
            HostOutput::KeyframeRequest { .. } => {
                if keyframe_throttle.request(Instant::now()) {
                    backend.request_keyframe();
                }
            }
            HostOutput::BitrateEstimate { bps } => {
                let kbps = ((bps / 1000) as u32).clamp(200, bitrate_cap_kbps);
                let changed = last_bitrate_kbps
                    .map(|previous| {
                        let delta = previous.abs_diff(kbps);
                        delta * 100 / previous.max(1) >= 15
                    })
                    .unwrap_or(true);
                if changed {
                    *last_bitrate_kbps = Some(kbps);
                    metrics.bitrate_kbps.store(kbps, Ordering::Relaxed);
                    backend.set_bitrate(kbps);
                }
            }
            HostOutput::IceState(ice) => {
                use palmpad_webrtc::IceConnectionState;
                match ice {
                    IceConnectionState::Connected | IceConnectionState::Completed => {
                        metrics.connected.store(true, Ordering::Relaxed);
                        *disconnect_deadline = None;
                        *ice_just_connected = true;
                    }
                    IceConnectionState::Disconnected => {
                        if disconnect_deadline.is_none() {
                            *disconnect_deadline = Some(Instant::now() + Duration::from_secs(4));
                        }
                    }
                    IceConnectionState::New | IceConnectionState::Checking => {}
                }
            }
            HostOutput::MediaData { data, .. } => {
                metrics.mic_packets_received.fetch_add(1, Ordering::Relaxed);
                metrics
                    .mic_bytes_received
                    .fetch_add(data.len() as u64, Ordering::Relaxed);
                if let Err(error) = handle_mic_packet(mic_feed, &data) {
                    tracing::warn!(%error, "phone microphone feed failed");
                    return Some("mic_failed".to_owned());
                }
            }
            HostOutput::Closed => return Some("closed".to_owned()),
            HostOutput::None => {}
        }
    }
    // The batch limit was reached while str0m may still have queued RTP
    // packets. Resume pumping immediately instead of sleeping 20 ms; the
    // delay let the latest-only frame watch coalesce scroll-burst frames.
    *next_timeout = Instant::now();
    tokio::task::yield_now().await;
    None
}

/// Pick the local interface address for RTC media that the peer can reach.
///
/// The control WebSocket's remote address tells us which local subnet the
/// phone is on; choose the local interface in that subnet. When no interface
/// matches (or the peer is unknown/IPv6), fall back to [`select_rtc_ip`].
pub fn select_rtc_ip_for_peer(advertised_host: &str, peer: Option<SocketAddr>) -> Ipv4Addr {
    let Some(SocketAddr::V4(peer)) = peer else {
        return select_rtc_ip(advertised_host);
    };
    let peer_ip = *peer.ip();
    if peer_ip.is_loopback() {
        return Ipv4Addr::LOCALHOST;
    }
    if peer_ip.is_unspecified() {
        return select_rtc_ip(advertised_host);
    }
    let interfaces: Vec<(Ipv4Addr, Ipv4Addr)> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V4(v4) => Some((v4.ip, v4.netmask)),
            _ => None,
        })
        .collect();
    let preferred = advertised_host.parse::<Ipv4Addr>().ok();
    if let Some(ip) = select_interface_ip(peer_ip, &interfaces, preferred) {
        return ip;
    }
    select_rtc_ip(advertised_host)
}

/// Pure subnet match: return the local IPv4 sharing the peer's subnet,
/// preferring `preferred` when several interfaces match.
fn select_interface_ip(
    peer: Ipv4Addr,
    interfaces: &[(Ipv4Addr, Ipv4Addr)],
    preferred: Option<Ipv4Addr>,
) -> Option<Ipv4Addr> {
    let mut fallback = None;
    for &(ip, netmask) in interfaces {
        if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() {
            continue;
        }
        let mask = u32::from(netmask);
        if mask == 0 || (u32::from(peer) & mask) != (u32::from(ip) & mask) {
            continue;
        }
        if Some(ip) == preferred {
            return Some(ip);
        }
        if fallback.is_none() {
            fallback = Some(ip);
        }
    }
    fallback
}

/// Pick the concrete IPv4 address to bind/advertise for RTC media.
///
/// Prefers the server's advertised host (what the phone used to reach the
/// control lane), then `PALMPAD_RTC_BIND`, then the routed interface, and
/// finally loopback. Never returns `0.0.0.0`: str0m needs the destination
/// address of incoming STUN checks to match the advertised host candidate.
pub fn select_rtc_ip(advertised_host: &str) -> Ipv4Addr {
    if let Ok(ip) = advertised_host.parse::<Ipv4Addr>() {
        if !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast() {
            return ip;
        }
    }
    if let Ok(value) = std::env::var("PALMPAD_RTC_BIND") {
        if let Ok(ip) = value.parse::<Ipv4Addr>() {
            if !ip.is_unspecified() {
                return ip;
            }
        }
    }
    // Route lookup without sending a packet.
    if let Ok(probe) = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) {
        if probe.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).is_ok() {
            if let Ok(addr) = probe.local_addr() {
                if let std::net::IpAddr::V4(ip) = addr.ip() {
                    if !ip.is_unspecified() && !ip.is_loopback() {
                        return ip;
                    }
                }
            }
        }
    }
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = interface.addr {
                if !v4.ip.is_loopback() && !v4.ip.is_link_local() {
                    return v4.ip;
                }
            }
        }
    }
    Ipv4Addr::LOCALHOST
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v4(a: u8, b: u8, c: u8, d: u8) -> Ipv4Addr {
        Ipv4Addr::new(a, b, c, d)
    }

    #[test]
    fn selects_the_local_interface_in_the_peer_subnet() {
        let interfaces = [
            (v4(192, 168, 122, 40), v4(255, 255, 255, 0)),
            (v4(192, 168, 110, 193), v4(255, 255, 255, 0)),
        ];
        // A phone on Wi-Fi must get the Wi-Fi address, not the VM bridge.
        assert_eq!(
            select_interface_ip(
                v4(192, 168, 110, 77),
                &interfaces,
                Some(v4(192, 168, 122, 40))
            ),
            Some(v4(192, 168, 110, 193))
        );
        // The advertised interface wins when both match (e.g. /16 overlaps).
        let overlapping = [
            (v4(10, 0, 1, 5), v4(255, 255, 0, 0)),
            (v4(10, 0, 2, 6), v4(255, 255, 0, 0)),
        ];
        assert_eq!(
            select_interface_ip(v4(10, 0, 3, 9), &overlapping, Some(v4(10, 0, 2, 6))),
            Some(v4(10, 0, 2, 6))
        );
        // No matching subnet falls back to None (caller uses select_rtc_ip).
        assert_eq!(
            select_interface_ip(v4(203, 0, 113, 5), &interfaces, None),
            None
        );
    }

    #[test]
    fn loopback_peer_uses_loopback_candidate() {
        let peer = SocketAddr::from((Ipv4Addr::LOCALHOST, 50000));
        assert_eq!(
            select_rtc_ip_for_peer("192.168.110.193", Some(peer)),
            Ipv4Addr::LOCALHOST
        );
    }
}
