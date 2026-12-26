//! Windows screen video and system-audio capture.

#[cfg(feature = "audio")]
mod audio;

#[cfg(feature = "audio")]
pub(crate) mod virtual_mic;

#[cfg(feature = "audio")]
pub(crate) use audio::WindowsAudioFactory;

#[cfg(feature = "video")]
mod capture;
#[cfg(feature = "video")]
mod encoder;
#[cfg(feature = "video")]
mod video;

#[cfg(feature = "video")]
pub(crate) use video::WindowsVideoBackend;
