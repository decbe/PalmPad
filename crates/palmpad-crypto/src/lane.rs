use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::error::{CryptoError, Result};

const SEQ_LEN: usize = 8;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MIN_FRAME_LEN: usize = SEQ_LEN + NONCE_LEN + TAG_LEN;

/// Which half of a lane cipher a peer needs.
///
/// Each direction gets its own key so the two sequence counters never feed the
/// same key, and a frame reflected back at its sender cannot be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    InitiatorToResponder,
    ResponderToInitiator,
}

impl Direction {
    fn label_suffix(self) -> &'static [u8] {
        match self {
            Direction::InitiatorToResponder => b"/i2r",
            Direction::ResponderToInitiator => b"/r2i",
        }
    }

    pub fn peer(self) -> Self {
        match self {
            Direction::InitiatorToResponder => Direction::ResponderToInitiator,
            Direction::ResponderToInitiator => Direction::InitiatorToResponder,
        }
    }
}

/// Per-lane, per-direction AEAD cipher.
///
/// Frame layout (not part of the application protocol):
/// `seq (8, BE) || nonce (24) || ciphertext+tag`
///
/// The sequence number is in clear so a receiver can reject a replayed or
/// out-of-order frame before touching the ciphertext; it is also the AAD, so
/// tampering with it fails the MAC.
pub struct LaneCipher {
    key: [u8; 32],
    tx_seq: u64,
    rx_seq: u64,
}

impl LaneCipher {
    /// Derive a directional lane key from the Noise transcript and a lane label.
    ///
    /// Labels are distinct per lane (`b"control"`, `b"media"`, `b"bulk"`) and get
    /// a direction suffix, so a frame from one lane or direction cannot be
    /// opened by another.
    pub fn new(handshake_hash: &[u8], label: &[u8], direction: Direction) -> Result<Self> {
        let hk = Hkdf::<Sha256>::new(Some(b"palmpad-noise-v1"), handshake_hash);
        let mut info = Vec::with_capacity(label.len() + 4);
        info.extend_from_slice(label);
        info.extend_from_slice(direction.label_suffix());

        let mut key = [0u8; 32];
        hk.expand(&info, &mut key)
            .map_err(|_| CryptoError::Aead("hkdf expand failed".into()))?;
        Ok(Self {
            key,
            tx_seq: 0,
            rx_seq: 0,
        })
    }

    /// Build the pair of ciphers one peer needs: `(send, receive)`.
    pub fn for_peer(
        handshake_hash: &[u8],
        label: &[u8],
        outgoing: Direction,
    ) -> Result<(Self, Self)> {
        Ok((
            Self::new(handshake_hash, label, outgoing)?,
            Self::new(handshake_hash, label, outgoing.peer())?,
        ))
    }

    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::getrandom(&mut nonce).map_err(|e| CryptoError::Random(e.to_string()))?;

