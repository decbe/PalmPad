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
pub const PROTOCOL_VERSION: u16 = 4;

/// Additive capability advertised in `Hello.capabilities`. Phones only show
/// the live text-target UI and send `text_bind` when the server lists it.
pub const TEXT_LIVE_CAPABILITY: &str = "text_live_v1";
