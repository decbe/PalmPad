//! Speech AGC operating in the dB domain with VAD / noise-floor gating,
//! peak safety protection, and gentle unity-gain recovery during silence.

use crate::frame::HOP_SAMPLES;
use crate::params::AgcParams;
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::{db_to_linear, linear_to_db};

const HOP_MS: f32 = 10.0;
const MIN_GAIN_DB: f32 = -20.0;
/// `-1.0 dBFS` peak protection ceiling (prevents clipping without crushing RMS to target).
const PEAK_CEILING: f32 = 0.891_250_9;
/// Time constant for relaxing gain back toward 0 dB during sustained silence.
const IDLE_DECAY_MS: f32 = 1000.0;
/// Short hold (200 ms) after speech before idling back toward 0 dB.
const SPEECH_HANG_HOPS: u32 = 20;
const VAD_SPEECH_THRESHOLD: f32 = 0.50;
const VAD_NOISE_THRESHOLD: f32 = 0.35;
const NOISE_FLOOR_INIT_DB: f32 = -70.0;
const NOISE_MARGIN_DB: f32 = 6.0;

pub struct AgcStage {
    params: AgcParams,
    gain_db: f32,
    attack_coeff: f32,
    release_coeff: f32,
    idle_coeff: f32,
    vad_prob: Option<f32>,
    noise_floor_db: f32,
    speech_hang_hops: u32,
}

impl AgcStage {
    pub fn new(params: AgcParams) -> Self {
        let mut s = Self {
            params: params.sanitized(),
            gain_db: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            idle_coeff: 0.0,
            vad_prob: None,
            noise_floor_db: NOISE_FLOOR_INIT_DB,
            speech_hang_hops: 0,
        };
        s.recompute();
        s
    }

    pub fn update(&mut self, params: AgcParams) {
        self.params = params.sanitized();
        self.recompute();
    }

    /// Provide the optional per-hop VAD probability from an upstream denoiser.
    pub fn set_vad_prob(&mut self, vad_prob: Option<f32>) {
        self.vad_prob = vad_prob
            .filter(|p| p.is_finite())
            .map(|p| p.clamp(0.0, 1.0));
    }

    fn recompute(&mut self) {
        self.attack_coeff = (-HOP_MS / self.params.attack_ms.max(1.0)).exp();
        self.release_coeff = (-HOP_MS / self.params.release_ms.max(1.0)).exp();
        self.idle_coeff = (-HOP_MS / IDLE_DECAY_MS).exp();
        // Keep the current gain so a lowered max_gain glides down in `process`
        // instead of stepping abruptly.
        self.gain_db = self.gain_db.max(MIN_GAIN_DB);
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
        self.gain_db = 0.0;
        self.vad_prob = None;
        self.noise_floor_db = NOISE_FLOOR_INIT_DB;
        self.speech_hang_hops = 0;
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for s in buf.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            *s = x;
            sum_sq += x * x;
            peak = peak.max(x.abs());
        }
        let rms = (sum_sq / HOP_SAMPLES as f32).sqrt();
        let rms_db = linear_to_db(rms.max(1e-8));
        let above_gate = rms_db > self.params.silence_gate_dbfs;

        // Track the ambient noise floor during silence or non-speech hops.
        if !above_gate || self.vad_prob.is_some_and(|p| p < VAD_NOISE_THRESHOLD) {
            let alpha = if rms_db < self.noise_floor_db {
                0.05
            } else {
                0.005
            };
            self.noise_floor_db += (rms_db - self.noise_floor_db) * alpha;
        } else if self.vad_prob.is_none() {
            if rms_db < self.noise_floor_db {
                self.noise_floor_db += (rms_db - self.noise_floor_db) * 0.05;
            } else if rms_db < self.noise_floor_db + NOISE_MARGIN_DB {
                self.noise_floor_db += (rms_db - self.noise_floor_db) * 0.002;
            }
        }

        let can_boost = above_gate
            && match self.vad_prob {
                Some(p) => p >= VAD_SPEECH_THRESHOLD,
                None => rms_db > self.noise_floor_db + NOISE_MARGIN_DB,
            };
        let desired_db =
            (self.params.target_dbfs - rms_db).clamp(MIN_GAIN_DB, self.params.max_gain_db);
        let prev_gain_db = self.gain_db;

        if can_boost {
            self.speech_hang_hops = SPEECH_HANG_HOPS;
            // Pulling gain down uses fast attack; lifting quiet speech uses slow release.
            let coeff = if desired_db < self.gain_db {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gain_db += (desired_db - self.gain_db) * (1.0 - coeff);
        } else if above_gate && desired_db < self.gain_db {
            // Allow loud transients to attenuate even when VAD is low, never boost.
            self.gain_db += (desired_db - self.gain_db) * (1.0 - self.attack_coeff);
        } else if self.gain_db > self.params.max_gain_db {
            self.gain_db += (self.params.max_gain_db - self.gain_db) * (1.0 - self.attack_coeff);
        } else if self.speech_hang_hops > 0 {
            self.speech_hang_hops -= 1;
        } else {
            // Relax gently back to unity gain instead of freezing high gain on noise.
            self.gain_db += (0.0 - self.gain_db) * (1.0 - self.idle_coeff);
        }

        // Peak safety protection (prevents clipping without crushing RMS to target).
        let target_linear = db_to_linear(self.gain_db);
        if peak > 1e-8 && peak * target_linear > PEAK_CEILING {
            self.gain_db = linear_to_db(PEAK_CEILING / peak).max(MIN_GAIN_DB);
        }

        let prev_linear = db_to_linear(prev_gain_db);
        let next_linear = db_to_linear(self.gain_db);
        let step = (next_linear - prev_linear) / HOP_SAMPLES as f32;
        let mut gain = prev_linear;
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
            quiet = [0.02f32; HOP_SAMPLES];
            agc.process(&mut quiet, None).unwrap();
        }
        assert!(quiet[0] > 0.02, "no gain applied: {}", quiet[0]);

