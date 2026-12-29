//! AI noise suppression via `nnnoiseless` (built-in RNNoise weights, 48 kHz / 480 samples),
//! with optional DeepFilterNet3 high quality under `feature = "dfn"`.
//!
//! **CRITICAL**: `nnnoiseless::DenoiseState::process_frame` expects input and
//! output samples in the `[-32768.0, 32767.0]` i16 scale, NOT `[-1.0, 1.0]`.
//! Scale by `32768.0` before and divide by `32768.0` after, or normal speech
//! will be misclassified as noise and completely swallowed.

use nnnoiseless::DenoiseState;

use crate::frame::HOP_SAMPLES;
use crate::params::DenoiseParams;
use crate::stage::{Stage, StageError, StageKind};

const I16_SCALE: f32 = 32768.0;

/// Per-hop budget for the optional DeepFilterNet3 engine. A hop that exceeds
/// it (or fails) degrades the stage back to `nnnoiseless` instead of tripping
/// the generic 8 ms `HopGuard` bypass.
#[cfg(feature = "dfn")]
const DFN_HOP_BUDGET_US: u64 = 6_000;

pub struct DenoiseStage {
    state: Box<DenoiseState<'static>>,
    scaled_in: [f32; HOP_SAMPLES],
    scaled_out: [f32; HOP_SAMPLES],
    params: DenoiseParams,
    current_strength: f32,
    current_floor: f32,
    first_frame: bool,
    #[cfg(feature = "dfn")]
    dfn: Option<crate::dfn::DfnEngine>,
    #[cfg(feature = "dfn")]
    dfn_failed: bool,
    #[cfg(feature = "dfn")]
    using_dfn: bool,
    #[cfg(feature = "dfn")]
    dry_delay: Vec<f32>,
    #[cfg(feature = "dfn")]
    dry_delay_pos: usize,
}

impl DenoiseStage {
    pub fn new(params: DenoiseParams) -> Self {
        let params = params.sanitized();
        Self {
            state: DenoiseState::new(),
            scaled_in: [0.0; HOP_SAMPLES],
            scaled_out: [0.0; HOP_SAMPLES],
            params,
            current_strength: params.strength,
            current_floor: params.floor_preserve,
            first_frame: true,
            #[cfg(feature = "dfn")]
            dfn: None,
            #[cfg(feature = "dfn")]
            dfn_failed: false,
            #[cfg(feature = "dfn")]
            using_dfn: false,
            #[cfg(feature = "dfn")]
            dry_delay: Vec::new(),
            #[cfg(feature = "dfn")]
            dry_delay_pos: 0,
        }
    }

    pub fn update(&mut self, params: DenoiseParams) {
        self.params = params.sanitized();
        #[cfg(feature = "dfn")]
        {
            self.using_dfn = self.params.high_quality && self.dfn.is_some() && !self.dfn_failed;
        }
    }

    /// Install a prepared DeepFilterNet3 engine. Must be called from the
    /// control path (never from the audio hot path) so model loading never
    /// runs inside a hop.
    #[cfg(feature = "dfn")]
    pub fn install_dfn(&mut self, engine: crate::dfn::DfnEngine) {
        self.dry_delay = vec![0.0; engine.delay_samples()];
        self.dry_delay_pos = 0;
        self.dfn = Some(engine);
        self.dfn_failed = false;
        self.using_dfn = self.params.high_quality;
        self.first_frame = true;
    }

    #[cfg(feature = "dfn")]
    fn delayed_dry(&mut self, buf: &[f32; HOP_SAMPLES], out: &mut [f32; HOP_SAMPLES]) {
        let len = self.dry_delay.len();
        if len == 0 {
            *out = *buf;
            return;
        }
        for (i, &sample) in buf.iter().enumerate() {
            let pos = self.dry_delay_pos;
            out[i] = self.dry_delay[pos];
            self.dry_delay[pos] = if sample.is_finite() { sample } else { 0.0 };
            self.dry_delay_pos = (pos + 1) % len;
        }
    }

    fn mix_denoised(
        &mut self,
        out: &mut [f32; HOP_SAMPLES],
        dry: &[f32; HOP_SAMPLES],
        denoised: &[f32; HOP_SAMPLES],
    ) {
        let target_strength = self.params.strength.clamp(0.0, 1.0);
        let target_floor = self.params.floor_preserve.clamp(0.0, 1.0);
        let strength_step = (target_strength - self.current_strength) / HOP_SAMPLES as f32;
        let floor_step = (target_floor - self.current_floor) / HOP_SAMPLES as f32;
        let mut strength = self.current_strength;
        let mut floor = self.current_floor;
        for (i, s) in out.iter_mut().enumerate() {
            strength += strength_step;
            floor += floor_step;
            let dry = if dry[i].is_finite() { dry[i] } else { 0.0 };
            let wet = denoised[i].clamp(-1.0, 1.0);
            let dry_preserved = wet * (1.0 - floor) + dry * floor;
            *s = dry * (1.0 - strength) + dry_preserved * strength;
        }
        self.current_strength = target_strength;
        self.current_floor = target_floor;
    }

    fn process_nnnoiseless(&mut self, buf: &mut [f32; HOP_SAMPLES]) -> Result<(), StageError> {
        for (i, &s) in buf.iter().enumerate() {
            // Scale normalized f32 into the i16 quantisation expected by RNNoise.
            // Non-finite input is clamped to finite first: nnnoiseless's FFT
            // backend uses `unwrap_unchecked` and aborts on NaN spectra.
            let finite = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            self.scaled_in[i] = finite * I16_SCALE;
        }
        self.state
            .process_frame(&mut self.scaled_out, &self.scaled_in);
        // The first output frame has fade-in artifacts; keep the dry input on it.
        if self.first_frame {
            self.first_frame = false;
            return Ok(());
        }
        let mut denoised = [0.0f32; HOP_SAMPLES];
        for (i, value) in denoised.iter_mut().enumerate() {
            *value = (self.scaled_out[i] / I16_SCALE).clamp(-1.0, 1.0);
        }
        let dry = *buf;
        self.mix_denoised(buf, &dry, &denoised);
        Ok(())
    }
}

