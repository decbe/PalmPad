//! PalmPad pure-Rust audio engine.
//!
//! Default features contain no system C library dependencies. The audio hot path
//! (`process_hop`, `FrameAdapter`, `process_phone_mic_i16`) performs zero heap
//! allocations and never blocks on a mutex: `dsp` is acquired with `try_lock`,
//! and when that fails under contention the `contention` counter is incremented
//! and the block (typically 20 ms for `process_phone_mic_i16`) is passed through
//! unchanged without any DSP.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::Instant;

pub mod debug;
#[cfg(feature = "dfn")]
pub mod dfn;
pub mod frame;
pub mod meter;
pub mod params;
pub mod ring;
pub mod stage;
pub mod stages;

pub use debug::{AudioDebugSnapshot, StageDebugInfo};
use frame::{FrameAdapter, HOP_SAMPLES, SAMPLE_RATE};
use meter::meter_pair;
pub use meter::{AudioMeterSnapshot, LevelAccumulator, MeterProducer, SpectrumAnalyzer};
pub use params::{
    AgcParams, AtomicHotParams, AudioPreset, AudioSettings, CompParams, DenoiseParams, Eq31Params,
    Eq3Params, ExpanderParams, GateParams, HotParams, HpfParams, LimiterParams, PolarityParams,
    UpwardParams,
};
use stage::{HopGuard, Stage, StageGuardState, StageKind};
use stages::agc::AgcStage;
use stages::comp::CompStage;
use stages::denoise::DenoiseStage;
use stages::eq3::Eq3Stage;
use stages::eq31::Eq31Stage;
use stages::expander::ExpanderStage;
use stages::gate::GateStage;
use stages::hpf::HpfStage;
use stages::limiter::LimiterStage;
use stages::polarity::PolarityStage;
use stages::upward::UpwardStage;

/// Whether the optional DeepFilterNet3 engine (`feature = "dfn"`) is compiled
/// in. The desktop UI uses this to show or hide the high-quality denoise
/// selector; settings always fall back to nnnoiseless when false.
pub const DFN_AVAILABLE: bool = cfg!(feature = "dfn");

#[allow(clippy::large_enum_variant)]
enum DspStage {
    Polarity(PolarityStage),
    Hpf(HpfStage),
    Gate(GateStage),
    Expander(ExpanderStage),
    Denoise(DenoiseStage),
    Eq3(Eq3Stage),
    Eq31(Eq31Stage),
    Comp(CompStage),
    Upward(UpwardStage),
    Agc(AgcStage),
    Limiter(LimiterStage),
}

impl DspStage {
    fn new(kind: StageKind, params: &HotParams) -> Self {
        match kind {
            StageKind::Polarity => Self::Polarity(PolarityStage::new(params.polarity)),
            StageKind::Hpf => Self::Hpf(HpfStage::new(params.hpf)),
            StageKind::Gate => Self::Gate(GateStage::new(params.gate)),
            StageKind::Expander => Self::Expander(ExpanderStage::new(params.expander)),
            StageKind::Denoise => Self::Denoise(DenoiseStage::new(params.denoise)),
            StageKind::Eq3 => Self::Eq3(Eq3Stage::new(params.eq3)),
            StageKind::Eq31 => Self::Eq31(Eq31Stage::new(&params.eq31)),
            StageKind::Comp => Self::Comp(CompStage::new(params.comp)),
            StageKind::Upward => Self::Upward(UpwardStage::new(params.upward)),
            StageKind::Agc => Self::Agc(AgcStage::new(params.agc)),
            StageKind::Limiter => Self::Limiter(LimiterStage::new(params.limiter)),
        }
    }

