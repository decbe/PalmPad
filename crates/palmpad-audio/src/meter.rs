//! Meter snapshots and off-hot-path 4800-point FFT spectrum analysis.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use realfft::{RealFftPlanner, RealToComplex};
use serde::{Deserialize, Serialize};

use crate::debug::{DenoiseBackend, DfnStatus};
use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::ring::{hop_channel, hop_pair, HopConsumer, HopProducer, STAGE_METER_RING_CAPACITY};
use crate::stage::StageKind;

pub const FFT_LEN: usize = 4800; // 100 ms at 48 kHz
pub const SPECTRUM_BINS: usize = 64;
const IDLE_HOLD_TICKS: u8 = 5;
const IDLE_DECAY_FACTOR: f32 = 0.82;
const IDLE_ZERO_EPS: f32 = 0.002;

/// Controls which spectrum channels are pushed on the audio thread and
/// analyzed when `meter_snapshot()` is called.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpectrumCapture {
    Off = 0,
    PrePost = 1,
    AllStages = 2,
}

impl SpectrumCapture {
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::PrePost,
            2 => Self::AllStages,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StageSpectrum {
    pub kind: StageKind,
    pub bins: Vec<f32>,
}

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
    #[serde(default)]
    pub stage_spectra: Vec<StageSpectrum>,
    #[serde(default)]
    pub denoise_backend: DenoiseBackend,
    #[serde(default)]
    pub dfn_status: DfnStatus,
    #[serde(default)]
    pub dfn_lsnr_db: Option<f32>,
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
            stage_spectra: Vec::new(),
            denoise_backend: DenoiseBackend::Nnnoiseless,
            dfn_status: DfnStatus::Unavailable,
            dfn_lsnr_db: None,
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

/// Audio-thread half of the meter: non-blocking SPSC producers for raw input,
/// final output, and each processing stage.
#[derive(Debug)]
pub struct MeterProducer {
    pub pre: HopProducer,
    pub post: HopProducer,
    pub stages: [HopProducer; StageKind::COUNT],
}

struct ChannelState {
    ring: HopConsumer,
    history: Box<[f32; FFT_LEN]>,
    history_len: usize,
    last_bins: [f32; SPECTRUM_BINS],
    idle_ticks: u8,
}

impl ChannelState {
    fn new(ring: HopConsumer) -> Self {
        Self {
            ring,
            history: Box::new([0.0; FFT_LEN]),
            history_len: 0,
            last_bins: [0.0; SPECTRUM_BINS],
            idle_ticks: 0,
        }
    }

    fn reset(&mut self) {
        self.ring.reset();
        self.history.fill(0.0);
        self.history_len = 0;
        self.last_bins = [0.0; SPECTRUM_BINS];
        self.idle_ticks = 0;
    }

