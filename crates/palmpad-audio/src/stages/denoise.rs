//! AI noise suppression via `nnnoiseless` (built-in RNNoise weights, 48 kHz / 480 samples),
//! with optional DeepFilterNet3 high quality under `feature = "dfn"`.
//!
//! **CRITICAL**: `nnnoiseless::DenoiseState::process_frame` expects input and
//! output samples in the `[-32768.0, 32767.0]` i16 scale, NOT `[-1.0, 1.0]`.
//! Scale by `32768.0` before and divide by `32768.0` after, or normal speech
//! will be misclassified as noise and completely swallowed.

use nnnoiseless::DenoiseState;

use crate::debug::{DenoiseBackend, DfnModelSource};
use crate::frame::HOP_SAMPLES;
use crate::params::DenoiseParams;
use crate::stage::{Stage, StageError, StageKind};

const I16_SCALE: f32 = 32768.0;

/// Per-hop budget for the optional DeepFilterNet3 engine.
#[cfg(feature = "dfn")]
const DFN_HOP_BUDGET_US: u64 = 6_000;
/// Strictly lower than `HopGuard`'s `BUDGET_OVERRUN_LIMIT` (5) so sustained
/// DFN overruns gracefully fall back to `nnnoiseless` before `HopGuard`
/// bypasses the entire denoise stage.
#[cfg(feature = "dfn")]
const DFN_BUDGET_OVERRUN_LIMIT: u32 = 4;
/// Short crossfade applied when switching between backends to suppress clicks.
#[cfg(feature = "dfn")]
const CROSSFADE_SAMPLES: usize = 240; // 5 ms at 48 kHz
#[cfg(feature = "dfn")]
const LSNR_VAD_MIN_DB: f32 = -5.0;
#[cfg(feature = "dfn")]
const LSNR_VAD_MAX_DB: f32 = 10.0;

/// Structured reason for automatic fallback from DeepFilterNet3 to `nnnoiseless`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DfnFallbackReason {
    BudgetExceeded(u64),
    InferenceError,
    NonFinite,
}

pub struct DenoiseStage {
    state: Box<DenoiseState<'static>>,
    scaled_in: [f32; HOP_SAMPLES],
    scaled_out: [f32; HOP_SAMPLES],
    /// Delayed dry input matching `nnnoiseless`'s exact 480-sample overlap-add latency.
    nn_dry_delay: [f32; HOP_SAMPLES],
    /// VAD probability returned by the most recent `nnnoiseless` or mapped DFN hop.
    last_vad_prob: Option<f32>,
    params: DenoiseParams,
    current_strength: f32,
    current_floor: f32,
    first_frame: bool,
    #[cfg(feature = "dfn")]
    dfn: Option<crate::dfn::DfnEngine>,
    #[cfg(feature = "dfn")]
    dfn_failed: bool,
    #[cfg(feature = "dfn")]
    dfn_fallback_reason: Option<DfnFallbackReason>,
    #[cfg(feature = "dfn")]
    dfn_budget_us: u64,
    #[cfg(feature = "dfn")]
    dfn_consecutive_overruns: u32,
    #[cfg(feature = "dfn")]
    dfn_sample_count: u64,
    #[cfg(feature = "dfn")]
    dfn_total_us: u64,
    #[cfg(feature = "dfn")]
    dfn_avg_us: f32,
    #[cfg(feature = "dfn")]
    dfn_max_us: u64,
    #[cfg(feature = "dfn")]
    last_lsnr_db: Option<f32>,
    #[cfg(feature = "dfn")]
    using_dfn: bool,
    #[cfg(feature = "dfn")]
    dry_delay: Vec<f32>,
    #[cfg(feature = "dfn")]
    dry_delay_pos: usize,
    #[cfg(feature = "dfn")]
    last_out_sample: f32,
    #[cfg(feature = "dfn")]
    crossfade_pending: bool,
}

