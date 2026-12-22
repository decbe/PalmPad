//! Sans-IO host WebRTC engine built on `str0m`.
//!
//! PalmPad uses WebRTC only as the media plane: the browser offers recvonly
//! video/audio transceivers for the PC → phone streams (plus an optional
//! sendonly audio transceiver for the phone microphone) on the existing
//! Noise-encrypted control channel. The host answers sendonly for the former and
//! recvonly for the latter. This crate wraps the standard stack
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
///
/// `has_video` / `has_audio` are the PC → phone streams (browser offered
/// recvonly, host sends). `has_mic` is the phone → PC microphone stream
/// (browser offered sendonly, host receives).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferSummary {
    pub has_video: bool,
    pub has_audio: bool,
    pub has_mic: bool,
    pub video_mid: Option<Mid>,
    pub audio_mid: Option<Mid>,
    pub mic_mid: Option<Mid>,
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
    mic: Option<Track>,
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
    /// An encoded media packet arrived from the browser (the phone mic Opus
    /// stream). `mid` and `pt` identify the negotiated m-line/payload type.
    MediaData { mid: Mid, pt: Pt, data: Vec<u8> },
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
            .and_then(|mid| select_track(&rtc, mid, MediaKind::Video));
        let audio = summary
            .audio_mid
            .and_then(|mid| select_track(&rtc, mid, MediaKind::Audio));
        let mic = summary
            .mic_mid
            .and_then(|mid| select_track(&rtc, mid, MediaKind::Audio));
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
        if summary.has_mic && mic.is_none() {
            return Err(RtcHostError::UnsupportedMedia(
                "offer has no compatible Opus mic audio".into(),
            ));
        }

        Ok((
            Self {
                rtc,
                video,
                audio,
                mic,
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
            Event::MediaData(data) => {
                if self.mic.as_ref().is_some_and(|mic| mic.mid == data.mid) {
                    HostOutput::MediaData {
                        mid: data.mid,
                        pt: data.pt,
                        data: data.data.to_vec(),
                    }
                } else {
                    HostOutput::None
                }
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

    pub fn has_mic(&self) -> bool {
        self.mic.is_some()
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

fn select_track(rtc: &Rtc, mid: Mid, kind: MediaKind) -> Option<Track> {
    // Use the negotiated remote payload types rather than `Rtc::writer(mid)`:
    // `writer` is the send-side API and its docs promise `None` for non-sending
    // directions, while a `recvonly` mic m-line is exactly what we need here.
    let media = rtc.media(mid)?;
    if media.disabled() {
        return None;
    }
    let remote_pts = media.remote_pts();
    let params: &PayloadParams = rtc.codec_config().params().iter().find(|params| {
        remote_pts.contains(&params.pt())
            && match kind {
                MediaKind::Video => params.spec().codec == Codec::H264,
                MediaKind::Audio => params.spec().codec == Codec::Opus,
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
        has_mic: false,
        video_mid: None,
        audio_mid: None,
        mic_mid: None,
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
        let slot = match (kind, direction) {
            ("video", Direction::RecvOnly) => {
                if summary.has_video {
                    return Err(RtcHostError::UnsupportedMedia(
                        "duplicate video m-line".into(),
                    ));
                }
                summary.has_video = true;
                summary.video_mid = Some(line.mid());
                "video"
            }
            ("audio", Direction::RecvOnly) => {
                if summary.has_audio {
                    return Err(RtcHostError::UnsupportedMedia(
                        "duplicate audio m-line".into(),
                    ));
                }
                summary.has_audio = true;
                summary.audio_mid = Some(line.mid());
                "audio"
            }
            ("audio", Direction::SendOnly) => {
                if summary.has_mic {
                    return Err(RtcHostError::UnsupportedMedia(
                        "duplicate audio sendonly (mic) m-line".into(),
                    ));
                }
                summary.has_mic = true;
                summary.mic_mid = Some(line.mid());
                "audio sendonly (mic)"
            }
            ("video", other) => {
                return Err(RtcHostError::UnsupportedMedia(format!(
                    "video must be recvonly (got {other:?})"
                )))
            }
            (_, other) => {
                return Err(RtcHostError::UnsupportedMedia(format!(
                    "audio must be recvonly (host playback) or sendonly (phone mic) (got {other:?})"
                )))
            }
        };
        if line.pts.is_empty() {
            return Err(RtcHostError::InvalidSdp(format!(
                "{slot} has no payload types"
            )));
        }
    }
    if !summary.has_video && !summary.has_audio && !summary.has_mic {
        return Err(RtcHostError::InvalidSdp("offer has no active media".into()));
    }
    Ok(summary)
}

/// Validate that the generated answer is sendonly/recvonly/inactive media and
/// has no data channel.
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
        if !line.disabled
            && !matches!(
                line.direction(),
                Direction::SendOnly | Direction::RecvOnly | Direction::Inactive
            )
        {
            return Err(RtcHostError::UnsupportedMedia(format!(
                "answer media must be sendonly/recvonly/inactive (got {:?})",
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

    fn offer_with(
        media: &[(MediaKind, Direction)],
    ) -> (String, Vec<Mid>, Rtc, str0m::change::SdpPendingOffer) {
        let mut offerer = Rtc::new(Instant::now());
        let mut change = offerer.sdp_api();
        let mids: Vec<Mid> = media
            .iter()
            .map(|&(kind, direction)| change.add_media(kind, direction, None, None, None))
            .collect();
        let (offer, pending) = change.apply().unwrap();
        (offer.to_sdp_string(), mids, offerer, pending)
    }

    fn goertzel_magnitude(samples: &[i16], freq: f32, rate: f32) -> f32 {
        let n = samples.len() as f32;
        let k = (freq * n / rate).round();
        let w = 2.0 * std::f32::consts::PI * k / n;
        let coeff = 2.0 * w.cos();
        let (mut s1, mut s2) = (0.0f32, 0.0f32);
        for &sample in samples {
            let s0 = sample as f32 + coeff * s1 - s2;
            s2 = s1;
            s1 = s0;
        }
        (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0).sqrt()
    }

    #[test]
    fn accepts_three_m_lines_video_audio_and_mic() {
        let (sdp, mids, mut offerer, pending) = offer_with(&[
            (MediaKind::Video, Direction::RecvOnly),
            (MediaKind::Audio, Direction::RecvOnly),
            (MediaKind::Audio, Direction::SendOnly),
        ]);
        let (vmid, amid, mic_mid) = (mids[0], mids[1], mids[2]);
        let inspected = inspect_offer(&sdp).unwrap();
        assert!(inspected.has_video && inspected.has_audio && inspected.has_mic);
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];
        let (host, answer, summary) = RtcHost::accept_offer(&sdp, &addrs).unwrap();
        assert_eq!(inspected, summary);

        assert!(summary.has_video && summary.has_audio && summary.has_mic);
        assert_eq!(summary.video_mid, Some(vmid));
        assert_eq!(summary.audio_mid, Some(amid));
        assert_eq!(summary.mic_mid, Some(mic_mid));
        assert!(host.has_video() && host.has_audio() && host.has_mic());

        let answer_sdp = answer.to_sdp_string();
        validate_answer(&answer_sdp).unwrap();
        let parsed = SdpAnswer::from_sdp_string(&answer_sdp).unwrap();
        let direction_of = |mid: Mid| {
            parsed
                .media_lines
                .iter()
                .find(|line| line.mid() == mid)
                .map(|line| line.direction())
                .unwrap()
        };
        assert_eq!(direction_of(vmid), Direction::SendOnly, "{answer_sdp}");
        assert_eq!(direction_of(amid), Direction::SendOnly, "{answer_sdp}");
        assert_eq!(direction_of(mic_mid), Direction::RecvOnly, "{answer_sdp}");

        // The offering phone must be able to apply the answer too.
        offerer.sdp_api().accept_answer(pending, answer).unwrap();
    }

    #[test]
    fn receives_phone_microphone_opus_and_decodes_tone() {
        use palmpad_media::{AudioFormat, OpusDecoder, OpusEncoder};

        let now = Instant::now();
        let (offer_sdp, mids, mut offerer, pending) =
            offer_with(&[(MediaKind::Audio, Direction::SendOnly)]);
        let mic_mid = mids[0];

        let host_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        host_socket.set_nonblocking(true).unwrap();
        let host_addr = host_socket.local_addr().unwrap();
        let phone_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        phone_socket.set_nonblocking(true).unwrap();
        let phone_addr = phone_socket.local_addr().unwrap();
        offerer.add_local_candidate(Candidate::host(phone_addr, "udp").unwrap());

        let (mut host, answer, summary) = RtcHost::accept_offer(&offer_sdp, &[host_addr]).unwrap();
        assert!(summary.has_mic && !summary.has_audio && !summary.has_video);
        assert_eq!(summary.mic_mid, Some(mic_mid));
        assert!(host.has_mic());
        let answer_sdp = answer.to_sdp_string();
        let parsed = SdpAnswer::from_sdp_string(&answer_sdp).unwrap();
        let mic_line = parsed
            .media_lines
            .iter()
            .find(|line| line.mid() == mic_mid)
            .expect("answer has the mic m-line");
        assert_eq!(mic_line.direction(), Direction::RecvOnly, "{answer_sdp}");
        offerer.sdp_api().accept_answer(pending, answer).unwrap();

        // Encode 25 x 20 ms frames of a 440 Hz mono tone with the real Opus encoder.
        let format = AudioFormat::VOICE;
        let frame_samples = format.samples_per_frame();
        let mut encoder = OpusEncoder::new(format, 32_000).unwrap();
        let packet_count = 25;
        let mut packets = Vec::with_capacity(packet_count);
        let mut phase = 0.0f32;
        let step = 440.0 * 2.0 * std::f32::consts::PI / format.sample_rate as f32;
        for _ in 0..packet_count {
            let samples: Vec<i16> = (0..frame_samples)
                .map(|_| {
                    let sample = (phase.sin() * 12_000.0) as i16;
                    phase = (phase + step) % (2.0 * std::f32::consts::PI);
                    sample
                })
                .collect();
            let packet = encoder.encode(&samples).unwrap();
            assert!(!packet.is_empty());
            packets.push(packet);
        }

        let opus_pt = offerer
            .writer(mic_mid)
            .expect("phone writer for mic m-line")
            .payload_params()
            .find(|params| params.spec().codec == Codec::Opus)
            .map(|params| params.pt())
            .expect("phone negotiated Opus");
        assert_eq!(host.mic.as_ref().map(|track| track.pt), Some(opus_pt));

        let mut buf = [0u8; 2000];
        let deadline = now + std::time::Duration::from_secs(10);
        let mut phone_connected = false;
        let mut sent = 0usize;
        let mut pts_us = 0u64;
        let mut next_send = Instant::now();
        let mut received: Vec<(Mid, Pt, Vec<u8>)> = Vec::new();
        while Instant::now() < deadline && received.len() < packets.len() {
            // Host -> phone socket.
            while let Ok((n, src)) = phone_socket.recv_from(&mut buf) {
                let now = Instant::now();
                let input = Input::Receive(
                    now,
                    str0m::net::Receive {
                        proto: str0m::net::Protocol::Udp,
                        source: src,
                        destination: phone_addr,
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
                        let _ = host_socket.send_to(&contents, destination);
                    }
                    HostOutput::Timeout(t) => {
                        if t <= Instant::now() {
                            let _ = host.handle_timeout(Instant::now());
                        }
                        break;
                    }
                    HostOutput::MediaData { mid, pt, data } => {
                        received.push((mid, pt, data));
                    }
                    HostOutput::Closed => break,
                    _ => {}
                }
            }
            // Phone -> host socket.
            while let Ok((n, src)) = host_socket.recv_from(&mut buf) {
                let now = Instant::now();
                let _ = host.handle_datagram(now, &buf[..n], src, host_addr);
            }
            // Pump phone outputs.
            loop {
                match offerer.poll_output() {
                    Ok(Output::Transmit(t)) => {
                        let _ = phone_socket.send_to(&t.contents, t.destination);
                    }
                    Ok(Output::Timeout(t)) => {
                        if t <= Instant::now() {
                            let _ = offerer.handle_input(Input::Timeout(Instant::now()));
                        }
                        break;
                    }
                    Ok(Output::Event(Event::IceConnectionStateChange(
                        IceConnectionState::Connected | IceConnectionState::Completed,
                    ))) => {
                        phone_connected = true;
                    }
                    Err(_) => break,
                    _ => {}
                }
            }
            if offerer.is_connected() {
                phone_connected = true;
            }
            if phone_connected
                && host.is_connected()
                && sent < packets.len()
                && Instant::now() >= next_send
            {
                let writer = offerer.writer(mic_mid).unwrap();
                writer
                    .write(
                        opus_pt,
                        Instant::now(),
                        MediaTime::from_micros(pts_us),
                        packets[sent].clone(),
                    )
                    .unwrap();
                sent += 1;
                pts_us += 20_000;
                next_send = Instant::now() + std::time::Duration::from_millis(20);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
            let _ = offerer.handle_input(Input::Timeout(Instant::now()));
        }

        assert!(host.is_connected(), "ICE should connect over loopback");
        assert!(phone_connected, "phone ICE should connect");
        assert_eq!(sent, packet_count, "phone should have written every packet");
        assert!(
            received.len() >= 20,
            "expected at least 20 mic packets, got {}",
            received.len()
        );
        for (mid, pt, data) in &received {
            assert_eq!(*mid, mic_mid);
            assert_eq!(*pt, opus_pt);
            assert!(!data.is_empty());
        }

        let mut decoder = OpusDecoder::new(format).unwrap();
        let mut pcm = Vec::new();
        let mut frame = vec![0i16; frame_samples * 3];
        for (_, _, packet) in &received {
            let decoded = decoder.decode(packet, &mut frame).unwrap();
            assert!(decoded >= frame_samples, "short Opus frame: {decoded}");
            pcm.extend_from_slice(&frame[..frame_samples]);
        }
        assert!(
            pcm.iter().any(|&sample| sample != 0),
            "decoded PCM is silent"
        );
        let rms = (pcm
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / pcm.len() as f64)
            .sqrt();
        assert!(
            (3_000.0..15_000.0).contains(&rms),
            "decoded PCM RMS {rms:.1} outside expected tone range"
        );
        let tone = goertzel_magnitude(&pcm, 440.0, format.sample_rate as f32);
        let off_tone = goertzel_magnitude(&pcm, 1_000.0, format.sample_rate as f32);
        assert!(
            tone > off_tone * 5.0,
            "decoded tone not dominant at 440 Hz (440={tone:.0}, 1000={off_tone:.0})"
        );
    }

    #[test]
    fn rejects_invalid_directions_and_duplicates() {
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];

        let (sdp, _, _, _) = offer_with(&[
            (MediaKind::Audio, Direction::RecvOnly),
            (MediaKind::Audio, Direction::RecvOnly),
        ]);
        let err = RtcHost::accept_offer(&sdp, &addrs).err().unwrap();
        assert!(
            matches!(&err, RtcHostError::UnsupportedMedia(message) if message.contains("duplicate audio")),
            "{err}"
        );

        let (sdp, _, _, _) = offer_with(&[
            (MediaKind::Audio, Direction::SendOnly),
            (MediaKind::Audio, Direction::SendOnly),
        ]);
        let err = RtcHost::accept_offer(&sdp, &addrs).err().unwrap();
        assert!(
            matches!(&err, RtcHostError::UnsupportedMedia(message) if message.contains("duplicate audio sendonly")),
            "{err}"
        );

        let (sdp, _, _, _) = offer_with(&[(MediaKind::Video, Direction::SendOnly)]);
        assert!(matches!(
            RtcHost::accept_offer(&sdp, &addrs),
            Err(RtcHostError::UnsupportedMedia(_))
        ));

        let (sdp, _, _, _) = offer_with(&[(MediaKind::Audio, Direction::SendRecv)]);
        assert!(matches!(
            RtcHost::accept_offer(&sdp, &addrs),
            Err(RtcHostError::UnsupportedMedia(_))
        ));

        let (sdp, _, _, _) = offer_with(&[(MediaKind::Audio, Direction::RecvOnly)]);
        let no_pts: String = sdp
            .lines()
            .map(|line| {
                if line.starts_with("m=audio ") {
                    let mut parts: Vec<&str> = line.split_whitespace().collect();
                    parts.truncate(3);
                    format!("{}\r\n", parts.join(" "))
                } else {
                    format!("{line}\r\n")
                }
            })
            .collect();
        assert!(matches!(
            RtcHost::accept_offer(&no_pts, &addrs),
            Err(RtcHostError::InvalidSdp(_) | RtcHostError::UnsupportedMedia(_))
        ));
    }

    #[test]
    fn validate_answer_rejects_sendrecv_and_application() {
        let (sdp, _, _, _) = offer_with(&[(MediaKind::Audio, Direction::RecvOnly)]);
        let addrs = [SocketAddr::from((Ipv4Addr::LOCALHOST, 9999))];
        let (_, answer, _) = RtcHost::accept_offer(&sdp, &addrs).unwrap();
        let answer_sdp = answer.to_sdp_string();
        let bad_direction = answer_sdp.replace("a=sendonly", "a=sendrecv");
        assert!(matches!(
            validate_answer(&bad_direction),
            Err(RtcHostError::UnsupportedMedia(_))
        ));
        let bad_application =
            format!("{answer_sdp}m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:9\r\n");
        assert!(matches!(
            validate_answer(&bad_application),
            Err(RtcHostError::InvalidSdp(_) | RtcHostError::UnsupportedMedia(_))
        ));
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
