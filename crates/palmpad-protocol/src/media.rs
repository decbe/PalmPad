use crate::FrameError;

pub const KIND_AUDIO_OPUS: u8 = 0x10;

/// `kind(1) + stream(1) + seq(4) + pts_ms(8) + flags(1)`.
pub const MEDIA_HEADER_LEN: usize = 15;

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
}
