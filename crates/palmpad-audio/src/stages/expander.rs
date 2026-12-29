//! Downward expander: signals below the threshold are attenuated by
//! `(ratio - 1) dB` per dB below the threshold, making quiet background noise
//! even quieter. Parameters follow the familiar OBS filter layout.

use super::DynamicsCore;
use crate::frame::HOP_SAMPLES;
use crate::params::ExpanderParams;
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::db_to_linear;

const MIN_GAIN_DB: f32 = -120.0;

pub struct ExpanderStage {
    params: ExpanderParams,
    core: DynamicsCore,
}

impl ExpanderStage {
    pub fn new(params: ExpanderParams) -> Self {
        let params = params.sanitized();
        let mut core = DynamicsCore::new();
        core.recompute(params.attack_ms, params.release_ms);
        Self { params, core }
    }

    pub fn update(&mut self, params: ExpanderParams) {
        self.params = params.sanitized();
        self.core
            .recompute(self.params.attack_ms, self.params.release_ms);
    }
}

impl Stage for ExpanderStage {
    fn kind(&self) -> StageKind {
        StageKind::Expander
    }
    fn name(&self) -> &'static str {
        "expander"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        self.core.reset();
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        let ratio = self.params.ratio.max(1.0);
        let threshold = self.params.threshold_dbfs;
        let slope = ratio - 1.0;
        let out_gain = db_to_linear(self.params.output_gain_db);
        self.core.process(
            buf,
            |env_db| {
                if env_db < threshold {
                    ((env_db - threshold) * slope).max(MIN_GAIN_DB)
                } else {
                    0.0
                }
            },
            out_gain,
        );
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

    fn max_delta(buf: &[f32; HOP_SAMPLES]) -> f32 {
        buf.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn static_curve_attenuates_below_threshold() {
        let mut exp = ExpanderStage::new(ExpanderParams {
            enabled: true,
            ratio: 2.0,
            threshold_dbfs: -40.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        });
        // DC 0.005 = -46.02 dBFS, 6.02 dB below threshold.
        let mut buf = [0.005f32; HOP_SAMPLES];
        for _ in 0..100 {
            buf = [0.005f32; HOP_SAMPLES];
            exp.process(&mut buf, None).unwrap();
        }
        let expected_db = 20.0 * 0.005f32.log10() + (20.0 * 0.005f32.log10() + 40.0);
        let actual_db = 20.0 * buf[HOP_SAMPLES - 1].max(1e-12).log10();
        assert!(
            (actual_db - expected_db).abs() < 0.5,
            "output {actual_db:.2} dBFS expected {expected_db:.2} dBFS"
        );
    }

    #[test]
    fn above_threshold_and_ratio_one_are_transparent() {
        let mut loud = ExpanderStage::new(ExpanderParams {
            enabled: true,
            ratio: 8.0,
            threshold_dbfs: -40.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        });
        for _ in 0..50 {
            let mut buf = [0.1f32; HOP_SAMPLES];
            loud.process(&mut buf, None).unwrap();
            assert!((buf[HOP_SAMPLES - 1] - 0.1).abs() < 1e-3);
        }
        let mut ratio_one = ExpanderStage::new(ExpanderParams {
            enabled: true,
            ratio: 1.0,
            threshold_dbfs: -40.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        });
        for _ in 0..50 {
            let mut buf = [0.005f32; HOP_SAMPLES];
            ratio_one.process(&mut buf, None).unwrap();
            assert!((buf[HOP_SAMPLES - 1] - 0.005).abs() < 1e-4);
        }
    }

    #[test]
    fn attack_and_release_time_constants_match_parameters() {
        let mut exp = ExpanderStage::new(ExpanderParams {
            enabled: true,
            ratio: 2.0,
            threshold_dbfs: -40.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            output_gain_db: 0.0,
        });
        let mut step = [0.5f32; HOP_SAMPLES];
        exp.process(&mut step, None).unwrap();
        let expected_attack = 0.5 * (1.0 - (-1.0f32).exp());
        assert!(
            (exp.core.env - expected_attack).abs() < 0.02,
            "env={} expected≈{expected_attack}",
            exp.core.env
        );
        let start = exp.core.env;
        for _ in 0..10 {
            let mut silence = [0.0f32; HOP_SAMPLES];
            exp.process(&mut silence, None).unwrap();
        }
        let expected_release = start * (-1.0f32).exp();
        assert!(
            (exp.core.env - expected_release).abs() < 0.02,
            "env={} expected≈{expected_release}",
            exp.core.env
        );
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut exp = ExpanderStage::new(ExpanderParams {
            enabled: true,
            ratio: 2.0,
            threshold_dbfs: -40.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            output_gain_db: 0.0,
        });
        let mut max_jump = 0.0f32;
        for hop in 0..40 {
            let mut buf = sine(hop, 200.0, 0.2);
            if hop == 15 {
                exp.update(ExpanderParams {
                    enabled: true,
                    ratio: 20.0,
                    threshold_dbfs: -6.0,
                    attack_ms: 1.0,
                    release_ms: 20.0,
                    output_gain_db: 0.0,
                });
            }
            exp.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(max_delta(&buf));
        }
        assert!(max_jump < 0.04, "click detected: max delta {max_jump}");
    }
}
