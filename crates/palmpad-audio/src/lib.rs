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
pub mod record;
pub mod ring;
pub mod stage;
pub mod stages;

pub use debug::{
    AudioDebugSnapshot, DenoiseBackend, DenoiseDebugInfo, DfnModelSource, DfnStatus, StageDebugInfo,
};
use frame::{FrameAdapter, HOP_SAMPLES, SAMPLE_RATE};
use meter::meter_pair;
pub use meter::{
    AudioMeterSnapshot, LevelAccumulator, MeterProducer, SpectrumAnalyzer, SpectrumCapture,
    StageSpectrum,
};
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

    /// Install a prepared DeepFilterNet3 engine (control path only) and return
    /// the previous engine so it can be dropped outside the DSP lock.
    #[cfg(feature = "dfn")]
    fn install_dfn(&mut self, engine: crate::dfn::DfnEngine) -> Option<crate::dfn::DfnEngine> {
        if let Self::Denoise(stage) = self {
            stage.install_dfn(engine)
        } else {
            None
        }
    }

    #[cfg(feature = "dfn")]
    fn unload_dfn(&mut self) -> Option<crate::dfn::DfnEngine> {
        if let Self::Denoise(stage) = self {
            stage.unload_dfn()
        } else {
            None
        }
    }

    #[cfg(feature = "dfn")]
    fn retry_dfn(&mut self) -> bool {
        if let Self::Denoise(stage) = self {
            stage.retry_dfn()
        } else {
            false
        }
    }

    fn as_denoise(&self) -> Option<&DenoiseStage> {
        match self {
            Self::Denoise(stage) => Some(stage),
            _ => None,
        }
    }

    fn denoise_vad_prob(&self) -> Option<f32> {
        match self {
            Self::Denoise(stage) => stage.last_vad_prob(),
            _ => None,
        }
    }

    fn set_agc_vad_prob(&mut self, vad_prob: Option<f32>) {
        if let Self::Agc(stage) = self {
            stage.set_vad_prob(vad_prob);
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

const DFN_FB_NONE: u8 = 0;
const DFN_FB_BUDGET: u8 = 1;
const DFN_FB_INFER: u8 = 2;
const DFN_FB_NON_FINITE: u8 = 3;
const DFN_FB_LOAD: u8 = 4;

/// Lock-free denoiser backend/telemetry state published from the audio thread
/// or control path. `load_error` is only touched off the audio hot path.
#[derive(Debug)]
struct DenoiseAtomicStats {
    backend: AtomicU8,
    status: AtomicU8,
    model_source: AtomicU8,
    fallback_code: AtomicU8,
    fallback_payload: AtomicU64,
    last_lsnr_bits: AtomicU32,
    consecutive_overruns: AtomicU32,
    dfn_avg_us_bits: AtomicU32,
    dfn_max_us: AtomicU64,
    has_load_error: AtomicBool,
    load_error: Mutex<Option<String>>,
}

impl Default for DenoiseAtomicStats {
    fn default() -> Self {
        Self {
            backend: AtomicU8::new(DenoiseBackend::Nnnoiseless.as_u8()),
            status: AtomicU8::new(if DFN_AVAILABLE {
                DfnStatus::Disabled.as_u8()
            } else {
                DfnStatus::Unavailable.as_u8()
            }),
            model_source: AtomicU8::new(DfnModelSource::None.as_u8()),
            fallback_code: AtomicU8::new(DFN_FB_NONE),
            fallback_payload: AtomicU64::new(0),
            last_lsnr_bits: AtomicU32::new(f32::NAN.to_bits()),
            consecutive_overruns: AtomicU32::new(0),
            dfn_avg_us_bits: AtomicU32::new(0.0f32.to_bits()),
            dfn_max_us: AtomicU64::new(0),
            has_load_error: AtomicBool::new(false),
            load_error: Mutex::new(None),
        }
    }
}

impl DenoiseAtomicStats {
    fn publish_from_stage(
        &self,
        stage: &DenoiseStage,
        requested_hq: bool,
        loading: bool,
        model_present: bool,
    ) {
        let backend = stage.active_backend();
        let source = stage.dfn_source();
        let fallback = stage.dfn_fallback_reason();
        let has_load_error = self.has_load_error.load(Ordering::Acquire);
        let status = if !DFN_AVAILABLE {
            DfnStatus::Unavailable
        } else if !model_present {
            DfnStatus::ModelMissing
        } else if !requested_hq {
            DfnStatus::Disabled
        } else if backend == DenoiseBackend::DeepFilterNet3 {
            DfnStatus::Active
        } else if loading {
            DfnStatus::Loading
        } else if fallback.is_some() {
            DfnStatus::Fallback
        } else if has_load_error {
            DfnStatus::Error
        } else {
            DfnStatus::Disabled
        };

        self.backend.store(backend.as_u8(), Ordering::Release);
        self.status.store(status.as_u8(), Ordering::Release);
        self.model_source.store(
            if model_present {
                source.as_u8()
            } else {
                DfnModelSource::None.as_u8()
            },
            Ordering::Release,
        );
        match fallback {
            Some(stages::denoise::DfnFallbackReason::BudgetExceeded(us)) if model_present => {
                self.fallback_code.store(DFN_FB_BUDGET, Ordering::Release);
                self.fallback_payload.store(us, Ordering::Release);
            }
            Some(stages::denoise::DfnFallbackReason::InferenceError) if model_present => {
                self.fallback_code.store(DFN_FB_INFER, Ordering::Release);
                self.fallback_payload.store(0, Ordering::Release);
            }
            Some(stages::denoise::DfnFallbackReason::NonFinite) if model_present => {
                self.fallback_code
                    .store(DFN_FB_NON_FINITE, Ordering::Release);
                self.fallback_payload.store(0, Ordering::Release);
            }
            None if has_load_error && requested_hq && model_present => {
                self.fallback_code.store(DFN_FB_LOAD, Ordering::Release);
                self.fallback_payload.store(0, Ordering::Release);
            }
            _ => {
                self.fallback_code.store(DFN_FB_NONE, Ordering::Release);
                self.fallback_payload.store(0, Ordering::Release);
            }
        }
        let lsnr_bits = stage.last_lsnr_db().unwrap_or(f32::NAN).to_bits();
        self.last_lsnr_bits.store(lsnr_bits, Ordering::Release);
        self.consecutive_overruns
            .store(stage.dfn_consecutive_overruns(), Ordering::Release);
        self.dfn_avg_us_bits
            .store(stage.dfn_avg_us().to_bits(), Ordering::Release);
        self.dfn_max_us.store(stage.dfn_max_us(), Ordering::Release);
    }

    #[cfg(feature = "dfn")]
    fn set_load_error(&self, error: Option<String>) {
        self.has_load_error
            .store(error.is_some(), Ordering::Release);
        if let Ok(mut slot) = self.load_error.lock() {
            *slot = error;
        }
    }

    #[cfg(feature = "dfn")]
    fn mark_loading(&self) {
        if DFN_AVAILABLE {
            self.status
                .store(DfnStatus::Loading.as_u8(), Ordering::Release);
            self.fallback_code.store(DFN_FB_NONE, Ordering::Release);
            self.fallback_payload.store(0, Ordering::Release);
        }
    }

    fn last_lsnr(&self) -> Option<f32> {
        let value = f32::from_bits(self.last_lsnr_bits.load(Ordering::Acquire));
        value.is_finite().then_some(value)
    }

    fn to_debug_info(&self, requested_hq: bool) -> DenoiseDebugInfo {
        let code = self.fallback_code.load(Ordering::Acquire);
        let payload = self.fallback_payload.load(Ordering::Acquire);
        let fallback_reason = match code {
            DFN_FB_BUDGET => Some(format!("连续超时（末次 {payload} us）")),
            DFN_FB_INFER => Some("DeepFilterNet3 推理失败".to_string()),
            DFN_FB_NON_FINITE => Some("DeepFilterNet3 输出非有限数值".to_string()),
            DFN_FB_LOAD => self
                .load_error
                .lock()
                .ok()
                .and_then(|err| err.clone())
                .or_else(|| Some("模型加载失败".to_string())),
            _ => None,
        };
        DenoiseDebugInfo {
            available: DFN_AVAILABLE,
            requested_high_quality: requested_hq,
            backend: DenoiseBackend::from_u8(self.backend.load(Ordering::Acquire)),
            status: DfnStatus::from_u8(self.status.load(Ordering::Acquire)),
            model_source: DfnModelSource::from_u8(self.model_source.load(Ordering::Acquire)),
            fallback_reason,
            last_lsnr_db: self.last_lsnr(),
            consecutive_overruns: self.consecutive_overruns.load(Ordering::Acquire),
            dfn_avg_us: f32::from_bits(self.dfn_avg_us_bits.load(Ordering::Acquire)),
            dfn_max_us: self.dfn_max_us.load(Ordering::Acquire),
        }
    }
}

#[cfg(feature = "dfn")]
struct PreparedDfn {
    generation: u64,
    local_dir: Option<std::path::PathBuf>,
    engine: crate::dfn::DfnEngine,
}

#[cfg(feature = "dfn")]
struct DfnLoadError {
    generation: u64,
    message: String,
}

#[cfg(feature = "dfn")]
struct DfnLoaderState {
    generation: AtomicU64,
    loading: AtomicBool,
    ready: Mutex<Option<PreparedDfn>>,
    error: Mutex<Option<DfnLoadError>>,
}

#[cfg(feature = "dfn")]
impl Default for DfnLoaderState {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(0),
            loading: AtomicBool::new(false),
            ready: Mutex::new(None),
            error: Mutex::new(None),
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
    /// Per-stage recording taps; `None` when the recorder is not wired up.
    record: Option<record::RecordTaps>,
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
            record: None,
        }
    }

    #[cfg(feature = "dfn")]
    fn install_dfn(&mut self, engine: crate::dfn::DfnEngine) -> Option<crate::dfn::DfnEngine> {
        self.stages[StageKind::Denoise.index()].install_dfn(engine)
    }

    #[cfg(feature = "dfn")]
    fn unload_dfn(&mut self) -> Option<crate::dfn::DfnEngine> {
        self.stages[StageKind::Denoise.index()].unload_dfn()
    }

    #[cfg(feature = "dfn")]
    fn retry_dfn(&mut self) -> bool {
        self.stages[StageKind::Denoise.index()].retry_dfn()
    }

    fn denoise_stage(&self) -> Option<&DenoiseStage> {
        self.stages[StageKind::Denoise.index()].as_denoise()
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

    fn node_views(
        &self,
        chain: &[StageKind; StageKind::COUNT],
    ) -> [record::NodeView; StageKind::COUNT] {
        std::array::from_fn(|position| {
            let idx = chain[position].index();
            let guard = &self.guards[idx];
            record::NodeView {
                enabled: guard.enabled,
                bypassed: guard.bypassed,
                latency_samples: self.stages[idx].latency_samples() as u64,
            }
        })
    }

    fn process_hop_locked(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        stream_epoch: Option<u64>,
        spectrum_capture: &AtomicU8,
        hot: &AtomicHotParams,
        stats: &EngineAtomicStats,
        stage_stats: &[StageAtomicStats; StageKind::COUNT],
        denoise_stats: &DenoiseAtomicStats,
        dfn_loading: bool,
        dfn_model_present: bool,
        input_level: &LevelAccumulator,
        output_level: &LevelAccumulator,
    ) {
        let capture_mode = SpectrumCapture::from_u8(spectrum_capture.load(Ordering::Acquire));
        let version = hot.version.load(Ordering::Acquire);
        if version != self.last_version {
            let params = hot.load();
            self.sync_params(params);
            self.last_version = version;
        }
        let chain = self.params.chain;
        let start = Instant::now();
        let mut capture = false;
        if let Some(epoch) = stream_epoch {
            if self.record.as_ref().is_some_and(|record| record.is_armed()) {
                let views = self.node_views(&chain);
                if let Some(record) = self.record.as_mut() {
                    capture = record.begin_hop(epoch, &chain, &views);
                    if capture {
                        // Raw is captured before sanitization and before any node.
                        record.push(0, buf);
                    }
                }
            }
        }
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

        let mut hop_vad: Option<f32> = None;
        for (position, &kind) in chain.iter().enumerate() {
            let idx = kind.index();
            let state = &mut self.guards[idx];
            if state.enabled && !state.bypassed {
                if kind == StageKind::Agc {
                    self.stages[idx].set_agc_vad_prob(hop_vad);
                }
                if self
                    .guard
                    .run(self.stages[idx].as_stage(), state, buf, None)
                    .is_err()
                {
                    stats.non_finite_resets.fetch_add(1, Ordering::Relaxed);
                } else {
                    if kind == StageKind::Denoise {
                        hop_vad = self.stages[idx].denoise_vad_prob();
                    }
                    if capture_mode == SpectrumCapture::AllStages {
                        self.meter.push_stage(kind, buf);
                    }
                }
            }
            // Only nodes that actually executed this segment have a tap;
            // disabled and bypassed nodes are not recorded.
            if capture {
                if let Some(record) = self.record.as_mut() {
                    record.push_node(position, buf);
                }
            }
        }

        // Push pre/post hops only after the chain so the two rings stay aligned.
        if capture_mode != SpectrumCapture::Off {
            self.meter.push(&pre, buf);
        }
        if capture {
            let views = self.node_views(&chain);
            if let Some(record) = self.record.as_mut() {
                record.push_output(buf);
                record.finish_hop(&views);
            }
        }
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
        if let Some(denoise) = self.denoise_stage() {
            denoise_stats.publish_from_stage(
                denoise,
                self.params.denoise.high_quality,
                dfn_loading,
                dfn_model_present,
            );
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
        stream_epoch: Option<u64>,
        spectrum_capture: &AtomicU8,
        hot: &AtomicHotParams,
        stats: &EngineAtomicStats,
        stage_stats: &[StageAtomicStats; StageKind::COUNT],
        denoise_stats: &DenoiseAtomicStats,
        dfn_loading: bool,
        dfn_model_present: bool,
        input_level: &LevelAccumulator,
        output_level: &LevelAccumulator,
    ) {
        let DspState { chain, adapter } = self;
        adapter.process_i16_in_place(samples, |hop| {
            chain.process_hop_locked(
                hop,
                stream_epoch,
                spectrum_capture,
                hot,
                stats,
                stage_stats,
                denoise_stats,
                dfn_loading,
                dfn_model_present,
                input_level,
                output_level,
            )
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
    /// Lock-free mirror of whether a valid local DeepFilterNet3 model exists.
    dfn_model_present: AtomicBool,
    /// Local model directory the installed engine was loaded from (`None`
    /// means the embedded model). Lets a newly imported local model replace
    /// the embedded one on the next settings apply.
    #[cfg(feature = "dfn")]
    dfn_model_dir: Mutex<Option<std::path::PathBuf>>,
    /// Local model directory currently being loaded on the background thread.
    #[cfg(feature = "dfn")]
    dfn_pending_local: Mutex<Option<std::path::PathBuf>>,
    /// Background loader state so `apply_settings` / `new` never stall on ONNX init.
    #[cfg(feature = "dfn")]
    dfn_loader: std::sync::Arc<DfnLoaderState>,
    hot: AtomicHotParams,
    spectrum_capture: AtomicU8,
    contention: AtomicU64,
    dsp: Mutex<DspState>,
    meter: Mutex<SpectrumAnalyzer>,
    /// Pipeline-recorder writer thread; `None` until `set_record_dir` wires
    /// it up. The recorder is desktop-only and off until armed.
    recorder: Mutex<Option<record::RecorderHandle>>,
    record_armed: AtomicBool,
    input_level: LevelAccumulator,
    output_level: LevelAccumulator,
    stats: EngineAtomicStats,
    stage_stats: [StageAtomicStats; StageKind::COUNT],
    denoise_stats: DenoiseAtomicStats,
}

impl AudioEngine {
    pub fn new(settings: &AudioSettings) -> Self {
        let s = settings.clone().sanitized();
        let hot = AtomicHotParams::new(&s);
        let params = hot.load();
        let (producer, analyzer) = meter_pair();
        let stage_stats = std::array::from_fn(|_| StageAtomicStats::default());
        let denoise_stats = DenoiseAtomicStats::default();
        let dsp = DspState::new(params, producer);
        let denoise_active = s.enabled
            && params.chain.contains(&StageKind::Denoise)
            && params.denoise.enabled
            && !dsp.chain.guards[StageKind::Denoise.index()].bypassed;
        for (g, st) in dsp.chain.guards.iter().zip(stage_stats.iter()) {
            st.publish(g);
        }
        if let Some(denoise) = dsp.chain.denoise_stage() {
            denoise_stats.publish_from_stage(denoise, s.denoise.high_quality, false, false);
        }
        let latency = dsp.chain.compute_latency_samples();
        Self {
            enabled: AtomicBool::new(s.enabled),
            denoise_active: AtomicBool::new(denoise_active),
            #[cfg(feature = "dfn")]
            model_dir: Mutex::new(None),
            #[cfg(feature = "dfn")]
            dfn_loaded: AtomicBool::new(false),
            dfn_model_present: AtomicBool::new(false),
            #[cfg(feature = "dfn")]
            dfn_model_dir: Mutex::new(None),
            #[cfg(feature = "dfn")]
            dfn_pending_local: Mutex::new(None),
            #[cfg(feature = "dfn")]
            dfn_loader: std::sync::Arc::new(DfnLoaderState::default()),
            hot,
            spectrum_capture: AtomicU8::new(SpectrumCapture::PrePost as u8),
            contention: AtomicU64::new(0),
            dsp: Mutex::new(dsp),
            meter: Mutex::new(analyzer),
            recorder: Mutex::new(None),
            record_armed: AtomicBool::new(false),
            input_level: LevelAccumulator::default(),
            output_level: LevelAccumulator::default(),
            stats: EngineAtomicStats {
                latency_samples: AtomicU64::new(latency as u64),
                ..Default::default()
            },
            stage_stats,
            denoise_stats,
        }
    }

    #[cfg(feature = "dfn")]
    fn spawn_dfn_load(
        &self,
        models_dir: Option<std::path::PathBuf>,
        want_local: Option<std::path::PathBuf>,
    ) {
        let generation = self.dfn_loader.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut pending) = self.dfn_pending_local.lock() {
            *pending = want_local.clone();
        }
        let stale_ready = self.dfn_loader.ready.lock().ok().and_then(|mut s| s.take());
        drop(stale_ready);
        if let Ok(mut err_slot) = self.dfn_loader.error.lock() {
            *err_slot = None;
        }
        self.denoise_stats.set_load_error(None);
        self.dfn_loader.loading.store(true, Ordering::Release);
        self.denoise_stats.mark_loading();

        let loader = std::sync::Arc::clone(&self.dfn_loader);
        let spawned = std::thread::Builder::new()
            .name("palmpad-dfn-load".to_string())
            .spawn(move || {
                let result = crate::dfn::DfnEngine::load(models_dir.as_deref());
                if loader.generation.load(Ordering::Acquire) != generation {
                    return;
                }
                match result {
                    Ok(engine) => {
                        if let Ok(mut slot) = loader.ready.lock() {
                            *slot = Some(PreparedDfn {
                                generation,
                                local_dir: want_local,
                                engine,
                            });
                        }
                    }
                    Err(crate::dfn::DfnLoadFailure::ModelMissing) => {
                        if let Ok(mut slot) = loader.error.lock() {
                            *slot = None;
                        }
                    }
                    Err(crate::dfn::DfnLoadFailure::Invalid(message)) => {
                        if let Ok(mut slot) = loader.error.lock() {
                            *slot = Some(DfnLoadError {
                                generation,
                                message,
                            });
                        }
                    }
                }
                if loader.generation.load(Ordering::Acquire) == generation {
                    loader.loading.store(false, Ordering::Release);
                }
            });
        if let Err(error) = spawned {
            self.dfn_loader.loading.store(false, Ordering::Release);
            let message = format!("cannot spawn DeepFilterNet3 loader thread: {error}");
            self.denoise_stats.set_load_error(Some(message));
            self.denoise_stats
                .status
                .store(DfnStatus::Error.as_u8(), Ordering::Release);
            self.denoise_stats
                .fallback_code
                .store(DFN_FB_LOAD, Ordering::Release);
        }
    }

    #[cfg(feature = "dfn")]
    fn cancel_dfn_load(&self) {
        self.dfn_loader.generation.fetch_add(1, Ordering::AcqRel);
        self.dfn_loader.loading.store(false, Ordering::Release);
        let stale_ready = self.dfn_loader.ready.lock().ok().and_then(|mut s| s.take());
        drop(stale_ready);
        if let Ok(mut err_slot) = self.dfn_loader.error.lock() {
            *err_slot = None;
        }
        if let Ok(mut pending) = self.dfn_pending_local.lock() {
            *pending = None;
        }
        self.denoise_stats.set_load_error(None);
    }

    /// Check whether a valid local DeepFilterNet3 model directory exists.
    pub fn has_dfn_model(&self) -> bool {
        #[cfg(feature = "dfn")]
        {
            let present = self
                .model_dir
                .lock()
                .ok()
                .and_then(|dir| dir.as_deref().and_then(crate::dfn::resolve_model_dir))
                .is_some();
            self.dfn_model_present.store(present, Ordering::Release);
            present
        }
        #[cfg(not(feature = "dfn"))]
        {
            false
        }
    }

    /// Unload any installed DeepFilterNet3 engine, cancel in-flight loads,
    /// fall back to `nnnoiseless`, and drop the old graph outside `self.dsp`.
    pub fn unload_dfn(&self) {
        #[cfg(feature = "dfn")]
        {
            self.cancel_dfn_load();
            self.dfn_loaded.store(false, Ordering::Release);
            self.dfn_model_present.store(false, Ordering::Release);
            if let Ok(mut slot) = self.dfn_model_dir.lock() {
                *slot = None;
            }
            let old_engine = if let Ok(mut dsp) = self.dsp.lock() {
                let old = dsp.chain.unload_dfn();
                let params = self.hot.load();
                dsp.chain.hops_since_publish = PUBLISH_EVERY;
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
                if let Some(denoise) = dsp.chain.denoise_stage() {
                    self.denoise_stats.publish_from_stage(
                        denoise,
                        params.denoise.high_quality,
                        false,
                        false,
                    );
                }
                old
            } else {
                None
            };
            drop(old_engine);
        }
    }

    /// Re-scan the configured `model_dir` on disk and synchronize engine state
    /// (loading on demand if present and requested, unloading if removed).
    pub fn refresh_dfn_model_status(&self) {
        #[cfg(feature = "dfn")]
        {
            let models_dir = self.model_dir.lock().ok().and_then(|dir| dir.clone());
            let want_local = models_dir
                .as_deref()
                .and_then(crate::dfn::resolve_model_dir);
            let Some(local_dir) = want_local else {
                self.unload_dfn();
                return;
            };
            self.dfn_model_present.store(true, Ordering::Release);
            let want_hq = self.hot.denoise_hq.load(Ordering::Acquire);
            if want_hq {
                let loaded_local = self.dfn_model_dir.lock().ok().and_then(|dir| dir.clone());
                let pending_local = self
                    .dfn_pending_local
                    .lock()
                    .ok()
                    .and_then(|dir| dir.clone());
                let is_loaded = self.dfn_loaded.load(Ordering::Acquire);
                let is_loading = self.dfn_loader.loading.load(Ordering::Acquire);
                let need_load = (!is_loaded && !is_loading)
                    || (is_loaded && loaded_local.as_ref() != Some(&local_dir))
                    || (is_loading && pending_local.as_ref() != Some(&local_dir));
                if need_load {
                    self.spawn_dfn_load(models_dir, Some(local_dir));
                }
            }
            if let Ok(dsp) = self.dsp.try_lock() {
                if let Some(denoise) = dsp.chain.denoise_stage() {
                    self.denoise_stats.publish_from_stage(
                        denoise,
                        want_hq,
                        self.is_dfn_loading(),
                        true,
                    );
                }
            }
        }
    }

    /// True while a background DeepFilterNet3 load is currently running.
    pub fn is_dfn_loading(&self) -> bool {
        #[cfg(feature = "dfn")]
        {
            self.dfn_loader.loading.load(Ordering::Acquire)
        }
        #[cfg(not(feature = "dfn"))]
        false
    }

    /// Non-blocking poll for a completed background DeepFilterNet3 load.
    /// Installs the prepared engine under `self.dsp` and drops any replaced
    /// engine only after releasing the lock. Returns `true` if a new engine
    /// was installed.
    pub fn poll_dfn_loader(&self) -> bool {
        #[cfg(not(feature = "dfn"))]
        {
            false
        }
        #[cfg(feature = "dfn")]
        {
            let ready = self
                .dfn_loader
                .ready
                .try_lock()
                .ok()
                .and_then(|mut slot| slot.take());
            if let Some(prepared) = ready {
                let current_gen = self.dfn_loader.generation.load(Ordering::Acquire);
                let want_hq = self.hot.denoise_hq.load(Ordering::Acquire);
                if prepared.generation != current_gen || !want_hq {
                    drop(prepared);
                    return false;
                }
                let old_engine = if let Ok(mut dsp) = self.dsp.lock() {
                    let old = dsp.chain.install_dfn(prepared.engine);
                    let params = self.hot.load();
                    dsp.chain.sync_params(params);
                    dsp.chain.hops_since_publish = PUBLISH_EVERY;
                    self.dfn_loaded.store(true, Ordering::Release);
                    if let Ok(mut slot) = self.dfn_model_dir.lock() {
                        *slot = prepared.local_dir;
                    }
                    self.denoise_stats.set_load_error(None);
                    let active = self.enabled.load(Ordering::Acquire)
                        && is_denoise_active(&params, &dsp.chain.guards);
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
                    if let Some(denoise) = dsp.chain.denoise_stage() {
                        self.denoise_stats.publish_from_stage(
                            denoise,
                            params.denoise.high_quality,
                            self.dfn_loader.loading.load(Ordering::Acquire),
                            true,
                        );
                    }
                    old
                } else {
                    Some(prepared.engine)
                };
                // Drop the previous (or rejected) tract graph outside the DSP lock.
                drop(old_engine);
                return true;
            }
            let load_err = self
                .dfn_loader
                .error
                .try_lock()
                .ok()
                .and_then(|mut slot| slot.take());
            if let Some(err) = load_err {
                if err.generation == self.dfn_loader.generation.load(Ordering::Acquire) {
                    self.denoise_stats.set_load_error(Some(err.message));
                    if let Ok(dsp) = self.dsp.try_lock() {
                        if let Some(denoise) = dsp.chain.denoise_stage() {
                            self.denoise_stats.publish_from_stage(
                                denoise,
                                self.hot.denoise_hq.load(Ordering::Acquire),
                                false,
                                self.dfn_model_present.load(Ordering::Acquire),
                            );
                        }
                    } else if self.hot.denoise_hq.load(Ordering::Acquire) {
                        self.denoise_stats
                            .status
                            .store(DfnStatus::Error.as_u8(), Ordering::Release);
                        self.denoise_stats
                            .fallback_code
                            .store(DFN_FB_LOAD, Ordering::Release);
                    }
                }
            }
            false
        }
    }

    /// Clear a previous fallback state and re-arm DeepFilterNet3 (via cheap
    /// template clone reset when loaded, or a fresh background load otherwise).
    pub fn retry_dfn(&self) {
        #[cfg(feature = "dfn")]
        {
            if !self.hot.denoise_hq.load(Ordering::Acquire) {
                return;
            }
            if !self.has_dfn_model() {
                self.unload_dfn();
                return;
            }
            let mut need_load = false;
            if let Ok(mut dsp) = self.dsp.lock() {
                if dsp.chain.retry_dfn() {
                    let params = self.hot.load();
                    dsp.chain.hops_since_publish = PUBLISH_EVERY;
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
                    if let Some(denoise) = dsp.chain.denoise_stage() {
                        self.denoise_stats.publish_from_stage(
                            denoise,
                            params.denoise.high_quality,
                            false,
                            true,
                        );
                    }
                } else {
                    need_load = true;
                }
            }
            if need_load {
                let models_dir = self.model_dir.lock().ok().and_then(|dir| dir.clone());
                let want_local = models_dir
                    .as_deref()
                    .and_then(crate::dfn::resolve_model_dir);
                if want_local.is_some() {
                    self.spawn_dfn_load(models_dir, want_local);
                }
            }
        }
    }

    /// Wait until any in-flight background DeepFilterNet3 load finishes and is
    /// installed (for tests and offline tools).
    #[cfg(feature = "dfn")]
    pub fn wait_for_dfn_load(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if self.poll_dfn_loader() {
                return true;
            }
            if !self.dfn_loader.loading.load(Ordering::Acquire) {
                let _ = self.poll_dfn_loader();
                return self.dfn_loaded.load(Ordering::Acquire);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    pub fn apply_settings(&self, settings: &AudioSettings) {
        let s = settings.clone().sanitized();
        self.hot.store(&s);
        self.enabled.store(s.enabled, Ordering::Release);
        #[cfg(feature = "dfn")]
        let model_present = {
            let models_dir = self.model_dir.lock().ok().and_then(|dir| dir.clone());
            let want_local = models_dir
                .as_deref()
                .and_then(crate::dfn::resolve_model_dir);
            let present = want_local.is_some();
            self.dfn_model_present.store(present, Ordering::Release);
            if !present {
                self.cancel_dfn_load();
            } else if s.denoise.high_quality {
                let loaded_local = self.dfn_model_dir.lock().ok().and_then(|dir| dir.clone());
                let pending_local = self
                    .dfn_pending_local
                    .lock()
                    .ok()
                    .and_then(|dir| dir.clone());
                let is_loaded = self.dfn_loaded.load(Ordering::Acquire);
                let is_loading = self.dfn_loader.loading.load(Ordering::Acquire);
                let need_load = (!is_loaded && !is_loading)
                    || (is_loaded && want_local != loaded_local)
                    || (is_loading && want_local != pending_local);
                if need_load {
                    self.spawn_dfn_load(models_dir, want_local);
                }
            } else {
                self.cancel_dfn_load();
            }
            present
        };
        #[cfg(not(feature = "dfn"))]
        let model_present = false;
        let old_engine = if let Ok(mut dsp) = self.dsp.lock() {
            let old = if !model_present {
                #[cfg(feature = "dfn")]
                {
                    self.dfn_loaded.store(false, Ordering::Release);
                    if let Ok(mut slot) = self.dfn_model_dir.lock() {
                        *slot = None;
                    }
                    dsp.chain.unload_dfn()
                }
                #[cfg(not(feature = "dfn"))]
                {
                    None
                }
            } else {
                None
            };
            if !s.enabled {
                if let Some(record) = dsp.chain.record.as_mut() {
                    record.stop_for_disabled();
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
            if let Some(denoise) = dsp.chain.denoise_stage() {
                self.denoise_stats.publish_from_stage(
                    denoise,
                    params.denoise.high_quality,
                    self.is_dfn_loading(),
                    model_present,
                );
            }
            self.stats.latency_samples.store(
                dsp.chain.compute_latency_samples() as u64,
                Ordering::Release,
            );
            old
        } else {
            self.denoise_active.store(false, Ordering::Release);
            None
        };
        drop(old_engine);
    }

    /// Point the optional DeepFilterNet3 engine at `<data_dir>/models`.
    /// Scans immediately so `DfnStatus::ModelMissing` reflects disk state.
    pub fn set_model_dir(&self, dir: Option<std::path::PathBuf>) {
        #[cfg(feature = "dfn")]
        {
            let present = dir
                .as_deref()
                .and_then(crate::dfn::resolve_model_dir)
                .is_some();
            if let Ok(mut slot) = self.model_dir.lock() {
                *slot = dir;
            }
            if let Ok(mut slot) = self.dfn_model_dir.lock() {
                *slot = None;
            }
            self.dfn_loaded.store(false, Ordering::Release);
            self.dfn_model_present.store(present, Ordering::Release);
            if let Ok(dsp) = self.dsp.try_lock() {
                if let Some(denoise) = dsp.chain.denoise_stage() {
                    self.denoise_stats.publish_from_stage(
                        denoise,
                        self.hot.denoise_hq.load(Ordering::Acquire),
                        self.is_dfn_loading(),
                        present,
                    );
                }
            }
        }
        #[cfg(not(feature = "dfn"))]
        let _ = dir;
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn spectrum_capture(&self) -> SpectrumCapture {
        SpectrumCapture::from_u8(self.spectrum_capture.load(Ordering::Acquire))
    }

    /// Switch spectrum capture mode. Transitioning to/from `Off` drains and
    /// zeroes the entire analyzer; switching between `PrePost` and `AllStages`
    /// resets only the per-stage channels. Never touches `self.dsp`.
    pub fn set_spectrum_capture(&self, mode: SpectrumCapture) {
        let prev =
            SpectrumCapture::from_u8(self.spectrum_capture.swap(mode as u8, Ordering::AcqRel));
        if prev == mode {
            return;
        }
        if let Ok(mut analyzer) = self.meter.lock() {
            if mode == SpectrumCapture::Off || prev == SpectrumCapture::Off {
                analyzer.reset();
            } else {
                analyzer.reset_stages();
            }
        }
    }

    /// Wire up the pipeline recorder under `dir` (typically
    /// `<data_dir>/audio-recordings`). Recording stays off until
    /// `set_recording_enabled(true)`. Idempotent.
    pub fn set_record_dir(&self, dir: std::path::PathBuf) {
        let mut slot = self
            .recorder
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_some() {
            return;
        }
        let armed = self.record_armed.load(Ordering::Acquire);
        let (mut taps, handle) = record::recorder_pair(dir);
        taps.set_armed(armed);
        if let Ok(mut dsp) = self.dsp.lock() {
            dsp.chain.record = Some(taps);
        }
        *slot = Some(handle);
    }

    /// Arm or disarm automatic recording. When armed, the next real mic
    /// stream opens a session; disarming finalizes an open session.
    pub fn set_recording_enabled(&self, armed: bool) {
        self.record_armed.store(armed, Ordering::Release);
        if let Ok(mut dsp) = self.dsp.lock() {
            if let Some(record) = dsp.chain.record.as_mut() {
                record.set_armed(armed);
            }
        }
    }

    pub fn recording_armed(&self) -> bool {
        self.record_armed.load(Ordering::Acquire)
    }

    /// Snapshot for the desktop UI. Never touches the DSP lock.
    pub fn recording_status(&self) -> record::RecordingStatus {
        let mut status = self
            .recorder
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(record::RecorderHandle::status))
            .unwrap_or_default();
        status.armed = self.recording_armed();
        status
    }

    /// Close the recording session for a released microphone lease epoch.
    /// Late or mismatched epochs are ignored.
    pub fn end_recording_stream(&self, epoch: u64) {
        if let Ok(mut dsp) = self.dsp.lock() {
            if let Some(record) = dsp.chain.record.as_mut() {
                record.end_stream(epoch, record::StopReason::StreamEnded);
            }
        }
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
            None,
            &self.spectrum_capture,
            &self.hot,
            &self.stats,
            &self.stage_stats,
            &self.denoise_stats,
            self.is_dfn_loading(),
            self.dfn_model_present.load(Ordering::Acquire),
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
        self.process_phone_mic_i16_scoped(samples, None);
    }

    /// Process a block tagged with the microphone lease epoch. Recording
    /// sessions start with the first hop of an armed epoch and are ended by
    /// the matching lease release, never by a silence timer.
    pub fn process_phone_mic_i16_stream(&self, samples: &mut [i16], stream_epoch: u64) {
        self.process_phone_mic_i16_scoped(samples, Some(stream_epoch));
    }

    fn process_phone_mic_i16_scoped(&self, samples: &mut [i16], stream_epoch: Option<u64>) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let Ok(mut dsp) = self.dsp.try_lock() else {
            self.contention.fetch_add(1, Ordering::Relaxed);
            return;
        };
        dsp.process_i16(
            samples,
            stream_epoch,
            &self.spectrum_capture,
            &self.hot,
            &self.stats,
            &self.stage_stats,
            &self.denoise_stats,
            self.is_dfn_loading(),
            self.dfn_model_present.load(Ordering::Acquire),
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
        let _ = self.poll_dfn_loader();
        let enabled = self.is_enabled();
        let capture_mode = self.spectrum_capture();
        let (input_rms, input_peak) = self.input_level.take();
        let (output_rms, output_peak) = self.output_level.take();
        let active_stages: Vec<StageKind> = if enabled && capture_mode == SpectrumCapture::AllStages
        {
            self.hot
                .chain
                .iter()
                .filter_map(|slot| {
                    let kind = StageKind::ALL
                        .get(slot.load(Ordering::Acquire) as usize)
                        .copied()?;
                    let st = &self.stage_stats[kind.index()];
                    (st.enabled.load(Ordering::Acquire) && !st.bypassed.load(Ordering::Acquire))
                        .then_some(kind)
                })
                .collect()
        } else {
            Vec::new()
        };
        let (spectrum_pre, spectrum_post, stage_spectra) = match capture_mode {
            SpectrumCapture::Off => (
                [0.0; meter::SPECTRUM_BINS],
                [0.0; meter::SPECTRUM_BINS],
                Vec::new(),
            ),
            SpectrumCapture::PrePost => match self.meter.lock() {
                Ok(mut analyzer) => {
                    let (pre, post) = analyzer.compute_spectrum();
                    (pre, post, Vec::new())
                }
                Err(_) => (
                    [0.0; meter::SPECTRUM_BINS],
                    [0.0; meter::SPECTRUM_BINS],
                    Vec::new(),
                ),
            },
            SpectrumCapture::AllStages => match self.meter.lock() {
                Ok(mut analyzer) => {
                    if enabled {
                        analyzer.compute_spectra(&active_stages)
                    } else {
                        let (pre, post) = analyzer.compute_spectrum();
                        (pre, post, Vec::new())
                    }
                }
                Err(_) => (
                    [0.0; meter::SPECTRUM_BINS],
                    [0.0; meter::SPECTRUM_BINS],
                    Vec::new(),
                ),
            },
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
            stage_spectra,
            denoise_backend: DenoiseBackend::from_u8(
                self.denoise_stats.backend.load(Ordering::Acquire),
            ),
            dfn_status: DfnStatus::from_u8(self.denoise_stats.status.load(Ordering::Acquire)),
            dfn_lsnr_db: self.denoise_stats.last_lsnr(),
        }
    }

    pub fn debug_snapshot(&self) -> AudioDebugSnapshot {
        let _ = self.poll_dfn_loader();
        let requested_hq = self.hot.denoise_hq.load(Ordering::Acquire);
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
            denoise: self.denoise_stats.to_debug_info(requested_hq),
        }
    }

    pub fn reset(&self) {
        let mut denoise_active = false;
        if let Ok(mut dsp) = self.dsp.lock() {
            if let Some(record) = dsp.chain.record.as_mut() {
                record.end_all(record::StopReason::Reset);
            }
            for s in dsp.chain.stages.iter_mut() {
                s.reset();
            }
            for g in dsp.chain.guards.iter_mut() {
                g.clear_bypass();
                g.sample_count = 0;
                g.total_us = 0;
                g.avg_us = 0.0;
                g.max_us = 0;
                g.consecutive_overruns = 0;
            }
            dsp.adapter.reset();
            dsp.chain.total_hop_us = 0;
            // Publish a fresh snapshot on the next hop after a reset.
            dsp.chain.hops_since_publish = PUBLISH_EVERY;
            if let Some(denoise) = dsp.chain.denoise_stage() {
                self.denoise_stats.publish_from_stage(
                    denoise,
                    self.hot.denoise_hq.load(Ordering::Acquire),
                    self.is_dfn_loading(),
                    self.dfn_model_present.load(Ordering::Acquire),
                );
            }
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

    #[test]
    fn meter_snapshot_reports_active_stages_in_chain_order_and_skips_disabled() {
        let mut settings = AudioSettings {
            enabled: true,
            chain: vec![StageKind::Denoise, StageKind::Hpf],
            ..Default::default()
        };
        settings.hpf = HpfParams {
            enabled: true,
            cutoff_hz: 120.0,
        };
        settings.denoise = DenoiseParams {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: false,
            ..Default::default()
        };
        settings.agc.enabled = false;
        settings.limiter.enabled = false;
        let engine = AudioEngine::new(&settings);
        assert_eq!(engine.spectrum_capture(), SpectrumCapture::PrePost);
        let mut seed = 0x1234_5678u64;
        let mut feed = |count: usize| {
            for _ in 0..count {
                let mut hop: [f32; HOP_SAMPLES] = std::array::from_fn(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    0.15 * (((seed % 2000) as f32 / 1000.0) - 1.0)
                });
                engine.process_hop(&mut hop);
            }
        };

        // Default PrePost computes pre/post without per-stage spectra.
        feed(16);
        let prepost = engine.meter_snapshot();
        assert!(prepost.spectrum_pre.iter().any(|&v| v > 0.0));
        assert!(prepost.spectrum_post.iter().any(|&v| v > 0.0));
        assert!(prepost.stage_spectra.is_empty());

        // AllStages tracks active stages in chain order.
        engine.set_spectrum_capture(SpectrumCapture::AllStages);
        feed(16);
        let snapshot = engine.meter_snapshot();
        let kinds: Vec<StageKind> = snapshot.stage_spectra.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, vec![StageKind::Denoise, StageKind::Hpf]);
        assert_eq!(snapshot.stage_spectra[0].bins.len(), meter::SPECTRUM_BINS);
        assert_ne!(snapshot.stage_spectra[0].bins, snapshot.spectrum_pre);

        // Disabling Hpf drops its spectrum line immediately.
        settings.hpf.enabled = false;
        engine.apply_settings(&settings);
        let snapshot_after = engine.meter_snapshot();
        let kinds_after: Vec<StageKind> = snapshot_after
            .stage_spectra
            .iter()
            .map(|s| s.kind)
            .collect();
        assert_eq!(kinds_after, vec![StageKind::Denoise]);

        // Switching Off drops and zeroes all spectrum buffers and skips capture.
        engine.set_spectrum_capture(SpectrumCapture::Off);
        feed(16);
        let off = engine.meter_snapshot();
        assert!(off.spectrum_pre.iter().all(|&v| v == 0.0));
        assert!(off.spectrum_post.iter().all(|&v| v == 0.0));
        assert!(off.stage_spectra.is_empty());

        // Re-enabling AllStages without feeding new hops must stay silent.
        engine.set_spectrum_capture(SpectrumCapture::AllStages);
        let reenabled = engine.meter_snapshot();
        assert!(reenabled.spectrum_pre.iter().all(|&v| v == 0.0));
        assert!(reenabled.spectrum_post.iter().all(|&v| v == 0.0));
        assert!(reenabled
            .stage_spectra
            .iter()
            .all(|s| s.bins.iter().all(|&v| v == 0.0)));
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn dfn_missing_model_stays_on_nnnoiseless_with_model_missing_status() {
        let mut settings = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        settings.denoise.high_quality = true;
        let engine = AudioEngine::new(&settings);
        assert!(!engine.has_dfn_model());
        assert!(!engine.is_dfn_loading());

        let dbg = engine.debug_snapshot();
        assert!(dbg.denoise.available);
        assert!(dbg.denoise.requested_high_quality);
        assert_eq!(dbg.denoise.backend, DenoiseBackend::Nnnoiseless);
        assert_eq!(dbg.denoise.status, DfnStatus::ModelMissing);
        assert_eq!(dbg.denoise.model_source, DfnModelSource::None);
        assert_eq!(dbg.latency_samples, 480);

        engine.apply_settings(&settings);
        assert!(!engine.is_dfn_loading());
        assert_eq!(
            engine.debug_snapshot().denoise.status,
            DfnStatus::ModelMissing
        );
    }

    #[cfg(feature = "dfn")]
    #[test]
    fn dfn_installed_engine_updates_snapshots_and_gates_agc() {
        let mut settings = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        settings.denoise.high_quality = true;
        settings.agc.enabled = true;
        let engine = AudioEngine::new(&settings);
        let model = crate::dfn::DfnEngine::load_for_tests().expect("test model");
        engine.dfn_model_present.store(true, Ordering::Release);
        engine.dfn_loaded.store(true, Ordering::Release);
        let old = {
            let mut dsp = engine.dsp.lock().unwrap();
            let old = dsp.chain.install_dfn(model);
            let params = engine.hot.load();
            dsp.chain.sync_params(params);
            for (i, g) in dsp.chain.guards.iter().enumerate() {
                let st = &engine.stage_stats[i];
                let latency = if g.enabled && !g.bypassed {
                    dsp.chain.stages[i].latency_samples()
                } else {
                    0
                };
                st.latency_samples.store(latency as u64, Ordering::Release);
                st.publish(g);
            }
            engine.stats.latency_samples.store(
                dsp.chain.compute_latency_samples() as u64,
                Ordering::Release,
            );
            if let Some(denoise) = dsp.chain.denoise_stage() {
                engine
                    .denoise_stats
                    .publish_from_stage(denoise, true, false, true);
            }
            old
        };
        drop(old);

        let dbg = engine.debug_snapshot();
        assert!(dbg.denoise.available);
        assert!(dbg.denoise.requested_high_quality);
        assert_eq!(dbg.denoise.backend, DenoiseBackend::DeepFilterNet3);
        assert_eq!(dbg.denoise.status, DfnStatus::Active);
        assert_eq!(dbg.denoise.model_source, DfnModelSource::Local);
        assert_eq!(dbg.latency_samples, 1440);

        // Feed low-level noise; mapped lsnr -> VAD should keep AGC from boosting.
        let mut seed = 0x9999_1111u64;
        let mut in_e = 0.0f64;
        let mut out_e = 0.0f64;
        for hop_idx in 0..80 {
            let mut hop: [f32; HOP_SAMPLES] = std::array::from_fn(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                0.008 * (((seed % 2000) as f32 / 1000.0) - 1.0)
            });
            let orig = hop;
            engine.process_hop(&mut hop);
            if hop_idx >= 40 {
                for i in 0..HOP_SAMPLES {
                    in_e += (orig[i] as f64).powi(2);
                    out_e += (hop[i] as f64).powi(2);
                }
            }
        }
        assert!(
            out_e <= in_e * 1.2,
            "AGC boosted low-lsnr ambient noise under DFN3: in_e={in_e:.6} out_e={out_e:.6}"
        );

        let meter = engine.meter_snapshot();
        assert_eq!(meter.denoise_backend, DenoiseBackend::DeepFilterNet3);
        assert_eq!(meter.dfn_status, DfnStatus::Active);
        assert!(meter.dfn_lsnr_db.is_some());

        engine.unload_dfn();
        let after = engine.debug_snapshot();
        assert_eq!(after.denoise.status, DfnStatus::ModelMissing);
        assert_eq!(after.denoise.backend, DenoiseBackend::Nnnoiseless);
        assert_eq!(after.latency_samples, 480);
    }
}

#[cfg(test)]
mod recording_tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn only(enabled: StageKind) -> AudioSettings {
        let mut settings = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        settings.polarity.enabled = enabled == StageKind::Polarity;
        settings.hpf.enabled = enabled == StageKind::Hpf;
        settings.gate.enabled = enabled == StageKind::Gate;
        settings.expander.enabled = enabled == StageKind::Expander;
        settings.denoise.enabled = enabled == StageKind::Denoise;
        settings.eq3.enabled = enabled == StageKind::Eq3;
        settings.eq31.enabled = enabled == StageKind::Eq31;
        settings.comp.enabled = enabled == StageKind::Comp;
        settings.upward.enabled = enabled == StageKind::Upward;
        settings.agc.enabled = enabled == StageKind::Agc;
        settings.limiter.enabled = enabled == StageKind::Limiter;
        settings
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "palmpad-engine-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn sessions(root: &Path) -> Vec<(PathBuf, serde_json::Value)> {
        let Ok(entries) = std::fs::read_dir(root) else {
            return Vec::new();
        };
        let mut out: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter_map(|path| {
                let raw = std::fs::read_to_string(path.join("manifest.json")).ok()?;
                let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
                Some((path, json))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn wait_finished(root: &Path, count: usize) -> Vec<(PathBuf, serde_json::Value)> {
        for _ in 0..300 {
            let found = sessions(root);
            if found.len() >= count
                && found.iter().take(count).all(|(_, json)| {
                    matches!(json["status"].as_str(), Some("completed" | "incomplete"))
                })
            {
                return found;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("recording did not finish: {:?}", sessions(root));
    }

    fn wav_samples(path: &Path) -> (u32, Vec<f32>) {
        let raw = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert_eq!(&raw[..4], b"RIFF");
        assert_eq!(&raw[8..12], b"WAVE");
        assert_eq!(u16::from_le_bytes([raw[20], raw[21]]), 3, "float WAV");
        let frames = u32::from_le_bytes(raw[46..50].try_into().unwrap());
        let data_len = u32::from_le_bytes(raw[54..58].try_into().unwrap()) as usize;
        assert_eq!(data_len, frames as usize * 4);
        let samples = raw[58..58 + data_len]
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
            .collect();
        (frames, samples)
    }

    #[test]
    fn records_only_active_nodes_with_raw_and_output() {
        let mut settings = only(StageKind::Polarity);
        settings.chain.swap(0, 1); // hpf first, polarity second
        let engine = AudioEngine::new(&settings);
        let root = temp_root("order");
        engine.set_record_dir(root.clone());
        engine.set_recording_enabled(true);

        let mut block = vec![1000i16; 960];
        for _ in 0..2 {
            engine.process_phone_mic_i16_stream(&mut block, 7);
        }
        engine.end_recording_stream(7);
        engine.set_recording_enabled(false);
        let found = wait_finished(&root, 1);
        let (session, manifest) = &found[0];
        assert_eq!(manifest["status"], "completed");
        assert_eq!(manifest["reason"], "stream_ended");
        assert_eq!(manifest["segments"][0]["reason"], "stream_ended");
        assert_eq!(manifest["schema"], 2);
        let segment = &manifest["segments"][0];
        let taps = segment["taps"].as_array().unwrap();
        // raw + the only active node (polarity) + output
        assert_eq!(taps.len(), 3);
        assert_eq!(taps[0]["frames"], 4 * 480);

        let files: Vec<&str> = taps.iter().map(|t| t["file"].as_str().unwrap()).collect();
        assert_eq!(files, ["000-raw.wav", "001-polarity.wav", "002-output.wav"]);
        let segment_dir = session.join(segment["dir"].as_str().unwrap());
        assert!(!segment_dir.join("001-hpf.wav").exists());
        assert!(!segment_dir.join("002-hpf.wav").exists());

        let chain = segment["chain"].as_array().unwrap();
        assert_eq!(chain.len(), StageKind::COUNT);
        let hpf = chain.iter().find(|n| n["stage"] == "hpf").unwrap();
        assert_eq!(hpf["active"], false);
        let polarity = chain.iter().find(|n| n["stage"] == "polarity").unwrap();
        assert_eq!(polarity["active"], true);

        let mut tracks = Vec::new();
        for tap in taps {
            let (wav_frames, samples) =
                wav_samples(&segment_dir.join(tap["file"].as_str().unwrap()));
            assert_eq!(wav_frames, 4 * 480);
            tracks.push(samples);
        }
        assert!(tracks[0][0] > 0.03);
        // The polarity stage fades in over its first hop, then inverts.
        assert!((tracks[1][480] + tracks[0][480]).abs() < 1e-6);
        assert_eq!(tracks[2], tracks[1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_active_nodes_records_only_raw_and_output() {
        let mut settings = only(StageKind::Polarity);
        settings.polarity.enabled = false;
        let engine = AudioEngine::new(&settings);
        let root = temp_root("none-active");
        engine.set_record_dir(root.clone());
        engine.set_recording_enabled(true);
        let mut block = vec![700i16; 960];
        engine.process_phone_mic_i16_stream(&mut block, 4);
        engine.end_recording_stream(4);
        engine.set_recording_enabled(false);
        let found = wait_finished(&root, 1);
        let (session, manifest) = &found[0];
        let segment = &manifest["segments"][0];
        let taps = segment["taps"].as_array().unwrap();
        let files: Vec<&str> = taps.iter().map(|t| t["file"].as_str().unwrap()).collect();
        assert_eq!(files, ["000-raw.wav", "001-output.wav"]);
        let segment_dir = session.join(segment["dir"].as_str().unwrap());
        let (_, raw) = wav_samples(&segment_dir.join("000-raw.wav"));
        let (_, out) = wav_samples(&segment_dir.join("001-output.wav"));
        assert_eq!(raw, out);
        assert!(segment["chain"]
            .as_array()
            .unwrap()
            .iter()
            .all(|node| node["active"] == false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stream_pauses_chain_changes_and_stale_epochs() {
        let settings = only(StageKind::Polarity);
        let engine = AudioEngine::new(&settings);
        let root = temp_root("lifecycle");
        engine.set_record_dir(root.clone());
        engine.set_recording_enabled(true);

        let mut block = vec![1200i16; 960];
        engine.process_phone_mic_i16_stream(&mut block, 1);
        std::thread::sleep(Duration::from_millis(120));
        engine.process_phone_mic_i16_stream(&mut block, 1);

        // Reordering the chain mid-stream opens a second segment of the same
        // session. Only polarity is active, so the file set stays minimal.
        let mut reordered = only(StageKind::Polarity);
        reordered.chain = {
            let mut chain = StageKind::ALL.to_vec();
            chain.swap(0, 2);
            chain
        };
        engine.apply_settings(&reordered);
        engine.process_phone_mic_i16_stream(&mut block, 1);

        // Enabling gate changes the active node set: a third segment adds its
        // WAV without touching earlier segments.
        let mut changed = reordered.clone();
        changed.gate.enabled = true;
        engine.apply_settings(&changed);
        engine.process_phone_mic_i16_stream(&mut block, 1);

        // Preemption: epoch 2 replaces epoch 1; a stale epoch-1 packet cannot
        // reopen or corrupt the epoch-2 session, and releasing epoch 1 does
        // not close it.
        engine.process_phone_mic_i16_stream(&mut block, 2);
        engine.process_phone_mic_i16_stream(&mut block, 1);
        engine.end_recording_stream(1);
        engine.process_phone_mic_i16_stream(&mut block, 2);
        engine.end_recording_stream(2);
        engine.process_phone_mic_i16_stream(&mut block, 1); // stale after end

        engine.set_recording_enabled(false);
        let found = wait_finished(&root, 2);
        assert_eq!(
            found.len(),
            2,
            "each phone mic stream keeps its own session directory"
        );
        let (first_dir, first) = &found[0];
        let segments = first["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 3);
        assert_eq!(first["reason"], "replaced");

        let first_taps = segments[0]["taps"].as_array().unwrap();
        let first_files: Vec<&str> = first_taps
            .iter()
            .map(|tap| tap["file"].as_str().unwrap())
            .collect();
        assert_eq!(
            first_files,
            ["000-raw.wav", "001-polarity.wav", "002-output.wav"]
        );
        assert_eq!(first_taps[0]["frames"], 4 * 480);

        let second_taps = segments[1]["taps"].as_array().unwrap();
        assert_eq!(second_taps.len(), 3);
        assert_eq!(second_taps[0]["frames"], 2 * 480);

        let third_taps = segments[2]["taps"].as_array().unwrap();
        let third_files: Vec<&str> = third_taps
            .iter()
            .map(|tap| tap["file"].as_str().unwrap())
            .collect();
        assert_eq!(
            third_files,
            [
                "000-raw.wav",
                "001-gate.wav",
                "002-polarity.wav",
                "003-output.wav"
            ]
        );
        assert_eq!(segments[2]["reason"], "replaced");
        assert_eq!(third_taps[0]["frames"], 2 * 480);
        let third_dir = first_dir.join(segments[2]["dir"].as_str().unwrap());
        assert!(!third_dir.join("001-hpf.wav").exists());
        assert!(!third_dir.join("002-hpf.wav").exists());

        let (_, second) = &found[1];
        assert_eq!(second["reason"], "stream_ended");
        let second_segments = second["segments"].as_array().unwrap();
        assert_eq!(second_segments.len(), 1);
        let second_taps = second_segments[0]["taps"].as_array().unwrap();
        let second_files: Vec<&str> = second_taps
            .iter()
            .map(|tap| tap["file"].as_str().unwrap())
            .collect();
        assert_eq!(
            second_files,
            [
                "000-raw.wav",
                "001-gate.wav",
                "002-polarity.wav",
                "003-output.wav"
            ]
        );
        assert_eq!(second_segments[0]["stream_epoch"], 2);
        assert_eq!(second_segments[0]["reason"], "stream_ended");
        assert_eq!(second_taps[0]["frames"], 4 * 480);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn switches_add_segments_in_the_same_stream_directory() {
        let settings = only(StageKind::Polarity);
        let engine = AudioEngine::new(&settings);
        let root = temp_root("disarm");
        engine.set_record_dir(root.clone());

        engine.set_recording_enabled(true);
        std::thread::sleep(Duration::from_millis(80));
        assert!(
            sessions(&root).is_empty(),
            "arming alone must not create a directory without audio"
        );

        let mut block = vec![500i16; 960];
        engine.process_phone_mic_i16_stream(&mut block, 3);
        engine.set_recording_enabled(false);
        for _ in 0..200 {
            let found = sessions(&root);
            if found.len() == 1
                && found[0].1["status"] == "armed"
                && found[0].1["segments"]
                    .as_array()
                    .is_some_and(|s| s.len() == 1)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let paused = sessions(&root);
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0].1["status"], "armed");
        assert_eq!(paused[0].1["segments"][0]["reason"], "paused");
        let first_dir = paused[0].0.clone();

        // Re-arming during the same phone mic stream adds segment-002 in the
        // same directory; it does not create another timestamp directory.
        engine.set_recording_enabled(true);
        engine.process_phone_mic_i16_stream(&mut block, 3);
        engine.end_recording_stream(3);
        let finished = wait_finished(&root, 1);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].0, first_dir);
        assert_eq!(finished[0].1["reason"], "stream_ended");
        let segments = finished[0].1["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0]["reason"], "paused");
        assert_eq!(segments[1]["reason"], "stream_ended");

        // A later phone mic stream gets the next timestamp directory.
        engine.process_phone_mic_i16_stream(&mut block, 4);
        engine.end_recording_stream(4);
        let finished = wait_finished(&root, 2);
        assert_eq!(finished.len(), 2);
        assert_ne!(finished[1].0, first_dir);
        assert_eq!(finished[1].1["segments"].as_array().unwrap().len(), 1);
        engine.set_recording_enabled(false);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn disabling_master_switch_closes_segment_with_disabled_reason() {
        let mut settings = only(StageKind::Polarity);
        let engine = AudioEngine::new(&settings);
        let root = temp_root("master-off");
        engine.set_record_dir(root.clone());
        engine.set_recording_enabled(true);

        let mut block = vec![600i16; 960];
        engine.process_phone_mic_i16_stream(&mut block, 9);

        // Disabling the master switch closes the active segment cleanly.
        settings.enabled = false;
        engine.apply_settings(&settings);
        for _ in 0..200 {
            let found = sessions(&root);
            if found.len() == 1
                && found[0].1["segments"]
                    .as_array()
                    .is_some_and(|s| s.len() == 1 && s[0]["status"] == "complete")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let paused = sessions(&root);
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0].1["segments"][0]["reason"], "disabled");

        // Re-enabling during the same stream opens segment-002 in the same dir.
        settings.enabled = true;
        engine.apply_settings(&settings);
        engine.process_phone_mic_i16_stream(&mut block, 9);
        engine.end_recording_stream(9);
        engine.set_recording_enabled(false);
        let finished = wait_finished(&root, 1);
        let segments = finished[0].1["segments"].as_array().unwrap();
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0]["reason"], "disabled");
        assert_eq!(segments[1]["reason"], "stream_ended");
        let _ = std::fs::remove_dir_all(&root);
    }
}