impl Stage for DenoiseStage {
    fn kind(&self) -> StageKind {
        StageKind::Denoise
    }
    fn name(&self) -> &'static str {
        "denoise"
    }
    fn latency_samples(&self) -> usize {
        #[cfg(feature = "dfn")]
        if self.using_dfn {
            if let Some(dfn) = &self.dfn {
                return dfn.delay_samples();
            }
        }
        // nnnoiseless processes 480-sample (10 ms) frames with internal lookahead.
        HOP_SAMPLES
    }
    fn reset(&mut self) {
        self.state = DenoiseState::new();
        self.current_strength = self.params.strength.clamp(0.0, 1.0);
        self.current_floor = self.params.floor_preserve.clamp(0.0, 1.0);
        self.first_frame = true;
        #[cfg(feature = "dfn")]
        {
            let reset_ok = match self.dfn.as_mut() {
                Some(dfn) => dfn.reset().is_ok(),
                None => true,
            };
            self.dfn_failed = !reset_ok;
            self.dry_delay.fill(0.0);
            self.dry_delay_pos = 0;
            self.using_dfn = self.params.high_quality && self.dfn.is_some() && !self.dfn_failed;
        }
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        #[cfg(feature = "dfn")]
        if self.using_dfn {
            if let Some(dfn) = self.dfn.as_mut() {
                let mut enhanced = [0.0f32; HOP_SAMPLES];
                let start = std::time::Instant::now();
                match dfn.process_hop(buf, &mut enhanced) {
                    Ok(()) if start.elapsed().as_micros() as u64 <= DFN_HOP_BUDGET_US => {
                        let mut dry = [0.0f32; HOP_SAMPLES];
                        self.delayed_dry(buf, &mut dry);
                        self.mix_denoised(buf, &dry, &enhanced);
                        return Ok(());
                    }
                    _ => {
                        // Over budget or inference failure: degrade to
                        // nnnoiseless instead of bypassing denoise entirely.
                        self.dfn_failed = true;
                        self.using_dfn = false;
                    }
                }
            } else {
                self.using_dfn = false;
            }
        }
        self.process_nnnoiseless(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denoise_does_not_swallow_normal_speech_level() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.85,
            floor_preserve: 0.05,
            high_quality: false,
        });
        let mut buf = [0.0f32; HOP_SAMPLES];
        let mut rms = 0.0;
        for hop in 0..20 {
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                *s = 0.25 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * 360.0 * t).sin()
                    + 0.02 * ((i * 7919 + hop * 104729) % 1000) as f32 / 500.0
                    - 0.02;
            }
            stage.process(&mut buf, None).unwrap();
            if hop >= 5 {
                rms += (buf.iter().map(|s| s * s).sum::<f32>() / HOP_SAMPLES as f32).sqrt();
            }
        }
        assert!(rms / 15.0 > 0.05, "speech swallowed: rms={}", rms / 15.0);
    }

    #[test]
    fn hot_strength_change_does_not_click() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.85,
            floor_preserve: 0.05,
            high_quality: false,
        });
        let mut max_jump = 0.0f32;
        for hop in 0..40 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                *s = 0.2 * (2.0 * std::f32::consts::PI * 200.0 * t).sin();
            }
            if hop == 20 {
                stage.update(DenoiseParams {
                    enabled: true,
                    strength: 0.1,
                    floor_preserve: 0.5,
                    high_quality: false,
                });
            }
            stage.process(&mut buf, None).unwrap();
            max_jump = max_jump.max(
                buf.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0, f32::max),
            );
        }
        // Strength/floor glide across the hop instead of stepping at the
        // parameter update boundary.
        assert!(max_jump < 0.08, "click detected: max delta {max_jump}");
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn installing_dfn_engine_reports_delay_and_stays_finite() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.85,
            floor_preserve: 0.05,
            high_quality: true,
        });
        assert_eq!(stage.latency_samples(), HOP_SAMPLES);
        let engine = crate::dfn::DfnEngine::load(None).expect("embedded DeepFilterNet3 model");
        let delay = engine.delay_samples();
        assert_eq!(delay, 1440, "DeepFilterNet3 has 30 ms latency at 48 kHz");
        stage.install_dfn(engine);
        assert_eq!(stage.latency_samples(), delay);
        let mut buf = [0.1f32; HOP_SAMPLES];
        stage.process(&mut buf, None).unwrap();
        assert!(buf.iter().all(|sample| sample.is_finite()));
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn dfn_path_aligns_dry_with_wet_delay() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.0,
            floor_preserve: 0.0,
            high_quality: true,
        });
        let engine = crate::dfn::DfnEngine::load(None).expect("embedded DeepFilterNet3 model");
        let delay = engine.delay_samples();
        assert_eq!(delay, 3 * HOP_SAMPLES);
        stage.install_dfn(engine);
        for hop in 0..3 {
            let mut buf = [0.5f32; HOP_SAMPLES];
            stage.process(&mut buf, None).unwrap();
            assert!(
                buf.iter().all(|sample| sample.abs() < 1e-6),
                "hop {hop} should be silent before the delay elapses"
            );
        }
        let mut buf = [0.5f32; HOP_SAMPLES];
        stage.process(&mut buf, None).unwrap();
        assert!(buf.iter().all(|sample| (sample - 0.5).abs() < 1e-6));
    }
}
