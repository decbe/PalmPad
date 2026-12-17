//! Sans-IO host WebRTC engine built on `str0m`.
//!
//! PalmPad uses WebRTC only as the media plane: the browser offers recvonly
//! video/audio transceivers on the existing Noise-encrypted control channel
//! and the host answers sendonly. This crate wraps the standard stack
//! (ICE/DTLS-SRTP/RTP/RTCP), validates the offered SDP, and exposes a small
//! event/datagram API that the server drives from its own UDP socket.

use std::net::SocketAddr;
use std::time::Instant;

use str0m::change::{SdpAnswer, SdpOffer};
use str0m::format::{Codec, PayloadParams};
use str0m::media::{MediaKind, MediaTime, Mid, Pt};
pub use str0m::IceConnectionState;
use str0m::{Candidate, Event, Input, Output, Rtc, RtcConfig};
use thiserror::Error;

/// Largest accepted SDP offer (defends the control lane against junk).
pub const MAX_SDP_LEN: usize = 32 * 1024;

/// H.264 profile-level-id constants for the supported capture caps.
pub const H264_PROFILE_LEVEL_ID_3_1: u32 = 0x0042_c01f;
pub const H264_PROFILE_LEVEL_ID_4_0: u32 = 0x0042_c028;
pub const H264_PROFILE_LEVEL_ID_5_0: u32 = 0x0042_c032;

/// Legacy/default profile-level-id (Constrained Baseline, level 3.1).
pub const H264_PROFILE_LEVEL_ID: u32 = H264_PROFILE_LEVEL_ID_3_1;

/// Pick the H.264 level advertised in the answer and emitted by the encoder.
/// 2K (2560x1440) needs level 5.0; 1080p needs 4.0; 720p fits 3.1.
pub fn h264_profile_level_id_for_size(width: u32, height: u32) -> u32 {
    if width > 1920 || height > 1080 {
        H264_PROFILE_LEVEL_ID_5_0
    } else if width > 1280 || height > 720 {
        H264_PROFILE_LEVEL_ID_4_0
    } else {
        H264_PROFILE_LEVEL_ID_3_1
    }
}

#[derive(Debug, Error)]
pub enum RtcHostError {
    #[error("offer is too large")]
    OfferTooLarge,
    #[error("offer is empty")]
    EmptyOffer,
    #[error("invalid offer: {0}")]
    InvalidSdp(String),
    #[error("unsupported media line: {0}")]
    UnsupportedMedia(String),
    #[error("str0m: {0}")]
    Str0m(#[from] str0m::RtcError),
    #[error("no local candidate")]
    NoCandidate,
}

/// What the browser offered, after validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferSummary {
    pub has_video: bool,
    pub has_audio: bool,
    pub video_mid: Option<Mid>,
    pub audio_mid: Option<Mid>,
}

/// Encoded H.264 access unit or Opus packet handed to the media writer.
#[derive(Debug, Clone)]
pub struct MediaSample {
    pub data: Vec<u8>,
    pub pts_us: u64,
    pub keyframe: bool,
}

/// Host-side RTC connection wrapping `str0m`.
pub struct RtcHost {
    rtc: Rtc,
    video: Option<Track>,
    audio: Option<Track>,
    connected: bool,
    closed: bool,
}

struct Track {
    mid: Mid,
    pt: Pt,
}

/// Outputs from the sans-IO engine for the caller to perform.
#[derive(Debug)]
pub enum HostOutput {
    /// Send these bytes to the peer over the session UDP socket.
    Transmit {
        contents: Vec<u8>,
        destination: SocketAddr,
    },
    /// Call `handle_timeout(now)` at this instant.
    Timeout(Instant),
    /// A media keyframe request (PLI/FIR) arrived for the browser.
    KeyframeRequest { kind: MediaKind },
    /// Estimated available bandwidth changed.
    BitrateEstimate { bps: u64 },
    /// ICE/DTLS state transitioned.
    IceState(IceConnectionState),
    /// The remote closed the RTC session.
    Closed,
    /// Nothing actionable.
    None,
}

impl RtcHost {
    /// Accept a browser offer. `local_addrs` are the host addresses to
    /// advertise (all on the same bound UDP port); the host runs ICE-lite so
    /// it only answers connectivity checks.
    pub fn accept_offer(
        offer_sdp: &str,
        local_addrs: &[SocketAddr],
    ) -> Result<(Self, SdpAnswer, OfferSummary), RtcHostError> {
        Self::accept_offer_with_h264_profile(offer_sdp, local_addrs, H264_PROFILE_LEVEL_ID)
    }

