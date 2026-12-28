//! Polarity inversion (-1x) with a one-hop fade so enabling it does not click.
//!
//! The stage only runs while enabled; on its first hop the gain ramps from
//! +1 to -1 over 10 ms instead of flipping the sign instantaneously.

use crate::frame::HOP_SAMPLES;
use crate::params::PolarityParams;
use crate::stage::{Stage, StageError, StageKind};

pub struct PolarityStage {
    gain: f32,
}

impl PolarityStage {
    pub fn new(_params: PolarityParams) -> Self {
        Self { gain: 1.0 }
    }

    pub fn update(&mut self, params: PolarityParams) {
        if !params.enabled {
            // Re-enabling must fade in again from +1 instead of flipping the
            // sign instantaneously.
            self.gain = 1.0;
        }
    }
}

impl Stage for PolarityStage {
    fn kind(&self) -> StageKind {
        StageKind::Polarity
    }
    fn name(&self) -> &'static str {
        "polarity"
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
        let prev = self.gain;
        let target = -1.0f32;
        let step = (target - prev) / HOP_SAMPLES as f32;
        let mut gain = prev;
        for s in buf.iter_mut() {
            *s = if s.is_finite() { *s * gain } else { 0.0 };
            gain += step;
        }
        self.gain = target;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn sine(hop_idx: usize, freq: f32, amp: f32) -> [f32; HOP_SAMPLES] {
        let mut buf = [0.0f32; HOP_SAMPLES];
        for (i, s) in buf.iter_mut().enumerate() {
            let t = (hop_idx * HOP_SAMPLES + i) as f32 / crate::frame::SAMPLE_RATE as f32;
            *s = amp * (2.0 * PI * freq * t).sin();
        }
        buf
    }

    #[test]
    fn inverts_signal_after_the_first_hop() {
        let mut stage = PolarityStage::new(PolarityParams { enabled: true });
        let mut first = sine(0, 1_000.0, 0.3);
        let original = first;
        stage.process(&mut first, None).unwrap();
        // First hop fades from +1 to -1 and never jumps.
        let max_jump = first
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_jump < 0.08, "fade click: {max_jump}");
        assert!(
            (first[HOP_SAMPLES - 1] + original[HOP_SAMPLES - 1]).abs() < 0.01,
            "last sample not inverted"
        );
        let mut second = sine(1, 1_000.0, 0.3);
        let original = second;
        stage.process(&mut second, None).unwrap();
        for i in 0..HOP_SAMPLES {
            assert!(
                (second[i] + original[i]).abs() < 1e-6,
                "sample {i} not inverted"
            );
        }
    }

    #[test]
    fn reset_restores_fade_in() {
        let mut stage = PolarityStage::new(PolarityParams { enabled: true });
        let mut buf = sine(0, 1_000.0, 0.3);
        stage.process(&mut buf, None).unwrap();
        assert_eq!(stage.gain, -1.0);
        stage.reset();
        assert_eq!(stage.gain, 1.0);
    }

    #[test]
    fn re_enabling_after_disable_fades_in_again() {
        let mut stage = PolarityStage::new(PolarityParams { enabled: true });
        let mut buf = sine(0, 1_000.0, 0.3);
        stage.process(&mut buf, None).unwrap();
        assert_eq!(stage.gain, -1.0);

        stage.update(PolarityParams { enabled: false });
        assert_eq!(stage.gain, 1.0);
        stage.update(PolarityParams { enabled: true });

        let mut first = sine(1, 1_000.0, 0.3);
        stage.process(&mut first, None).unwrap();
        let max_jump = first
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(max_jump < 0.08, "re-enable fade click: {max_jump}");
        assert!((first[HOP_SAMPLES - 1] + sine(1, 1_000.0, 0.3)[HOP_SAMPLES - 1]).abs() < 0.01);
    }
}
