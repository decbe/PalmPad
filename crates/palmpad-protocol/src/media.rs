use crate::FrameError;

pub const KIND_AUDIO_OPUS: u8 = 0x10;
/// H.264 Annex-B access unit on the media lane (WebSocket video fallback).
pub const KIND_VIDEO_H264: u8 = 0x11;
/// 48 kHz mono s16le PCM frame on the media lane (WebSocket mic fallback).
pub const KIND_MIC_PCM16: u8 = 0x12;

/// `flags` bit 0 marks an H.264 IDR access unit; a non-keyframe must never be
/// used to start a decoder (the reference chain may have gaps after a watch
/// coalescing or a reconnect).
pub const FLAG_VIDEO_KEYFRAME: u8 = 0x01;

/// `kind(1) + stream(1) + seq(4) + pts_ms(8) + flags(1)`.
pub const MEDIA_HEADER_LEN: usize = 15;
/// video payload prefix: `width: u32 BE || height: u32 BE`.
pub const VIDEO_HEADER_LEN: usize = 8;
/// Standard 20 ms frame at 48 kHz = 960 samples = 1920 bytes.
pub const MIC_PCM_FRAME_SAMPLES: usize = 960;
pub const MIC_PCM_FRAME_BYTES: usize = MIC_PCM_FRAME_SAMPLES * 2;
/// Server accepts slightly irregular chunks but caps them to avoid a slow-loris.
pub const MIC_PCM_MAX_BYTES: usize = 4096;

/// A media packet on the media lane.
///
/// Audio packets are 20 ms Opus frames, encrypted by the lane cipher before
/// hitting the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFrame {
    pub kind: u8,
    pub stream: u8,
    pub seq: u32,
    pub pts_ms: u64,
    pub flags: u8,
    pub payload: Vec<u8>,
}

impl MediaFrame {
    pub fn audio(stream: u8, seq: u32, pts_ms: u64, opus: Vec<u8>) -> Self {
        Self {
            kind: KIND_AUDIO_OPUS,
            stream,
            seq,
            pts_ms,
            flags: 0,
            payload: opus,
        }
    }

    /// `payload = width: u32 BE || height: u32 BE || Annex-B access unit`.
    pub fn video(
        stream: u8,
        seq: u32,
        pts_ms: u64,
        keyframe: bool,
        width: u32,
        height: u32,
        annex_b: Vec<u8>,
    ) -> Self {
        let mut payload = Vec::with_capacity(VIDEO_HEADER_LEN + annex_b.len());
        payload.extend_from_slice(&width.to_be_bytes());
        payload.extend_from_slice(&height.to_be_bytes());
        payload.extend_from_slice(&annex_b);
        Self {
            kind: KIND_VIDEO_H264,
            stream,
            seq,
            pts_ms,
            flags: if keyframe { FLAG_VIDEO_KEYFRAME } else { 0 },
            payload,
        }
    }

    /// Split a video payload back into its dimensions and Annex-B access unit.
    pub fn video_payload(&self) -> Result<(u32, u32, &[u8]), FrameError> {
        if self.kind != KIND_VIDEO_H264 {
            return Err(FrameError::UnexpectedKind(self.kind));
        }
        if self.payload.len() < VIDEO_HEADER_LEN {
            return Err(FrameError::TooShort(self.payload.len()));
        }
        Ok((
            u32::from_be_bytes(self.payload[0..4].try_into().expect("length checked")),
            u32::from_be_bytes(self.payload[4..8].try_into().expect("length checked")),
            &self.payload[VIDEO_HEADER_LEN..],
        ))
    }

    pub fn is_video_keyframe(&self) -> bool {
        self.kind == KIND_VIDEO_H264 && self.flags & FLAG_VIDEO_KEYFRAME != 0
    }

    pub fn mic(stream: u8, seq: u32, pts_ms: u64, pcm: Vec<u8>) -> Self {
        Self {
            kind: KIND_MIC_PCM16,
            stream,
            seq,
            pts_ms,
            flags: 0,
            payload: pcm,
        }
    }

