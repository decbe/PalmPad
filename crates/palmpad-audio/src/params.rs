//! Serializable audio settings, sanitization and lock-free hot parameters.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

use crate::stage::StageKind;
use crate::stages::biquad::BiquadCoeffs;
use crate::stages::eq31::{compute_coefficients, Eq31Runtime, EQ31_TOTAL};

/// ISO 1/3-octave band centres (Hz), 20 Hz–20 kHz.
pub const EQ31_BANDS: usize = 31;
pub const EQ31_FREQS: [f32; EQ31_BANDS] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];
pub const EQ31_GAIN_MIN_DB: f32 = -24.0;
pub const EQ31_GAIN_MAX_DB: f32 = 24.0;

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        fallback
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioPreset {
    #[default]
    Meeting,
    Stream,
    Quiet,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HpfParams {
    pub enabled: bool,
    pub cutoff_hz: f32,
}

impl Default for HpfParams {
    fn default() -> Self {
        Self {
            enabled: true,
            cutoff_hz: 80.0,
        }
    }
}

impl HpfParams {
    pub fn sanitized(mut self) -> Self {
        self.cutoff_hz = finite_or(self.cutoff_hz, 80.0).clamp(20.0, 300.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DenoiseParams {
    pub enabled: bool,
    pub strength: f32,
    pub floor_preserve: f32,
    /// Prefer the optional DeepFilterNet3 engine (`feature = "dfn"`). Ignored
    /// (falls back to nnnoiseless) when the feature is not compiled in.
    pub high_quality: bool,
    /// DeepFilterNet3 native attenuation limit in dB (`6.0..=100.0`; `>= 100.0` unlimited).
    pub dfn_atten_lim_db: f32,
    /// DeepFilterNet3 post-filter beta (`0.0..=0.05`; `0.0` disabled).
    pub dfn_post_filter_beta: f32,
}

impl Default for DenoiseParams {
    fn default() -> Self {
        Self {
            enabled: true,
            strength: 1.0,
            floor_preserve: 0.0,
            high_quality: false,
            dfn_atten_lim_db: 100.0,
            dfn_post_filter_beta: 0.0,
        }
    }
}

impl DenoiseParams {
    pub fn sanitized(mut self) -> Self {
        self.strength = finite_or(self.strength, 1.0).clamp(0.0, 1.0);
        self.floor_preserve = finite_or(self.floor_preserve, 0.0).clamp(0.0, 1.0);
        self.dfn_atten_lim_db = finite_or(self.dfn_atten_lim_db, 100.0).clamp(6.0, 100.0);
        self.dfn_post_filter_beta = finite_or(self.dfn_post_filter_beta, 0.0).clamp(0.0, 0.05);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgcParams {
    pub enabled: bool,
    pub target_dbfs: f32,
    pub max_gain_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub silence_gate_dbfs: f32,
}

impl Default for AgcParams {
    fn default() -> Self {
        Self {
            enabled: false,
            target_dbfs: -16.0,
            max_gain_db: 12.0,
            attack_ms: 30.0,
            release_ms: 1200.0,
            silence_gate_dbfs: -38.0,
        }
    }
}

impl AgcParams {
    pub fn sanitized(mut self) -> Self {
        self.target_dbfs = finite_or(self.target_dbfs, -16.0).clamp(-36.0, -6.0);
        self.max_gain_db = finite_or(self.max_gain_db, 12.0).clamp(0.0, 30.0);
        self.attack_ms = finite_or(self.attack_ms, 30.0).clamp(1.0, 200.0);
        self.release_ms = finite_or(self.release_ms, 1200.0).clamp(20.0, 2000.0);
        self.silence_gate_dbfs = finite_or(self.silence_gate_dbfs, -38.0).clamp(-80.0, -20.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LimiterParams {
    pub enabled: bool,
    pub ceiling_dbfs: f32,
    pub release_ms: f32,
}

impl Default for LimiterParams {
    fn default() -> Self {
        Self {
            enabled: true,
            ceiling_dbfs: -1.0,
            release_ms: 50.0,
        }
    }
}

impl LimiterParams {
    pub fn sanitized(mut self) -> Self {
        self.ceiling_dbfs = finite_or(self.ceiling_dbfs, -1.0).clamp(-12.0, 0.0);
        self.release_ms = finite_or(self.release_ms, 50.0).clamp(5.0, 500.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GateParams {
    pub enabled: bool,
    pub close_threshold_dbfs: f32,
    pub open_threshold_dbfs: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
}

impl Default for GateParams {
    fn default() -> Self {
        Self {
            enabled: false,
            close_threshold_dbfs: -32.0,
            open_threshold_dbfs: -26.0,
            attack_ms: 25.0,
            hold_ms: 200.0,
            release_ms: 150.0,
        }
    }
}

impl GateParams {
    pub fn sanitized(mut self) -> Self {
        self.close_threshold_dbfs = finite_or(self.close_threshold_dbfs, -32.0).clamp(-60.0, -10.0);
        self.open_threshold_dbfs = finite_or(self.open_threshold_dbfs, -26.0).clamp(-60.0, -10.0);
        // Hysteresis requires the open threshold to be at or above the close
        // threshold; otherwise the gate could never latch open.
        if self.open_threshold_dbfs < self.close_threshold_dbfs {
            self.open_threshold_dbfs = self.close_threshold_dbfs;
        }
        self.attack_ms = finite_or(self.attack_ms, 25.0).clamp(1.0, 1000.0);
        self.hold_ms = finite_or(self.hold_ms, 200.0).clamp(1.0, 1000.0);
        self.release_ms = finite_or(self.release_ms, 150.0).clamp(1.0, 1000.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompParams {
    pub enabled: bool,
    pub ratio: f32,
    pub threshold_dbfs: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub output_gain_db: f32,
}

impl Default for CompParams {
    fn default() -> Self {
        Self {
            enabled: false,
            ratio: 6.0,
            threshold_dbfs: -18.0,
            attack_ms: 6.0,
            release_ms: 60.0,
            output_gain_db: 0.0,
        }
    }
}

impl CompParams {
    pub fn sanitized(mut self) -> Self {
        self.ratio = finite_or(self.ratio, 6.0).clamp(1.0, 32.0);
        self.threshold_dbfs = finite_or(self.threshold_dbfs, -18.0).clamp(-60.0, 0.0);
        self.attack_ms = finite_or(self.attack_ms, 6.0).clamp(1.0, 200.0);
        self.release_ms = finite_or(self.release_ms, 60.0).clamp(20.0, 1000.0);
        self.output_gain_db = finite_or(self.output_gain_db, 0.0).clamp(-32.0, 32.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExpanderParams {
    pub enabled: bool,
    pub ratio: f32,
    pub threshold_dbfs: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub output_gain_db: f32,
}

impl Default for ExpanderParams {
    fn default() -> Self {
        Self {
            enabled: false,
            ratio: 2.0,
            threshold_dbfs: -40.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            output_gain_db: 0.0,
        }
    }
}

impl ExpanderParams {
    pub fn sanitized(mut self) -> Self {
        self.ratio = finite_or(self.ratio, 2.0).clamp(1.0, 32.0);
        self.threshold_dbfs = finite_or(self.threshold_dbfs, -40.0).clamp(-60.0, 0.0);
        self.attack_ms = finite_or(self.attack_ms, 10.0).clamp(1.0, 200.0);
        self.release_ms = finite_or(self.release_ms, 100.0).clamp(20.0, 1000.0);
        self.output_gain_db = finite_or(self.output_gain_db, 0.0).clamp(-32.0, 32.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpwardParams {
    pub enabled: bool,
    pub ratio: f32,
    pub threshold_dbfs: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub output_gain_db: f32,
}

impl Default for UpwardParams {
    fn default() -> Self {
        Self {
            enabled: false,
            ratio: 2.0,
            threshold_dbfs: -40.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            output_gain_db: 0.0,
        }
    }
}

impl UpwardParams {
    pub fn sanitized(mut self) -> Self {
        self.ratio = finite_or(self.ratio, 2.0).clamp(1.0, 32.0);
        self.threshold_dbfs = finite_or(self.threshold_dbfs, -40.0).clamp(-60.0, 0.0);
        self.attack_ms = finite_or(self.attack_ms, 10.0).clamp(1.0, 200.0);
        self.release_ms = finite_or(self.release_ms, 100.0).clamp(20.0, 1000.0);
        self.output_gain_db = finite_or(self.output_gain_db, 0.0).clamp(-32.0, 32.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq3Params {
    pub enabled: bool,
    pub low_gain_db: f32,
    pub mid_gain_db: f32,
    pub high_gain_db: f32,
    pub low_freq_hz: f32,
    pub mid_freq_hz: f32,
    pub high_freq_hz: f32,
}

impl Default for Eq3Params {
    fn default() -> Self {
        Self {
            enabled: false,
            low_gain_db: 0.0,
            mid_gain_db: 0.0,
            high_gain_db: 0.0,
            low_freq_hz: 100.0,
            mid_freq_hz: 1_000.0,
            high_freq_hz: 10_000.0,
        }
    }
}

impl Eq3Params {
    pub fn sanitized(mut self) -> Self {
        self.low_gain_db = finite_or(self.low_gain_db, 0.0).clamp(-20.0, 20.0);
        self.mid_gain_db = finite_or(self.mid_gain_db, 0.0).clamp(-20.0, 20.0);
        self.high_gain_db = finite_or(self.high_gain_db, 0.0).clamp(-20.0, 20.0);
        self.low_freq_hz = finite_or(self.low_freq_hz, 100.0).clamp(40.0, 500.0);
        self.mid_freq_hz = finite_or(self.mid_freq_hz, 1_000.0).clamp(200.0, 5_000.0);
        self.high_freq_hz = finite_or(self.high_freq_hz, 10_000.0).clamp(2_000.0, 16_000.0);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PolarityParams {
    pub enabled: bool,
}

impl PolarityParams {
    pub fn sanitized(self) -> Self {
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq31Params {
    pub enabled: bool,
    pub gains_db: [f32; EQ31_BANDS],
    pub low_cut_enabled: bool,
    pub low_cut_hz: f32,
    pub high_cut_enabled: bool,
    pub high_cut_hz: f32,
}

impl Default for Eq31Params {
    fn default() -> Self {
        Self {
            enabled: false,
            gains_db: [0.0; EQ31_BANDS],
            low_cut_enabled: false,
            low_cut_hz: 80.0,
            high_cut_enabled: false,
            high_cut_hz: 8_000.0,
        }
    }
}

impl Eq31Params {
    pub fn sanitized(mut self) -> Self {
        for gain in self.gains_db.iter_mut() {
            *gain = finite_or(*gain, 0.0).clamp(EQ31_GAIN_MIN_DB, EQ31_GAIN_MAX_DB);
        }
        self.low_cut_hz = finite_or(self.low_cut_hz, 80.0).clamp(20.0, 2_000.0);
        self.high_cut_hz = finite_or(self.high_cut_hz, 8_000.0).clamp(2_000.0, 20_000.0);
        if self.low_cut_hz >= self.high_cut_hz {
            self.low_cut_hz = (self.high_cut_hz * 0.5).clamp(20.0, 2_000.0);
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    pub enabled: bool,
    pub preset: AudioPreset,
    pub chain: Vec<StageKind>,
    pub hpf: HpfParams,
    pub denoise: DenoiseParams,
    pub agc: AgcParams,
    pub limiter: LimiterParams,
    pub polarity: PolarityParams,
    pub gate: GateParams,
    pub expander: ExpanderParams,
    pub eq3: Eq3Params,
    pub eq31: Eq31Params,
    pub comp: CompParams,
    pub upward: UpwardParams,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: AudioPreset::Meeting,
            chain: StageKind::ALL.to_vec(),
            hpf: HpfParams::default(),
            denoise: DenoiseParams::default(),
            agc: AgcParams::default(),
            limiter: LimiterParams::default(),
            polarity: PolarityParams::default(),
            gate: GateParams::default(),
            expander: ExpanderParams::default(),
            eq3: Eq3Params::default(),
            eq31: Eq31Params::default(),
            comp: CompParams::default(),
            upward: UpwardParams::default(),
            extra: serde_json::Map::new(),
        }
    }
}

impl AudioSettings {
    /// Whether `kind` is present in the chain and enabled by its own flag.
    pub fn stage_enabled(&self, kind: StageKind) -> bool {
        self.chain.contains(&kind)
            && match kind {
                StageKind::Polarity => self.polarity.enabled,
                StageKind::Hpf => self.hpf.enabled,
                StageKind::Gate => self.gate.enabled,
                StageKind::Expander => self.expander.enabled,
                StageKind::Denoise => self.denoise.enabled,
                StageKind::Eq3 => self.eq3.enabled,
                StageKind::Eq31 => self.eq31.enabled,
                StageKind::Comp => self.comp.enabled,
                StageKind::Upward => self.upward.enabled,
                StageKind::Agc => self.agc.enabled,
                StageKind::Limiter => self.limiter.enabled,
            }
    }

    /// Apply a named preset (does not change `enabled` or `chain` order).
    /// Every P2 filter returns to its neutral, disabled default so a preset
    /// always yields the same sound as it did before P2.
    pub fn apply_preset(&mut self, preset: AudioPreset) {
        self.preset = preset;
        if preset == AudioPreset::Custom {
            // "Custom" only reflects that parameters were edited by hand; it
            // must never reset the P2 filters the user already configured.
            return;
        }
        self.polarity = PolarityParams::default();
        self.gate = GateParams::default();
        self.expander = ExpanderParams::default();
        self.eq3 = Eq3Params::default();
        self.eq31 = Eq31Params::default();
        self.comp = CompParams::default();
        self.upward = UpwardParams::default();
        match preset {
            AudioPreset::Meeting => {
                self.hpf = HpfParams {
                    enabled: true,
                    cutoff_hz: 80.0,
                };
                self.denoise = DenoiseParams {
                    enabled: true,
                    strength: 1.0,
                    floor_preserve: 0.0,
                    high_quality: false,
                    dfn_atten_lim_db: 100.0,
                    dfn_post_filter_beta: 0.0,
                };
                self.agc = AgcParams {
                    enabled: false,
                    ..AgcParams::default()
                };
                self.limiter = LimiterParams {
                    enabled: true,
                    ceiling_dbfs: -1.0,
                    release_ms: 50.0,
                };
            }
            AudioPreset::Stream => {
                self.hpf = HpfParams {
                    enabled: true,
                    cutoff_hz: 60.0,
                };
                self.denoise = DenoiseParams {
                    enabled: true,
                    strength: 0.90,
                    floor_preserve: 0.02,
                    high_quality: false,
                    dfn_atten_lim_db: 24.0,
                    dfn_post_filter_beta: 0.0,
                };
                self.agc = AgcParams {
                    enabled: true,
                    target_dbfs: -14.0,
                    ..AgcParams::default()
                };
                self.limiter = LimiterParams {
                    enabled: true,
                    ceiling_dbfs: -0.5,
                    release_ms: 50.0,
                };
            }
            AudioPreset::Quiet => {
                self.hpf = HpfParams {
                    enabled: true,
                    cutoff_hz: 60.0,
                };
                self.denoise = DenoiseParams {
                    enabled: true,
                    strength: 0.65,
                    floor_preserve: 0.05,
                    high_quality: false,
                    dfn_atten_lim_db: 18.0,
                    dfn_post_filter_beta: 0.0,
                };
                self.agc = AgcParams {
                    enabled: false,
                    ..AgcParams::default()
                };
                self.limiter = LimiterParams {
                    enabled: true,
                    ceiling_dbfs: -1.0,
                    release_ms: 50.0,
                };
            }
            AudioPreset::Custom => {}
        }
    }

    /// Clamp all numeric fields, drop duplicate stage kinds, append any missing
    /// stage kinds in canonical order so the chain is always well-formed.
    pub fn sanitized(mut self) -> Self {
        self.hpf = self.hpf.sanitized();
        self.denoise = self.denoise.sanitized();
        self.agc = self.agc.sanitized();
        self.limiter = self.limiter.sanitized();
        self.polarity = self.polarity.sanitized();
        self.gate = self.gate.sanitized();
        self.expander = self.expander.sanitized();
        self.eq3 = self.eq3.sanitized();
        self.eq31 = self.eq31.sanitized();
        self.comp = self.comp.sanitized();
        self.upward = self.upward.sanitized();

        // Migrate the exact legacy P1 default chain (and its auto-expanded
        // 11-stage form) back to canonical order so Gate/Expander run before
        // Denoise/AGC and Limiter stays last. Custom orders are untouched.
        const LEGACY_P1_CHAIN: [StageKind; 4] = [
            StageKind::Hpf,
            StageKind::Denoise,
            StageKind::Agc,
            StageKind::Limiter,
        ];
        const LEGACY_P1_EXPANDED: [StageKind; StageKind::COUNT] = [
            StageKind::Hpf,
            StageKind::Denoise,
            StageKind::Agc,
            StageKind::Limiter,
            StageKind::Polarity,
            StageKind::Gate,
            StageKind::Expander,
            StageKind::Eq3,
            StageKind::Eq31,
            StageKind::Comp,
            StageKind::Upward,
        ];
        if self.chain.as_slice() == LEGACY_P1_CHAIN || self.chain.as_slice() == LEGACY_P1_EXPANDED {
            self.chain = StageKind::ALL.to_vec();
        }

        let mut seen = [false; StageKind::COUNT];
        let mut chain = Vec::with_capacity(StageKind::COUNT);
        for kind in self.chain {
            let idx = kind.index();
            if !seen[idx] {
                seen[idx] = true;
                chain.push(kind);
            }
        }
        for &kind in StageKind::ALL.iter() {
            if !seen[kind.index()] {
                chain.push(kind);
            }
        }
        self.chain = chain;
        self
    }
}

/// Lock-free snapshot of all stage parameters + enable flags for the audio thread.
#[derive(Debug, Clone, Copy)]
pub struct HotParams {
    pub hpf: HpfParams,
    pub denoise: DenoiseParams,
    pub agc: AgcParams,
    pub limiter: LimiterParams,
    pub polarity: PolarityParams,
    pub gate: GateParams,
    pub expander: ExpanderParams,
    pub eq3: Eq3Params,
    pub eq31: Eq31Runtime,
    pub eq31_enabled: bool,
    pub comp: CompParams,
    pub upward: UpwardParams,
    pub chain: [StageKind; StageKind::COUNT],
}

impl Default for HotParams {
    fn default() -> Self {
        Self {
            hpf: HpfParams::default(),
            denoise: DenoiseParams::default(),
            agc: AgcParams::default(),
            limiter: LimiterParams::default(),
            polarity: PolarityParams::default(),
            gate: GateParams::default(),
            expander: ExpanderParams::default(),
            eq3: Eq3Params::default(),
            eq31: Eq31Runtime::default(),
            eq31_enabled: false,
            comp: CompParams::default(),
            upward: UpwardParams::default(),
            chain: StageKind::ALL,
        }
    }
}

impl HotParams {
    /// Whether `kind` is present in the chain and enabled by its own flag.
    pub fn stage_enabled(&self, kind: StageKind) -> bool {
        self.chain.contains(&kind)
            && match kind {
                StageKind::Polarity => self.polarity.enabled,
                StageKind::Hpf => self.hpf.enabled,
                StageKind::Gate => self.gate.enabled,
                StageKind::Expander => self.expander.enabled,
                StageKind::Denoise => self.denoise.enabled,
                StageKind::Eq3 => self.eq3.enabled,
                StageKind::Eq31 => self.eq31_enabled,
                StageKind::Comp => self.comp.enabled,
                StageKind::Upward => self.upward.enabled,
                StageKind::Agc => self.agc.enabled,
                StageKind::Limiter => self.limiter.enabled,
            }
    }
}

/// Atomic parameter slots: a single `AtomicU32` bit-packed float per scalar
/// parameter plus `AtomicBool` enable flags and a monotonic version counter.
/// Audio-thread reads use `Ordering::Acquire` and never take a mutex.
/// 31-band EQ biquad coefficients are precomputed off the realtime thread in
/// [`AtomicHotParams::store`] and copied through `eq31_coeffs_bits`.
pub struct AtomicHotParams {
    pub version: AtomicU64,
    pub hpf_enabled: AtomicBool,
    pub hpf_cutoff_bits: AtomicU32,
    pub denoise_enabled: AtomicBool,
    pub denoise_strength_bits: AtomicU32,
    pub denoise_floor_bits: AtomicU32,
    pub denoise_hq: AtomicBool,
    pub denoise_dfn_atten_lim_bits: AtomicU32,
    pub denoise_dfn_pf_beta_bits: AtomicU32,
    pub agc_enabled: AtomicBool,
    pub agc_target_bits: AtomicU32,
    pub agc_max_gain_bits: AtomicU32,
    pub agc_attack_bits: AtomicU32,
    pub agc_release_bits: AtomicU32,
    pub agc_gate_bits: AtomicU32,
    pub limiter_enabled: AtomicBool,
    pub limiter_ceiling_bits: AtomicU32,
    pub limiter_release_bits: AtomicU32,
    pub polarity_enabled: AtomicBool,
    pub gate_enabled: AtomicBool,
    pub gate_close_bits: AtomicU32,
    pub gate_open_bits: AtomicU32,
    pub gate_attack_bits: AtomicU32,
    pub gate_hold_bits: AtomicU32,
    pub gate_release_bits: AtomicU32,
    pub comp_enabled: AtomicBool,
    pub comp_ratio_bits: AtomicU32,
    pub comp_threshold_bits: AtomicU32,
    pub comp_attack_bits: AtomicU32,
    pub comp_release_bits: AtomicU32,
    pub comp_gain_bits: AtomicU32,
    pub expander_enabled: AtomicBool,
    pub expander_ratio_bits: AtomicU32,
    pub expander_threshold_bits: AtomicU32,
    pub expander_attack_bits: AtomicU32,
    pub expander_release_bits: AtomicU32,
    pub expander_gain_bits: AtomicU32,
    pub upward_enabled: AtomicBool,
    pub upward_ratio_bits: AtomicU32,
    pub upward_threshold_bits: AtomicU32,
    pub upward_attack_bits: AtomicU32,
    pub upward_release_bits: AtomicU32,
    pub upward_gain_bits: AtomicU32,
    pub eq3_enabled: AtomicBool,
    pub eq3_low_gain_bits: AtomicU32,
    pub eq3_mid_gain_bits: AtomicU32,
    pub eq3_high_gain_bits: AtomicU32,
    pub eq3_low_freq_bits: AtomicU32,
    pub eq3_mid_freq_bits: AtomicU32,
    pub eq3_high_freq_bits: AtomicU32,
    pub eq31_enabled: AtomicBool,
    pub eq31_low_cut_enabled: AtomicBool,
    pub eq31_low_cut_bits: AtomicU32,
    pub eq31_high_cut_enabled: AtomicBool,
    pub eq31_high_cut_bits: AtomicU32,
    pub eq31_coeffs_bits: [[AtomicU32; 5]; EQ31_TOTAL],
    pub chain: [AtomicU8; StageKind::COUNT],
}

impl AtomicHotParams {
    pub fn new(settings: &AudioSettings) -> Self {
        let slots = Self {
            version: AtomicU64::new(0),
            hpf_enabled: AtomicBool::new(settings.hpf.enabled),
            hpf_cutoff_bits: AtomicU32::new(settings.hpf.cutoff_hz.to_bits()),
            denoise_enabled: AtomicBool::new(settings.denoise.enabled),
            denoise_strength_bits: AtomicU32::new(settings.denoise.strength.to_bits()),
            denoise_floor_bits: AtomicU32::new(settings.denoise.floor_preserve.to_bits()),
            denoise_hq: AtomicBool::new(settings.denoise.high_quality),
            denoise_dfn_atten_lim_bits: AtomicU32::new(settings.denoise.dfn_atten_lim_db.to_bits()),
            denoise_dfn_pf_beta_bits: AtomicU32::new(
                settings.denoise.dfn_post_filter_beta.to_bits(),
            ),
            agc_enabled: AtomicBool::new(settings.agc.enabled),
            agc_target_bits: AtomicU32::new(settings.agc.target_dbfs.to_bits()),
            agc_max_gain_bits: AtomicU32::new(settings.agc.max_gain_db.to_bits()),
            agc_attack_bits: AtomicU32::new(settings.agc.attack_ms.to_bits()),
            agc_release_bits: AtomicU32::new(settings.agc.release_ms.to_bits()),
            agc_gate_bits: AtomicU32::new(settings.agc.silence_gate_dbfs.to_bits()),
            limiter_enabled: AtomicBool::new(settings.limiter.enabled),
            limiter_ceiling_bits: AtomicU32::new(settings.limiter.ceiling_dbfs.to_bits()),
            limiter_release_bits: AtomicU32::new(settings.limiter.release_ms.to_bits()),
            polarity_enabled: AtomicBool::new(settings.polarity.enabled),
            gate_enabled: AtomicBool::new(settings.gate.enabled),
            gate_close_bits: AtomicU32::new(settings.gate.close_threshold_dbfs.to_bits()),
            gate_open_bits: AtomicU32::new(settings.gate.open_threshold_dbfs.to_bits()),
            gate_attack_bits: AtomicU32::new(settings.gate.attack_ms.to_bits()),
            gate_hold_bits: AtomicU32::new(settings.gate.hold_ms.to_bits()),
            gate_release_bits: AtomicU32::new(settings.gate.release_ms.to_bits()),
            comp_enabled: AtomicBool::new(settings.comp.enabled),
            comp_ratio_bits: AtomicU32::new(settings.comp.ratio.to_bits()),
            comp_threshold_bits: AtomicU32::new(settings.comp.threshold_dbfs.to_bits()),
            comp_attack_bits: AtomicU32::new(settings.comp.attack_ms.to_bits()),
            comp_release_bits: AtomicU32::new(settings.comp.release_ms.to_bits()),
            comp_gain_bits: AtomicU32::new(settings.comp.output_gain_db.to_bits()),
            expander_enabled: AtomicBool::new(settings.expander.enabled),
            expander_ratio_bits: AtomicU32::new(settings.expander.ratio.to_bits()),
            expander_threshold_bits: AtomicU32::new(settings.expander.threshold_dbfs.to_bits()),
            expander_attack_bits: AtomicU32::new(settings.expander.attack_ms.to_bits()),
            expander_release_bits: AtomicU32::new(settings.expander.release_ms.to_bits()),
            expander_gain_bits: AtomicU32::new(settings.expander.output_gain_db.to_bits()),
            upward_enabled: AtomicBool::new(settings.upward.enabled),
            upward_ratio_bits: AtomicU32::new(settings.upward.ratio.to_bits()),
            upward_threshold_bits: AtomicU32::new(settings.upward.threshold_dbfs.to_bits()),
            upward_attack_bits: AtomicU32::new(settings.upward.attack_ms.to_bits()),
            upward_release_bits: AtomicU32::new(settings.upward.release_ms.to_bits()),
            upward_gain_bits: AtomicU32::new(settings.upward.output_gain_db.to_bits()),
            eq3_enabled: AtomicBool::new(settings.eq3.enabled),
            eq3_low_gain_bits: AtomicU32::new(settings.eq3.low_gain_db.to_bits()),
            eq3_mid_gain_bits: AtomicU32::new(settings.eq3.mid_gain_db.to_bits()),
            eq3_high_gain_bits: AtomicU32::new(settings.eq3.high_gain_db.to_bits()),
            eq3_low_freq_bits: AtomicU32::new(settings.eq3.low_freq_hz.to_bits()),
            eq3_mid_freq_bits: AtomicU32::new(settings.eq3.mid_freq_hz.to_bits()),
            eq3_high_freq_bits: AtomicU32::new(settings.eq3.high_freq_hz.to_bits()),
            eq31_enabled: AtomicBool::new(settings.eq31.enabled),
            eq31_low_cut_enabled: AtomicBool::new(settings.eq31.low_cut_enabled),
            eq31_low_cut_bits: AtomicU32::new(settings.eq31.low_cut_hz.to_bits()),
            eq31_high_cut_enabled: AtomicBool::new(settings.eq31.high_cut_enabled),
            eq31_high_cut_bits: AtomicU32::new(settings.eq31.high_cut_hz.to_bits()),
            eq31_coeffs_bits: std::array::from_fn(|_| std::array::from_fn(|_| AtomicU32::new(0))),
            chain: std::array::from_fn(|_| AtomicU8::new(0)),
        };
        slots.store(settings);
        slots
    }

    pub fn store(&self, settings: &AudioSettings) {
        let s = settings.clone().sanitized();
        self.hpf_enabled.store(s.hpf.enabled, Ordering::Release);
        self.hpf_cutoff_bits
            .store(s.hpf.cutoff_hz.to_bits(), Ordering::Release);
        self.denoise_enabled
            .store(s.denoise.enabled, Ordering::Release);
        self.denoise_strength_bits
            .store(s.denoise.strength.to_bits(), Ordering::Release);
        self.denoise_floor_bits
            .store(s.denoise.floor_preserve.to_bits(), Ordering::Release);
        self.denoise_hq
            .store(s.denoise.high_quality, Ordering::Release);
        self.denoise_dfn_atten_lim_bits
            .store(s.denoise.dfn_atten_lim_db.to_bits(), Ordering::Release);
        self.denoise_dfn_pf_beta_bits
            .store(s.denoise.dfn_post_filter_beta.to_bits(), Ordering::Release);
        self.agc_enabled.store(s.agc.enabled, Ordering::Release);
        self.agc_target_bits
            .store(s.agc.target_dbfs.to_bits(), Ordering::Release);
        self.agc_max_gain_bits
            .store(s.agc.max_gain_db.to_bits(), Ordering::Release);
        self.agc_attack_bits
            .store(s.agc.attack_ms.to_bits(), Ordering::Release);
        self.agc_release_bits
            .store(s.agc.release_ms.to_bits(), Ordering::Release);
        self.agc_gate_bits
            .store(s.agc.silence_gate_dbfs.to_bits(), Ordering::Release);
        self.limiter_enabled
            .store(s.limiter.enabled, Ordering::Release);
        self.limiter_ceiling_bits
            .store(s.limiter.ceiling_dbfs.to_bits(), Ordering::Release);
        self.limiter_release_bits
            .store(s.limiter.release_ms.to_bits(), Ordering::Release);
        self.polarity_enabled
            .store(s.polarity.enabled, Ordering::Release);
        self.gate_enabled.store(s.gate.enabled, Ordering::Release);
        self.gate_close_bits
            .store(s.gate.close_threshold_dbfs.to_bits(), Ordering::Release);
        self.gate_open_bits
            .store(s.gate.open_threshold_dbfs.to_bits(), Ordering::Release);
        self.gate_attack_bits
            .store(s.gate.attack_ms.to_bits(), Ordering::Release);
        self.gate_hold_bits
            .store(s.gate.hold_ms.to_bits(), Ordering::Release);
        self.gate_release_bits
            .store(s.gate.release_ms.to_bits(), Ordering::Release);
        self.comp_enabled.store(s.comp.enabled, Ordering::Release);
        self.comp_ratio_bits
            .store(s.comp.ratio.to_bits(), Ordering::Release);
        self.comp_threshold_bits
            .store(s.comp.threshold_dbfs.to_bits(), Ordering::Release);
        self.comp_attack_bits
            .store(s.comp.attack_ms.to_bits(), Ordering::Release);
        self.comp_release_bits
            .store(s.comp.release_ms.to_bits(), Ordering::Release);
        self.comp_gain_bits
            .store(s.comp.output_gain_db.to_bits(), Ordering::Release);
        self.expander_enabled
            .store(s.expander.enabled, Ordering::Release);
        self.expander_ratio_bits
            .store(s.expander.ratio.to_bits(), Ordering::Release);
        self.expander_threshold_bits
            .store(s.expander.threshold_dbfs.to_bits(), Ordering::Release);
        self.expander_attack_bits
            .store(s.expander.attack_ms.to_bits(), Ordering::Release);
        self.expander_release_bits
            .store(s.expander.release_ms.to_bits(), Ordering::Release);
        self.expander_gain_bits
            .store(s.expander.output_gain_db.to_bits(), Ordering::Release);
        self.upward_enabled
            .store(s.upward.enabled, Ordering::Release);
        self.upward_ratio_bits
            .store(s.upward.ratio.to_bits(), Ordering::Release);
        self.upward_threshold_bits
            .store(s.upward.threshold_dbfs.to_bits(), Ordering::Release);
        self.upward_attack_bits
            .store(s.upward.attack_ms.to_bits(), Ordering::Release);
        self.upward_release_bits
            .store(s.upward.release_ms.to_bits(), Ordering::Release);
        self.upward_gain_bits
            .store(s.upward.output_gain_db.to_bits(), Ordering::Release);
        self.eq3_enabled.store(s.eq3.enabled, Ordering::Release);
        self.eq3_low_gain_bits
            .store(s.eq3.low_gain_db.to_bits(), Ordering::Release);
        self.eq3_mid_gain_bits
            .store(s.eq3.mid_gain_db.to_bits(), Ordering::Release);
        self.eq3_high_gain_bits
            .store(s.eq3.high_gain_db.to_bits(), Ordering::Release);
        self.eq3_low_freq_bits
            .store(s.eq3.low_freq_hz.to_bits(), Ordering::Release);
        self.eq3_mid_freq_bits
            .store(s.eq3.mid_freq_hz.to_bits(), Ordering::Release);
        self.eq3_high_freq_bits
            .store(s.eq3.high_freq_hz.to_bits(), Ordering::Release);
        self.eq31_enabled.store(s.eq31.enabled, Ordering::Release);
        self.eq31_low_cut_enabled
            .store(s.eq31.low_cut_enabled, Ordering::Release);
        self.eq31_low_cut_bits
            .store(s.eq31.low_cut_hz.to_bits(), Ordering::Release);
        self.eq31_high_cut_enabled
            .store(s.eq31.high_cut_enabled, Ordering::Release);
        self.eq31_high_cut_bits
            .store(s.eq31.high_cut_hz.to_bits(), Ordering::Release);
        let runtime = compute_coefficients(&s.eq31);
        for (slot, coeffs) in self.eq31_coeffs_bits.iter().zip(runtime.coeffs.iter()) {
            slot[0].store(coeffs.b0.to_bits(), Ordering::Release);
            slot[1].store(coeffs.b1.to_bits(), Ordering::Release);
            slot[2].store(coeffs.b2.to_bits(), Ordering::Release);
            slot[3].store(coeffs.a1.to_bits(), Ordering::Release);
            slot[4].store(coeffs.a2.to_bits(), Ordering::Release);
        }
        for (slot, &kind) in self.chain.iter().zip(s.chain.iter()) {
            slot.store(kind.index() as u8, Ordering::Release);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn load(&self) -> HotParams {
        let mut chain = [StageKind::Hpf; StageKind::COUNT];
        for (i, slot) in self.chain.iter().enumerate() {
            let idx = slot.load(Ordering::Acquire) as usize;
            chain[i] = StageKind::ALL.get(idx).copied().unwrap_or(StageKind::Hpf);
        }
        let eq31 = Eq31Runtime {
            coeffs: std::array::from_fn(|i| {
                let slot = &self.eq31_coeffs_bits[i];
                BiquadCoeffs {
                    b0: f32::from_bits(slot[0].load(Ordering::Acquire)),
                    b1: f32::from_bits(slot[1].load(Ordering::Acquire)),
                    b2: f32::from_bits(slot[2].load(Ordering::Acquire)),
                    a1: f32::from_bits(slot[3].load(Ordering::Acquire)),
                    a2: f32::from_bits(slot[4].load(Ordering::Acquire)),
                }
            }),
        };
        HotParams {
            hpf: HpfParams {
                enabled: self.hpf_enabled.load(Ordering::Acquire),
                cutoff_hz: f32::from_bits(self.hpf_cutoff_bits.load(Ordering::Acquire)),
            },
            denoise: DenoiseParams {
                enabled: self.denoise_enabled.load(Ordering::Acquire),
                strength: f32::from_bits(self.denoise_strength_bits.load(Ordering::Acquire)),
                floor_preserve: f32::from_bits(self.denoise_floor_bits.load(Ordering::Acquire)),
                high_quality: self.denoise_hq.load(Ordering::Acquire),
                dfn_atten_lim_db: f32::from_bits(
                    self.denoise_dfn_atten_lim_bits.load(Ordering::Acquire),
                ),
                dfn_post_filter_beta: f32::from_bits(
                    self.denoise_dfn_pf_beta_bits.load(Ordering::Acquire),
                ),
            },
            agc: AgcParams {
                enabled: self.agc_enabled.load(Ordering::Acquire),
                target_dbfs: f32::from_bits(self.agc_target_bits.load(Ordering::Acquire)),
                max_gain_db: f32::from_bits(self.agc_max_gain_bits.load(Ordering::Acquire)),
                attack_ms: f32::from_bits(self.agc_attack_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.agc_release_bits.load(Ordering::Acquire)),
                silence_gate_dbfs: f32::from_bits(self.agc_gate_bits.load(Ordering::Acquire)),
            },
            limiter: LimiterParams {
                enabled: self.limiter_enabled.load(Ordering::Acquire),
                ceiling_dbfs: f32::from_bits(self.limiter_ceiling_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.limiter_release_bits.load(Ordering::Acquire)),
            },
            polarity: PolarityParams {
                enabled: self.polarity_enabled.load(Ordering::Acquire),
            },
            gate: GateParams {
                enabled: self.gate_enabled.load(Ordering::Acquire),
                close_threshold_dbfs: f32::from_bits(self.gate_close_bits.load(Ordering::Acquire)),
                open_threshold_dbfs: f32::from_bits(self.gate_open_bits.load(Ordering::Acquire)),
                attack_ms: f32::from_bits(self.gate_attack_bits.load(Ordering::Acquire)),
                hold_ms: f32::from_bits(self.gate_hold_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.gate_release_bits.load(Ordering::Acquire)),
            },
            comp: CompParams {
                enabled: self.comp_enabled.load(Ordering::Acquire),
                ratio: f32::from_bits(self.comp_ratio_bits.load(Ordering::Acquire)),
                threshold_dbfs: f32::from_bits(self.comp_threshold_bits.load(Ordering::Acquire)),
                attack_ms: f32::from_bits(self.comp_attack_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.comp_release_bits.load(Ordering::Acquire)),
                output_gain_db: f32::from_bits(self.comp_gain_bits.load(Ordering::Acquire)),
            },
            expander: ExpanderParams {
                enabled: self.expander_enabled.load(Ordering::Acquire),
                ratio: f32::from_bits(self.expander_ratio_bits.load(Ordering::Acquire)),
                threshold_dbfs: f32::from_bits(
                    self.expander_threshold_bits.load(Ordering::Acquire),
                ),
                attack_ms: f32::from_bits(self.expander_attack_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.expander_release_bits.load(Ordering::Acquire)),
                output_gain_db: f32::from_bits(self.expander_gain_bits.load(Ordering::Acquire)),
            },
            upward: UpwardParams {
                enabled: self.upward_enabled.load(Ordering::Acquire),
                ratio: f32::from_bits(self.upward_ratio_bits.load(Ordering::Acquire)),
                threshold_dbfs: f32::from_bits(self.upward_threshold_bits.load(Ordering::Acquire)),
                attack_ms: f32::from_bits(self.upward_attack_bits.load(Ordering::Acquire)),
                release_ms: f32::from_bits(self.upward_release_bits.load(Ordering::Acquire)),
                output_gain_db: f32::from_bits(self.upward_gain_bits.load(Ordering::Acquire)),
            },
            eq3: Eq3Params {
                enabled: self.eq3_enabled.load(Ordering::Acquire),
                low_gain_db: f32::from_bits(self.eq3_low_gain_bits.load(Ordering::Acquire)),
                mid_gain_db: f32::from_bits(self.eq3_mid_gain_bits.load(Ordering::Acquire)),
                high_gain_db: f32::from_bits(self.eq3_high_gain_bits.load(Ordering::Acquire)),
                low_freq_hz: f32::from_bits(self.eq3_low_freq_bits.load(Ordering::Acquire)),
                mid_freq_hz: f32::from_bits(self.eq3_mid_freq_bits.load(Ordering::Acquire)),
                high_freq_hz: f32::from_bits(self.eq3_high_freq_bits.load(Ordering::Acquire)),
            },
            eq31,
            eq31_enabled: self.eq31_enabled.load(Ordering::Acquire),
            chain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stages::eq31::compute_coefficients;

    #[test]
    fn sanitize_handles_nan_bounds_and_duplicates() {
        let mut settings = AudioSettings::default();
        settings.hpf.cutoff_hz = f32::NAN;
        settings.denoise.strength = 99.0;
        settings.denoise.dfn_atten_lim_db = 1.0;
        settings.denoise.dfn_post_filter_beta = 0.5;
        settings.chain = vec![StageKind::Agc, StageKind::Agc];
        let s = settings.sanitized();
        assert_eq!(s.hpf.cutoff_hz, 80.0);
        assert_eq!(s.denoise.strength, 1.0);
        assert_eq!(s.denoise.dfn_atten_lim_db, 6.0);
        assert_eq!(s.denoise.dfn_post_filter_beta, 0.05);
        assert_eq!(s.chain[0], StageKind::Agc);
        assert_eq!(s.chain.len(), StageKind::COUNT);
        for kind in StageKind::ALL {
            assert!(s.chain.contains(&kind));
        }
        // Missing kinds are appended in canonical order after the kept prefix.
        let expected: Vec<StageKind> = StageKind::ALL
            .iter()
            .copied()
            .filter(|k| *k != StageKind::Agc)
            .collect();
        assert_eq!(&s.chain[1..], expected.as_slice());
    }

    #[test]
    fn sanitize_clamps_new_stage_parameters() {
        let mut settings = AudioSettings::default();
        settings.gate.close_threshold_dbfs = -5.0;
        settings.gate.open_threshold_dbfs = -50.0;
        settings.comp.ratio = 99.0;
        settings.expander.threshold_dbfs = 10.0;
        settings.upward.output_gain_db = -99.0;
        settings.eq3.mid_freq_hz = 1.0;
        settings.eq31.gains_db[0] = 99.0;
        settings.eq31.gains_db[1] = f32::NAN;
        settings.eq31.low_cut_hz = 20_000.0;
        settings.eq31.high_cut_hz = 2_000.0;
        let s = settings.sanitized();
        assert_eq!(s.gate.close_threshold_dbfs, -10.0);
        assert_eq!(s.gate.open_threshold_dbfs, -10.0);
        assert_eq!(s.comp.ratio, 32.0);
        assert_eq!(s.expander.threshold_dbfs, 0.0);
        assert_eq!(s.upward.output_gain_db, -32.0);
        assert_eq!(s.eq3.mid_freq_hz, 200.0);
        assert_eq!(s.eq31.gains_db[0], 24.0);
        assert_eq!(s.eq31.gains_db[1], 0.0);
        assert!(s.eq31.low_cut_hz < s.eq31.high_cut_hz);
    }

    #[test]
    fn p2_stages_default_disabled_and_presets_reset_them() {
        let mut s = AudioSettings::default();
        assert_eq!(s.chain, StageKind::ALL.to_vec());
        for kind in [
            StageKind::Polarity,
            StageKind::Gate,
            StageKind::Expander,
            StageKind::Eq3,
            StageKind::Eq31,
            StageKind::Comp,
            StageKind::Upward,
        ] {
            assert!(!s.stage_enabled(kind), "{kind:?} should default off");
        }
        s.gate.enabled = true;
        s.comp.enabled = true;
        s.eq31.gains_db[5] = 9.0;
        s.apply_preset(AudioPreset::Meeting);
        assert!(!s.gate.enabled);
        assert!(!s.comp.enabled);
        assert_eq!(s.eq31.gains_db[5], 0.0);

        // Selecting "Custom" only records the preset state; it must not wipe
        // the P2 filters the user configured.
        s.gate.enabled = true;
        s.comp.enabled = true;
        s.eq31.gains_db[5] = 9.0;
        s.apply_preset(AudioPreset::Custom);
        assert_eq!(s.preset, AudioPreset::Custom);
        assert!(s.gate.enabled);
        assert!(s.comp.enabled);
        assert_eq!(s.eq31.gains_db[5], 9.0);
    }

    #[test]
    fn atomic_slots_roundtrip() {
        let mut s = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        s.apply_preset(AudioPreset::Stream);
        let slots = AtomicHotParams::new(&s);
        let loaded = slots.load();
        assert_eq!(loaded.hpf.cutoff_hz, 60.0);
        assert_eq!(loaded.denoise.strength, 0.90);
        assert_eq!(loaded.denoise.floor_preserve, 0.02);
        assert!(loaded.agc.enabled);
        assert_eq!(loaded.agc.target_dbfs, -14.0);
        assert_eq!(loaded.limiter.ceiling_dbfs, -0.5);
        assert_eq!(loaded.chain, StageKind::ALL);
    }

    #[test]
    fn sanitized_migrates_legacy_p1_chain_to_canonical_order() {
        let legacy4 = AudioSettings {
            chain: vec![
                StageKind::Hpf,
                StageKind::Denoise,
                StageKind::Agc,
                StageKind::Limiter,
            ],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(legacy4.chain, StageKind::ALL.to_vec());

        let legacy11 = AudioSettings {
            chain: vec![
                StageKind::Hpf,
                StageKind::Denoise,
                StageKind::Agc,
                StageKind::Limiter,
                StageKind::Polarity,
                StageKind::Gate,
                StageKind::Expander,
                StageKind::Eq3,
                StageKind::Eq31,
                StageKind::Comp,
                StageKind::Upward,
            ],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(legacy11.chain, StageKind::ALL.to_vec());

        let custom = AudioSettings {
            chain: vec![StageKind::Comp, StageKind::Hpf, StageKind::Limiter],
            ..Default::default()
        }
        .sanitized();
        assert_eq!(
            &custom.chain[..3],
            [StageKind::Comp, StageKind::Hpf, StageKind::Limiter]
        );
    }

    #[test]
    fn p2_parameters_roundtrip_through_atomic_slots() {
        let mut s = AudioSettings {
            enabled: true,
            ..Default::default()
        };
        s.polarity.enabled = true;
        s.gate = GateParams {
            enabled: true,
            close_threshold_dbfs: -35.0,
            open_threshold_dbfs: -28.0,
            attack_ms: 12.0,
            hold_ms: 180.0,
            release_ms: 140.0,
        };
        s.comp = CompParams {
            enabled: true,
            ratio: 4.5,
            threshold_dbfs: -20.0,
            attack_ms: 8.0,
            release_ms: 80.0,
            output_gain_db: 3.0,
        };
        s.expander.enabled = true;
        s.expander.ratio = 3.0;
        s.expander.threshold_dbfs = -45.0;
        s.expander.attack_ms = 7.0;
        s.expander.release_ms = 90.0;
        s.expander.output_gain_db = -2.0;
        s.upward.enabled = true;
        s.upward.ratio = 2.5;
        s.upward.threshold_dbfs = -38.0;
        s.upward.attack_ms = 9.0;
        s.upward.release_ms = 110.0;
        s.upward.output_gain_db = 1.5;
        s.hpf.cutoff_hz = 120.0;
        s.denoise.strength = 0.6;
        s.denoise.floor_preserve = 0.2;
        s.agc.target_dbfs = -16.0;
        s.agc.max_gain_db = 12.0;
        s.agc.attack_ms = 30.0;
        s.agc.release_ms = 250.0;
        s.agc.silence_gate_dbfs = -45.0;
        s.limiter.ceiling_dbfs = -2.0;
        s.limiter.release_ms = 80.0;
        s.eq3 = Eq3Params {
            enabled: true,
            low_gain_db: 2.0,
            mid_gain_db: -3.0,
            high_gain_db: 4.0,
            low_freq_hz: 120.0,
            mid_freq_hz: 1_500.0,
            high_freq_hz: 9_000.0,
        };
        s.eq31.enabled = true;
        s.eq31.gains_db[3] = 6.0;
        s.eq31.gains_db[17] = -9.0;
        s.eq31.low_cut_enabled = true;
        s.eq31.low_cut_hz = 100.0;
        s.eq31.high_cut_enabled = true;
        s.eq31.high_cut_hz = 7_000.0;
        s.denoise.high_quality = true;
        s.denoise.dfn_atten_lim_db = 24.0;
        s.denoise.dfn_post_filter_beta = 0.02;
        s.chain = vec![StageKind::Eq31, StageKind::Comp, StageKind::Polarity];
        let sanitized = s.clone().sanitized();
        let slots = AtomicHotParams::new(&s);
        let loaded = slots.load();
        assert_eq!(loaded.polarity, sanitized.polarity);
        assert_eq!(loaded.hpf, sanitized.hpf);
        assert_eq!(loaded.gate, sanitized.gate);
        assert_eq!(loaded.comp, sanitized.comp);
        assert_eq!(loaded.expander, sanitized.expander);
        assert_eq!(loaded.upward, sanitized.upward);
        assert_eq!(loaded.eq3, sanitized.eq3);
        assert_eq!(loaded.denoise, sanitized.denoise);
        assert_eq!(loaded.agc, sanitized.agc);
        assert_eq!(loaded.limiter, sanitized.limiter);
        assert_eq!(loaded.eq31, compute_coefficients(&sanitized.eq31));
        assert_eq!(loaded.chain[0], StageKind::Eq31);
        assert_eq!(loaded.chain[1], StageKind::Comp);
        assert_eq!(loaded.chain[2], StageKind::Polarity);
        assert_eq!(loaded.chain.len(), StageKind::COUNT);
    }
}