    /// Accept an offer while advertising the H.264 level matching the host's
    /// configured capture cap. The caller must keep the encoder at the same
    /// level; `palmpad_media` chooses it from the same max dimensions.
    pub fn accept_offer_with_h264_profile(
        offer_sdp: &str,
        local_addrs: &[SocketAddr],
        h264_profile_level_id: u32,
    ) -> Result<(Self, SdpAnswer, OfferSummary), RtcHostError> {
        if offer_sdp.len() > MAX_SDP_LEN {
            return Err(RtcHostError::OfferTooLarge);
        }
        if offer_sdp.trim().is_empty() {
            return Err(RtcHostError::EmptyOffer);
        }
        let offer = SdpOffer::from_sdp_string(offer_sdp)
            .map_err(|e| RtcHostError::InvalidSdp(e.to_string()))?;
        let summary = validate_offer(&offer)?;

        let mut config = RtcConfig::default().set_ice_lite(true);
        config.codec_config().clear();
        config.codec_config().enable_opus(true, false);
        // The software encoder emits Constrained Baseline SPS 42 c0 1f;
        // advertise exactly that profile-level-id so browsers accept it.
        config
            .codec_config()
            .add_h264(102.into(), Some(103.into()), true, h264_profile_level_id);

        let mut rtc = config.build(Instant::now());
        for addr in local_addrs {
            let candidate = Candidate::host(*addr, "udp")
                .map_err(|e| RtcHostError::InvalidSdp(e.to_string()))?;
            rtc.add_local_candidate(candidate);
        }
        if local_addrs.is_empty() {
            return Err(RtcHostError::NoCandidate);
        }

        let answer = rtc.sdp_api().accept_offer(offer)?;
        validate_answer(&answer.to_sdp_string())?;

        let video = summary
            .video_mid
            .and_then(|mid| select_track(&mut rtc, mid, MediaKind::Video));
        let audio = summary
            .audio_mid
            .and_then(|mid| select_track(&mut rtc, mid, MediaKind::Audio));
        if summary.has_video && video.is_none() {
            return Err(RtcHostError::UnsupportedMedia(
                "offer has no compatible H.264 video".into(),
            ));
        }
        if summary.has_audio && audio.is_none() {
            return Err(RtcHostError::UnsupportedMedia(
                "offer has no compatible Opus audio".into(),
            ));
        }

        Ok((
            Self {
                rtc,
                video,
                audio,
                connected: false,
                closed: false,
            },
            answer,
            summary,
        ))
    }

    /// Feed one received UDP datagram.
    pub fn handle_datagram(
        &mut self,
        now: Instant,
        contents: &[u8],
        source: SocketAddr,
        destination: SocketAddr,
    ) -> Result<(), RtcHostError> {
        let input = Input::Receive(
            now,
            str0m::net::Receive {
                proto: str0m::net::Protocol::Udp,
                source,
                destination,
                contents: contents
                    .try_into()
                    .map_err(|_| RtcHostError::InvalidSdp("bad datagram".into()))?,
            },
        );
        if self.rtc.accepts(&input) {
            self.rtc.handle_input(input)?;
        }
        Ok(())
    }

    /// Advance timers.
    pub fn handle_timeout(&mut self, now: Instant) -> Result<(), RtcHostError> {
        self.rtc.handle_input(Input::Timeout(now))?;
        Ok(())
    }

    /// Poll one output (transmit, timeout, event).
    pub fn poll_output(&mut self) -> HostOutput {
        if !self.rtc.is_alive() {
            self.closed = true;
            return HostOutput::Closed;
        }
        match self.rtc.poll_output() {
            Ok(Output::Transmit(t)) => HostOutput::Transmit {
                contents: t.contents.to_vec(),
                destination: t.destination,
            },
            Ok(Output::Timeout(t)) => HostOutput::Timeout(t),
            Ok(Output::Event(event)) => self.handle_event(event),
            Err(error) => {
                tracing::debug!(%error, "str0m poll failed");
                self.closed = true;
                HostOutput::Closed
            }
        }
    }

