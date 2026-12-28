//! Meter snapshots and off-hot-path 4800-point FFT spectrum analysis.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::ring::{hop_pair, HopConsumer, HopProducer};

pub const FFT_LEN: usize = 4800; // 100 ms at 48 kHz
pub const SPECTRUM_BINS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioMeterSnapshot {
    pub enabled: bool,
    pub denoise_active: bool,
    pub latency_ms: f32,
    pub input_rms: f32,
    pub input_peak: f32,
    pub output_rms: f32,
    pub output_peak: f32,
    pub cpu_load_pct: f32,
    pub spectrum_pre: Vec<f32>,
    pub spectrum_post: Vec<f32>,
}

impl Default for AudioMeterSnapshot {
    fn default() -> Self {
        Self {
            enabled: false,
            denoise_active: false,
            latency_ms: 0.0,
            input_rms: 0.0,
            input_peak: 0.0,
            output_rms: 0.0,
            output_peak: 0.0,
            cpu_load_pct: 0.0,
            spectrum_pre: vec![0.0; SPECTRUM_BINS],
            spectrum_post: vec![0.0; SPECTRUM_BINS],
        }
    }
}

/// Atomic accumulator for RMS / peak updated on the audio thread.
#[derive(Debug, Default)]
pub struct LevelAccumulator {
    sum_sq: AtomicU32, // f32 bits
    peak: AtomicU32,   // f32 bits
    samples: AtomicU64,
}

impl LevelAccumulator {
    pub fn push_hop(&self, hop: &[f32; HOP_SAMPLES]) {
        let mut sum = 0.0f32;
        let mut peak = 0.0f32;
        for &s in hop {
            let a = s.abs();
            sum += s * s;
            if a > peak {
                peak = a;
            }
        }
        fetch_add_f32(&self.sum_sq, sum);
        let prev = f32::from_bits(self.peak.load(Ordering::Relaxed));
        if peak > prev {
            self.peak.store(peak.to_bits(), Ordering::Relaxed);
        }
        self.samples
            .fetch_add(HOP_SAMPLES as u64, Ordering::Relaxed);
    }

    pub fn take(&self) -> (f32, f32) {
        let sq = f32::from_bits(self.sum_sq.swap(0, Ordering::Relaxed));
        let peak = f32::from_bits(self.peak.swap(0, Ordering::Relaxed));
        let n = self.samples.swap(0, Ordering::Relaxed);
        if n == 0 {
            return (0.0, 0.0);
        }
        ((sq / n as f32).sqrt().min(1.0), peak.min(1.0))
    }

    pub fn reset(&self) {
        self.sum_sq.store(0, Ordering::Relaxed);
        self.peak.store(0, Ordering::Relaxed);
        self.samples.store(0, Ordering::Relaxed);
    }
}

fn fetch_add_f32(slot: &AtomicU32, delta: f32) {
    let mut cur = slot.load(Ordering::Relaxed);
    loop {
        let next = (f32::from_bits(cur) + delta).to_bits();
        match slot.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return,
            Err(actual) => cur = actual,
        }
    }
}

/// Spectrum analyzer. FFT runs only in `compute_spectrum`, called from
/// `meter_snapshot()` on the UI/HTTP thread — never in the audio hot path.
/// Audio-thread half of the meter: two non-blocking SPSC producers.
#[derive(Debug)]
pub struct MeterProducer {
    pub pre: HopProducer,
    pub post: HopProducer,
}

/// Analysis-thread half of the meter: SPSC consumers + FFT planner.
pub struct SpectrumAnalyzer {
    pre_ring: HopConsumer,
    post_ring: HopConsumer,
    pre_history: [f32; FFT_LEN],
    post_history: [f32; FFT_LEN],
    history_len: usize,
    window: [f32; FFT_LEN],
    planner: RealFftPlanner<f32>,
    scratch: Vec<realfft::num_complex::Complex<f32>>,
    input: Vec<f32>,
    output: Vec<realfft::num_complex::Complex<f32>>,
}

/// Create a matched producer/consumer meter pair.
pub fn meter_pair() -> (MeterProducer, SpectrumAnalyzer) {
    let (pre_p, post_p, pre_c, post_c) = hop_pair();
    let mut window = [0.0f32; FFT_LEN];
    for (i, w) in window.iter_mut().enumerate() {
        *w = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * i as f32 / (FFT_LEN - 1) as f32).cos());
    }
    let mut planner = RealFftPlanner::new();
    let fft = planner.plan_fft_forward(FFT_LEN);
    let scratch = vec![realfft::num_complex::Complex::new(0.0, 0.0); fft.get_scratch_len()];
    let input = fft.make_input_vec();
    let output = fft.make_output_vec();
    (
        MeterProducer {
            pre: pre_p,
            post: post_p,
        },
        SpectrumAnalyzer {
            pre_ring: pre_c,
            post_ring: post_c,
            pre_history: [0.0; FFT_LEN],
            post_history: [0.0; FFT_LEN],
            history_len: 0,
            window,
            planner,
            scratch,
            input,
            output,
        },
    )
}