impl DenoiseStage {
    pub fn new(params: DenoiseParams) -> Self {
        let params = params.sanitized();
        Self {
            state: DenoiseState::new(),
            scaled_in: [0.0; HOP_SAMPLES],
            scaled_out: [0.0; HOP_SAMPLES],
            nn_dry_delay: [0.0; HOP_SAMPLES],
            last_vad_prob: None,
            params,
            current_strength: params.strength,
            current_floor: params.floor_preserve,
            first_frame: true,
            #[cfg(feature = "dfn")]
            dfn: None,
            #[cfg(feature = "dfn")]
            dfn_failed: false,
            #[cfg(feature = "dfn")]
            dfn_fallback_reason: None,
            #[cfg(feature = "dfn")]
            dfn_budget_us: DFN_HOP_BUDGET_US,
            #[cfg(feature = "dfn")]
            dfn_consecutive_overruns: 0,
            #[cfg(feature = "dfn")]
            dfn_sample_count: 0,
            #[cfg(feature = "dfn")]
            dfn_total_us: 0,
            #[cfg(feature = "dfn")]
            dfn_avg_us: 0.0,
            #[cfg(feature = "dfn")]
            dfn_max_us: 0,
            #[cfg(feature = "dfn")]
            last_lsnr_db: None,
            #[cfg(feature = "dfn")]
            using_dfn: false,
            #[cfg(feature = "dfn")]
            dry_delay: Vec::new(),
            #[cfg(feature = "dfn")]
            dry_delay_pos: 0,
            #[cfg(feature = "dfn")]
            last_out_sample: 0.0,
            #[cfg(feature = "dfn")]
            crossfade_pending: false,
        }
    }

    /// Speech probability (`0.0..=1.0`) from the most recent hop (`nnnoiseless`
    /// VAD or mapped DeepFilterNet3 `lsnr`). Returns `None` on warm-up, reset,
    /// or when DFN attenuation is bypassed (`atten_lim < 0.01 dB`).
    pub fn last_vad_prob(&self) -> Option<f32> {
        self.last_vad_prob
    }

    pub fn active_backend(&self) -> DenoiseBackend {
        #[cfg(feature = "dfn")]
        if self.using_dfn && self.dfn.is_some() && !self.dfn_failed {
            return DenoiseBackend::DeepFilterNet3;
        }
        DenoiseBackend::Nnnoiseless
    }

    pub fn dfn_loaded(&self) -> bool {
        #[cfg(feature = "dfn")]
        {
            self.dfn.is_some()
        }
        #[cfg(not(feature = "dfn"))]
        false
    }

    pub fn dfn_source(&self) -> DfnModelSource {
        #[cfg(feature = "dfn")]
        if let Some(dfn) = &self.dfn {
            return dfn.source();
        }
        DfnModelSource::None
    }

    pub fn dfn_fallback_reason(&self) -> Option<DfnFallbackReason> {
        #[cfg(feature = "dfn")]
        {
            self.dfn_fallback_reason
        }
        #[cfg(not(feature = "dfn"))]
        None
    }

    pub fn last_lsnr_db(&self) -> Option<f32> {
        #[cfg(feature = "dfn")]
        {
            self.last_lsnr_db
        }
        #[cfg(not(feature = "dfn"))]
        None
    }

    pub fn dfn_consecutive_overruns(&self) -> u32 {
        #[cfg(feature = "dfn")]
        {
            self.dfn_consecutive_overruns
        }
        #[cfg(not(feature = "dfn"))]
        0
    }

    pub fn dfn_avg_us(&self) -> f32 {
        #[cfg(feature = "dfn")]
        {
            self.dfn_avg_us
        }
        #[cfg(not(feature = "dfn"))]
        0.0
    }

    pub fn dfn_max_us(&self) -> u64 {
        #[cfg(feature = "dfn")]
        {
            self.dfn_max_us
        }
        #[cfg(not(feature = "dfn"))]
        0
    }

