//! Noise gate with open/close hysteresis, hold time, attack and release.
//!
//! The detector uses the RMS level of each 10 ms hop (dBFS). The gate opens
//! when the level rises to `open_threshold_dbfs` and closes only after the
//! level has stayed below `close_threshold_dbfs` for `hold_ms`. Gain changes
//! use one-pole time constants (`attack_ms` / `release_ms`) and are applied
//! as a per-sample ramp so opening and closing never click.

use crate::frame::HOP_SAMPLES;
use crate::params::GateParams;
use crate::stage::{Stage, StageError, StageKind};

const HOP_MS: f32 = 10.0;

pub struct GateStage {
    params: GateParams,
    open: bool,
    hold_left_ms: f32,
    gain: f32,
}

impl GateStage {
    pub fn new(params: GateParams) -> Self {
        Self {
            params: params.sanitized(),
            open: false,
            hold_left_ms: 0.0,
            gain: 0.0,
        }
    }

    pub fn update(&mut self, params: GateParams) {
        self.params = params.sanitized();
    }

    fn attack_coeff(&self) -> f32 {
        1.0 - (-HOP_MS / self.params.attack_ms.max(0.1)).exp()
    }

    fn release_coeff(&self) -> f32 {
        1.0 - (-HOP_MS / self.params.release_ms.max(0.1)).exp()
    }
}

impl Stage for GateStage {
    fn kind(&self) -> StageKind {
        StageKind::Gate
    }
    fn name(&self) -> &'static str {
        "gate"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        self.open = false;
        self.hold_left_ms = 0.0;
        self.gain = 0.0;
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        let mut sum_sq = 0.0f32;
        for s in buf.iter() {
            let x = if s.is_finite() { *s } else { 0.0 };
            sum_sq += x * x;
        }
        let rms = (sum_sq / HOP_SAMPLES as f32).sqrt();
        let rms_db = 20.0 * rms.max(1e-8).log10();

        if !self.open {
            if rms_db >= self.params.open_threshold_dbfs {
                self.open = true;
                self.hold_left_ms = self.params.hold_ms;
            }
        } else if rms_db < self.params.close_threshold_dbfs {
            self.hold_left_ms -= HOP_MS;
            if self.hold_left_ms <= 0.0 {
                self.open = false;
                self.hold_left_ms = 0.0;
            }
        } else {
            self.hold_left_ms = self.params.hold_ms;
        }

        let target = if self.open { 1.0 } else { 0.0 };
        let coeff = if target > self.gain {
            self.attack_coeff()
        } else {
            self.release_coeff()
        };
        let prev = self.gain;
        self.gain += (target - self.gain) * coeff;
        if (target - self.gain).abs() < 1e-6 {
            self.gain = target;
        }