    fn handle_event(&mut self, event: Event) -> HostOutput {
        match event {
            Event::IceConnectionStateChange(state) => {
                self.connected = matches!(
                    state,
                    IceConnectionState::Connected | IceConnectionState::Completed
                );
                HostOutput::IceState(state)
            }
            Event::KeyframeRequest(req) => {
                if let Some(video) = &self.video {
                    if req.mid == video.mid {
                        return HostOutput::KeyframeRequest {
                            kind: MediaKind::Video,
                        };
                    }
                }
                HostOutput::None
            }
            Event::EgressBitrateEstimate(estimate) => {
                if let Some(bps) = bwe_bps(estimate) {
                    HostOutput::BitrateEstimate { bps }
                } else {
                    HostOutput::None
                }
            }
            Event::Closed => {
                self.closed = true;
                HostOutput::Closed
            }
            _ => HostOutput::None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connected
    }

    pub fn is_closed(&self) -> bool {
        self.closed || !self.rtc.is_alive()
    }

    pub fn has_video(&self) -> bool {
        self.video.is_some()
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    /// Write an encoded H.264 Annex-B access unit (video) to the browser.
    pub fn write_video(&mut self, sample: &MediaSample) -> Result<(), RtcHostError> {
        let Some(track) = self.video.as_ref() else {
            return Ok(());
        };
        let mid = track.mid;
        let pt = track.pt;
        let now = Instant::now();
        let time = MediaTime::from_micros(sample.pts_us);
        let writer = self
            .rtc
            .writer(mid)
            .ok_or(RtcHostError::UnsupportedMedia("video writer gone".into()))?;
        writer.write(pt, now, time, sample.data.clone())?;
        Ok(())
    }

    /// Write one Opus packet (audio) to the browser.
    pub fn write_audio(&mut self, sample: &MediaSample) -> Result<(), RtcHostError> {
        let Some(track) = self.audio.as_ref() else {
            return Ok(());
        };
        let mid = track.mid;
        let pt = track.pt;
        let now = Instant::now();
        let time = MediaTime::from_micros(sample.pts_us);
        let writer = self
            .rtc
            .writer(mid)
            .ok_or(RtcHostError::UnsupportedMedia("audio writer gone".into()))?;
        writer.write(pt, now, time, sample.data.clone())?;
        Ok(())
    }

    /// Terminate the session.
    pub fn close(&mut self) {
        self.rtc.disconnect();
        self.closed = true;
    }
}

/// Parse and validate an offer without creating a session yet. Used by the
/// server to check scopes/limits before binding a UDP socket.
pub fn inspect_offer(offer_sdp: &str) -> Result<OfferSummary, RtcHostError> {
    if offer_sdp.len() > MAX_SDP_LEN {
        return Err(RtcHostError::OfferTooLarge);
    }
    if offer_sdp.trim().is_empty() {
        return Err(RtcHostError::EmptyOffer);
    }
    let offer = SdpOffer::from_sdp_string(offer_sdp)
        .map_err(|e| RtcHostError::InvalidSdp(e.to_string()))?;
    validate_offer(&offer)
}

fn bwe_bps(estimate: str0m::bwe::BweKind) -> Option<u64> {
    use str0m::bwe::BweKind;
    match estimate {
        BweKind::Twcc { estimate, .. } | BweKind::Remb { estimate, .. } => Some(estimate.as_u64()),
        _ => None,
    }
}

fn select_track(rtc: &mut Rtc, mid: Mid, kind: MediaKind) -> Option<Track> {
    let writer = rtc.writer(mid)?;
    let params: PayloadParams = writer.payload_params().copied().find(|params| {
        let codec = params.spec().codec;
        match kind {
            MediaKind::Video => codec == Codec::H264,
            MediaKind::Audio => codec == Codec::Opus,
        }
    })?;
    Some(Track {
        mid,
        pt: params.pt(),
    })
}

/// Validate that the browser offer is media-only and receive-only.
pub fn validate_offer(offer: &SdpOffer) -> Result<OfferSummary, RtcHostError> {
    if offer.media_lines.is_empty() {
        return Err(RtcHostError::InvalidSdp("offer has no m-lines".into()));
    }
    let mut summary = OfferSummary {
        has_video: false,
        has_audio: false,
        video_mid: None,
        audio_mid: None,
    };
    for line in &offer.media_lines {
        use str0m::media::Direction;
        let typ = line.typ.to_string();
        let kind = match typ.as_str() {
            "video" => "video",
            "audio" => "audio",
            other => {
                return Err(RtcHostError::UnsupportedMedia(format!(
                    "only video/audio m-lines are allowed, got {other}"
                )))
            }
        };
        if line.disabled {
            continue;
        }
        let direction = line.direction();
        if !matches!(direction, Direction::RecvOnly) {
            return Err(RtcHostError::UnsupportedMedia(format!(
                "{kind} must be recvonly (got {direction:?})"
            )));
        }
        if line.pts.is_empty() {
            return Err(RtcHostError::InvalidSdp(format!(
                "{kind} has no payload types"
            )));
        }
        match kind {
            "video" => {
                if summary.has_video {
                    return Err(RtcHostError::UnsupportedMedia(
                        "duplicate video m-line".into(),
                    ));
                }
                summary.has_video = true;
                summary.video_mid = Some(line.mid());
            }
            _ => {
                if summary.has_audio {
                    return Err(RtcHostError::UnsupportedMedia(
                        "duplicate audio m-line".into(),
                    ));
                }
                summary.has_audio = true;
                summary.audio_mid = Some(line.mid());
            }
        }
    }
    if !summary.has_video && !summary.has_audio {
        return Err(RtcHostError::InvalidSdp("offer has no active media".into()));
    }
    Ok(summary)
}

/// Validate that the generated answer is sendonly/inactive media and has no
/// data channel.
pub fn validate_answer(answer_sdp: &str) -> Result<(), RtcHostError> {
    let answer = SdpAnswer::from_sdp_string(answer_sdp)
        .map_err(|e| RtcHostError::InvalidSdp(e.to_string()))?;
    for line in &answer.media_lines {
        use str0m::media::Direction;
        let typ = line.typ.to_string();
        if typ != "video" && typ != "audio" {
            return Err(RtcHostError::UnsupportedMedia(format!(
                "answer must not contain {typ}"
            )));
        }
        if !line.disabled && !matches!(line.direction(), Direction::SendOnly | Direction::Inactive)
        {
            return Err(RtcHostError::UnsupportedMedia(format!(
                "answer media must be sendonly/inactive (got {:?})",
                line.direction()
            )));
        }
    }
    if answer.media_lines.is_empty() {
        return Err(RtcHostError::InvalidSdp("answer has no m-lines".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use str0m::media::{Direction, MediaKind, Mid};

    fn browser_offer() -> String {
        let mut offerer = Rtc::new(Instant::now());
        let mut change = offerer.sdp_api();
        change.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
        change.add_media(MediaKind::Audio, Direction::RecvOnly, None, None, None);
        let (offer, _pending) = change.apply().unwrap();
        offer.to_sdp_string()
    }

    #[test]
    fn h264_profile_level_tracks_hd_cap() {
        assert_eq!(
            h264_profile_level_id_for_size(1280, 720),
            H264_PROFILE_LEVEL_ID_3_1
        );
        assert_eq!(
            h264_profile_level_id_for_size(1920, 1080),
            H264_PROFILE_LEVEL_ID_4_0
        );
        assert_eq!(
            h264_profile_level_id_for_size(2560, 1440),
            H264_PROFILE_LEVEL_ID_5_0
        );
    }

    #[test]
    fn accepts_recvonly_video_and_audio() {
        let sdp = browser_offer();
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];
        let (host, answer, summary) = RtcHost::accept_offer(&sdp, &addrs).unwrap();
        assert!(summary.has_video && summary.has_audio);
        assert!(host.has_video() && host.has_audio());
        let answer_sdp = answer.to_sdp_string();
        assert!(answer_sdp.contains("a=sendonly"), "{answer_sdp}");
        assert!(answer_sdp.contains("a=ice-lite"), "{answer_sdp}");
        assert!(answer_sdp.contains("a=candidate:"), "{answer_sdp}");
        assert!(!answer_sdp.contains("m=application"), "{answer_sdp}");
        assert!(
            answer_sdp
                .to_ascii_lowercase()
                .contains("profile-level-id=42c01f"),
            "{answer_sdp}"
        );
    }

    #[test]
    fn answer_advertises_the_requested_hd_profile_level() {
        let sdp = browser_offer();
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];
        let (_, answer, _) =
            RtcHost::accept_offer_with_h264_profile(&sdp, &addrs, H264_PROFILE_LEVEL_ID_5_0)
                .unwrap();
        let answer_sdp = answer.to_sdp_string();
        assert!(
            answer_sdp
                .to_ascii_lowercase()
                .contains("profile-level-id=42c032"),
            "{answer_sdp}"
        );
    }

    #[test]
    fn rejects_application_m_line() {
        // Inject a data-channel m-line into an otherwise valid offer.
        let sdp = browser_offer();
        let bogus = format!("{sdp}m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:9\r\n");
        let err = RtcHost::accept_offer(&bogus, &[SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))])
            .err()
            .expect("application m-line must be rejected");
        assert!(matches!(
            err,
            RtcHostError::UnsupportedMedia(_) | RtcHostError::InvalidSdp(_)
        ));
    }

    #[test]
    fn rejects_oversized_and_empty_offers() {
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];
        assert!(matches!(
            RtcHost::accept_offer(&"x".repeat(MAX_SDP_LEN + 1), &addrs),
            Err(RtcHostError::OfferTooLarge)
        ));
        assert!(matches!(
            RtcHost::accept_offer("   ", &addrs),
            Err(RtcHostError::EmptyOffer)
        ));
    }

