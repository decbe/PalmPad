//! Opus encode/decode for the media lane.
//!
//! 48 kHz mono, 20 ms frames (960 samples), 32–96 kbps. The encoder is used on
//! whichever side produces audio (PC system/mic capture, or the phone), the
//! decoder on the receiving side.

use audiopus::{coder::Decoder, coder::Encoder, Application, Channels, SampleRate};

use crate::{AudioFormat, MediaError};

/// Largest Opus packet for 20 ms at 510 kbps; comfortably above our bitrate.
pub const MAX_OPUS_PACKET: usize = 1500;

pub struct OpusEncoder {
    encoder: Encoder,
    format: AudioFormat,
    packet: Vec<u8>,
}

impl OpusEncoder {
    pub fn new(format: AudioFormat, bitrate: u32) -> Result<Self, MediaError> {
        let channels = if format.channels >= 2 {
            Channels::Stereo
        } else {
            Channels::Mono
        };
        let rate = match format.sample_rate {
            8_000 => SampleRate::Hz8000,
            12_000 => SampleRate::Hz12000,
            16_000 => SampleRate::Hz16000,
            24_000 => SampleRate::Hz24000,
            48_000 => SampleRate::Hz48000,
            other => {
                return Err(MediaError::Encode(format!(
                    "unsupported Opus sample rate: {other}"
                )))
            }
        };
        let mut encoder = Encoder::new(rate, channels, Application::Audio)
            .map_err(|error| MediaError::Encode(error.to_string()))?;
        encoder
            .set_bitrate(audiopus::Bitrate::BitsPerSecond(bitrate as i32))
            .map_err(|error| MediaError::Encode(error.to_string()))?;
        // In-band FEC needs headroom: at low bitrates libopus spends the
        // redundancy budget on noise instead of intelligible recovery, so it
        // is only enabled above a threshold that keeps it useful (libopus
        // ignores FEC entirely at complexity < 1 anyway; default complexity 5
        // is fine). The packet-loss hint matches LAN WiFi, where burst loss
        // is rare and a small percentage keeps overhead bounded.
        if bitrate >= 64_000 {
            encoder
                .enable_inband_fec()
                .map_err(|error| MediaError::Encode(error.to_string()))?;
            encoder
                .set_packet_loss_perc(10)
                .map_err(|error| MediaError::Encode(error.to_string()))?;
        }
        Ok(Self {
            encoder,
            format,
            packet: vec![0u8; MAX_OPUS_PACKET],
        })
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    /// Encode one frame of interleaved `i16` samples.
    pub fn encode(&mut self, samples: &[i16]) -> Result<Vec<u8>, MediaError> {
        let written = self
            .encoder
            .encode(samples, &mut self.packet)
            .map_err(|error| MediaError::Encode(error.to_string()))?;
        Ok(self.packet[..written].to_vec())
    }
}

pub struct OpusDecoder {
    decoder: Decoder,
    format: AudioFormat,
}

impl OpusDecoder {
    pub fn new(format: AudioFormat) -> Result<Self, MediaError> {
        let channels = if format.channels >= 2 {
            Channels::Stereo
        } else {
            Channels::Mono
        };
        let rate = match format.sample_rate {
            8_000 => SampleRate::Hz8000,
            12_000 => SampleRate::Hz12000,
            16_000 => SampleRate::Hz16000,
            24_000 => SampleRate::Hz24000,
            48_000 => SampleRate::Hz48000,
            other => {
                return Err(MediaError::Decode(format!(
                    "unsupported Opus sample rate: {other}"
                )))
            }
        };
        let decoder =
            Decoder::new(rate, channels).map_err(|error| MediaError::Decode(error.to_string()))?;
        Ok(Self { decoder, format })
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    /// Decode one packet into `out`; returns the number of samples written.
    pub fn decode(&mut self, packet: &[u8], out: &mut [i16]) -> Result<usize, MediaError> {
        let written = self
            .decoder
            .decode(Some(packet), out, false)
            .map_err(|error| MediaError::Decode(error.to_string()))?;
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_tone() {
        let format = AudioFormat::VOICE;
        let mut encoder = OpusEncoder::new(format, 32_000).unwrap();
        let mut decoder = OpusDecoder::new(format).unwrap();

        let samples: Vec<i16> = (0..format.samples_per_frame())
            .map(|index| {
                let phase = index as f32 * 440.0 * 2.0 * std::f32::consts::PI / 48_000.0;
                (phase.sin() * 12_000.0) as i16
            })
            .collect();
        let packet = encoder.encode(&samples).unwrap();
        assert!(!packet.is_empty());
        assert!(packet.len() < MAX_OPUS_PACKET);

        let mut out = vec![0i16; format.samples_per_frame() * 3];
        let decoded = decoder.decode(&packet, &mut out).unwrap();
        assert!(decoded >= format.samples_per_frame());
        // Opus is lossy but the tone must survive as audible energy.
        let energy: i64 = out[..decoded].iter().map(|s| i64::from(*s).abs()).sum();
        assert!(energy > 100_000, "decoded energy {energy} is too low");
    }

    #[test]
    fn rejects_an_unsupported_rate() {
        let format = AudioFormat {
            sample_rate: 44_100,
            channels: 1,
            frame_ms: 20,
        };
        assert!(OpusEncoder::new(format, 32_000).is_err());
        assert!(OpusDecoder::new(format).is_err());
    }
}