    fn update(&mut self, params: &HotParams) {
        match self {
            Self::Polarity(s) => s.update(params.polarity),
            Self::Hpf(s) => s.update(params.hpf),
            Self::Gate(s) => s.update(params.gate),
            Self::Expander(s) => s.update(params.expander),
            Self::Denoise(s) => s.update(params.denoise),
            Self::Eq3(s) => s.update(params.eq3),
            Self::Eq31(s) => s.update(&params.eq31),
            Self::Comp(s) => s.update(params.comp),
            Self::Upward(s) => s.update(params.upward),
            Self::Agc(s) => s.update(params.agc),
            Self::Limiter(s) => s.update(params.limiter),
        }
    }

    fn latency_samples(&self) -> usize {
        match self {
            Self::Polarity(s) => s.latency_samples(),
            Self::Hpf(s) => s.latency_samples(),
            Self::Gate(s) => s.latency_samples(),
            Self::Expander(s) => s.latency_samples(),
            Self::Denoise(s) => s.latency_samples(),
            Self::Eq3(s) => s.latency_samples(),
            Self::Eq31(s) => s.latency_samples(),
            Self::Comp(s) => s.latency_samples(),
            Self::Upward(s) => s.latency_samples(),
            Self::Agc(s) => s.latency_samples(),
            Self::Limiter(s) => s.latency_samples(),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Polarity(s) => s.reset(),
            Self::Hpf(s) => s.reset(),
            Self::Gate(s) => s.reset(),
            Self::Expander(s) => s.reset(),
            Self::Denoise(s) => s.reset(),
            Self::Eq3(s) => s.reset(),
            Self::Eq31(s) => s.reset(),
            Self::Comp(s) => s.reset(),
            Self::Upward(s) => s.reset(),
            Self::Agc(s) => s.reset(),
            Self::Limiter(s) => s.reset(),
        }
    }

    fn as_stage(&mut self) -> &mut dyn Stage {
        match self {
            Self::Polarity(s) => s,
            Self::Hpf(s) => s,
            Self::Gate(s) => s,
            Self::Expander(s) => s,
            Self::Denoise(s) => s,
            Self::Eq3(s) => s,
            Self::Eq31(s) => s,
            Self::Comp(s) => s,
            Self::Upward(s) => s,
            Self::Agc(s) => s,
            Self::Limiter(s) => s,
        }
    }

    /// Install a prepared DeepFilterNet3 engine (control path only).
    #[cfg(feature = "dfn")]
    fn install_dfn(&mut self, engine: crate::dfn::DfnEngine) {
        if let Self::Denoise(stage) = self {
            stage.install_dfn(engine);
        }
    }
}

/// Lock-free per-stage telemetry snapshot readable from the UI/HTTP thread
/// without taking `dsp`.
#[derive(Debug, Default)]
pub struct StageAtomicStats {
    pub enabled: AtomicBool,
    pub bypassed: AtomicBool,
    /// Lock-free encoding of [`StageGuardState::bypass_reason`]: `0` none,
    /// `1` [`StageError::NonFinite`], `2` [`StageError::Failed`], `3`
    /// [`StageError::BudgetExceeded`] with `bypass_reason_payload` in µs.
    pub bypass_reason_code: AtomicU8,
    pub bypass_reason_payload: AtomicU64,
    pub latency_samples: AtomicU64,
    pub avg_us_bits: AtomicU32,
    pub max_us: AtomicU64,
}

const REASON_NONE: u8 = 0;
const REASON_NON_FINITE: u8 = 1;
const REASON_FAILED: u8 = 2;
const REASON_BUDGET_EXCEEDED: u8 = 3;