        let seq_bytes = self.tx_seq.to_be_bytes();
        let cipher = XChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| CryptoError::Aead(e.to_string()))?;
        let ciphertext = cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &seq_bytes,
                },
            )
            .map_err(|e| CryptoError::Aead(e.to_string()))?;

        let mut frame = Vec::with_capacity(SEQ_LEN + NONCE_LEN + ciphertext.len());
        frame.extend_from_slice(&seq_bytes);
        frame.extend_from_slice(&nonce);
        frame.extend_from_slice(&ciphertext);
        self.tx_seq += 1;
        Ok(frame)
    }

    pub fn open(&mut self, frame: &[u8]) -> Result<Vec<u8>> {
        if frame.len() < MIN_FRAME_LEN {
            return Err(CryptoError::InvalidLength(frame.len()));
        }

        let seq_bytes = &frame[..SEQ_LEN];
        let seq = u64::from_be_bytes(seq_bytes.try_into().expect("length checked"));
        if seq != self.rx_seq {
            return Err(CryptoError::Replay {
                expected: self.rx_seq,
                got: seq,
            });
        }

        let nonce = &frame[SEQ_LEN..SEQ_LEN + NONCE_LEN];
        let ciphertext = &frame[SEQ_LEN + NONCE_LEN..];
        let cipher = XChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| CryptoError::Aead(e.to_string()))?;
        let plaintext = cipher
            .decrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: seq_bytes,
                },
            )
            .map_err(|e| CryptoError::Aead(e.to_string()))?;

        self.rx_seq += 1;
        Ok(plaintext)
    }

    pub fn tx_seq(&self) -> u64 {
        self.tx_seq
    }

    pub fn rx_seq(&self) -> u64 {
        self.rx_seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(seed: u8) -> Vec<u8> {
        vec![seed; 32]
    }

    fn peer_pair(h: &[u8], label: &[u8]) -> ([LaneCipher; 2], [LaneCipher; 2]) {
        let initiator = LaneCipher::for_peer(h, label, Direction::InitiatorToResponder).unwrap();
        let responder = LaneCipher::for_peer(h, label, Direction::ResponderToInitiator).unwrap();
        ([initiator.0, initiator.1], [responder.0, responder.1])
    }

    #[test]
    fn seal_open_round_trips() {
        let h = hash(7);
        let ([mut i_tx, _], [_r_tx, mut r_rx]) = peer_pair(&h, b"control");
        let msg = b"hello lane";
        let frame = i_tx.seal(msg).unwrap();
        assert_eq!(r_rx.open(&frame).unwrap(), msg);
        assert_eq!(i_tx.tx_seq(), 1);
        assert_eq!(r_rx.rx_seq(), 1);
    }

    #[test]
    fn directions_have_distinct_keys() {
        let h = hash(9);
        let ([mut i_tx, _], [_r_tx, mut r_rx]) = peer_pair(&h, b"control");
        let frame = i_tx.seal(b"x").unwrap();
        // Same lane, wrong direction: the i2r ciphertext must not open under r2i.
        let mut wrong = LaneCipher::new(&h, b"control", Direction::ResponderToInitiator).unwrap();
        assert!(matches!(wrong.open(&frame), Err(CryptoError::Aead(_))));
        assert_eq!(r_rx.open(&frame).unwrap(), b"x");
    }

    #[test]
    fn reflected_frame_is_rejected() {
        let h = hash(10);
        let ([mut i_tx, mut i_rx], _) = peer_pair(&h, b"media");
        let frame = i_tx.seal(b"echo").unwrap();
        assert!(i_rx.open(&frame).is_err());
    }

    #[test]
    fn replay_is_rejected() {
        let h = hash(1);
        let ([mut i_tx, _], [_r_tx, mut r_rx]) = peer_pair(&h, b"media");
        let frame = i_tx.seal(b"audio").unwrap();
        r_rx.open(&frame).unwrap();
        assert!(matches!(r_rx.open(&frame), Err(CryptoError::Replay { .. })));
    }

    #[test]
    fn tampering_is_rejected() {
        let h = hash(2);
        let ([mut i_tx, _], [_r_tx, mut r_rx]) = peer_pair(&h, b"bulk");
        let mut frame = i_tx.seal(b"file chunk").unwrap();
        let last = frame.len() - 1;
        frame[last] ^= 0x01;
        assert!(matches!(r_rx.open(&frame), Err(CryptoError::Aead(_))));
    }

    #[test]
    fn labels_are_isolated() {
        let h = hash(3);
        let mut tx = LaneCipher::new(&h, b"control", Direction::InitiatorToResponder).unwrap();
        let mut rx = LaneCipher::new(&h, b"media", Direction::InitiatorToResponder).unwrap();
        let frame = tx.seal(b"wrong lane").unwrap();
        assert!(matches!(rx.open(&frame), Err(CryptoError::Aead(_))));
    }

    #[test]
    fn out_of_order_is_rejected() {
        let h = hash(4);
        let ([mut i_tx, _], [_r_tx, mut r_rx]) = peer_pair(&h, b"control");
        let first = i_tx.seal(b"zero").unwrap();
        let second = i_tx.seal(b"one").unwrap();
        assert!(matches!(
            r_rx.open(&second),
            Err(CryptoError::Replay { .. })
        ));
        assert_eq!(r_rx.open(&first).unwrap(), b"zero");
    }

    #[test]
    fn short_frame_is_rejected() {
        let h = hash(5);
        let mut rx = LaneCipher::new(&h, b"control", Direction::InitiatorToResponder).unwrap();
        assert!(matches!(
            rx.open(&[0u8; 8]),
            Err(CryptoError::InvalidLength(8))
        ));
    }
}
