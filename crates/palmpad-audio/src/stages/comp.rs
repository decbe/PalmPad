//! Feed-forward compressor with threshold, ratio, attack, release and output
//! gain, following the familiar OBS filter parameters.
//!
//! A per-sample peak envelope tracks the input with `attack_ms` / `release_ms`
//! time constants. The static curve reduces everything above
//! `threshold_dbfs` by `1 - 1/ratio`; a short 2 ms smoother on the applied
//! gain keeps hot parameter changes click-free.

use super::DynamicsCore;
use crate::frame::HOP_SAMPLES;
use crate::params::CompParams;
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::db_to_linear;

pub struct CompStage {
    params: CompParams,
    core: DynamicsCore,
}

impl CompStage {
    pub fn new(params: CompParams) -> Self {
        let params = params.sanitized();
        let mut core = DynamicsCore::new();
        core.recompute(params.attack_ms, params.release_ms);
        Self { params, core }
    }

    pub fn update(&mut self, params: CompParams) {
        self.params = params.sanitized();
        self.core
            .recompute(self.params.attack_ms, self.params.release_ms);
    }
}

impl Stage for CompStage {
    fn kind(&self) -> StageKind {
        StageKind::Comp
    }
    fn name(&self) -> &'static str {
        "comp"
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
        let slope = 1.0 - 1.0 / ratio;
        let out_gain = db_to_linear(self.params.output_gain_db);
        self.core.process(
            buf,
            |env_db| {
                if env_db > threshold {
                    -(env_db - threshold) * slope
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
    fn static_curve_matches_threshold_and_ratio() {
        let params = CompParams {
            enabled: true,
            ratio: 4.0,
            threshold_dbfs: -18.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        };
        let mut comp = CompStage::new(params);
        // DC 0.25 = -12.04 dBFS, 5.96 dB over threshold.
        let mut buf = [0.25f32; HOP_SAMPLES];
        for _ in 0..100 {
            buf = [0.25f32; HOP_SAMPLES];
            comp.process(&mut buf, None).unwrap();
        }
        let expected_db = 20.0 * 0.25f32.log10() - 5.96 * (1.0 - 0.25);
        let actual_db = 20.0 * buf[HOP_SAMPLES - 1].max(1e-12).log10();
        assert!(
            (actual_db - expected_db).abs() < 0.5,
            "output {actual_db:.2} dBFS expected {expected_db:.2} dBFS"
        );
    }

    #[test]
    fn ratio_one_and_below_threshold_are_transparent() {
        let mut comp = CompStage::new(CompParams {
            enabled: true,
            ratio: 1.0,
            threshold_dbfs: -18.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        });
        for _ in 0..50 {
            let mut buf = [0.25f32; HOP_SAMPLES];
            comp.process(&mut buf, None).unwrap();
            assert!((buf[HOP_SAMPLES - 1] - 0.25).abs() < 1e-4);
        }

        let mut quiet = CompStage::new(CompParams {
            enabled: true,
            ratio: 8.0,
            threshold_dbfs: -18.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 0.0,
        });
        for _ in 0..50 {
            let mut buf = [0.05f32; HOP_SAMPLES];
            quiet.process(&mut buf, None).unwrap();
            assert!((buf[HOP_SAMPLES - 1] - 0.05).abs() < 1e-4);
        }
    }

    #[test]
    fn output_gain_applies_after_compression() {
        let mut comp = CompStage::new(CompParams {
            enabled: true,
            ratio: 4.0,
            threshold_dbfs: -18.0,
            attack_ms: 1.0,
            release_ms: 50.0,
            output_gain_db: 6.0,
        });
        let mut buf = [0.05f32; HOP_SAMPLES];
        for _ in 0..50 {
            buf = [0.05f32; HOP_SAMPLES];
            comp.process(&mut buf, None).unwrap();
        }
        let expected = 0.05 * db_to_linear(6.0);
        assert!(
            (buf[HOP_SAMPLES - 1] - expected).abs() < 0.002,
            "output={} expected≈{expected}",
            buf[HOP_SAMPLES - 1]
        );
    }

    #[test]
    fn attack_and_release_time_constants_match_parameters() {
        let mut comp = CompStage::new(CompParams {
            enabled: true,
            ratio: 6.0,
            threshold_dbfs: -18.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            output_gain_db: 0.0,
        });
        // One hop (10 ms) of a 0.5 step: envelope reaches 1 - 1/e of the step.
        let mut step = [0.5f32; HOP_SAMPLES];
        comp.process(&mut step, None).unwrap();
        let expected_attack = 0.5 * (1.0 - (-1.0f32).exp());
        assert!(
            (comp.core.env - expected_attack).abs() < 0.02,
            "env={} expected≈{expected_attack}",
            comp.core.env
        );
        // Ten hops (100 ms) of silence: envelope decays to 1/e.
        let start = comp.core.env;
        for _ in 0..10 {
            let mut silence = [0.0f32; HOP_SAMPLES];
            comp.process(&mut silence, None).unwrap();
        }
        let expected_release = start * (-1.0f32).exp();
        assert!(
            (comp.core.env - expected_release).abs() < 0.02,
            "env={} expected≈{expected_release}",
            comp.core.env
        );
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut comp = CompStage::new(CompParams {
            enabled: true,
            ratio: 6.0,
            threshold_dbfs: -18.0,
            attack_ms: 6.0,
            release_ms: 60.0,
            output_gain_db: 0.0,
        });
        let mut max_jump = 0.0f32;
        for hop in 0..40 {
            let mut buf = sine(hop, 200.0, 0.2);
            if hop == 15 {
                comp.update(CompParams {
                    enabled: true,
                    ratio: 20.0,
                    threshold_dbfs: -40.0,
                    attack_ms: 1.0,
                    release_ms: 20.0,
                    output_gain_db: 6.0,
                });
            }
            comp.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(max_delta(&buf));
        }
        // 200 Hz / 0.2 sine slope is ~0.0052 per sample; after +6 dB ~0.0105.
        assert!(max_jump < 0.04, "click detected: max delta {max_jump}");
    }
}