impl StageAtomicStats {
    fn publish(&self, state: &StageGuardState) {
        self.enabled.store(state.enabled, Ordering::Release);
        self.bypassed.store(state.bypassed, Ordering::Release);
        match state.bypass_reason {
            None => {
                self.bypass_reason_code
                    .store(REASON_NONE, Ordering::Release);
                self.bypass_reason_payload.store(0, Ordering::Release);
            }
            Some(stage::StageError::NonFinite) => {
                self.bypass_reason_code
                    .store(REASON_NON_FINITE, Ordering::Release);
                self.bypass_reason_payload.store(0, Ordering::Release);
            }
            Some(stage::StageError::Failed(_)) => {
                self.bypass_reason_code
                    .store(REASON_FAILED, Ordering::Release);
                self.bypass_reason_payload.store(0, Ordering::Release);
            }
            Some(stage::StageError::BudgetExceeded(us)) => {
                self.bypass_reason_code
                    .store(REASON_BUDGET_EXCEEDED, Ordering::Release);
                self.bypass_reason_payload.store(us, Ordering::Release);
            }
        }
        self.avg_us_bits
            .store(state.avg_us.to_bits(), Ordering::Release);
        self.max_us.store(state.max_us, Ordering::Release);
    }

    fn reset(&self) {
        self.bypassed.store(false, Ordering::Release);
        self.bypass_reason_code
            .store(REASON_NONE, Ordering::Release);
        self.bypass_reason_payload.store(0, Ordering::Release);
        self.avg_us_bits.store(0.0f32.to_bits(), Ordering::Release);
        self.max_us.store(0, Ordering::Release);
    }

    pub fn avg_us(&self) -> f32 {
        f32::from_bits(self.avg_us_bits.load(Ordering::Acquire))
    }

    pub fn bypass_reason(&self) -> Option<stage::StageError> {
        let code = self.bypass_reason_code.load(Ordering::Acquire);
        match code {
            REASON_NON_FINITE => Some(stage::StageError::NonFinite),
            REASON_FAILED => Some(stage::StageError::Failed("stage failed")),
            REASON_BUDGET_EXCEEDED => Some(stage::StageError::BudgetExceeded(
                self.bypass_reason_payload.load(Ordering::Acquire),
            )),
            _ => None,
        }
    }
}

/// Lock-free summary of engine stats, published by the audio thread.
#[derive(Debug, Default)]
pub struct EngineAtomicStats {
    pub latency_samples: AtomicU64,
    pub avg_hop_us_bits: AtomicU32,
    pub frames_in: AtomicU64,
    pub frames_out: AtomicU64,
    pub non_finite_resets: AtomicU64,
    pub last_hop_us: AtomicU64,
    pub max_hop_us: AtomicU64,
}

impl EngineAtomicStats {
    fn reset(&self) {
        self.latency_samples.store(0, Ordering::Release);
        self.avg_hop_us_bits
            .store(0.0f32.to_bits(), Ordering::Release);
        self.frames_in.store(0, Ordering::Release);
        self.frames_out.store(0, Ordering::Release);
        self.non_finite_resets.store(0, Ordering::Release);
        self.last_hop_us.store(0, Ordering::Release);
        self.max_hop_us.store(0, Ordering::Release);
    }

    pub fn avg_hop_us(&self) -> f32 {
        f32::from_bits(self.avg_hop_us_bits.load(Ordering::Acquire))
    }
}

/// Telemetry snapshots are published every N hops (100 ms at 48 kHz) instead
/// of every hop; the per-hop frame counters and the CPU-time accumulator stay
/// per-hop so the published averages remain exact.
const PUBLISH_EVERY: u32 = 10;

/// Everything the audio thread needs except the `i16` frame adapter. Kept
/// separate so `process_i16` can borrow the adapter and the chain at the same
/// time without moving the adapter out of `DspState`.
struct Chain {
    stages: [DspStage; StageKind::COUNT],
    guards: [StageGuardState; StageKind::COUNT],
    guard: HopGuard,
    meter: MeterProducer,
    params: HotParams,
    last_version: u64,
    total_hop_us: u64,
    hops_since_publish: u32,
}

