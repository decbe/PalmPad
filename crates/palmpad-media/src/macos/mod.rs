//! macOS screen video and system-audio capture (ScreenCaptureKit +
//! VideoToolbox).

mod ffi;

#[cfg(feature = "audio")]
mod audio;
#[cfg(feature = "audio")]
pub(crate) use audio::MacAudioFactory;

#[cfg(feature = "video")]
mod video;
#[cfg(feature = "video")]
pub(crate) use video::MacVideoBackend;
