//! 31-band ISO 1/3-octave graphic equalizer (20 Hz–20 kHz, ±24 dB) with
//! low-cut / high-cut filters.
//!
//! Biquad coefficients are computed off the realtime thread (in
//! `AtomicHotParams::store`) and passed in as [`Eq31Runtime`]. The stage only
//! glides its current coefficients toward the new target over a few hops and
//! runs the active filters, so parameter changes are click-free and never do
//! trigonometry on the audio thread.

use crate::frame::HOP_SAMPLES;
use crate::params::{Eq31Params, EQ31_BANDS, EQ31_FREQS, EQ31_GAIN_MAX_DB, EQ31_GAIN_MIN_DB};
use crate::stage::{Stage, StageError, StageKind};
use crate::stages::biquad::{self, BiquadCoeffs, BiquadState};

/// Number of biquads: low-cut + 31 peaking bands + high-cut.
pub const EQ31_TOTAL: usize = EQ31_BANDS + 2;
/// ISO 1/3-octave peaking Q (`sqrt(2^(1/3)) / (2^(1/3) - 1)`).
pub const EQ31_Q: f32 = 4.3185;
/// Per-hop coefficient smoothing factor.
const SMOOTH_ALPHA: f32 = 0.25;
const SNAP_EPS: f32 = 1e-5;

/// Precomputed coefficient set for the 31-band EQ. Built on the control
/// thread and copied to the audio thread through the hot-parameter slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eq31Runtime {
    pub coeffs: [BiquadCoeffs; EQ31_TOTAL],
}

impl Default for Eq31Runtime {
    fn default() -> Self {
        Self {
            coeffs: [BiquadCoeffs::IDENTITY; EQ31_TOTAL],
        }
    }
}

/// Compute all biquad coefficients for an [`Eq31Params`] configuration.
/// Disabled cuts and zero-gain bands become identity biquads.
pub fn compute_coefficients(params: &Eq31Params) -> Eq31Runtime {
    let mut coeffs = [BiquadCoeffs::IDENTITY; EQ31_TOTAL];
    if params.low_cut_enabled {
        coeffs[0] = biquad::highpass(params.low_cut_hz);
    }
    for (i, &freq) in EQ31_FREQS.iter().enumerate() {
        let gain = params.gains_db[i].clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB);
        if gain.is_finite() && gain.abs() > 1e-6 {
            coeffs[1 + i] = biquad::peaking(freq, EQ31_Q, gain);
        }
    }
    if params.high_cut_enabled {
        coeffs[EQ31_TOTAL - 1] = biquad::lowpass(params.high_cut_hz);
    }
    Eq31Runtime { coeffs }
}

pub struct Eq31Stage {
    current: [BiquadCoeffs; EQ31_TOTAL],
    target: [BiquadCoeffs; EQ31_TOTAL],
    states: [BiquadState; EQ31_TOTAL],
    active: [bool; EQ31_TOTAL],
    smoothing: bool,
}

impl Eq31Stage {
    pub fn new(runtime: &Eq31Runtime) -> Self {
        let mut active = [false; EQ31_TOTAL];
        for (i, coeffs) in runtime.coeffs.iter().enumerate() {
            active[i] = !coeffs.is_identity();
        }
        Self {
            current: runtime.coeffs,
            target: runtime.coeffs,
            states: [BiquadState::default(); EQ31_TOTAL],
            active,
            smoothing: false,
        }
    }

    pub fn update(&mut self, runtime: &Eq31Runtime) {
        if runtime.coeffs != self.target {
            self.target = runtime.coeffs;
            self.smoothing = true;
        }
    }

    fn step_smoothing(&mut self) {
        let done = biquad::smooth_toward(&mut self.current, &self.target, SMOOTH_ALPHA, SNAP_EPS);
        for (active, coeffs) in self.active.iter_mut().zip(self.current.iter()) {
            *active = !coeffs.is_identity();
        }
        self.smoothing = !done;
    }
}

