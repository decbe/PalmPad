use crate::FrameError;

/// Kind byte for a fast pointer frame.
pub const KIND_FAST_POINTER: u8 = 0x01;

/// `kind(1) + seq(4) + dx(2) + dy(2) + flags(1)`.
pub const FAST_POINTER_LEN: usize = 10;

/// Pointer/mouse fast frame.
///
/// `flags` packs buttons in bits 0–2 and modifiers in bits 3–6:
/// `buttons | (mods << 3)`. This keeps a 120 Hz pointer event at 10 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FastPointer {
    pub seq: u32,
    pub dx: i16,
    pub dy: i16,
    pub buttons: u8,
    pub mods: u8,
}

impl FastPointer {
    pub fn encode(&self) -> [u8; FAST_POINTER_LEN] {
        let mut out = [0u8; FAST_POINTER_LEN];
        out[0] = KIND_FAST_POINTER;
        out[1..5].copy_from_slice(&self.seq.to_be_bytes());
        out[5..7].copy_from_slice(&self.dx.to_be_bytes());
        out[7..9].copy_from_slice(&self.dy.to_be_bytes());
        out[9] = (self.buttons & 0x07) | ((self.mods & 0x0f) << 3);
        out
    }

    pub fn decode(frame: &[u8]) -> Result<Self, FrameError> {
        if frame.len() < FAST_POINTER_LEN {
            return Err(FrameError::TooShort(frame.len()));
        }
        if frame[0] != KIND_FAST_POINTER {
            return Err(FrameError::UnexpectedKind(frame[0]));
        }
        let seq = u32::from_be_bytes(frame[1..5].try_into().expect("length checked"));
        let dx = i16::from_be_bytes(frame[5..7].try_into().expect("length checked"));
        let dy = i16::from_be_bytes(frame[7..9].try_into().expect("length checked"));
        let flags = frame[9];
        Ok(Self {
            seq,
            dx,
            dy,
            buttons: flags & 0x07,
            mods: (flags >> 3) & 0x0f,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let frame = FastPointer {
            seq: 42,
            dx: -12,
            dy: 300,
            buttons: 0b101,
            mods: 0b0101,
        };
        let bytes = frame.encode();
        assert_eq!(bytes.len(), FAST_POINTER_LEN);
        assert_eq!(FastPointer::decode(&bytes).unwrap(), frame);
    }

    #[test]
    fn rejects_wrong_kind() {
        let mut bytes = FastPointer {
            seq: 1,
            dx: 0,
            dy: 0,
            buttons: 0,
            mods: 0,
        }
        .encode();
        bytes[0] = 0x02;
        assert_eq!(
            FastPointer::decode(&bytes),
            Err(FrameError::UnexpectedKind(0x02))
        );
    }

    #[test]
    fn rejects_short_frame() {
        assert_eq!(
            FastPointer::decode(&[KIND_FAST_POINTER; 9]),
            Err(FrameError::TooShort(9))
        );
    }

    #[test]
    fn negative_deltas_survive() {
        let frame = FastPointer {
            seq: u32::MAX,
            dx: i16::MIN,
            dy: i16::MAX,
            buttons: 0,
            mods: 0,
        };
        assert_eq!(FastPointer::decode(&frame.encode()).unwrap(), frame);
    }
}
