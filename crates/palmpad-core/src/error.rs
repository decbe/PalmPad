use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("codec error: {0}")]
    Codec(String),

    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),

    #[error("invalid frame: {0}")]
    InvalidFrame(String),

    #[error("protocol error: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, Error>;