    fn update(
        &mut self,
        fft: &Arc<dyn RealToComplex<f32>>,
        window: &[f32; FFT_LEN],
        input: &mut [f32],
        output: &mut [realfft::num_complex::Complex<f32>],
        scratch: &mut [realfft::num_complex::Complex<f32>],
    ) -> [f32; SPECTRUM_BINS] {
        let shift = HOP_SAMPLES;
        let history = &mut self.history;
        let history_len = &mut self.history_len;
        let drained = self.ring.drain(|hop| {
            history.copy_within(shift..FFT_LEN, 0);
            history[FFT_LEN - shift..].copy_from_slice(hop);
            *history_len = FFT_LEN;
        });
        if drained > 0 {
            self.idle_ticks = 0;
            self.last_bins = analyze_bins(fft, window, &self.history, input, output, scratch);
            return self.last_bins;
        }
        if self.history_len == 0 {
            return [0.0; SPECTRUM_BINS];
        }
        self.idle_ticks = self.idle_ticks.saturating_add(1);
        if self.idle_ticks > IDLE_HOLD_TICKS {
            let mut max_bin = 0.0f32;
            for bin in &mut self.last_bins {
                *bin *= IDLE_DECAY_FACTOR;
                max_bin = max_bin.max(*bin);
            }
            if max_bin < IDLE_ZERO_EPS {
                self.history.fill(0.0);
                self.history_len = 0;
                self.last_bins = [0.0; SPECTRUM_BINS];
                self.idle_ticks = 0;
            }
        }
        self.last_bins
    }
}

/// Analysis-thread half of the meter: SPSC consumers + cached FFT planner.
/// FFT runs only in `compute_spectrum` / `compute_spectra`, called from
/// `meter_snapshot()` on the UI/HTTP thread — never in the audio hot path.
pub struct SpectrumAnalyzer {
    pre: ChannelState,
    post: ChannelState,
    stages: [ChannelState; StageKind::COUNT],
    window: [f32; FFT_LEN],
    fft: Arc<dyn RealToComplex<f32>>,
    scratch: Vec<realfft::num_complex::Complex<f32>>,
    input: Vec<f32>,
    output: Vec<realfft::num_complex::Complex<f32>>,
}

/// Create a matched producer/consumer meter pair (pre, post, and all stages).
pub fn meter_pair() -> (MeterProducer, SpectrumAnalyzer) {
    let (pre_p, post_p, pre_c, post_c) = hop_pair();
    let mut stage_producers = Vec::with_capacity(StageKind::COUNT);
    let mut stage_consumers = Vec::with_capacity(StageKind::COUNT);
    for _ in 0..StageKind::COUNT {
        let (p, c) = hop_channel(STAGE_METER_RING_CAPACITY);
        stage_producers.push(p);
        stage_consumers.push(ChannelState::new(c));
    }
    let stages_p: [HopProducer; StageKind::COUNT] = stage_producers
        .try_into()
        .expect("stage producer count matches StageKind::COUNT");
    let stages_c: [ChannelState; StageKind::COUNT] = stage_consumers
        .try_into()
        .unwrap_or_else(|_| panic!("stage consumer count matches StageKind::COUNT"));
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
            stages: stages_p,
        },
        SpectrumAnalyzer {
            pre: ChannelState::new(pre_c),
            post: ChannelState::new(post_c),
            stages: stages_c,
            window,
            fft,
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

    /// Non-blocking push after an active processing stage executes.
    pub fn push_stage(&mut self, kind: StageKind, hop: &[f32; HOP_SAMPLES]) {
        self.stages[kind.index()].push_hop(hop);
    }

    pub fn dropped(&self) -> u64 {
        self.pre.dropped().saturating_add(self.post.dropped())
    }
}

impl SpectrumAnalyzer {
    pub fn reset(&mut self) {
        self.pre.reset();
        self.post.reset();
        self.reset_stages();
    }

    pub fn reset_stages(&mut self) {
        for stage in &mut self.stages {
            stage.reset();
        }
    }

    pub fn compute_spectrum(&mut self) -> ([f32; SPECTRUM_BINS], [f32; SPECTRUM_BINS]) {
        let pre = self.pre.update(
            &self.fft,
            &self.window,
            &mut self.input,
            &mut self.output,
            &mut self.scratch,
        );
        let post = self.post.update(
            &self.fft,
            &self.window,
            &mut self.input,
            &mut self.output,
            &mut self.scratch,
        );
        (pre, post)
    }