        let mut silent = [0.00001f32; HOP_SAMPLES];
        let frozen_db = agc.gain_db;
        let frozen_lin = db_to_linear(frozen_db);
        agc.process(&mut silent, None).unwrap();
        assert_eq!(agc.gain_db, frozen_db, "gain changed during hang silence");
        assert!(
            (silent[0] - 0.00001 * frozen_lin).abs() < 1e-7,
            "silence gain frozen value not applied"
        );
    }

    #[test]
    fn sustained_silence_relaxes_gain_toward_unity() {
        let mut agc = AgcStage::new(AgcParams {
            enabled: true,
            release_ms: 200.0,
            ..AgcParams::default()
        });
        for _ in 0..60 {
            let mut quiet = [0.02f32; HOP_SAMPLES];
            agc.process(&mut quiet, None).unwrap();
        }
        let peak_gain = agc.gain_db;
        assert!(peak_gain > 5.0, "expected boost, got {peak_gain:.2} dB");
        for _ in 0..250 {
            let mut silence = [0.00001f32; HOP_SAMPLES];
            agc.process(&mut silence, None).unwrap();
        }
        assert!(
            agc.gain_db < peak_gain * 0.25 && agc.gain_db >= -0.1,
            "gain did not relax toward 0 dB: {peak_gain:.2} -> {:.2} dB",
            agc.gain_db
        );
    }

    #[test]
    fn low_vad_ambient_noise_never_boosts_gain() {
        let mut agc = AgcStage::new(AgcParams {
            enabled: true,
            release_ms: 100.0,
            ..AgcParams::default()
        });
        agc.set_vad_prob(Some(0.1));
        for _ in 0..100 {
            let mut ambient = [0.02f32; HOP_SAMPLES];
            agc.process(&mut ambient, None).unwrap();
        }
        assert!(
            agc.gain_db <= 0.01,
            "ambient noise with low VAD was boosted: {:.2} dB",
            agc.gain_db
        );
    }

    #[test]
    fn loud_speech_follows_attack_ms_without_hard_target_clamp() {
        let mut agc = AgcStage::new(AgcParams {
            enabled: true,
            target_dbfs: -18.0,
            attack_ms: 100.0,
            ..AgcParams::default()
        });
        // 0.35 RMS = -9.1 dBFS, 8.9 dB above target, well below -1 dBFS peak ceiling.
        let mut buf = [0.35f32; HOP_SAMPLES];
        agc.process(&mut buf, None).unwrap();
        let expected_db = (-8.88) * (1.0 - (-10.0f32 / 100.0).exp());
        assert!(
            (agc.gain_db - expected_db).abs() < 0.25,
            "gain bypassed attack_ms: got {:.2} dB expected {:.2} dB",
            agc.gain_db,
            expected_db
        );
    }

    #[test]
    fn db_domain_release_does_not_spike_on_short_burst() {
        let mut agc = AgcStage::new(AgcParams {
            enabled: true,
            target_dbfs: -16.0,
            max_gain_db: 18.0,
            release_ms: 300.0,
            silence_gate_dbfs: -50.0,
            ..AgcParams::default()
        });
        agc.set_vad_prob(Some(0.9));
        let mut burst = [0.01f32; HOP_SAMPLES]; // -40 dBFS => desired = +18 dB
        agc.process(&mut burst, None).unwrap();
        let expected_db = 18.0 * (1.0 - (-10.0f32 / 300.0).exp());
        assert!(
            (agc.gain_db - expected_db).abs() < 0.1,
            "dB-domain release jumped too fast: got {:.2} dB expected {:.2} dB",
            agc.gain_db,
            expected_db
        );
    }

    #[test]
    fn peak_safety_prevents_clipping() {
        let mut agc = AgcStage::new(AgcParams {
            enabled: true,
            target_dbfs: -6.0,
            max_gain_db: 24.0,
            attack_ms: 200.0,
            ..AgcParams::default()
        });
        let mut buf = [0.0f32; HOP_SAMPLES];
        buf[100] = 0.98;
        agc.process(&mut buf, None).unwrap();
        let safe_db = linear_to_db(PEAK_CEILING / 0.98);
        assert!(
            agc.gain_db <= safe_db + 0.01,
            "peak safety did not lower gain: got {:.2} dB expected <= {safe_db:.2} dB",
            agc.gain_db
        );
        // Once the smooth ramp reaches the target gain at the end of the hop,
        // a repeated peak stays at or below PEAK_CEILING.
        let mut buf2 = [0.0f32; HOP_SAMPLES];
        buf2[100] = 0.98;
        agc.process(&mut buf2, None).unwrap();
        let max_out = buf2.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(
            max_out <= PEAK_CEILING + 1e-3,
            "peak safety failed: max_out={max_out}"
        );
    }

    #[test]
    fn attenuates_overloud_speech() {
        let mut agc = AgcStage::new(AgcParams::default());
        let mut loud = [0.8f32; HOP_SAMPLES];
        for _ in 0..10 {
            loud = [0.8f32; HOP_SAMPLES];
            agc.process(&mut loud, None).unwrap();
        }
        assert!(agc.gain_db < 0.0, "no attenuation: gain_db={}", agc.gain_db);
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
