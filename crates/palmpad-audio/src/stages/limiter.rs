//! Peak limiter with fast attack, configurable release and hard clipping.

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::params::LimiterParams;
use crate::stage::{Stage, StageError, StageKind};

pub struct LimiterStage {
    ceiling: f32,
    target_ceiling: f32,
    release_coeff: f32,
    env: f32,
}

impl LimiterStage {
    pub fn new(params: LimiterParams) -> Self {
        let mut s = Self {
            ceiling: 1.0,
            target_ceiling: 1.0,
            release_coeff: 0.0,
            env: 0.0,
        };
        s.update(params);
        s.ceiling = s.target_ceiling;
        s
    }

    pub fn update(&mut self, params: LimiterParams) {
        let params = params.sanitized();
        self.target_ceiling = 10.0f32.powf(params.ceiling_dbfs / 20.0);
        // Per-sample time constant: exp(-1 / (release_ms * 0.001 * sample_rate)).
        self.release_coeff = (-1.0 / (params.release_ms * 0.001 * SAMPLE_RATE as f32)).exp();
    }

    /// Fast attack: 0.5 ms time constant expressed per sample at 48 kHz.
    const ATTACK_COEFF: f32 = 0.9592; // exp(-1 / (0.0005 * 48000))
}

impl Stage for LimiterStage {
    fn kind(&self) -> StageKind {
        StageKind::Limiter
    }
    fn name(&self) -> &'static str {
        "limiter"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        self.env = 0.0;
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        let (prev_ceiling, target_ceiling) = (self.ceiling, self.target_ceiling);
        let ceiling_step = (target_ceiling - prev_ceiling) / HOP_SAMPLES as f32;
        let mut ceiling = prev_ceiling;
        let (attack, release) = (Self::ATTACK_COEFF, self.release_coeff);
        let mut env = self.env;
        for s in buf.iter_mut() {
            let x = if s.is_finite() { s.abs() } else { 0.0 };
            let coeff = if x > env { attack } else { release };
            env = x + (env - x) * coeff;
            ceiling += ceiling_step;
            let gain = if env > ceiling { ceiling / env } else { 1.0 };
            *s = (*s * gain).clamp(-ceiling, ceiling);
        }
        self.env = env;
        self.ceiling = target_ceiling;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_peak_to_ceiling() {
        let mut limiter = LimiterStage::new(LimiterParams {
            enabled: true,
            ceiling_dbfs: -6.0,
            release_ms: 50.0,
        });
        let mut buf = [0.95f32; HOP_SAMPLES];
        limiter.process(&mut buf, None).unwrap();
        let ceiling = 10.0f32.powf(-6.0 / 20.0);
        assert!(
            buf.iter().all(|s| s.abs() <= ceiling + 1e-4),
            "max={}",
            buf[0]
        );
    }

    #[test]
    fn first_small_signal_after_silence_is_not_attenuated() {
        let mut limiter = LimiterStage::new(LimiterParams {
            enabled: true,
            ceiling_dbfs: -1.0,
            release_ms: 50.0,
        });
        let mut buf = [0.01f32; HOP_SAMPLES];
        limiter.process(&mut buf, None).unwrap();
        assert!(
            (buf[0] - 0.01).abs() < 1e-5,
            "first hop was compressed: {}",
            buf[0]
        );
    }

    #[test]
    fn release_follows_50ms_time_constant() {
        let params = LimiterParams {
            enabled: true,
            ceiling_dbfs: -6.0,
            release_ms: 50.0,
        };
        let mut limiter = LimiterStage::new(params);
        // Burst above ceiling.
        let mut burst = [0.95f32; HOP_SAMPLES];
        limiter.process(&mut burst, None).unwrap();
        assert!(limiter.env > 0.9);

        // 10 ms silence hop: envelope should decay by exp(-10/50) ≈ 0.82, not to 0.
        let mut silence = [0.0f32; HOP_SAMPLES];
        limiter.process(&mut silence, None).unwrap();
        let expected = 0.95 * (-10.0f32 / 50.0f32).exp();
        assert!(
            (limiter.env - expected).abs() < 0.03,
            "env={} expected≈{expected}",
            limiter.env
        );
        assert!(limiter.env > 0.5, "release too fast");
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut limiter = LimiterStage::new(LimiterParams {
            enabled: true,
            ceiling_dbfs: -6.0,
            release_ms: 50.0,
        });
        let mut max_jump = 0.0f32;
        for hop in 0..40 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
                *s = 0.8 * (2.0 * std::f32::consts::PI * 200.0 * t).sin();
            }
            if hop == 15 {
                limiter.update(LimiterParams {
                    enabled: true,
                    ceiling_dbfs: -12.0,
                    release_ms: 200.0,
                });
            }
            limiter.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(
                buf.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0, f32::max),
            );
        }
        // The ceiling ramps over one hop instead of stepping at the boundary.
        assert!(max_jump < 0.08, "click detected: max delta {max_jump}");
    }
}
