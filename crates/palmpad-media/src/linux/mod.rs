//! Linux audio capture. Window capture was removed with the preview feature.

#[cfg(feature = "audio")]
mod audio;

#[cfg(feature = "audio")]
pub use audio::{CommandAudioFactory, CommandSource};