impl Chain {
    fn new(params: HotParams, meter: MeterProducer) -> Self {
        let stages = std::array::from_fn(|i| DspStage::new(StageKind::ALL[i], &params));
        let mut guards = std::array::from_fn(|_| StageGuardState::default());
        for (i, g) in guards.iter_mut().enumerate() {
            let kind = StageKind::ALL[i];
            g.enabled = params.stage_enabled(kind);
        }
        Self {
            stages,
            guards,
            guard: HopGuard::new(),
            meter,
            params,
            last_version: 0,
            total_hop_us: 0,
            // Publish on the first hop, then every PUBLISH_EVERY hops.
            hops_since_publish: PUBLISH_EVERY,
        }
    }

    #[cfg(feature = "dfn")]
    fn install_dfn(&mut self, engine: crate::dfn::DfnEngine) {
        self.stages[StageKind::Denoise.index()].install_dfn(engine);
    }

    fn sync_params(&mut self, params: HotParams) {
        for i in 0..StageKind::COUNT {
            let kind = StageKind::ALL[i];
            let enabled = params.stage_enabled(kind);
            self.guards[i].enabled = enabled;
            if !enabled {
                self.guards[i].clear_bypass();
            }
            self.stages[i].update(&params);
        }
        self.params = params;
    }

    fn process_hop_locked(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        hot: &AtomicHotParams,
        stats: &EngineAtomicStats,
        stage_stats: &[StageAtomicStats; StageKind::COUNT],
        input_level: &LevelAccumulator,
        output_level: &LevelAccumulator,
    ) {
        let version = hot.version.load(Ordering::Acquire);
        if version != self.last_version {
            let params = hot.load();
            self.sync_params(params);
            self.last_version = version;
        }
        let chain = self.params.chain;
        let start = Instant::now();
        // Sanitize non-finite input once so downstream stages (and their FFT
        // backends) never see NaN; HopGuard still catches the denoiser
        // producing non-finite output and restores the sanitized input.
        for s in buf.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
        let mut pre = [0.0f32; HOP_SAMPLES];
        pre.copy_from_slice(buf);
        input_level.push_hop(&pre);
        stats.frames_in.fetch_add(1, Ordering::Relaxed);

        for &kind in chain.iter() {
            let idx = kind.index();
            let state = &mut self.guards[idx];
            if !state.enabled || state.bypassed {
                continue;
            }
            if self
                .guard
                .run(self.stages[idx].as_stage(), state, buf, None)
                .is_err()
            {
                stats.non_finite_resets.fetch_add(1, Ordering::Relaxed);
            }
        }

        // Push pre/post hops only after the chain so the two rings stay aligned.
        self.meter.push(&pre, buf);
        output_level.push_hop(buf);
        let us = start.elapsed().as_micros().min(u64::MAX as u128) as u64;
        self.total_hop_us = self.total_hop_us.saturating_add(us);
        stats.frames_out.fetch_add(1, Ordering::Relaxed);
        // The statistical snapshot (11 atomic stat blocks plus the per-stage
        // latency scan) is the only expensive tail work, so publish it in
        // batches instead of every hop.
        self.hops_since_publish = self.hops_since_publish.saturating_add(1);
        if self.hops_since_publish < PUBLISH_EVERY {
            return;
        }
        self.hops_since_publish = 0;
        let frames_out = stats.frames_out.load(Ordering::Relaxed);
        let avg = self.total_hop_us as f32 / frames_out as f32;
        stats
            .avg_hop_us_bits
            .store(avg.to_bits(), Ordering::Relaxed);
        stats.last_hop_us.store(us, Ordering::Relaxed);
        stats.max_hop_us.fetch_max(us, Ordering::Relaxed);
        stats
            .latency_samples
            .store(self.compute_latency_samples() as u64, Ordering::Relaxed);
        for (i, (g, s)) in self.guards.iter().zip(stage_stats.iter()).enumerate() {
            let latency = if g.enabled && !g.bypassed {
                self.stages[i].latency_samples()
            } else {
                0
            };
            s.latency_samples.store(latency as u64, Ordering::Relaxed);
            s.publish(g);
        }
    }