impl MeterProducer {
    /// Non-blocking push of the pre- and post-processing hops.
    pub fn push(&mut self, pre: &[f32; HOP_SAMPLES], post: &[f32; HOP_SAMPLES]) {
        self.pre.push_hop(pre);
        self.post.push_hop(post);
    }

    pub fn dropped(&self) -> u64 {
        self.pre.dropped().saturating_add(self.post.dropped())
    }
}

impl SpectrumAnalyzer {
    pub fn reset(&mut self) {
        self.pre_ring.reset();
        self.post_ring.reset();
        self.pre_history.fill(0.0);
        self.post_history.fill(0.0);
        self.history_len = 0;
    }

    pub fn compute_spectrum(&mut self) -> ([f32; SPECTRUM_BINS], [f32; SPECTRUM_BINS]) {
        let shift = HOP_SAMPLES;
        let n_pre = self.pre_ring.drain(|hop| {
            self.pre_history.copy_within(shift..FFT_LEN, 0);
            self.pre_history[FFT_LEN - shift..].copy_from_slice(hop);
            self.history_len = FFT_LEN;
        });
        let n_post = self.post_ring.drain(|hop| {
            self.post_history.copy_within(shift..FFT_LEN, 0);
            self.post_history[FFT_LEN - shift..].copy_from_slice(hop);
            self.history_len = FFT_LEN;
        });
        if n_pre == 0 && n_post == 0 && self.history_len == 0 {
            return ([0.0; SPECTRUM_BINS], [0.0; SPECTRUM_BINS]);
        }
        let (pre, post) = {
            let pre_hist = self.pre_history;
            let post_hist = self.post_history;
            (self.analyze(&pre_hist), self.analyze(&post_hist))
        };
        (pre, post)
    }

    fn analyze(&mut self, history: &[f32; FFT_LEN]) -> [f32; SPECTRUM_BINS] {
        self.input
            .iter_mut()
            .zip(history.iter())
            .zip(self.window.iter())
            .for_each(|((dst, &s), &w)| *dst = s * w);
        let fft = self.planner.plan_fft_forward(FFT_LEN);
        if fft
            .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
            .is_err()
        {
            return [0.0; SPECTRUM_BINS];
        }
        let output = &self.output;
        let mut bins = [0.0f32; SPECTRUM_BINS];
        let bin_hz = SAMPLE_RATE as f32 / FFT_LEN as f32;
        let log_min = 20.0f32.ln();
        let log_max = 20_000.0f32.ln();
        let scale = (log_max - log_min) / SPECTRUM_BINS as f32;
        for (i, bin) in bins.iter_mut().enumerate() {
            // Logarithmic band edges between 20 Hz and 20 kHz.
            let lo = (log_min + i as f32 * scale).exp();
            let hi = (log_min + (i + 1) as f32 * scale).exp();
            let k0 = (lo / bin_hz).ceil() as usize;
            let k1 = ((hi / bin_hz).floor() as usize + 1).min(output.len());
            let (k0, k1) = if k0 >= k1 {
                let center =
                    (((lo + hi) * 0.5 / bin_hz).round() as usize).clamp(1, output.len() - 1);
                (center, center + 1)
            } else {
                (k0, k1.min(output.len()))
            };
            let mut mag_sq = 0.0f32;
            for c in &output[k0..k1] {
                mag_sq += c.re * c.re + c.im * c.im;
            }
            let mag = (mag_sq / (FFT_LEN as f32 * FFT_LEN as f32)).sqrt() * 2.0;
            let dbfs = 20.0 * mag.max(1e-6).log10();
            *bin = ((dbfs + 90.0) / 90.0).clamp(0.0, 1.0);
        }
        bins
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_produces_spectrum_peak() {
        let (mut producer, mut analyzer) = meter_pair();
        for hop_idx in 0..12 {
            let mut hop = [0.0f32; HOP_SAMPLES];
            for (i, s) in hop.iter_mut().enumerate() {
                *s = 0.5
                    * (2.0 * std::f32::consts::PI * 1000.0 * (hop_idx * HOP_SAMPLES + i) as f32
                        / SAMPLE_RATE as f32)
                        .sin();
            }
            producer.push(&hop, &hop);
        }
        let (pre, post) = analyzer.compute_spectrum();
        assert_eq!(pre, post);
        assert!(pre.iter().any(|&v| v > 0.5), "no visible peak: {pre:?}");
    }

    #[test]
    fn level_accumulator_tracks_rms_and_peak() {
        let acc = LevelAccumulator::default();
        acc.push_hop(&[0.5f32; HOP_SAMPLES]);
        let (rms, peak) = acc.take();
        assert!((rms - 0.5).abs() < 1e-4);
        assert!((peak - 0.5).abs() < 1e-4);
    }
}
