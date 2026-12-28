//! 2nd-order Butterworth high-pass filter (RBJ Audio EQ Cookbook), with
//! coefficient smoothing on parameter changes to avoid clicks.

use crate::frame::HOP_SAMPLES;
use crate::params::HpfParams;
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::{self, BiquadCoeffs, BiquadState};

/// Smooth coefficient transition over one hop (10 ms).
const SMOOTH_ALPHA: f32 = 0.25;
/// Snap to the target once coefficients are this close.
const SNAP_EPS: f32 = 1e-5;

pub struct HpfStage {
    current: BiquadCoeffs,
    target: BiquadCoeffs,
    state: BiquadState,
    smoothing: bool,
}

impl HpfStage {
    pub fn new(params: HpfParams) -> Self {
        let params = params.sanitized();
        let coeffs = biquad::highpass(params.cutoff_hz);
        Self {
            current: coeffs,
            target: coeffs,
            state: BiquadState::default(),
            smoothing: false,
        }
    }

    pub fn update(&mut self, params: HpfParams) {
        let target = biquad::highpass(params.sanitized().cutoff_hz);
        if target != self.target {
            self.target = target;
            self.smoothing = true;
        }
    }

    fn step_smoothing(&mut self) {
        if self.smoothing {
            self.smoothing = !biquad::smooth_toward(
                std::slice::from_mut(&mut self.current),
                std::slice::from_ref(&self.target),
                SMOOTH_ALPHA,
                SNAP_EPS,
            );
        }
    }
}

impl Stage for HpfStage {
    fn kind(&self) -> StageKind {
        StageKind::Hpf
    }
    fn name(&self) -> &'static str {
        "hpf"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        self.state.reset();
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        self.step_smoothing();
        let coeffs = self.current;
        for s in buf.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            *s = self.state.process(&coeffs, x);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::SAMPLE_RATE;
    use std::f32::consts::PI;

    fn sine(hop_idx: usize, freq: f32, amp: f32) -> [f32; HOP_SAMPLES] {
        let mut buf = [0.0f32; HOP_SAMPLES];
        for (i, s) in buf.iter_mut().enumerate() {
            let t = (hop_idx * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
            *s = amp * (2.0 * PI * freq * t).sin();
        }
        buf
    }

    fn rms(buf: &[f32; HOP_SAMPLES]) -> f32 {
        (buf.iter().map(|s| s * s).sum::<f32>() / HOP_SAMPLES as f32).sqrt()
    }

    fn max_delta(buf: &[f32; HOP_SAMPLES]) -> f32 {
        buf.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    fn measured_gain_db(params: HpfParams, freq_hz: f32) -> f32 {
        let mut stage = HpfStage::new(params);
        let amp = 0.1f32;
        let mut out_energy = 0.0f64;
        let mut in_energy = 0.0f64;
        for hop in 0..200 {
            let mut buf = sine(hop, freq_hz, amp);
            let input = buf;
            stage.process(&mut buf, None).unwrap();
            if hop >= 100 {
                for i in 0..HOP_SAMPLES {
                    out_energy += (buf[i] as f64).powi(2);
                    in_energy += (input[i] as f64).powi(2);
                }
            }
        }
        10.0 * (out_energy / in_energy.max(1e-30)).log10() as f32
    }

    #[test]
    fn attenuates_low_frequency_and_passes_high() {
        let mut low = HpfStage::new(HpfParams {
            enabled: true,
            cutoff_hz: 300.0,
        });
        let mut high = HpfStage::new(HpfParams {
            enabled: true,
            cutoff_hz: 80.0,
        });
        let mut low_buf = [0.0f32; HOP_SAMPLES];
        let mut high_buf = [0.0f32; HOP_SAMPLES];
        for hop in 0..10 {
            for (i, (l, h)) in low_buf.iter_mut().zip(high_buf.iter_mut()).enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
                *l = (2.0 * PI * 40.0 * t).sin();
                *h = (2.0 * PI * 1000.0 * t).sin();
            }
            low.process(&mut low_buf, None).unwrap();
            high.process(&mut high_buf, None).unwrap();
        }
        assert!(
            rms(&low_buf) < 0.02,
            "low not attenuated: {}",
            rms(&low_buf)
        );
        assert!(rms(&high_buf) > 0.6, "high not passed: {}", rms(&high_buf));
    }

    #[test]
    fn frequency_response_is_within_half_db_in_passband() {
        let params = HpfParams {
            enabled: true,
            cutoff_hz: 80.0,
        };
        for freq in [1_000.0, 8_000.0] {
            let gain = measured_gain_db(params, freq);
            assert!(gain.abs() < 0.5, "{freq} Hz passband gain {gain:.2} dB");
        }
        let stop = measured_gain_db(params, 20.0);
        assert!(stop < -18.0, "20 Hz stopband gain only {stop:.2} dB");
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut stage = HpfStage::new(HpfParams {
            enabled: true,
            cutoff_hz: 80.0,
        });
        let mut max_jump = 0.0f32;
        for hop in 0..60 {
            let mut buf = sine(hop, 200.0, 0.2);
            if hop == 20 {
                stage.update(HpfParams {
                    enabled: true,
                    cutoff_hz: 300.0,
                });
            }
            stage.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(max_delta(&buf));
        }
        // 200 Hz / 0.2 sine slope is ~0.0052; the 25%/hop glide keeps the
        // update hop click-free.
        assert!(max_jump < 0.06, "click detected: max delta {max_jump}");
    }
}
