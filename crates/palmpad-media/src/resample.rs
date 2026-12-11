//! A small linear-interpolation resampler.
//!
//! Capture devices rarely run at the 48 kHz the media lane expects, and ASR
//! engines usually want 16 kHz. Rather than pull in a DSP crate for a one-pole
//! linear interpolator, the conversion lives here and is shared by capture and
//! the ASR uplink.
//!
//! Quality is adequate for speech: linear interpolation at these ratios is well
//! inside the noise floor of a phone microphone. Music-grade conversion needs
//! something better, which is out of scope.

/// Streaming mono resampler. Keeps its fractional position between calls so
/// chunk boundaries do not click.
pub struct Resampler {
    step: f64,
    position: f64,
    last: i16,
}

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        let step = if output_rate == 0 {
            1.0
        } else {
            f64::from(input_rate) / f64::from(output_rate)
        };
        Self {
            step,
            position: 0.0,
            last: 0,
        }
    }

    /// Convert a chunk of mono PCM. The output length is proportional to
    /// `input.len() / step`, give or take the fractional remainder.
    pub fn process(&mut self, input: &[i16]) -> Vec<i16> {
        if input.is_empty() {
            return Vec::new();
        }
        if (self.step - 1.0).abs() < f64::EPSILON {
            return input.to_vec();
        }
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 2);
        while self.position < input.len() as f64 {
            let index = self.position.floor() as usize;
            let fraction = self.position - index as f64;
            let current = input.get(index).copied().unwrap_or(self.last);
            let next = input.get(index + 1).copied().unwrap_or(current);
            let value = f64::from(current) * (1.0 - fraction) + f64::from(next) * fraction;
            out.push(value.round() as i16);
            self.position += self.step;
        }
        self.position -= input.len() as f64;
        self.last = *input.last().unwrap_or(&self.last);
        out
    }

    /// Output rate ratio, for callers that need to know the conversion factor.
    pub fn step(&self) -> f64 {
        self.step
    }
}

/// Root-mean-square level of a chunk, normalised to 0..1. Used for the phone's
/// level meter and for the server's audio audit entries.
pub fn rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples
        .iter()
        .map(|sample| {
            let value = f64::from(*sample) / f64::from(i16::MAX);
            value * value
        })
        .sum();
    (sum / samples.len() as f64).sqrt() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_the_sample_count() {
        let mut resampler = Resampler::new(96_000, 48_000);
        let input: Vec<i16> = (0..960).map(|i| (i % 100) as i16).collect();
        let out = resampler.process(&input);
        assert!((out.len() as i32 - 480).abs() <= 2, "len {}", out.len());
    }

    #[test]
    fn passes_through_equal_rates() {
        let mut resampler = Resampler::new(48_000, 48_000);
        let input: Vec<i16> = (0..960).collect();
        assert_eq!(resampler.process(&input), input);
    }

    #[test]
    fn keeps_a_continuous_position_across_chunks() {
        let mut resampler = Resampler::new(48_000, 16_000);
        let total: usize = (0..3)
            .map(|_| {
                let chunk: Vec<i16> = (0..480).map(|i| (i % 50) as i16).collect();
                resampler.process(&chunk).len()
            })
            .sum();
        // 1440 input samples at 1/3 the rate is 480 output samples.
        assert!((total as i32 - 480).abs() <= 3, "total {total}");
    }

    #[test]
    fn empty_input_stays_empty() {
        let mut resampler = Resampler::new(48_000, 16_000);
        assert!(resampler.process(&[]).is_empty());
    }

    #[test]
    fn rms_is_normalised() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0i16; 100]), 0.0);
        let loud: Vec<i16> = vec![i16::MAX; 100];
        assert!((rms(&loud) - 1.0).abs() < 0.001);
    }
}