    fn compute_latency_samples(&self) -> usize {
        self.stages
            .iter()
            .zip(self.guards.iter())
            .filter(|(_, g)| g.enabled && !g.bypassed)
            .map(|(s, _)| s.latency_samples())
            .sum()
    }
}

/// Audio-thread state: the DSP chain plus the `i16` frame adapter. Keeping them
/// as separate fields lets `process_i16` borrow the adapter and the chain at the
/// same time instead of moving the adapter out with `mem::replace`.
struct DspState {
    chain: Chain,
    adapter: FrameAdapter,
}

impl DspState {
    fn new(params: HotParams, meter: MeterProducer) -> Self {
        Self {
            chain: Chain::new(params, meter),
            adapter: FrameAdapter::new(),
        }
    }

    fn process_i16(
        &mut self,
        samples: &mut [i16],
        hot: &AtomicHotParams,
        stats: &EngineAtomicStats,
        stage_stats: &[StageAtomicStats; StageKind::COUNT],
        input_level: &LevelAccumulator,
        output_level: &LevelAccumulator,
    ) {
        let DspState { chain, adapter } = self;
        adapter.process_i16_in_place(samples, |hop| {
            chain.process_hop_locked(hop, hot, stats, stage_stats, input_level, output_level)
        });
    }
}

/// Thread-safe audio processor. All hot-path state changes travel through
/// atomic slots; a `try_lock()` protects mutable DSP state with non-blocking
/// bypass on rare contention. Meter snapshots use an independent lock and
/// never touch `dsp`.
pub struct AudioEngine {
    enabled: AtomicBool,
    denoise_active: AtomicBool,
    /// Optional DeepFilterNet3 model directory (`<data_dir>/models`). Only
    /// read on the control path; the audio hot path never touches it.
    #[cfg(feature = "dfn")]
    model_dir: Mutex<Option<std::path::PathBuf>>,
    /// True once a DeepFilterNet3 engine has been installed in `dsp`.
    #[cfg(feature = "dfn")]
    dfn_loaded: AtomicBool,
    /// Local model directory the installed engine was loaded from (`None`
    /// means the embedded model). Lets a newly imported local model replace
    /// the embedded one on the next settings apply.
    #[cfg(feature = "dfn")]
    dfn_model_dir: Mutex<Option<std::path::PathBuf>>,
    hot: AtomicHotParams,
    contention: AtomicU64,
    dsp: Mutex<DspState>,
    meter: Mutex<SpectrumAnalyzer>,
    input_level: LevelAccumulator,
    output_level: LevelAccumulator,
    stats: EngineAtomicStats,
    stage_stats: [StageAtomicStats; StageKind::COUNT],
}

impl AudioEngine {
    pub fn new(settings: &AudioSettings) -> Self {
        let s = settings.clone().sanitized();
        let hot = AtomicHotParams::new(&s);
        let params = hot.load();
        let (producer, analyzer) = meter_pair();
        let stage_stats = std::array::from_fn(|_| StageAtomicStats::default());
        let dsp = DspState::new(params, producer);
        #[cfg(feature = "dfn")]
        let (dsp, dfn_loaded) = {
            let mut dsp = dsp;
            let mut loaded = false;
            if s.denoise.high_quality {
                if let Ok(engine) = crate::dfn::DfnEngine::load(None) {
                    dsp.chain.install_dfn(engine);
                    dsp.chain.sync_params(hot.load());
                    loaded = true;
                }
            }
            (dsp, loaded)
        };
        let denoise_active = s.enabled
            && params.chain.contains(&StageKind::Denoise)
            && params.denoise.enabled
            && !dsp.chain.guards[StageKind::Denoise.index()].bypassed;
        for (g, st) in dsp.chain.guards.iter().zip(stage_stats.iter()) {
            st.publish(g);
        }
        let latency = dsp.chain.compute_latency_samples();
        Self {
            enabled: AtomicBool::new(s.enabled),
            denoise_active: AtomicBool::new(denoise_active),
            #[cfg(feature = "dfn")]
            model_dir: Mutex::new(None),
            #[cfg(feature = "dfn")]
            dfn_loaded: AtomicBool::new(dfn_loaded),
            #[cfg(feature = "dfn")]
            dfn_model_dir: Mutex::new(None),
            hot,
            contention: AtomicU64::new(0),
            dsp: Mutex::new(dsp),
            meter: Mutex::new(analyzer),
            input_level: LevelAccumulator::default(),
            output_level: LevelAccumulator::default(),
            stats: EngineAtomicStats {
                latency_samples: AtomicU64::new(latency as u64),
                ..Default::default()
            },
            stage_stats,
        }
    }