    pub fn update(&mut self, params: DenoiseParams) {
        self.params = params.sanitized();
        #[cfg(feature = "dfn")]
        {
            if let Some(dfn) = self.dfn.as_mut() {
                dfn.set_runtime_params(
                    self.params.dfn_atten_lim_db,
                    self.params.dfn_post_filter_beta,
                );
            }
            let next_dfn = self.params.high_quality && self.dfn.is_some() && !self.dfn_failed;
            if next_dfn != self.using_dfn {
                self.nn_dry_delay.fill(0.0);
                self.dry_delay.fill(0.0);
                self.dry_delay_pos = 0;
                self.first_frame = true;
                self.last_vad_prob = None;
                self.last_lsnr_db = None;
                self.dfn_consecutive_overruns = 0;
                self.crossfade_pending = true;
            }
            self.using_dfn = next_dfn;
        }
    }

    /// Install a prepared DeepFilterNet3 engine and return the previous one so
    /// the caller can drop it outside the DSP lock.
    #[cfg(feature = "dfn")]
    pub fn install_dfn(
        &mut self,
        mut engine: crate::dfn::DfnEngine,
    ) -> Option<crate::dfn::DfnEngine> {
        engine.set_runtime_params(
            self.params.dfn_atten_lim_db,
            self.params.dfn_post_filter_beta,
        );
        self.dry_delay = vec![0.0; engine.delay_samples()];
        self.dry_delay_pos = 0;
        self.nn_dry_delay.fill(0.0);
        self.last_vad_prob = None;
        self.last_lsnr_db = None;
        let prev = self.dfn.replace(engine);
        self.dfn_failed = false;
        self.dfn_fallback_reason = None;
        self.dfn_consecutive_overruns = 0;
        self.using_dfn = self.params.high_quality;
        self.first_frame = true;
        self.crossfade_pending = true;
        prev
    }

    /// Remove the currently installed DeepFilterNet3 engine and return it so
    /// the caller can drop it outside the DSP lock.
    #[cfg(feature = "dfn")]
    pub fn unload_dfn(&mut self) -> Option<crate::dfn::DfnEngine> {
        let prev = self.dfn.take();
        self.using_dfn = false;
        self.dfn_failed = false;
        self.dfn_fallback_reason = None;
        self.dfn_consecutive_overruns = 0;
        self.last_lsnr_db = None;
        self.last_vad_prob = None;
        self.dry_delay.clear();
        self.dry_delay_pos = 0;
        self.nn_dry_delay.fill(0.0);
        self.first_frame = true;
        self.crossfade_pending = true;
        prev
    }