    /// Compute pre, post, and per-stage spectra for the currently active stages
    /// in chain order. Inactive stages are drained and reset so stale energy
    /// never flashes back when a stage is re-enabled.
    pub fn compute_spectra(
        &mut self,
        active_stages: &[StageKind],
    ) -> (
        [f32; SPECTRUM_BINS],
        [f32; SPECTRUM_BINS],
        Vec<StageSpectrum>,
    ) {
        let (pre, post) = self.compute_spectrum();
        for kind in StageKind::ALL {
            if !active_stages.contains(&kind) {
                self.stages[kind.index()].reset();
            }
        }
        let mut stage_spectra = Vec::with_capacity(active_stages.len());
        for &kind in active_stages {
            let bins = self.stages[kind.index()].update(
                &self.fft,
                &self.window,
                &mut self.input,
                &mut self.output,
                &mut self.scratch,
            );
            stage_spectra.push(StageSpectrum {
                kind,
                bins: bins.to_vec(),
            });
        }
        (pre, post, stage_spectra)
    }
}

fn analyze_bins(
    fft: &Arc<dyn RealToComplex<f32>>,
    window: &[f32; FFT_LEN],
    history: &[f32; FFT_LEN],
    input: &mut [f32],
    output: &mut [realfft::num_complex::Complex<f32>],
    scratch: &mut [realfft::num_complex::Complex<f32>],
) -> [f32; SPECTRUM_BINS] {
    input
        .iter_mut()
        .zip(history.iter())
        .zip(window.iter())
        .for_each(|((dst, &s), &w)| *dst = s * w);
    if fft.process_with_scratch(input, output, scratch).is_err() {
        return [0.0; SPECTRUM_BINS];
    }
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
            let center = (((lo + hi) * 0.5 / bin_hz).round() as usize).clamp(1, output.len() - 1);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_hop(hop_idx: usize, freq_hz: f32, amp: f32) -> [f32; HOP_SAMPLES] {
        std::array::from_fn(|i| {
            amp * (2.0 * std::f32::consts::PI * freq_hz * (hop_idx * HOP_SAMPLES + i) as f32
                / SAMPLE_RATE as f32)
                .sin()
        })
    }

    #[test]
    fn tone_produces_spectrum_peak() {
        let (mut producer, mut analyzer) = meter_pair();
        for hop_idx in 0..12 {
            let hop = sine_hop(hop_idx, 1000.0, 0.5);
            producer.push(&hop, &hop);
        }
        let (pre, post) = analyzer.compute_spectrum();
        assert_eq!(pre, post);
        assert!(pre.iter().any(|&v| v > 0.5), "no visible peak: {pre:?}");
    }

    #[test]
    fn stage_spectra_track_only_active_stages_in_chain_order() {
        let (mut producer, mut analyzer) = meter_pair();
        for hop_idx in 0..12 {
            let low = sine_hop(hop_idx, 200.0, 0.5);
            let high = sine_hop(hop_idx, 4000.0, 0.5);
            let stale = sine_hop(hop_idx, 1000.0, 0.5);
            producer.push_stage(StageKind::Hpf, &low);
            producer.push_stage(StageKind::Denoise, &high);
            producer.push_stage(StageKind::Gate, &stale);
        }
        let order = [StageKind::Denoise, StageKind::Hpf];
        let (_pre, _post, spectra) = analyzer.compute_spectra(&order);
        let kinds: Vec<StageKind> = spectra.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, order);
        let peak_bin = |bins: &[f32]| -> usize {
            bins.iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
                .unwrap()
                .0
        };
        assert!(
            peak_bin(&spectra[0].bins) > peak_bin(&spectra[1].bins),
            "4 kHz denoise peak should sit above 200 Hz hpf peak"
        );
        // Gate was inactive and must have been reset; re-activating with no
        // new hops produces all zeros instead of stale 1 kHz energy.
        let (_pre, _post, spectra_with_gate) =
            analyzer.compute_spectra(&[StageKind::Gate, StageKind::Hpf]);
        assert_eq!(spectra_with_gate[0].kind, StageKind::Gate);
        assert!(spectra_with_gate[0].bins.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn idle_ticks_decay_spectrum_back_to_zero() {
        let (mut producer, mut analyzer) = meter_pair();
        for hop_idx in 0..12 {
            let hop = sine_hop(hop_idx, 1000.0, 0.5);
            producer.push(&hop, &hop);
        }
        let (initial, _) = analyzer.compute_spectrum();
        let initial_peak = initial.iter().copied().fold(0.0f32, f32::max);
        assert!(initial_peak > 0.5);

        let mut last_peak = initial_peak;
        for _ in 0..IDLE_HOLD_TICKS {
            let (bins, _) = analyzer.compute_spectrum();
            last_peak = bins.iter().copied().fold(0.0f32, f32::max);
            assert_eq!(last_peak, initial_peak, "should hold during short gaps");
        }
        for _ in 0..60 {
            let (bins, _) = analyzer.compute_spectrum();
            last_peak = bins.iter().copied().fold(0.0f32, f32::max);
        }
        assert_eq!(last_peak, 0.0, "idle spectrum should decay fully to zero");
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