    pub fn apply_settings(&self, settings: &AudioSettings) {
        let s = settings.clone().sanitized();
        self.hot.store(&s);
        self.enabled.store(s.enabled, Ordering::Release);
        // Build the optional DeepFilterNet3 engine outside the DSP lock so a
        // slow model load never stalls audio hops.
        #[cfg(feature = "dfn")]
        let prepared_dfn = if s.denoise.high_quality {
            let models_dir = self.model_dir.lock().ok().and_then(|dir| dir.clone());
            let want_local = models_dir
                .as_deref()
                .and_then(crate::dfn::resolve_model_dir);
            let loaded_local = self.dfn_model_dir.lock().ok().and_then(|dir| dir.clone());
            if !self.dfn_loaded.load(Ordering::Acquire) || want_local != loaded_local {
                crate::dfn::DfnEngine::load(models_dir.as_deref())
                    .ok()
                    .map(|engine| (engine, want_local))
            } else {
                None
            }
        } else {
            None
        };
        if let Ok(mut dsp) = self.dsp.lock() {
            #[cfg(feature = "dfn")]
            if let Some((engine, local_dir)) = prepared_dfn {
                dsp.chain.install_dfn(engine);
                self.dfn_loaded.store(true, Ordering::Release);
                if let Ok(mut slot) = self.dfn_model_dir.lock() {
                    *slot = local_dir;
                }
            }
            let version = self.hot.version.load(Ordering::Acquire);
            let params = self.hot.load();
            dsp.chain.sync_params(params);
            dsp.chain.last_version = version;
            // Republish on the next hop so the UI sees the new settings
            // immediately instead of waiting for the next 100 ms batch.
            dsp.chain.hops_since_publish = PUBLISH_EVERY;
            let active = s.enabled && is_denoise_active(&params, &dsp.chain.guards);
            self.denoise_active.store(active, Ordering::Release);
            for (i, g) in dsp.chain.guards.iter().enumerate() {
                let st = &self.stage_stats[i];
                let latency = if g.enabled && !g.bypassed {
                    dsp.chain.stages[i].latency_samples()
                } else {
                    0
                };
                st.latency_samples.store(latency as u64, Ordering::Release);
                st.publish(g);
            }
            self.stats.latency_samples.store(
                dsp.chain.compute_latency_samples() as u64,
                Ordering::Release,
            );
        } else {
            self.denoise_active.store(false, Ordering::Release);
        }
    }

