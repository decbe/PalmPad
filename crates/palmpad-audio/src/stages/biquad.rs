//! Shared RBJ-cookbook biquad coefficients and direct-form-I state.
//!
//! Formulas follow the public RBJ Audio EQ Cookbook. All coefficients are
//! normalised by `a0` so the difference equation is
//! `y = b0*x + b1*x1 + b2*x2 - a1*y1 - a2*y2`.

use crate::frame::SAMPLE_RATE;

/// Normalised biquad coefficients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoeffs {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl BiquadCoeffs {
    /// Pass-through filter (`y = x`).
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    pub fn is_finite(&self) -> bool {
        self.b0.is_finite()
            && self.b1.is_finite()
            && self.b2.is_finite()
            && self.a1.is_finite()
            && self.a2.is_finite()
    }

    /// Linear interpolation used to glide between coefficient sets.
    pub fn lerp(self, target: Self, alpha: f32) -> Self {
        Self {
            b0: self.b0 + alpha * (target.b0 - self.b0),
            b1: self.b1 + alpha * (target.b1 - self.b1),
            b2: self.b2 + alpha * (target.b2 - self.b2),
            a1: self.a1 + alpha * (target.a1 - self.a1),
            a2: self.a2 + alpha * (target.a2 - self.a2),
        }
    }

    /// Largest absolute coefficient difference to `other`.
    pub fn max_diff(self, other: Self) -> f32 {
        (self.b0 - other.b0)
            .abs()
            .max((self.b1 - other.b1).abs())
            .max((self.b2 - other.b2).abs())
            .max((self.a1 - other.a1).abs())
            .max((self.a2 - other.a2).abs())
    }
}

/// Direct-form-I biquad state.
#[derive(Debug, Clone, Copy, Default)]
pub struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl BiquadState {
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, c: &BiquadCoeffs, x0: f32) -> f32 {
        let y0 = c.b0 * x0 + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x0;
        self.y2 = self.y1;
        self.y1 = y0;
        y0
    }
}

/// Clamp a filter frequency into a safe range below Nyquist.
fn clamp_freq(freq_hz: f32) -> f32 {
    if !freq_hz.is_finite() {
        return 1_000.0;
    }
    freq_hz.clamp(10.0, SAMPLE_RATE as f32 * 0.49)
}

