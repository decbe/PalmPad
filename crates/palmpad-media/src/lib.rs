//! PC → phone audio contracts.
//!
//! Platform implementations land per OS; keeping the traits and the synthetic
//! source here lets the server be tested without a sound card.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("media is not supported on this platform")]
    Unsupported,

    #[error("capture failed: {0}")]
    Capture(String),

    #[error("encoder failed: {0}")]
    Encode(String),

    #[error("decoder failed: {0}")]
    Decode(String),

    #[error("device unavailable: {0}")]
    Device(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_ms: u16,
}

impl AudioFormat {
    pub const VOICE: Self = Self {
        sample_rate: 48_000,
        channels: 1,
        frame_ms: 20,
    };

    /// System-audio (sink monitor) capture: stereo keeps the music image and
    /// pairs with a higher Opus bitrate. The macOS backend still downmixes to
    /// mono (its FFI refuses stereo), so callers must fall back when `open`
    /// rejects this format.
    pub const MUSIC: Self = Self {
        sample_rate: 48_000,
        channels: 2,
        frame_ms: 20,
    };

    pub fn samples_per_frame(&self) -> usize {
        (self.sample_rate as usize * self.frame_ms as usize) / 1000 * self.channels as usize
    }
}

/// A 16-bit PCM source (the PC's system audio, never its microphone).
pub trait AudioSource: Send {
    fn format(&self) -> AudioFormat;
    fn read(&mut self, out: &mut [i16]) -> Result<usize, MediaError>;
    fn stop(&mut self);
}

/// A 16-bit PCM sink (phone playback, PC monitor output or virtual mic feed).
pub trait AudioSink: Send {
    fn format(&self) -> AudioFormat;
    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError>;
    fn stop(&mut self);
    /// Frames dropped because the sink's bounded queue was full.
    fn dropped_frames(&self) -> u64 {
        0
    }
}

/// Lifecycle state of the host virtual microphone node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualMicNodeState {
    Unsupported,
    Stopped,
    Starting,
    Running,
    Degraded,
    Error,
}

impl VirtualMicNodeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Degraded => "degraded",
            Self::Error => "error",
        }
    }
}

/// A persistently described virtual microphone (phone -> PC). The backend is a
/// lazy controller: probing checks capabilities without spawning helpers, and
/// `ensure_started` creates the PipeWire source only when a qualified client is
/// alive. Each active `MicOwner` opens one lightweight writer for an epoch.
pub trait VirtualMic: Send + Sync {
    /// Human-readable backend name for logs and status.
    fn name(&self) -> &'static str;

    /// Static capability check (zero side effects).
    fn supported(&self) -> bool {
        self.available()
    }

    /// Whether the persistent source is currently running and usable.
    fn available(&self) -> bool {
        self.is_running()
    }

    /// Current node lifecycle state.
    fn node_state(&self) -> VirtualMicNodeState {
        if self.available() {
            VirtualMicNodeState::Running
        } else {
            VirtualMicNodeState::Stopped
        }
    }

    fn is_running(&self) -> bool {
        matches!(self.node_state(), VirtualMicNodeState::Running)
    }

    /// Idempotently start the node and its singleton output pump.
    fn ensure_started(&self) -> Result<(), MediaError> {
        Ok(())
    }

    /// Idempotently stop the node and its helper processes.
    fn stop(&self) {}

    /// Switch the epoch allowed to feed the output pump. Older epochs are
    /// silently discarded by `write`.
    fn set_active_epoch(&self, _epoch: Option<u64>) {}

    /// Human-readable last node failure, if any.
    fn detail(&self) -> Option<String> {
        None
    }

    /// Open a fresh PCM feed into the persistent source (legacy interface).
    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError>;

    /// Open a lightweight logical writer bound to `epoch`.
    fn open_writer(
        &self,
        format: AudioFormat,
        _epoch: u64,
    ) -> Result<Box<dyn AudioSink>, MediaError> {
        self.open(format)
    }
}

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(all(target_os = "windows", any(feature = "audio", feature = "video")))]
pub(crate) mod windows;

#[cfg(all(target_os = "macos", any(feature = "audio", feature = "video")))]
pub(crate) mod macos;

pub mod audio_source;
#[cfg(feature = "audio")]
pub mod opus;
pub mod resample;
pub mod video;

pub use audio_source::{
    AudioSourceFactory, SyntheticAudio, SyntheticAudioFactory, UnsupportedAudio,
};

#[cfg(feature = "audio")]
pub use opus::{OpusDecoder, OpusEncoder, MAX_OPUS_PACKET};

pub use resample::{rms, Resampler};

/// Audio factory for the media lane. Requires the `audio` feature. Linux
/// shells out to `pw-record`/`parec`, Windows uses WASAPI loopback and macOS
/// captures system audio through ScreenCaptureKit.
#[cfg(all(target_os = "linux", feature = "audio"))]
pub fn platform_audio() -> std::sync::Arc<dyn AudioSourceFactory> {
    std::sync::Arc::new(linux::CommandAudioFactory::detect())
}

#[cfg(all(target_os = "windows", feature = "audio"))]
pub fn platform_audio() -> std::sync::Arc<dyn AudioSourceFactory> {
    std::sync::Arc::new(windows::WindowsAudioFactory)
}

#[cfg(all(target_os = "macos", feature = "audio"))]
pub fn platform_audio() -> std::sync::Arc<dyn AudioSourceFactory> {
    std::sync::Arc::new(macos::MacAudioFactory)
}

#[cfg(not(any(
    all(target_os = "linux", feature = "audio"),
    all(target_os = "windows", feature = "audio"),
    all(target_os = "macos", feature = "audio")
)))]
pub fn platform_audio() -> std::sync::Arc<dyn AudioSourceFactory> {
    std::sync::Arc::new(UnsupportedAudio)
}

/// Probe the platform virtual microphone backend without spawning its owner
/// thread. Linux uses PipeWire (`pw-loopback`), Windows uses Valve's Steam
/// Streaming Microphone render/capture pair. Other platforms are unsupported.
pub fn platform_virtual_mic() -> Result<std::sync::Arc<dyn VirtualMic>, MediaError> {
    #[cfg(target_os = "linux")]
    {
        let mic = linux::PipeWireVirtualMic::probe()?;
        Ok(std::sync::Arc::new(mic))
    }
    #[cfg(target_os = "windows")]
    {
        let mic = windows::virtual_mic::SteamVirtualMic::probe()?;
        Ok(std::sync::Arc::new(mic))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err(MediaError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_frame_is_twenty_ms() {
        assert_eq!(AudioFormat::VOICE.samples_per_frame(), 960);
    }

    #[test]
    fn stereo_frame_counts_both_channels() {
        let format = AudioFormat {
            sample_rate: 48_000,
            channels: 2,
            frame_ms: 20,
        };
        assert_eq!(format.samples_per_frame(), 1920);
    }
}
