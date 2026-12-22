//! Linux audio capture. Window capture was removed with the preview feature.

#[cfg(feature = "audio")]
mod audio;
mod virtual_mic;

#[cfg(feature = "audio")]
pub use audio::{CommandAudioFactory, CommandSource};
pub use virtual_mic::PipeWireVirtualMic;
