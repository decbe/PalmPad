//! Crypto primitives for PalmPad.
//!
//! - `handshake`: Noise `XX` (first pairing) and `IK` (known keys) over X25519.
//! - `lane`: per-lane XChaCha20-Poly1305 with explicit monotonic sequence numbers.
//!
//! The handshake itself is delegated to `snow`; we do not hand-roll Noise.
//! Lane keys are derived from the handshake hash with HKDF-SHA256 and a stable
//! label, so control/media/bulk never share a key.

pub mod error;
pub mod handshake;
pub mod lane;

pub use error::{CryptoError, Result};
pub use handshake::{Handshake, Identity, Pattern, StaticKeypair};
pub use lane::{Direction, LaneCipher};
