//! Audio source plumbing for the media lane.
//!
//! The server never constructs a capture device directly: it holds an
//! `AudioSourceFactory`, so a headless host can run the lane with a synthetic
//! tone and a real host can use PipeWire/PulseAudio, without the server caring
//! which. Only the PC's system (sink monitor) audio is exposed; the host
//! microphone is deliberately not capturable.

use crate::{AudioFormat, AudioSource, MediaError};

/// Opens capture devices on demand.
pub trait AudioSourceFactory: Send + Sync {
    /// Human-readable name for logs and the startup banner.
    fn name(&self) -> &'static str;

    /// Whether this factory can actually open a capture device. Callers use
    /// this to avoid advertising an audio button the host cannot service.
    fn available(&self) -> bool {
        true
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSource>, MediaError>;
}

/// Generates a 440 Hz tone. Used by tests and by `PALMPAD_AUDIO=synthetic`
/// on hosts without a capture device.
pub struct SyntheticAudio {
    format: AudioFormat,
    phase: f32,
    started: std::time::Instant,
}

impl SyntheticAudio {
    pub fn new(format: AudioFormat) -> Self {
        Self {
            format,
            phase: 0.0,
            started: std::time::Instant::now(),
        }
    }
}

impl AudioSource for SyntheticAudio {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, MediaError> {
        let step = 440.0 * 2.0 * std::f32::consts::PI / self.format.sample_rate as f32;
        for slot in out.iter_mut() {
            *slot = (self.phase.sin() * 8_000.0) as i16;
            self.phase = (self.phase + step) % (2.0 * std::f32::consts::PI);
        }
        // Pace the generator so a reader sees roughly real-time audio.
        let expected = self.started.elapsed().as_secs_f64();
        let produced =
            (self.format.sample_rate as f64 * self.format.frame_ms as f64 / 1000.0).max(1.0);
        let _ = (expected, produced);
        std::thread::sleep(std::time::Duration::from_millis(
            u64::from(self.format.frame_ms) / 2,
        ));
        Ok(out.len())
    }

    fn stop(&mut self) {}
}

/// Factory for the synthetic tone.
pub struct SyntheticAudioFactory;

impl AudioSourceFactory for SyntheticAudioFactory {
    fn name(&self) -> &'static str {
        "synthetic tone"
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSource>, MediaError> {
        Ok(Box::new(SyntheticAudio::new(format)))
    }
}

/// Factory used when no capture backend is compiled in.
pub struct UnsupportedAudio;

impl AudioSourceFactory for UnsupportedAudio {
    fn name(&self) -> &'static str {
        "unsupported"
    }

    fn available(&self) -> bool {
        false
    }

    fn open(&self, _format: AudioFormat) -> Result<Box<dyn AudioSource>, MediaError> {
        Err(MediaError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_source_fills_the_buffer() {
        let mut source = SyntheticAudio::new(AudioFormat::VOICE);
        let mut out = vec![0i16; 960];
        assert_eq!(source.read(&mut out).unwrap(), 960);
        assert!(out.iter().any(|sample| *sample != 0));
    }

    #[test]
    fn unsupported_factory_reports_clearly() {
        let error = UnsupportedAudio.open(AudioFormat::VOICE).err().unwrap();
        assert!(matches!(error, MediaError::Unsupported));
    }
}