    /// Clear a previous fallback state and re-arm DeepFilterNet3 using the
    /// already-loaded engine (fast template clone reset). Returns whether an
    /// engine is currently loaded.
    #[cfg(feature = "dfn")]
    pub fn retry_dfn(&mut self) -> bool {
        self.dfn_failed = false;
        self.dfn_fallback_reason = None;
        self.dfn_consecutive_overruns = 0;
        self.last_lsnr_db = None;
        self.last_vad_prob = None;
        self.nn_dry_delay.fill(0.0);
        self.dry_delay.fill(0.0);
        self.dry_delay_pos = 0;
        self.first_frame = true;
        if let Some(dfn) = self.dfn.as_mut() {
            dfn.set_runtime_params(
                self.params.dfn_atten_lim_db,
                self.params.dfn_post_filter_beta,
            );
            dfn.reset();
            self.using_dfn = self.params.high_quality;
            self.crossfade_pending = true;
            true
        } else {
            self.using_dfn = false;
            false
        }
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

    #[cfg(feature = "dfn")]
    fn apply_crossfade(&mut self, buf: &mut [f32; HOP_SAMPLES]) {
        if self.crossfade_pending {
            let prev = self.last_out_sample;
            let len = CROSSFADE_SAMPLES.min(HOP_SAMPLES);
            for (i, sample) in buf[..len].iter_mut().enumerate() {
                let alpha = (i + 1) as f32 / len as f32;
                *sample = prev * (1.0 - alpha) + *sample * alpha;
            }
            self.crossfade_pending = false;
        }
        self.last_out_sample = buf[HOP_SAMPLES - 1];
    }

    fn mix_denoised_with_floor(
        &mut self,
        out: &mut [f32; HOP_SAMPLES],
        dry: &[f32; HOP_SAMPLES],
        denoised: &[f32; HOP_SAMPLES],
        target_floor: f32,
    ) {
        let target_strength = self.params.strength.clamp(0.0, 1.0);
        let target_floor = target_floor.clamp(0.0, 1.0);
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
        let mut finite_in = [0.0f32; HOP_SAMPLES];
        for (i, &s) in buf.iter().enumerate() {
            // Scale normalized f32 into the i16 quantisation expected by RNNoise.
            // Non-finite input is clamped to finite first: nnnoiseless's FFT
            // backend uses `unwrap_unchecked` and aborts on NaN spectra.
            let finite = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            finite_in[i] = finite;
            self.scaled_in[i] = finite * I16_SCALE;
        }
        let vad = self
            .state
            .process_frame(&mut self.scaled_out, &self.scaled_in);
        // `nnnoiseless` overlap-add introduces an exact 480-sample (10 ms)
        // delay, so delay the dry signal by one hop before mixing to prevent
        // 100 Hz comb filtering when strength < 1 or floor_preserve > 0.
        let dry = self.nn_dry_delay;
        self.nn_dry_delay = finite_in;
        // The first output frame has fade-in artifacts; emit the aligned zero
        // dry frame instead of an unaligned input hop.
        if self.first_frame {
            self.first_frame = false;
            self.last_vad_prob = None;
            buf.fill(0.0);
            return Ok(());
        }
        self.last_vad_prob = if vad.is_finite() {
            Some(vad.clamp(0.0, 1.0))
        } else {
            None
        };
        let mut denoised = [0.0f32; HOP_SAMPLES];
        for (i, value) in denoised.iter_mut().enumerate() {
            *value = (self.scaled_out[i] / I16_SCALE).clamp(-1.0, 1.0);
        }
        self.mix_denoised_with_floor(buf, &dry, &denoised, self.params.floor_preserve);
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
        if self.using_dfn && !self.dfn_failed {
            if let Some(dfn) = &self.dfn {
                return dfn.delay_samples();
            }
        }
        // nnnoiseless processes 480-sample (10 ms) frames with internal lookahead.
        HOP_SAMPLES
    }
    fn reset(&mut self) {
        self.state = DenoiseState::new();
        self.nn_dry_delay.fill(0.0);
        self.last_vad_prob = None;
        self.current_strength = self.params.strength.clamp(0.0, 1.0);
        self.current_floor = self.params.floor_preserve.clamp(0.0, 1.0);
        self.first_frame = true;
        #[cfg(feature = "dfn")]
        {
            if let Some(dfn) = self.dfn.as_mut() {
                dfn.reset();
            }
            self.dfn_failed = false;
            self.dfn_fallback_reason = None;
            self.dfn_consecutive_overruns = 0;
            self.dfn_sample_count = 0;
            self.dfn_total_us = 0;
            self.dfn_avg_us = 0.0;
            self.dfn_max_us = 0;
            self.last_lsnr_db = None;
            self.dry_delay.fill(0.0);
            self.dry_delay_pos = 0;
            self.last_out_sample = 0.0;
            self.crossfade_pending = false;
            self.using_dfn = self.params.high_quality && self.dfn.is_some();
        }
    }
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        _aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError> {
        #[cfg(feature = "dfn")]
        if self.using_dfn && !self.dfn_failed {
            if let Some(dfn) = self.dfn.as_mut() {
                let mut enhanced = [0.0f32; HOP_SAMPLES];
                let start = std::time::Instant::now();
                let result = dfn.process_hop(buf, &mut enhanced);
                let us = start.elapsed().as_micros().min(u64::MAX as u128) as u64;
                self.dfn_sample_count = self.dfn_sample_count.saturating_add(1);
                self.dfn_total_us = self.dfn_total_us.saturating_add(us);
                self.dfn_avg_us = self.dfn_total_us as f32 / self.dfn_sample_count as f32;
                self.dfn_max_us = self.dfn_max_us.max(us);
                match result {
                    Ok(lsnr) => {
                        let attenuates = dfn.attenuates();
                        let mut dry = [0.0f32; HOP_SAMPLES];
                        self.delayed_dry(buf, &mut dry);
                        // In DFN mode attenuation limiting is applied inside the
                        // frequency domain (`dfn_atten_lim_db`), so skip outer
                        // `floor_preserve` to avoid double-mixing noisy dry audio.
                        self.mix_denoised_with_floor(buf, &dry, &enhanced, 0.0);
                        self.last_lsnr_db = lsnr.is_finite().then_some(lsnr);
                        self.last_vad_prob = if attenuates && lsnr.is_finite() {
                            Some(
                                ((lsnr - LSNR_VAD_MIN_DB) / (LSNR_VAD_MAX_DB - LSNR_VAD_MIN_DB))
                                    .clamp(0.0, 1.0),
                            )
                        } else {
                            None
                        };
                        self.apply_crossfade(buf);
                        if us <= self.dfn_budget_us {
                            self.dfn_consecutive_overruns = 0;
                        } else {
                            self.dfn_consecutive_overruns =
                                self.dfn_consecutive_overruns.saturating_add(1);
                            if self.dfn_consecutive_overruns >= DFN_BUDGET_OVERRUN_LIMIT {
                                // Emit this hop cleanly, then switch to nnnoiseless
                                // on the next hop with a crossfade.
                                self.dfn_failed = true;
                                self.dfn_fallback_reason =
                                    Some(DfnFallbackReason::BudgetExceeded(us));
                                self.using_dfn = false;
                                self.nn_dry_delay.fill(0.0);
                                self.first_frame = true;
                                self.last_lsnr_db = None;
                                self.crossfade_pending = true;
                            }
                        }
                        return Ok(());
                    }
                    Err(msg) => {
                        self.dfn_failed = true;
                        self.dfn_fallback_reason = Some(if msg.contains("non-finite") {
                            DfnFallbackReason::NonFinite
                        } else {
                            DfnFallbackReason::InferenceError
                        });
                        self.using_dfn = false;
                        self.nn_dry_delay.fill(0.0);
                        self.first_frame = true;
                        self.last_vad_prob = None;
                        self.last_lsnr_db = None;
                        self.crossfade_pending = true;
                    }
                }
            } else {
                self.using_dfn = false;
                self.nn_dry_delay.fill(0.0);
                self.first_frame = true;
                self.last_vad_prob = None;
                self.last_lsnr_db = None;
                self.crossfade_pending = true;
            }
        }
        let res = self.process_nnnoiseless(buf);
        #[cfg(feature = "dfn")]
        if res.is_ok() {
            self.apply_crossfade(buf);
        }
        res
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
            ..Default::default()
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
            ..Default::default()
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
                    ..Default::default()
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

    #[test]
    fn nnnoiseless_aligns_dry_with_wet_delay() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.0,
            floor_preserve: 0.0,
            high_quality: false,
            ..Default::default()
        });
        let inputs: [[f32; HOP_SAMPLES]; 5] = std::array::from_fn(|hop| {
            std::array::from_fn(|i| {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                let amp = 0.1 + 0.12 * hop as f32;
                amp * (2.0 * std::f32::consts::PI * 317.0 * t).sin()
            })
        });
        let mut first = inputs[0];
        stage.process(&mut first, None).unwrap();
        assert!(
            first.iter().all(|s| s.abs() < 1e-6),
            "first hop must be silent while dry delay primes"
        );
        for hop in 1..inputs.len() {
            let mut out = inputs[hop];
            stage.process(&mut out, None).unwrap();
            for (i, (&got, &want)) in out.iter().zip(inputs[hop - 1].iter()).enumerate() {
                assert!(
                    (got - want).abs() < 1e-6,
                    "hop {hop} sample {i} mismatch: got={got} want={want}"
                );
            }
        }
    }

    #[test]
    fn nnnoiseless_mixed_strength_has_no_10ms_comb_notches() {
        let measure_gain_db = |freq_hz: f32| -> f32 {
            let mut stage = DenoiseStage::new(DenoiseParams {
                enabled: true,
                strength: 0.5,
                floor_preserve: 0.0,
                high_quality: false,
                ..Default::default()
            });
            let mut in_e = 0.0f64;
            let mut out_e = 0.0f64;
            for hop in 0..80 {
                let mut buf = [0.0f32; HOP_SAMPLES];
                for (i, s) in buf.iter_mut().enumerate() {
                    let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                    *s = 0.25 * (2.0 * std::f32::consts::PI * freq_hz * t).sin();
                }
                let input = buf;
                stage.process(&mut buf, None).unwrap();
                if hop >= 40 {
                    for i in 0..HOP_SAMPLES {
                        in_e += (input[i] as f64).powi(2);
                        out_e += (buf[i] as f64).powi(2);
                    }
                }
            }
            10.0 * (out_e / in_e.max(1e-30)).log10() as f32
        };
        let mut peaks = Vec::new();
        let mut notches = Vec::new();
        for k in 2..=10 {
            peaks.push(measure_gain_db(k as f32 * 100.0));
            notches.push(measure_gain_db(k as f32 * 100.0 + 50.0));
        }
        let avg_peak = peaks.iter().sum::<f32>() / peaks.len() as f32;
        let avg_notch = notches.iter().sum::<f32>() / notches.len() as f32;
        assert!(
            (avg_peak - avg_notch).abs() < 1.0,
            "10 ms comb ripple detected: peaks={avg_peak:.2} dB notches={avg_notch:.2} dB"
        );
    }

    #[test]
    fn nnnoiseless_exposes_vad_probability() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: false,
            ..Default::default()
        });
        assert_eq!(stage.last_vad_prob(), None);
        let mut seen_some = false;
        for hop in 0..30 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                *s = 0.25 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * 360.0 * t).sin()
                    + 0.08 * (2.0 * std::f32::consts::PI * 540.0 * t).sin();
            }
            stage.process(&mut buf, None).unwrap();
            if hop == 0 {
                assert_eq!(stage.last_vad_prob(), None);
            } else if let Some(prob) = stage.last_vad_prob() {
                assert!((0.0..=1.0).contains(&prob), "invalid vad prob: {prob}");
                seen_some = true;
            }
        }
        assert!(seen_some, "nnnoiseless should expose VAD probability");
        stage.reset();
        assert_eq!(stage.last_vad_prob(), None);
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn installing_dfn_engine_reports_delay_and_stays_finite() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 0.85,
            floor_preserve: 0.05,
            high_quality: true,
            ..Default::default()
        });
        assert_eq!(stage.latency_samples(), HOP_SAMPLES);
        let engine = crate::dfn::DfnEngine::load_for_tests().expect("test DeepFilterNet3 model");
        let delay = engine.delay_samples();
        assert_eq!(delay, 1440, "DeepFilterNet3 has 30 ms latency at 48 kHz");
        assert!(stage.install_dfn(engine).is_none());
        assert_eq!(stage.latency_samples(), delay);
        assert_eq!(stage.active_backend(), DenoiseBackend::DeepFilterNet3);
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
            ..Default::default()
        });
        let engine = crate::dfn::DfnEngine::load_for_tests().expect("test DeepFilterNet3 model");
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

    #[cfg(feature = "dfn")]
    #[test]
    fn dfn_single_budget_overrun_does_not_fallback_but_sustained_does() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: true,
            ..Default::default()
        });
        let engine = crate::dfn::DfnEngine::load_for_tests().expect("test DeepFilterNet3 model");
        stage.install_dfn(engine);
        stage.dfn_budget_us = 0;

        let mut buf = [0.1f32; HOP_SAMPLES];
        for hop in 1..DFN_BUDGET_OVERRUN_LIMIT {
            stage.process(&mut buf, None).unwrap();
            assert_eq!(
                stage.active_backend(),
                DenoiseBackend::DeepFilterNet3,
                "fell back early on hop {hop}"
            );
            assert_eq!(stage.dfn_consecutive_overruns(), hop);
        }
        stage.process(&mut buf, None).unwrap();
        assert_eq!(stage.active_backend(), DenoiseBackend::Nnnoiseless);
        assert!(matches!(
            stage.dfn_fallback_reason(),
            Some(DfnFallbackReason::BudgetExceeded(_))
        ));

        assert!(stage.retry_dfn());
        assert_eq!(stage.active_backend(), DenoiseBackend::DeepFilterNet3);
        assert_eq!(stage.dfn_fallback_reason(), None);
        assert_eq!(stage.dfn_consecutive_overruns(), 0);
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn dfn_exposes_lsnr_and_maps_to_vad_prob() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: true,
            ..Default::default()
        });
        let engine = crate::dfn::DfnEngine::load_for_tests().expect("test DeepFilterNet3 model");
        stage.install_dfn(engine);

        let mut buf = [0.0f32; HOP_SAMPLES];
        for _ in 0..10 {
            buf.fill(0.0);
            stage.process(&mut buf, None).unwrap();
        }
        let silence_lsnr = stage.last_lsnr_db().expect("dfn silence lsnr");
        let silence_vad = stage.last_vad_prob().expect("mapped silence vad");
        assert!(
            silence_vad <= 0.1,
            "expected low vad on silence, got {silence_vad}"
        );

        let mut max_speech_vad = 0.0f32;
        for hop in 0..20 {
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                *s = 0.25 * (2.0 * std::f32::consts::PI * 200.0 * t).sin()
                    + 0.15 * (2.0 * std::f32::consts::PI * 400.0 * t).sin()
                    + 0.08 * (2.0 * std::f32::consts::PI * 600.0 * t).sin();
            }
            stage.process(&mut buf, None).unwrap();
            if let Some(v) = stage.last_vad_prob() {
                max_speech_vad = max_speech_vad.max(v);
            }
        }
        let speech_lsnr = stage.last_lsnr_db().expect("dfn speech lsnr");
        assert!(
            speech_lsnr > silence_lsnr || max_speech_vad > silence_vad,
            "speech should raise lsnr/vad: sil=({silence_lsnr:.2}, {silence_vad:.2}) sp=({speech_lsnr:.2}, {max_speech_vad:.2})"
        );
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn switching_between_nnnoiseless_and_dfn_crossfades_without_click() {
        let mut stage = DenoiseStage::new(DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: false,
            ..Default::default()
        });
        let engine = crate::dfn::DfnEngine::load_for_tests().expect("test DeepFilterNet3 model");
        let make_hop = |hop: usize| -> [f32; HOP_SAMPLES] {
            std::array::from_fn(|i| {
                let t = (hop * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
                0.2 * (2.0 * std::f32::consts::PI * 200.0 * t).sin()
            })
        };
        let mut max_jump = 0.0f32;
        let mut prev_tail = 0.0f32;
        let mut engine_opt = Some(engine);
        for hop in 0..30 {
            if hop == 10 {
                stage.update(DenoiseParams {
                    enabled: true,
                    strength: 1.0,
                    floor_preserve: 0.0,
                    high_quality: true,
                    ..Default::default()
                });
                let _ = stage.install_dfn(engine_opt.take().unwrap());
            } else if hop == 20 {
                stage.update(DenoiseParams {
                    enabled: true,
                    strength: 1.0,
                    floor_preserve: 0.0,
                    high_quality: false,
                    ..Default::default()
                });
            }
            let mut buf = make_hop(hop);
            stage.process(&mut buf, None).unwrap();
            if hop > 0 {
                max_jump = max_jump.max((buf[0] - prev_tail).abs());
            }
            max_jump = max_jump.max(
                buf.windows(2)
                    .map(|w| (w[1] - w[0]).abs())
                    .fold(0.0, f32::max),
            );
            prev_tail = buf[HOP_SAMPLES - 1];
        }
        assert!(
            max_jump < 0.08,
            "click detected during backend switch: max jump {max_jump}"
        );
    }
}