    /// Point the optional DeepFilterNet3 engine at `<data_dir>/models`.
    /// The next `apply_settings` with `denoise.high_quality` enabled loads a
    /// local `DeepFilterNet3/` model when present, else the embedded model.
    pub fn set_model_dir(&self, dir: Option<std::path::PathBuf>) {
        #[cfg(feature = "dfn")]
        {
            if let Ok(mut slot) = self.model_dir.lock() {
                *slot = dir;
            }
            if let Ok(mut slot) = self.dfn_model_dir.lock() {
                *slot = None;
            }
            self.dfn_loaded.store(false, Ordering::Release);
        }
        #[cfg(not(feature = "dfn"))]
        let _ = dir;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn is_denoise_active(&self) -> bool {
        self.enabled.load(Ordering::Acquire) && self.denoise_active.load(Ordering::Acquire)
    }

    pub fn latency_ms(&self) -> f32 {
        self.stats.latency_samples.load(Ordering::Acquire) as f32 * 1000.0 / SAMPLE_RATE as f32
    }

    /// Lock-free readout of the per-stage telemetry (no `dsp` lock).
    pub fn stage_stats(&self) -> &[StageAtomicStats; StageKind::COUNT] {
        &self.stage_stats
    }

    /// Process one 10 ms `f32` hop. Used by the engine and unit tests.
    pub fn process_hop(&self, buf: &mut [f32; HOP_SAMPLES]) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut dsp) = self.dsp.try_lock() else {
            // Never block or silence on rare concurrent contention.
            self.contention.fetch_add(1, Ordering::Relaxed);
            return;
        };
        dsp.chain.process_hop_locked(
            buf,
            &self.hot,
            &self.stats,
            &self.stage_stats,
            &self.input_level,
            &self.output_level,
        );
        self.denoise_active.store(
            is_denoise_active(&dsp.chain.params, &dsp.chain.guards),
            Ordering::Release,
        );
    }

    /// Process an `i16` block (48 kHz mono), typically 960 samples / 20 ms.
    /// When `enabled == false`, returns immediately with zero copy and zero DSP.
    pub fn process_phone_mic_i16(&self, samples: &mut [i16]) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut dsp) = self.dsp.try_lock() else {
            self.contention.fetch_add(1, Ordering::Relaxed);
            return;
        };
        dsp.process_i16(
            samples,
            &self.hot,
            &self.stats,
            &self.stage_stats,
            &self.input_level,
            &self.output_level,
        );
        self.denoise_active.store(
            is_denoise_active(&dsp.chain.params, &dsp.chain.guards),
            Ordering::Release,
        );
    }

    /// Pull meter data; the 4800-point FFT runs here on `self.meter`, never on
    /// the audio thread and never contending for `self.dsp`.
    pub fn meter_snapshot(&self) -> AudioMeterSnapshot {
        let enabled = self.is_enabled();
        let (input_rms, input_peak) = self.input_level.take();
        let (output_rms, output_peak) = self.output_level.take();
        let (spectrum_pre, spectrum_post) = match self.meter.lock() {
            Ok(mut analyzer) => analyzer.compute_spectrum(),
            Err(_) => ([0.0; meter::SPECTRUM_BINS], [0.0; meter::SPECTRUM_BINS]),
        };
        let latency_ms =
            self.stats.latency_samples.load(Ordering::Acquire) as f32 * 1000.0 / SAMPLE_RATE as f32;
        let cpu_load_pct = (self.stats.avg_hop_us() / 10_000.0 * 100.0).min(100.0);
        AudioMeterSnapshot {
            enabled,
            denoise_active: self.is_denoise_active(),
            latency_ms,
            input_rms,
            input_peak,
            output_rms,
            output_peak,
            cpu_load_pct,
            spectrum_pre: spectrum_pre.to_vec(),
            spectrum_post: spectrum_post.to_vec(),
        }
    }

    pub fn debug_snapshot(&self) -> AudioDebugSnapshot {
        let stages = StageKind::ALL
            .iter()
            .enumerate()
            .map(|(i, &kind)| {
                let st = &self.stage_stats[i];
                StageDebugInfo {
                    kind,
                    name: kind.as_str().to_string(),
                    enabled: st.enabled.load(Ordering::Acquire),
                    bypassed: st.bypassed.load(Ordering::Acquire),
                    bypass_reason: st.bypass_reason().map(|e| e.to_string()),
                    latency_samples: self.stage_stats[i].latency_samples.load(Ordering::Acquire)
                        as usize,
                    avg_us: st.avg_us(),
                    max_us: st.max_us.load(Ordering::Acquire),
                }
            })
            .collect();
        let latency_samples = self.stats.latency_samples.load(Ordering::Acquire) as usize;
        let dropped_frames = self
            .dsp
            .try_lock()
            .map(|dsp| dsp.chain.meter.dropped())
            .unwrap_or(0);
        AudioDebugSnapshot {
            enabled: self.is_enabled(),
            sample_rate: SAMPLE_RATE,
            hop_samples: HOP_SAMPLES,
            latency_samples,
            latency_ms: latency_samples as f32 * 1000.0 / SAMPLE_RATE as f32,
            frames_in: self.stats.frames_in.load(Ordering::Acquire),
            frames_out: self.stats.frames_out.load(Ordering::Acquire),
            underruns: 0,
            overruns: 0,
            dropped_frames,
            non_finite_resets: self.stats.non_finite_resets.load(Ordering::Acquire),
            try_lock_contentions: self.contention.load(Ordering::Relaxed),
            last_hop_us: self.stats.last_hop_us.load(Ordering::Acquire),
            avg_hop_us: self.stats.avg_hop_us(),
            max_hop_us: self.stats.max_hop_us.load(Ordering::Acquire),
            stages,
        }
    }

    pub fn reset(&self) {
        let mut denoise_active = false;
        if let Ok(mut dsp) = self.dsp.lock() {
            for s in dsp.chain.stages.iter_mut() {
                s.reset();
            }
            for g in dsp.chain.guards.iter_mut() {
                g.clear_bypass();
                g.sample_count = 0;
                g.total_us = 0;
                g.avg_us = 0.0;
                g.max_us = 0;
            }
            dsp.adapter.reset();
            dsp.chain.total_hop_us = 0;
            // Publish a fresh snapshot on the next hop after a reset.
            dsp.chain.hops_since_publish = PUBLISH_EVERY;
            denoise_active = self.enabled.load(Ordering::Acquire)
                && is_denoise_active(&dsp.chain.params, &dsp.chain.guards);
        }
        if let Ok(mut analyzer) = self.meter.lock() {
            analyzer.reset();
        }
        self.input_level.reset();
        self.output_level.reset();
        self.stats.reset();
        for st in self.stage_stats.iter() {
            st.reset();
        }
        self.denoise_active.store(denoise_active, Ordering::Release);
    }
}

