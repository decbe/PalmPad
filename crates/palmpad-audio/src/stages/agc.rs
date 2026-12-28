//! Simple speech AGC targeting a configurable RMS level with a silence gate.

use crate::frame::HOP_SAMPLES;
use crate::params::AgcParams;
use crate::stage::{Stage, StageError, StageKind};

pub struct AgcStage {
    params: AgcParams,
    gain: f32,
    max_gain: f32,
    attack_coeff: f32,
    release_coeff: f32,
}

impl AgcStage {
    pub fn new(params: AgcParams) -> Self {
        let mut s = Self {
            params: params.sanitized(),
            gain: 1.0,
            max_gain: 1.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
        };
        s.recompute();
        s
    }

    pub fn update(&mut self, params: AgcParams) {
        self.params = params.sanitized();
        self.recompute();
    }

    fn recompute(&mut self) {
        self.max_gain = 10.0f32.powf(self.params.max_gain_db / 20.0);
        let hop_ms = 10.0;
        self.attack_coeff = (-hop_ms / self.params.attack_ms.max(1.0)).exp();
        self.release_coeff = (-hop_ms / self.params.release_ms.max(1.0)).exp();
        // Keep the current gain so a lowered max_gain glides down via the
        // per-hop ramp in `process` instead of jumping.
        self.gain = self.gain.max(0.1);
    }
}

impl Stage for AgcStage {
    fn kind(&self) -> StageKind {
        StageKind::Agc
    }
    fn name(&self) -> &'static str {
        "agc"
    }
    fn latency_samples(&self) -> usize {
        0
    }
    fn reset(&mut self) {
        self.gain = 1.0;
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        let rms = (buf.iter().map(|s| s * s).sum::<f32>() / HOP_SAMPLES as f32).sqrt();
        let rms_db = 20.0 * rms.max(1e-8).log10();
        let gated = rms_db <= self.params.silence_gate_dbfs;

        let prev_gain = self.gain;
        if !gated {
            let target_rms = 10.0f32.powf(self.params.target_dbfs / 20.0);
            let desired = (target_rms / rms.max(1e-8)).clamp(0.1, self.max_gain);
            // Pulling gain down uses fast attack; lifting quiet speech uses slow release.
            let coeff = if desired < self.gain {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gain += (desired - self.gain) * (1.0 - coeff);
        }
        // Immediate safety attenuation for sudden loud input, smoothed over
        // the hop so there is no click.
        let ceiling = 10.0f32.powf(self.params.target_dbfs / 20.0);
        if !gated && rms * self.gain > ceiling {
            self.gain = ceiling / rms.max(1e-8);
        }
        // On silence the gain is frozen and still applied to the hop (no cliff).
        let step = (self.gain - prev_gain) / HOP_SAMPLES as f32;
        let mut gain = prev_gain;
        for s in buf.iter_mut() {
            *s = (*s * gain).clamp(-1.0, 1.0);
            gain += step;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raises_quiet_speech_and_freezes_on_silence() {
        let mut agc = AgcStage::new(AgcParams::default());
        let mut quiet = [0.02f32; HOP_SAMPLES];
        for _ in 0..30 {
            agc.process(&mut quiet, None).unwrap();
        }
        assert!(quiet[0] > 0.02, "no gain applied: {}", quiet[0]);

        let mut silent = [0.00001f32; HOP_SAMPLES];
        let frozen = agc.gain;
        agc.process(&mut silent, None).unwrap();
        assert_eq!(agc.gain, frozen, "gain changed on silence");
        assert!(
            (silent[0] - 0.00001 * frozen).abs() < 1e-7,
            "silence gain frozen value not applied"
        );
    }

    #[test]
    fn attenuates_overloud_speech() {
        let mut agc = AgcStage::new(AgcParams::default());
        let mut loud = [0.8f32; HOP_SAMPLES];
        for _ in 0..10 {
            agc.process(&mut loud, None).unwrap();
        }
        assert!(agc.gain < 1.0, "no attenuation: gain={}", agc.gain);
        assert!(loud[0] < 0.8, "loud signal not reduced: {}", loud[0]);
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut agc = AgcStage::new(AgcParams::default());
        let mut max_jump = 0.0f32;
        for hop in 0..40 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                *s = 0.2 * (2.0 * std::f32::consts::PI * 200.0 * t).sin();
            }
            if hop == 15 {
                agc.update(AgcParams {
                    target_dbfs: -10.0,
                    max_gain_db: 6.0,
                    ..AgcParams::default()
                });
            }
            agc.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(
                buf.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0, f32::max),
            );
        }
        assert!(max_jump < 0.08, "click detected: max delta {max_jump}");
    }
}