/// 2nd-order Butterworth high-pass (Q = 1/sqrt(2)).
pub fn highpass(cutoff_hz: f32) -> BiquadCoeffs {
    let w0 = 2.0 * std::f32::consts::PI * clamp_freq(cutoff_hz) / SAMPLE_RATE as f32;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / std::f32::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    BiquadCoeffs {
        b0: ((1.0 + cos) / 2.0) / a0,
        b1: -(1.0 + cos) / a0,
        b2: ((1.0 + cos) / 2.0) / a0,
        a1: (-2.0 * cos) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

/// 2nd-order Butterworth low-pass (Q = 1/sqrt(2)).
pub fn lowpass(cutoff_hz: f32) -> BiquadCoeffs {
    let w0 = 2.0 * std::f32::consts::PI * clamp_freq(cutoff_hz) / SAMPLE_RATE as f32;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / std::f32::consts::SQRT_2;
    let a0 = 1.0 + alpha;
    BiquadCoeffs {
        b0: ((1.0 - cos) / 2.0) / a0,
        b1: (1.0 - cos) / a0,
        b2: ((1.0 - cos) / 2.0) / a0,
        a1: (-2.0 * cos) / a0,
        a2: (1.0 - alpha) / a0,
    }
}

/// Peaking EQ (RBJ cookbook). `gain_db` of 0 returns identity coefficients.
pub fn peaking(freq_hz: f32, q: f32, gain_db: f32) -> BiquadCoeffs {
    if !gain_db.is_finite() || gain_db.abs() < 1e-6 {
        return BiquadCoeffs::IDENTITY;
    }
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f32::consts::PI * clamp_freq(freq_hz) / SAMPLE_RATE as f32;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / (2.0 * q.max(0.1));
    let a0 = 1.0 + alpha / a;
    BiquadCoeffs {
        b0: (1.0 + alpha * a) / a0,
        b1: (-2.0 * cos) / a0,
        b2: (1.0 - alpha * a) / a0,
        a1: (-2.0 * cos) / a0,
        a2: (1.0 - alpha / a) / a0,
    }
}

/// Low-shelf EQ (RBJ cookbook, shelf slope S = 1). `gain_db` of 0 is identity.
pub fn low_shelf(freq_hz: f32, gain_db: f32) -> BiquadCoeffs {
    if !gain_db.is_finite() || gain_db.abs() < 1e-6 {
        return BiquadCoeffs::IDENTITY;
    }
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f32::consts::PI * clamp_freq(freq_hz) / SAMPLE_RATE as f32;
    let (sin, cos) = w0.sin_cos();
    // S = 1 => (A + 1/A) * (1/S - 1) + 2 = 2.
    let alpha = sin / 2.0 * std::f32::consts::SQRT_2;
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
    let a0 = (a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha;
    BiquadCoeffs {
        b0: a * ((a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha) / a0,
        b1: 2.0 * a * ((a - 1.0) - (a + 1.0) * cos) / a0,
        b2: a * ((a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha) / a0,
        a1: -2.0 * ((a - 1.0) + (a + 1.0) * cos) / a0,
        a2: ((a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha) / a0,
    }
}

/// High-shelf EQ (RBJ cookbook, shelf slope S = 1). `gain_db` of 0 is identity.
pub fn high_shelf(freq_hz: f32, gain_db: f32) -> BiquadCoeffs {
    if !gain_db.is_finite() || gain_db.abs() < 1e-6 {
        return BiquadCoeffs::IDENTITY;
    }
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * std::f32::consts::PI * clamp_freq(freq_hz) / SAMPLE_RATE as f32;
    let (sin, cos) = w0.sin_cos();
    let alpha = sin / 2.0 * std::f32::consts::SQRT_2;
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
    let a0 = (a + 1.0) - (a - 1.0) * cos + two_sqrt_a_alpha;
    BiquadCoeffs {
        b0: a * ((a + 1.0) + (a - 1.0) * cos + two_sqrt_a_alpha) / a0,
        b1: -2.0 * a * ((a - 1.0) + (a + 1.0) * cos) / a0,
        b2: a * ((a + 1.0) + (a - 1.0) * cos - two_sqrt_a_alpha) / a0,
        a1: 2.0 * ((a - 1.0) - (a + 1.0) * cos) / a0,
        a2: ((a + 1.0) - (a - 1.0) * cos - two_sqrt_a_alpha) / a0,
    }
}

/// Linear gain from decibels.
#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

/// Decibels from a linear magnitude.
#[inline]
pub fn linear_to_db(value: f32) -> f32 {
    20.0 * value.max(1e-12).log10()
}

/// Glide every coefficient set in `current` toward `target` by `alpha`.
/// Returns `true` once all sets have reached their target (within `eps`).
pub fn smooth_toward(
    current: &mut [BiquadCoeffs],
    target: &[BiquadCoeffs],
    alpha: f32,
    eps: f32,
) -> bool {
    let mut done = true;
    for (cur, tgt) in current.iter_mut().zip(target.iter()) {
        if *cur != *tgt {
            let next = cur.lerp(*tgt, alpha);
            if next.max_diff(*tgt) < eps {
                *cur = *tgt;
            } else {
                *cur = next;
                done = false;
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response_db(c: BiquadCoeffs, freq_hz: f32) -> f32 {
        // Evaluate H(e^{jw}) for a unit-amplitude tone at freq_hz.
        let w = 2.0 * std::f32::consts::PI * freq_hz / SAMPLE_RATE as f32;
        let (sin1, cos1) = w.sin_cos();
        let (sin2, cos2) = (2.0 * w).sin_cos();
        let num_re = c.b0 + c.b1 * cos1 + c.b2 * cos2;
        let num_im = -(c.b1 * sin1 + c.b2 * sin2);
        let den_re = 1.0 + c.a1 * cos1 + c.a2 * cos2;
        let den_im = -(c.a1 * sin1 + c.a2 * sin2);
        let num = (num_re * num_re + num_im * num_im).sqrt();
        let den = (den_re * den_re + den_im * den_im).sqrt();
        linear_to_db(num / den.max(1e-12))
    }

    #[test]
    fn peaking_is_exact_at_center() {
        let c = peaking(1_000.0, 4.318, 6.0);
        assert!((response_db(c, 1_000.0) - 6.0).abs() < 0.05);
        assert!(response_db(c, 250.0).abs() < 0.2);
        assert!(peaking(1_000.0, 4.318, 0.0).is_identity());
    }

    #[test]
    fn shelves_reach_full_gain_away_from_corner() {
        let low = low_shelf(100.0, 6.0);
        assert!((response_db(low, 20.0) - 6.0).abs() < 0.2);
        let high = high_shelf(10_000.0, 6.0);
        assert!((response_db(high, 20_000.0) - 6.0).abs() < 0.2);
    }

    #[test]
    fn highpass_and_lowpass_roll_off() {
        assert!(response_db(highpass(200.0), 50.0) < -20.0);
        assert!(response_db(highpass(200.0), 2_000.0).abs() < 0.2);
        assert!(response_db(lowpass(2_000.0), 8_000.0) < -20.0);
        assert!(response_db(lowpass(2_000.0), 200.0).abs() < 0.2);
    }
}
