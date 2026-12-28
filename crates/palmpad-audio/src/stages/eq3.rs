//! 3-band equalizer: low shelf, mid peaking, high shelf (RBJ cookbook).
//!
//! Coefficients glide toward new targets over a few hops so hot parameter
//! changes never click.

use crate::frame::HOP_SAMPLES;
use crate::params::Eq3Params;
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::{self, BiquadCoeffs, BiquadState};

/// Per-hop coefficient smoothing factor.
const SMOOTH_ALPHA: f32 = 0.25;
/// Snap to the target once coefficients are this close.
const SNAP_EPS: f32 = 1e-5;

pub struct Eq3Stage {
    current: [BiquadCoeffs; 3],
    target: [BiquadCoeffs; 3],
    states: [BiquadState; 3],
    smoothing: bool,
}

fn coefficients(params: &Eq3Params) -> [BiquadCoeffs; 3] {
    [
        biquad::low_shelf(params.low_freq_hz, params.low_gain_db),
        biquad::peaking(params.mid_freq_hz, 1.0, params.mid_gain_db),
        biquad::high_shelf(params.high_freq_hz, params.high_gain_db),
    ]
}

impl Eq3Stage {
    pub fn new(params: Eq3Params) -> Self {
        let params = params.sanitized();
        let target = coefficients(&params);
        Self {
            current: target,
            target,
            states: [BiquadState::default(); 3],
            smoothing: false,
        }
    }

    pub fn update(&mut self, params: Eq3Params) {
        let target = coefficients(&params.sanitized());
        if target != self.target {
            self.target = target;
            self.smoothing = true;
        }
    }

    fn step_smoothing(&mut self) {
        self.smoothing =
            !biquad::smooth_toward(&mut self.current, &self.target, SMOOTH_ALPHA, SNAP_EPS);
    }
}

impl Stage for Eq3Stage {
    fn kind(&self) -> StageKind {
        StageKind::Eq3
    }
    fn name(&self) -> &'static str {
        "eq3"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        for state in self.states.iter_mut() {
            state.reset();
        }
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        if self.smoothing {
            self.step_smoothing();
        }
        for i in 0..3 {
            let coeffs = self.current[i];
            if coeffs.is_identity() {
                continue;
            }
            let state = &mut self.states[i];
            for s in buf.iter_mut() {
                let x = if s.is_finite() { *s } else { 0.0 };
                *s = state.process(&coeffs, x);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::SAMPLE_RATE;
    use std::f32::consts::PI;

    fn flat() -> Eq3Params {
        Eq3Params {
            enabled: true,
            low_gain_db: 0.0,
            mid_gain_db: 0.0,
            high_gain_db: 0.0,
            low_freq_hz: 100.0,
            mid_freq_hz: 1_000.0,
            high_freq_hz: 10_000.0,
        }
    }

    /// Steady-state gain in dB for a sine at `freq_hz` (1 s warm-up, 1 s measure).
    fn measured_gain_db(params: Eq3Params, freq_hz: f32) -> f32 {
        let mut stage = Eq3Stage::new(params);
        let amp = 0.1f32;
        let mut out_energy = 0.0f64;
        let mut in_energy = 0.0f64;
        let warmup_hops = 100;
        let measure_hops = 100;
        for hop in 0..(warmup_hops + measure_hops) {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
                *s = amp * (2.0 * PI * freq_hz * t).sin();
            }
            let input = buf;
            stage.process(&mut buf, None).unwrap();
            if hop >= warmup_hops {
                for i in 0..HOP_SAMPLES {
                    out_energy += (buf[i] as f64).powi(2);
                    in_energy += (input[i] as f64).powi(2);
                }
            }
        }
        10.0 * (out_energy / in_energy.max(1e-30)).log10() as f32
    }

    #[test]
    fn flat_settings_are_transparent() {
        let gain = measured_gain_db(flat(), 1_000.0);
        assert!(gain.abs() < 0.05, "flat EQ changed gain by {gain:.2} dB");
    }

    #[test]
    fn low_mid_high_gains_match_frequency_response() {
        let mut low = flat();
        low.low_gain_db = 6.0;
        let gain = measured_gain_db(low, 20.0);
        assert!((gain - 6.0).abs() < 0.5, "low shelf gain {gain:.2} dB");

        let mut mid = flat();
        mid.mid_gain_db = 6.0;
        let gain = measured_gain_db(mid, 1_000.0);
        assert!((gain - 6.0).abs() < 0.5, "mid peak gain {gain:.2} dB");

        let mut mid_cut = flat();
        mid_cut.mid_gain_db = -6.0;
        let gain = measured_gain_db(mid_cut, 1_000.0);
        assert!((gain + 6.0).abs() < 0.5, "mid cut gain {gain:.2} dB");

        let mut high = flat();
        high.high_gain_db = 6.0;
        let gain = measured_gain_db(high, 20_000.0);
        assert!((gain - 6.0).abs() < 0.5, "high shelf gain {gain:.2} dB");
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut stage = Eq3Stage::new(flat());
        let mut max_jump = 0.0f32;
        for hop in 0..80 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
                *s = 0.2 * (2.0 * PI * 200.0 * t).sin();
            }
            if hop == 20 {
                stage.update(Eq3Params {
                    low_gain_db: 12.0,
                    mid_gain_db: -12.0,
                    high_gain_db: 12.0,
                    ..flat()
                });
            }
            stage.process(&mut buf, None).unwrap();
            for pair in buf.windows(2) {
                max_jump = max_jump.max((pair[1] - pair[0]).abs());
            }
        }
        // 200 Hz / 0.2 sine slope is ~0.0052; +12 dB steady state is ~0.021.
        assert!(max_jump < 0.06, "click detected: max delta {max_jump}");
    }
}