fn is_denoise_active(params: &HotParams, guards: &[StageGuardState; StageKind::COUNT]) -> bool {
    let idx = StageKind::Denoise.index();
    params.chain.contains(&StageKind::Denoise)
        && params.denoise.enabled
        && guards[idx].enabled
        && !guards[idx].bypassed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::StageError;

    #[test]
    fn stage_atomic_stats_encode_bypass_reason_without_mutex() {
        let stats = StageAtomicStats::default();
        assert_eq!(stats.bypass_reason(), None);

        let mut state = StageGuardState::default();
        state.bypass(StageError::NonFinite);
        stats.publish(&state);
        assert_eq!(stats.bypass_reason(), Some(StageError::NonFinite));

        state.bypass(StageError::BudgetExceeded(1234));
        stats.publish(&state);
        assert_eq!(
            stats.bypass_reason(),
            Some(StageError::BudgetExceeded(1234))
        );

        state.bypass(StageError::Failed("injected"));
        stats.publish(&state);
        assert!(matches!(stats.bypass_reason(), Some(StageError::Failed(_))));

        state.clear_bypass();
        stats.publish(&state);
        assert_eq!(stats.bypass_reason(), None);
    }

    #[test]
    fn reset_preserves_denoise_active_for_enabled_engine() {
        let settings = AudioSettings {
            enabled: true,
            denoise: DenoiseParams {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let engine = AudioEngine::new(&settings);
        assert!(engine.is_denoise_active());
        engine.reset();
        assert!(engine.is_denoise_active());
    }
}