        let step = (self.gain - prev) / HOP_SAMPLES as f32;
        let mut gain = prev;
        for s in buf.iter_mut() {
            *s = if s.is_finite() { *s * gain } else { 0.0 };
            gain += step;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn sine(hop_idx: usize, freq: f32, amp: f32) -> [f32; HOP_SAMPLES] {
        let mut buf = [0.0f32; HOP_SAMPLES];
        for (i, s) in buf.iter_mut().enumerate() {
            let t = (hop_idx * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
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

    #[test]
    fn opens_above_open_threshold_and_closes_after_hold_and_release() {
        let mut gate = GateStage::new(GateParams::default());
        // Loud tone: RMS ≈ -13.5 dBFS, well above the -26 dBFS open threshold.
        for hop in 0..40 {
            let mut out = sine(hop, 1_000.0, 0.3);
            let input_rms = rms(&out);
            gate.process(&mut out, None).unwrap();
            if hop == 39 {
                let ratio = rms(&out) / input_rms;
                assert!((ratio - 1.0).abs() < 0.02, "gate not open: ratio={ratio}");
            }
        }
        assert!(gate.open);

        // Quiet tone below the close threshold: hold 200 ms (20 hops) then release.
        let mut last = [0.0f32; HOP_SAMPLES];
        for hop in 0..100 {
            last = sine(hop, 1_000.0, 0.001);
            gate.process(&mut last, None).unwrap();
        }
        assert!(!gate.open, "gate should have closed");
        assert!(rms(&last) < 1e-4, "gate leaked after close: {}", rms(&last));
    }

    #[test]
    fn hysteresis_keeps_state_between_thresholds() {
        // RMS of a 0.05 amplitude sine is -29 dBFS: between close (-32) and open (-26).
        let mut closed = GateStage::new(GateParams::default());
        for hop in 0..50 {
            let mut buf = sine(hop, 1_000.0, 0.05);
            closed.process(&mut buf, None).unwrap();
        }
        assert!(!closed.open, "gate opened below the open threshold");
        assert!(closed.gain < 1e-3, "closed gate leaked gain");

        let mut opened = GateStage::new(GateParams::default());
        for hop in 0..20 {
            let mut buf = sine(hop, 1_000.0, 0.3);
            opened.process(&mut buf, None).unwrap();
        }
        assert!(opened.open);
        for hop in 0..50 {
            let mut buf = sine(hop, 1_000.0, 0.05);
            opened.process(&mut buf, None).unwrap();
        }
        assert!(opened.open, "gate closed above the close threshold");
        assert!((opened.gain - 1.0).abs() < 0.01);
    }

    #[test]
    fn attack_time_constant_matches_parameter() {
        let params = GateParams {
            attack_ms: 30.0, // 3 hops
            ..GateParams::default()
        };
        let mut gate = GateStage::new(params);
        for hop in 0..3 {
            let mut buf = sine(hop, 1_000.0, 0.3);
            gate.process(&mut buf, None).unwrap();
        }
        let expected = 1.0 - (-1.0f32).exp(); // 0.632
        assert!(
            (gate.gain - expected).abs() < 0.02,
            "gain={} expected≈{expected}",
            gate.gain
        );
    }

    #[test]
    fn release_time_constant_is_applied_after_hold() {
        let params = GateParams {
            hold_ms: 10.0,    // one hop
            release_ms: 30.0, // three hops per e-fold
            ..GateParams::default()
        };
        let mut gate = GateStage::new(params);
        for hop in 0..20 {
            let mut buf = sine(hop, 1_000.0, 0.3);
            gate.process(&mut buf, None).unwrap();
        }
        assert!((gate.gain - 1.0).abs() < 1e-3);
        // First hop below close threshold consumes the hold and starts release.
        let mut buf = sine(0, 1_000.0, 0.001);
        gate.process(&mut buf, None).unwrap();
        assert!(!gate.open);
        let after_hold = gate.gain;
        assert!(after_hold > 0.5, "release started too fast: {after_hold}");
        for hop in 1..4 {
            let mut buf = sine(hop, 1_000.0, 0.001);
            gate.process(&mut buf, None).unwrap();
        }
        let expected = after_hold * (-1.0f32).exp();
        assert!(
            (gate.gain - expected).abs() < 0.03,
            "gain={} expected≈{expected}",
            gate.gain
        );
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut gate = GateStage::new(GateParams::default());
        let mut max_jump = 0.0f32;
        for hop in 0..30 {
            let mut buf = sine(hop, 200.0, 0.2);
            if hop == 10 {
                gate.update(GateParams {
                    close_threshold_dbfs: -10.0,
                    open_threshold_dbfs: -5.0,
                    ..GateParams::default()
                });
            }
            if hop == 20 {
                gate.update(GateParams::default());
            }
            gate.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(max_delta(&buf));
        }
        // Natural 200 Hz / 0.2 sine slope is ~0.0052 per sample.
        assert!(max_jump < 0.02, "click detected: max delta {max_jump}");
    }
}
