//! Debug snapshots for `/debug/audio` and the console advanced section.

use serde::{Deserialize, Serialize};

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::stage::StageKind;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenoiseBackend {
    #[default]
    Nnnoiseless,
    DeepFilterNet3,
}

impl DenoiseBackend {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Nnnoiseless => 0,
            Self::DeepFilterNet3 => 1,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::DeepFilterNet3,
            _ => Self::Nnnoiseless,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfnStatus {
    #[default]
    Unavailable,
    ModelMissing,
    Disabled,
    Loading,
    Active,
    Fallback,
    Error,
}

impl DfnStatus {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Unavailable => 0,
            Self::ModelMissing => 1,
            Self::Disabled => 2,
            Self::Loading => 3,
            Self::Active => 4,
            Self::Fallback => 5,
            Self::Error => 6,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::ModelMissing,
            2 => Self::Disabled,
            3 => Self::Loading,
            4 => Self::Active,
            5 => Self::Fallback,
            6 => Self::Error,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfnModelSource {
    #[default]
    None,
    Embedded,
    Local,
}

impl DfnModelSource {
    pub fn as_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Embedded => 1,
            Self::Local => 2,
        }
    }

    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Embedded,
            2 => Self::Local,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DenoiseDebugInfo {
    pub available: bool,
    pub requested_high_quality: bool,
    pub backend: DenoiseBackend,
    pub status: DfnStatus,
    pub model_source: DfnModelSource,
    pub fallback_reason: Option<String>,
    pub last_lsnr_db: Option<f32>,
    pub consecutive_overruns: u32,
    pub dfn_avg_us: f32,
    pub dfn_max_us: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StageDebugInfo {
    pub kind: StageKind,
    pub name: String,
    pub enabled: bool,
    pub bypassed: bool,
    pub bypass_reason: Option<String>,
    pub latency_samples: usize,
    pub avg_us: f32,
    pub max_us: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AudioDebugSnapshot {
    pub enabled: bool,
    pub sample_rate: u32,
    pub hop_samples: usize,
    pub latency_samples: usize,
    pub latency_ms: f32,
    pub frames_in: u64,
    pub frames_out: u64,
    /// Not measured in this version; always 0.
    pub underruns: u64,
    /// Not measured in this version; always 0.
    pub overruns: u64,
    pub dropped_frames: u64,
    pub non_finite_resets: u64,
    pub try_lock_contentions: u64,
    pub last_hop_us: u64,
    pub avg_hop_us: f32,
    pub max_hop_us: u64,
    pub stages: Vec<StageDebugInfo>,
    #[serde(default)]
    pub denoise: DenoiseDebugInfo,
}

impl AudioDebugSnapshot {
    pub fn empty() -> Self {
        Self {
            enabled: false,
            sample_rate: SAMPLE_RATE,
            hop_samples: HOP_SAMPLES,
            ..Default::default()
        }
    }
}