impl Stage for Eq31Stage {
    fn kind(&self) -> StageKind {
        StageKind::Eq31
    }
    fn name(&self) -> &'static str {
        "eq31"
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
        for i in 0..EQ31_TOTAL {
            if !self.active[i] {
                continue;
            }
            let coeffs = self.current[i];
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

    fn band_index(freq_hz: f32) -> usize {
        EQ31_FREQS
            .iter()
            .position(|f| (*f - freq_hz).abs() < 0.01)
            .expect("band frequency")
    }

    fn flat() -> Eq31Params {
        Eq31Params {
            enabled: true,
            ..Eq31Params::default()
        }
    }

    fn measured_gain_db(params: Eq31Params, freq_hz: f32) -> f32 {
        let runtime = compute_coefficients(&params);
        let mut stage = Eq31Stage::new(&runtime);
        let amp = 0.05f32;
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
    fn flat_curve_is_bit_exact_passthrough() {
        let runtime = compute_coefficients(&flat());
        let mut stage = Eq31Stage::new(&runtime);
        let mut buf = [0.0f32; HOP_SAMPLES];
        for (i, s) in buf.iter_mut().enumerate() {
            *s = 0.25 * (2.0 * PI * 440.0 * i as f32 / SAMPLE_RATE as f32).sin();
        }
        let input = buf;
        stage.process(&mut buf, None).unwrap();
        assert_eq!(buf, input, "flat 31-band EQ must be a passthrough");
    }

    #[test]
    fn single_band_gain_matches_at_center_frequency() {
        let mut boost = flat();
        boost.gains_db[band_index(1_000.0)] = 6.0;
        let gain = measured_gain_db(boost, 1_000.0);
        assert!((gain - 6.0).abs() < 0.5, "1 kHz boost gain {gain:.2} dB");

        let mut cut = flat();
        cut.gains_db[band_index(1_000.0)] = -12.0;
        let gain = measured_gain_db(cut, 1_000.0);
        assert!((gain + 12.0).abs() < 0.5, "1 kHz cut gain {gain:.2} dB");
    }

    #[test]
    fn multiple_bands_respond_independently() {
        let mut params = flat();
        params.gains_db[band_index(100.0)] = 6.0;
        params.gains_db[band_index(1_000.0)] = -6.0;
        params.gains_db[band_index(10_000.0)] = 6.0;
        for (freq, expected) in [(100.0, 6.0), (1_000.0, -6.0), (10_000.0, 6.0)] {
            let gain = measured_gain_db(params, freq);
            assert!(
                (gain - expected).abs() < 0.5,
                "{freq} Hz gain {gain:.2} dB expected {expected} dB"
            );
        }
    }

    #[test]
    fn low_cut_and_high_cut_attenuate_outside_the_passband() {
        let mut low_cut = flat();
        low_cut.low_cut_enabled = true;
        low_cut.low_cut_hz = 200.0;
        let stop = measured_gain_db(low_cut, 50.0);
        assert!(stop < -18.0, "low cut attenuation only {stop:.2} dB");
        let pass = measured_gain_db(low_cut, 1_000.0);
        assert!(pass.abs() < 0.5, "low cut passband changed {pass:.2} dB");

        let mut high_cut = flat();
        high_cut.high_cut_enabled = true;
        high_cut.high_cut_hz = 2_000.0;
        let stop = measured_gain_db(high_cut, 8_000.0);
        assert!(stop < -18.0, "high cut attenuation only {stop:.2} dB");
        let pass = measured_gain_db(high_cut, 1_000.0);
        assert!(pass.abs() < 0.5, "high cut passband changed {pass:.2} dB");
    }

    #[test]
    fn hot_parameter_change_does_not_click() {
        let mut stage = Eq31Stage::new(&compute_coefficients(&flat()));
        let mut max_jump = 0.0f32;
        for hop in 0..80 {
            let mut buf = [0.0f32; HOP_SAMPLES];
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (hop * HOP_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
                *s = 0.02 * (2.0 * PI * 1_000.0 * t).sin();
            }
            if hop == 20 {
                let mut params = flat();
                params.gains_db[band_index(1_000.0)] = 24.0;
                params.gains_db[band_index(2_000.0)] = -24.0;
                stage.update(&compute_coefficients(&params));
            }
            stage.process(&mut buf, None).unwrap();
            for pair in buf.windows(2) {
                max_jump = max_jump.max((pair[1] - pair[0]).abs());
            }
        }
        // 0.02 sine at 1 kHz has a natural slope of ~0.0026; after +24 dB the
        // steady-state slope is ~0.042. An abrupt coefficient swap would jump
        // to ~0.3 at the update hop.
        assert!(max_jump < 0.06, "click detected: max delta {max_jump}");
    }

    #[test]
    fn extreme_bands_at_max_gain_and_cut_match_response() {
        let mut boost = flat();
        boost.gains_db[band_index(50.0)] = 24.0;
        let gain = measured_gain_db(boost, 50.0);
        assert!((gain - 24.0).abs() < 0.5, "50 Hz +24 dB gain {gain:.2} dB");

        let mut cut = flat();
        cut.gains_db[band_index(12_500.0)] = -24.0;
        let gain = measured_gain_db(cut, 12_500.0);
        assert!(
            (gain + 24.0).abs() < 0.5,
            "12.5 kHz -24 dB gain {gain:.2} dB"
        );
    }

    #[test]
    fn coefficients_cover_all_bands_and_cuts() {
        let mut params = flat();
        params.gains_db[0] = 6.0;
        params.gains_db[EQ31_BANDS - 1] = -6.0;
        params.low_cut_enabled = true;
        params.high_cut_enabled = true;
        let runtime = compute_coefficients(&params);
        assert!(!runtime.coeffs[0].is_identity());
        assert!(!runtime.coeffs[1].is_identity());
        assert!(!runtime.coeffs[EQ31_BANDS].is_identity());
        assert!(!runtime.coeffs[EQ31_TOTAL - 1].is_identity());
        assert!(runtime.coeffs[2].is_identity());
        assert!(runtime.coeffs.iter().all(BiquadCoeffs::is_finite));
    }
}
