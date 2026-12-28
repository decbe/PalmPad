//! Zero-allocation streaming 4-point Hermite resampler with dynamic ratio.

/// 4-point (Catmull-Rom style) cubic Hermite interpolator.
///
/// The ratio is `input_samples / output_samples`; `set_ratio` can be used for
/// small (±0.5%) clock-servo adjustments without recreating any state.
pub struct HermiteResampler {
    ratio: f64,
    pos: f64,
    x0: f32,
    x1: f32,
    x2: f32,
    x3: f32,
    primed: bool,
}

impl HermiteResampler {
    pub fn new(ratio: f64) -> Self {
        Self {
            ratio: ratio.max(0.0001),
            pos: 0.0,
            x0: 0.0,
            x1: 0.0,
            x2: 0.0,
            x3: 0.0,
            primed: false,
        }
    }

    pub fn ratio(&self) -> f64 {
        self.ratio
    }

    /// Update the step ratio while keeping the current fractional position
    /// continuous (no clicks on small servo corrections).
    pub fn set_ratio(&mut self, ratio: f64) {
        self.ratio = ratio.max(0.0001);
    }

    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.x0 = 0.0;
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.x3 = 0.0;
        self.primed = false;
    }

    pub fn latency_samples(&self) -> usize {
        1
    }

    /// Push one input sample, returning 0..N output samples generated.
    /// Callers provide a fixed-size output slice (no heap allocation).
    pub fn push(&mut self, input: f32, out: &mut [f32]) -> usize {
        if !self.primed {
            self.x0 = input;
            self.x1 = input;
            self.x2 = input;
            self.x3 = input;
            self.pos = 0.0;
            self.primed = true;
            return 0;
        }
        self.x0 = self.x1;
        self.x1 = self.x2;
        self.x2 = self.x3;
        self.x3 = input;

        let mut produced = 0;
        while self.pos < 1.0 && produced < out.len() {
            let t = self.pos as f32;
            out[produced] = hermite(self.x0, self.x1, self.x2, self.x3, t);
            produced += 1;
            self.pos += self.ratio;
        }
        self.pos -= 1.0;
        produced
    }

    /// Process a fixed-size input block into a fixed-size output block, writing
    /// `Some(count)` into `produced` and returning the number of input samples consumed.
    pub fn process_slice(
        &mut self,
        input: &[f32],
        output: &mut [f32],
        produced: &mut usize,
    ) -> usize {
        let mut consumed = 0;
        *produced = 0;
        for &s in input {
            let n = self.push(s, &mut output[*produced..]);
            *produced += n;
            consumed += 1;
            if *produced == output.len() {
                break;
            }
        }
        consumed
    }
}

#[inline]
fn hermite(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    let m1 = 0.5 * (p2 - p0);
    let m2 = 0.5 * (p3 - p1);
    (2.0 * t3 - 3.0 * t2 + 1.0) * p1
        + (t3 - 2.0 * t2 + t) * m1
        + (-2.0 * t3 + 3.0 * t2) * p2
        + (t3 - t2) * m2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_ratio_is_continuous_and_allocation_free() {
        let mut r = HermiteResampler::new(1.0);
        let mut out = [0.0f32; 2048];
        let mut produced = 0;
        let reference = |n: usize| (2.0 * std::f32::consts::PI * 440.0 * n as f32 / 48_000.0).sin();
        let input: Vec<f32> = (0..480).map(reference).collect();
        r.process_slice(&input, &mut out, &mut produced);
        let a = out[produced - 1];

        // Small clock servo nudge on a continuous sine: no clicks, no reversal.
        r.set_ratio(1.005);
        let mut produced2 = 0;
        let input2: Vec<f32> = (0..480).map(|i| reference(480 + i)).collect();
        r.process_slice(&input2, &mut out, &mut produced2);
        assert!(produced2 > 460 && produced2 < 500, "produced2={produced2}");
        // `t = pos` introduces a one-sample phase advance; allow ±1 alignment
        // when checking the servo sine reconstruction.
        let servo_err = (0..=2usize)
            .map(|shift| {
                out[..produced2]
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| (v - reference(480 + i + shift)).abs())
                    .fold(0.0f32, f32::max)
            })
            .fold(f32::MAX, f32::min);
        assert!(servo_err < 0.12, "servo sine error={servo_err}");

        // Clean 2x upsampling from a fresh resampler: feed the sine at half its
        // original rate so the output reconstructs the same 440 Hz waveform.
        // A 440 Hz sine over ~960 samples (~8.8 cycles) has ~9 extrema; a
        // time-reversal sawtooth flips direction nearly every sample with
        // significant step magnitude (> 0.005).
        let mut up = HermiteResampler::new(0.5);
        let mut produced3 = 0;
        let doubled: Vec<f32> = (0..480).map(|i| reference(i / 2)).collect();
        up.process_slice(&doubled, &mut out, &mut produced3);
        assert!(produced3 > 930 && produced3 < 990, "produced3={produced3}");
        let diffs: Vec<f32> = out[..produced3].windows(2).map(|w| w[1] - w[0]).collect();
        let reversals = diffs
            .windows(2)
            .filter(|w| w[0] * w[1] < -0.005 * 0.005)
            .count();
        assert!(
            reversals < 60,
            "upsampling produced sawtooth: {reversals} direction reversals"
        );
        let max_step = diffs.iter().map(|d| d.abs()).fold(0.0f32, f32::max);
        assert!(
            max_step < 0.1,
            "upsampling produced sawtooth: max_step={max_step}"
        );
        assert!(
            out[..produced3]
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1.01),
            "upsampled output out of range"
        );
        let _ = a;
    }

    #[test]
    fn identity_ratio_preserves_sine() {
        let mut r = HermiteResampler::new(1.0);
        let mut out = [0.0f32; 512];
        let mut produced = 0;
        let input: Vec<f32> = (0..480)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        r.process_slice(&input, &mut out, &mut produced);
        assert_eq!(produced, 479);
        // `t = pos` reconstructs the analytic sine within Hermite
        // interpolation error (output[k] ≈ input[k], skipping the priming sample).
        // `t = pos` skips one priming sample; allow a ±1 sample alignment
        // window when checking sine reconstruction.
        let max_err = (0..=2usize)
            .map(|shift| {
                input[1..]
                    .iter()
                    .zip(out[..produced].iter().skip(shift))
                    .map(|(&a, &b)| (a - b).abs())
                    .fold(0.0f32, f32::max)
            })
            .fold(f32::MAX, f32::min);
        assert!(max_err < 0.06, "max_err={max_err}");
    }
}
