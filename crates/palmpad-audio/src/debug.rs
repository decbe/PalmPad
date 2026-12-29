//! Debug snapshots for `/debug/audio` and the console advanced section.

use serde::{Deserialize, Serialize};

use crate::frame::{HOP_SAMPLES, SAMPLE_RATE};
use crate::stage::StageKind;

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
