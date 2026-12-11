use thiserror::Error;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("noise error: {0}")]
    Noise(String),

    #[error("handshake is not finished")]
    HandshakeNotFinished,

    #[error("aead error: {0}")]
    Aead(String),

    #[error("replay: expected seq {expected}, got {got}")]
    Replay { expected: u64, got: u64 },

    #[error("random source failed: {0}")]
    Random(String),

    #[error("invalid frame length: {0}")]
    InvalidLength(usize),

    #[error("storage error: {0}")]
    Storage(String),
}

pub type Result<T> = std::result::Result<T, CryptoError>;
