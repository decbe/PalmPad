//! DSP stages (P1 core chain + P2 OBS-style filter suite).

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::stages::biquad::{db_to_linear, linear_to_db};

pub mod agc;
pub mod biquad;
pub mod comp;
pub mod denoise;
pub mod eq3;
pub mod eq31;
pub mod expander;
pub mod gate;
pub mod hpf;
pub mod limiter;
pub mod polarity;
pub mod upward;

const GAIN_SMOOTH_MS: f32 = 2.0;

/// Shared envelope-follower and gain-smoothing core for the dynamics stages
/// (compressor, expander, upward compressor).
pub(crate) struct DynamicsCore {
    pub(crate) env: f32,
    pub(crate) gain_db: f32,
    attack_coeff: f32,
    release_coeff: f32,
    smooth_coeff: f32,
}

impl DynamicsCore {
    pub(crate) fn new() -> Self {
        Self {
            env: 0.0,
            gain_db: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            smooth_coeff: 0.0,
        }
    }

    pub(crate) fn recompute(&mut self, attack_ms: f32, release_ms: f32) {
        let sr = SAMPLE_RATE as f32;
        self.attack_coeff = 1.0 - (-1.0 / (attack_ms.max(0.1) * 0.001 * sr)).exp();
        self.release_coeff = 1.0 - (-1.0 / (release_ms.max(0.1) * 0.001 * sr)).exp();
        self.smooth_coeff = 1.0 - (-1.0 / (GAIN_SMOOTH_MS * 0.001 * sr)).exp();
    }

    pub(crate) fn reset(&mut self) {
        self.env = 0.0;
        self.gain_db = 0.0;
    }

    /// Run one hop: track a peak envelope and apply `curve(env_db)` as the
    /// desired gain in dB, smoothed per sample to avoid clicks.
    pub(crate) fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        curve: impl Fn(f32) -> f32,
        out_gain: f32,
    ) {
        let (attack, release, smooth) = (self.attack_coeff, self.release_coeff, self.smooth_coeff);
        let mut env = self.env;
        let mut gain_db = self.gain_db;
        for s in buf.iter_mut() {
            let x = if s.is_finite() { *s } else { 0.0 };
            let ax = x.abs();
            let coeff = if ax > env { attack } else { release };
            env += (ax - env) * coeff;
            let desired_db = curve(linear_to_db(env));
            gain_db += (desired_db - gain_db) * smooth;
            *s = x * db_to_linear(gain_db) * out_gain;
        }
        self.env = env;
        self.gain_db = gain_db;
    }
}