    #[test]
    fn rejects_sendrecv_offer_direction() {
        let mut offerer = Rtc::new(Instant::now());
        let mut change = offerer.sdp_api();
        change.add_media(MediaKind::Video, Direction::SendRecv, None, None, None);
        let (offer, _pending) = change.apply().unwrap();
        let sdp = offer.to_sdp_string();
        let err = RtcHost::accept_offer(&sdp, &[SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))])
            .err()
            .unwrap();
        assert!(matches!(err, RtcHostError::UnsupportedMedia(_)));
    }

    #[test]
    fn end_to_end_handshake_and_video_rtp() {
        use str0m::media::MediaKind;
        let now = Instant::now();
        // Two str0m endpoints on loopback: one plays the browser (offerer),
        // the other is RtcHost (answerer, ICE-lite).
        let mut offerer = Rtc::new(now);
        let mut change = offerer.sdp_api();
        let vmid: Mid = change.add_media(MediaKind::Video, Direction::RecvOnly, None, None, None);
        let (offer, pending) = change.apply().unwrap();
        let offer_sdp = offer.to_sdp_string();

        // Bind a host socket the answer will advertise.
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let host_addr = socket.local_addr().unwrap();
        let browser_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        browser_socket.set_nonblocking(true).unwrap();
        let browser_addr = browser_socket.local_addr().unwrap();
        offerer.add_local_candidate(Candidate::host(browser_addr, "udp").unwrap());

        let (mut host, answer, _summary) = RtcHost::accept_offer(&offer_sdp, &[host_addr]).unwrap();
        offerer.sdp_api().accept_answer(pending, answer).unwrap();

        let mut buf = [0u8; 2000];
        let deadline = now + std::time::Duration::from_secs(10);
        let mut sent_video = false;
        let mut got_video = false;
        while Instant::now() < deadline && !got_video {
            // Pump browser -> host.
            while let Ok((n, src)) = browser_socket.recv_from(&mut buf) {
                let now = Instant::now();
                let input = Input::Receive(
                    now,
                    str0m::net::Receive {
                        proto: str0m::net::Protocol::Udp,
                        source: src,
                        destination: browser_addr,
                        contents: buf[..n].try_into().unwrap(),
                    },
                );
                if offerer.accepts(&input) {
                    let _ = offerer.handle_input(input);
                }
            }
            // Pump host outputs.
            loop {
                match host.poll_output() {
                    HostOutput::Transmit {
                        contents,
                        destination,
                    } => {
                        let _ = socket.send_to(&contents, destination);
                    }
                    HostOutput::Timeout(t) => {
                        if t <= Instant::now() {
                            let _ = host.handle_timeout(Instant::now());
                        }
                        break;
                    }
                    HostOutput::Closed => break,
                    _ => {}
                }
            }
            // Pump host -> browser.
            while let Ok((n, src)) = socket.recv_from(&mut buf) {
                let now = Instant::now();
                let _ = host.handle_datagram(now, &buf[..n], src, host_addr);
            }
            // Pump browser outputs.
            loop {
                match offerer.poll_output() {
                    Ok(Output::Transmit(t)) => {
                        let _ = browser_socket.send_to(&t.contents, t.destination);
                    }
                    Ok(Output::Timeout(t)) => {
                        if t <= Instant::now() {
                            let _ = offerer.handle_input(Input::Timeout(Instant::now()));
                        }
                        break;
                    }
                    Ok(Output::Event(Event::MediaData(data))) => {
                        if data.mid == vmid && !data.data.is_empty() {
                            got_video = true;
                        }
                    }
                    Ok(Output::Event(Event::IceConnectionStateChange(
                        IceConnectionState::Connected,
                    ))) => {}
                    Err(_) => break,
                    _ => {}
                }
            }
            if host.is_connected() && host.has_video() {
                sent_video = true;
            }
            if sent_video && !got_video {
                // Write an Annex-B keyframe NAL.
                let sample = MediaSample {
                    data: vec![0, 0, 0, 1, 0x65, 0x88, 0x84, 0x00, 0x01],
                    pts_us: 33_333,
                    keyframe: true,
                };
                let _ = host.write_video(&sample);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            // Advance browser timers too.
            let _ = offerer.handle_input(Input::Timeout(Instant::now()));
        }
        assert!(host.is_connected(), "ICE should connect over loopback");
        assert!(got_video, "browser should receive video RTP");
    }
}
