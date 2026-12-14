//! Shared protocol types for PalmPad.
//!
//! This crate is intentionally I/O-free: it defines the control-plane message
//! schema and the MessagePack codec. The server, desktop host, and mobile host
//! all depend on it, and `ts-rs` exports the same types to TypeScript so the
//! PWA cannot drift from Rust.

pub mod codec;
pub mod error;
pub mod protocol;

pub use codec::{decode_control, encode_control};
pub use error::{Error, Result};
pub use protocol::*;

/// Wire protocol version. Bumped only for breaking changes.
///
/// 4: `audio_start` lost its `source` field; the host no longer offers its
/// microphone, only the default sink's monitor.
///
/// 5: live text (`text_bind`/`text_target`/`text_sync`/fields scope) was
/// removed wholesale, along with `live_id`/`force`/`composing`/`seq` fields on
/// the text messages.
pub const PROTOCOL_VERSION: u16 = 5;