    /// Validate a mic payload: non-empty, even (s16le) and bounded.
    pub fn mic_payload_valid(payload: &[u8]) -> bool {
        !payload.is_empty() && payload.len() <= MIC_PCM_MAX_BYTES && payload.len().is_multiple_of(2)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(MEDIA_HEADER_LEN + self.payload.len());
        out.push(self.kind);
        out.push(self.stream);
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.pts_ms.to_be_bytes());
        out.push(self.flags);
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn decode(frame: &[u8]) -> Result<Self, FrameError> {
        if frame.len() < MEDIA_HEADER_LEN {
            return Err(FrameError::TooShort(frame.len()));
        }
        Ok(Self {
            kind: frame[0],
            stream: frame[1],
            seq: u32::from_be_bytes(frame[2..6].try_into().expect("length checked")),
            pts_ms: u64::from_be_bytes(frame[6..14].try_into().expect("length checked")),
            flags: frame[14],
            payload: frame[MEDIA_HEADER_LEN..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_round_trips() {
        let frame = MediaFrame::audio(3, 7, 1_700_000_000_000, vec![0x4f, 0x70, 0x75, 0x73]);
        let decoded = MediaFrame::decode(&frame.encode()).unwrap();
        assert_eq!(decoded, frame);
        assert_eq!(decoded.kind, KIND_AUDIO_OPUS);
    }

    #[test]
    fn empty_payload_is_valid() {
        let frame = MediaFrame::audio(0, 0, 0, Vec::new());
        assert_eq!(MediaFrame::decode(&frame.encode()).unwrap(), frame);
    }

    #[test]
    fn short_frame_is_rejected() {
        assert_eq!(
            MediaFrame::decode(&[0u8; MEDIA_HEADER_LEN - 1]),
            Err(FrameError::TooShort(MEDIA_HEADER_LEN - 1))
        );
    }

    #[test]
    fn video_round_trips_with_keyframe_flag_and_dimensions() {
        let frame = MediaFrame::video(
            1,
            9,
            1234,
            true,
            1920,
            1080,
            vec![0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x28, 0, 0, 0, 1, 0x65, 0x88],
        );
        let decoded = MediaFrame::decode(&frame.encode()).unwrap();
        assert_eq!(decoded.kind, KIND_VIDEO_H264);
        assert_eq!(decoded.stream, 1);
        assert_eq!(decoded.seq, 9);
        assert_eq!(decoded.pts_ms, 1234);
        assert!(decoded.is_video_keyframe());
        assert_eq!(
            decoded.video_payload().unwrap(),
            (1920, 1080, frame.payload[VIDEO_HEADER_LEN..].as_ref())
        );
        assert_eq!(decoded, frame);

        let p = MediaFrame::video(1, 10, 1235, false, 4, 2, vec![0, 0, 0, 1, 0x41]);
        assert!(!p.is_video_keyframe());
    }

    #[test]
    fn video_payload_rejects_wrong_kind_and_short_header() {
        let audio = MediaFrame::audio(0, 0, 0, vec![1, 2, 3]);
        assert_eq!(
            audio.video_payload(),
            Err(FrameError::UnexpectedKind(KIND_AUDIO_OPUS))
        );
        let mut malformed = MediaFrame::video(1, 0, 0, true, 4, 2, vec![]);
        malformed.payload = vec![0, 0, 0];
        assert_eq!(malformed.video_payload(), Err(FrameError::TooShort(3)));
    }

    #[test]
    fn mic_payload_validation() {
        assert!(MediaFrame::mic_payload_valid(&[0; MIC_PCM_FRAME_BYTES]));
        assert!(MediaFrame::mic_payload_valid(&[0; 2]));
        assert!(!MediaFrame::mic_payload_valid(&[]));
        assert!(!MediaFrame::mic_payload_valid(&[0, 1, 2]));
        assert!(!MediaFrame::mic_payload_valid(&[0; MIC_PCM_MAX_BYTES + 1]));
        let frame = MediaFrame::mic(1, 5, 77, vec![0x01, 0xfe]);
        let decoded = MediaFrame::decode(&frame.encode()).unwrap();
        assert_eq!(decoded.kind, KIND_MIC_PCM16);
        assert_eq!(decoded.seq, 5);
        assert!(MediaFrame::mic_payload_valid(&decoded.payload));
    }
}
