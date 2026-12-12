//! Binary framing for the media and fast-input lanes.
//!
//! The control lane uses MessagePack (`palmpad-core`). High-rate pointer
//! events and media packets use fixed headers so the hot path never pays a
//! codec tax.

pub mod fast;
pub mod media;

pub use fast::{FastPointer, FAST_POINTER_LEN, KIND_FAST_POINTER};
pub use media::{MediaFrame, KIND_AUDIO_OPUS, KIND_PCM_S16LE, MEDIA_HEADER_LEN};

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("frame too short: {0} bytes")]
    TooShort(usize),

    #[error("unexpected kind: 0x{0:02x}")]
    UnexpectedKind(u8),
}
