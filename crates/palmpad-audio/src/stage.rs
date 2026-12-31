//! Stage trait and per-hop safety guard.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::frame::HOP_SAMPLES;

/// Default per-stage time budget in microseconds (8 ms).
pub const STAGE_BUDGET_US: u64 = 8_000;
/// Consecutive over-budget hops (50 ms at 10 ms/hop) before a stage is bypassed.
pub const BUDGET_OVERRUN_LIMIT: u32 = 5;

/// Every processing stage in the phone-mic chain. Variant order is the
/// canonical signal-flow order (also the order of [`StageKind::ALL`]) and the
/// default chain order for new installations.
#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageKind {
    /// Polarity inversion (-1x).
    Polarity,
    /// 2nd-order Butterworth high-pass filter.
    #[default]
    Hpf,
    /// Noise gate with hysteresis and hold.
    Gate,
    /// Downward expander.
    Expander,
    /// AI noise suppression (nnnoiseless / optional DeepFilterNet3).
    Denoise,
    /// 3-band shelving/peaking equalizer.
    Eq3,
    /// 31-band ISO 1/3-octave graphic equalizer.
    Eq31,
    /// Feed-forward compressor.
    Comp,
    /// Upward compressor (raises quiet signals).
    Upward,
    /// Automatic gain control.
    Agc,
    /// Peak limiter.
    Limiter,
}

impl StageKind {
    /// Number of stage kinds (and the length of every per-stage array).
    pub const COUNT: usize = 11;

    /// All stages in canonical chain order.
    pub const ALL: [StageKind; Self::COUNT] = [
        StageKind::Polarity,
        StageKind::Hpf,
        StageKind::Gate,
        StageKind::Expander,
        StageKind::Denoise,
        StageKind::Eq3,
        StageKind::Eq31,
        StageKind::Comp,
        StageKind::Upward,
        StageKind::Agc,
        StageKind::Limiter,
    ];

    /// Dense index in `0..StageKind::COUNT`, matching [`StageKind::ALL`].
    #[inline]
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn as_str(self) -> &'static str {
        match self {
            StageKind::Polarity => "polarity",
            StageKind::Hpf => "hpf",
            StageKind::Gate => "gate",
            StageKind::Expander => "expander",
            StageKind::Denoise => "denoise",
            StageKind::Eq3 => "eq3",
            StageKind::Eq31 => "eq31",
            StageKind::Comp => "comp",
            StageKind::Upward => "upward",
            StageKind::Agc => "agc",
            StageKind::Limiter => "limiter",
        }
    }
}

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum StageError {
    #[error("stage reported an error: {0}")]
    Failed(&'static str),
    #[error("non-finite sample produced")]
    NonFinite,
    #[error("stage exceeded time budget ({0} us)")]
    BudgetExceeded(u64),
}

pub trait Stage: Send {
    fn kind(&self) -> StageKind;
    fn name(&self) -> &'static str;
    fn latency_samples(&self) -> usize;
    fn reset(&mut self);
    fn process(
        &mut self,
        buf: &mut [f32; HOP_SAMPLES],
        aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<(), StageError>;
}

/// Per-stage telemetry and bypass state.
#[derive(Debug, Clone, Default)]
pub struct StageGuardState {
    pub enabled: bool,
    pub bypassed: bool,
    pub bypass_reason: Option<StageError>,
    pub avg_us: f32,
    pub max_us: u64,
    pub sample_count: u64,
    pub total_us: u64,
    pub consecutive_overruns: u32,
}

impl StageGuardState {
    fn record(&mut self, us: u64) {
        self.sample_count = self.sample_count.saturating_add(1);
        self.total_us = self.total_us.saturating_add(us);
        self.avg_us = self.total_us as f32 / self.sample_count as f32;
        self.max_us = self.max_us.max(us);
    }

    /// Mark the stage as bypassed. The bypass is persistent: it is only
    /// cleared through [`Self::clear_bypass`], which the engine calls when the
    /// stage is disabled or the engine is reset — changing parameters does not
    /// restore the stage by itself.
    pub fn bypass(&mut self, reason: StageError) {
        self.bypassed = true;
        self.bypass_reason = Some(reason);
    }

    pub fn clear_bypass(&mut self) {
        self.bypassed = false;
        self.bypass_reason = None;
        self.consecutive_overruns = 0;
    }
}

/// Wraps a stage call with a time-budget check and an error check. The AI
/// denoiser additionally gets an input snapshot and a finite-sample scan, and
/// its input is restored on any anomaly so audio is never silenced.
pub struct HopGuard {
    backup: [f32; HOP_SAMPLES],
    pub budget_us: u64,
}

impl HopGuard {
    pub fn new() -> Self {
        Self {
            backup: [0.0; HOP_SAMPLES],
            budget_us: STAGE_BUDGET_US,
        }
    }

    /// Run `stage` under the time-budget and error checks. Errors and
    /// non-finite outputs bypass immediately (restoring the denoiser input).
    /// Because wall-clock timing runs on a non-realtime thread, budget
    /// overruns only trip a persistent bypass after [`BUDGET_OVERRUN_LIMIT`]
    /// consecutive hops.
    pub fn run(
        &mut self,
        stage: &mut dyn Stage,
        state: &mut StageGuardState,
        buf: &mut [f32; HOP_SAMPLES],
        aux: Option<&[f32; HOP_SAMPLES]>,
    ) -> Result<u64, StageError> {
        if !state.enabled || state.bypassed {
            return Ok(0);
        }
        // Only the AI denoiser can emit non-finite samples; the linear stages
        // do not need a 480-sample backup or a full NaN scan every hop.
        let restore_input = stage.kind() == StageKind::Denoise;
        if restore_input {
            self.backup.copy_from_slice(buf);
        }
        let start = Instant::now();
        let result = stage.process(buf, aux);
        let us = start.elapsed().as_micros().min(u64::MAX as u128) as u64;
        state.record(us);

        let err = match result {
            Ok(()) => {
                if restore_input && buf.iter().any(|s| !s.is_finite()) {
                    state.consecutive_overruns = 0;
                    Some(StageError::NonFinite)
                } else if us > self.budget_us {
                    state.consecutive_overruns = state.consecutive_overruns.saturating_add(1);
                    if state.consecutive_overruns >= BUDGET_OVERRUN_LIMIT {
                        Some(StageError::BudgetExceeded(us))
                    } else {
                        None
                    }
                } else {
                    state.consecutive_overruns = 0;
                    None
                }
            }
            Err(e) => {
                state.consecutive_overruns = 0;
                Some(e)
            }
        };

        if let Some(e) = err {
            if restore_input {
                buf.copy_from_slice(&self.backup);
            }
            state.bypass(e);
            return Err(e);
        }
        Ok(us)
    }
}

impl Default for HopGuard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Faulty;

    impl Stage for Faulty {
        fn kind(&self) -> StageKind {
            StageKind::Denoise
        }
        fn name(&self) -> &'static str {
            "faulty"
        }
        fn latency_samples(&self) -> usize {
            0
        }
        fn reset(&mut self) {}
        fn process(
            &mut self,
            buf: &mut [f32; HOP_SAMPLES],
            _aux: Option<&[f32; HOP_SAMPLES]>,
        ) -> Result<(), StageError> {
            buf[10] = f32::NAN;
            Ok(())
        }
    }

    #[test]
    fn nan_output_restores_input_and_marks_bypass() {
        let mut guard = HopGuard::new();
        let mut state = StageGuardState {
            enabled: true,
            ..Default::default()
        };
        let mut buf = [0.25f32; HOP_SAMPLES];
        let err = guard.run(&mut Faulty, &mut state, &mut buf, None);
        assert_eq!(err, Err(StageError::NonFinite));
        assert!(state.bypassed);
        assert!(state.bypass_reason.is_some());
        assert!(buf.iter().all(|s| *s == 0.25));
    }

    #[test]
    fn stage_indices_match_canonical_order() {
        for (i, kind) in StageKind::ALL.iter().enumerate() {
            assert_eq!(kind.index(), i, "index mismatch for {kind:?}");
        }
    }

    struct SlowStage {
        sleep_us: u64,
    }

    impl Stage for SlowStage {
        fn kind(&self) -> StageKind {
            StageKind::Hpf
        }
        fn name(&self) -> &'static str {
            "slow"
        }
        fn latency_samples(&self) -> usize {
            0
        }
        fn reset(&mut self) {}
        fn process(
            &mut self,
            buf: &mut [f32; HOP_SAMPLES],
            _aux: Option<&[f32; HOP_SAMPLES]>,
        ) -> Result<(), StageError> {
            if self.sleep_us > 0 {
                std::thread::sleep(std::time::Duration::from_micros(self.sleep_us));
            }
            buf.fill(0.5);
            Ok(())
        }
    }

    #[test]
    fn single_budget_overrun_does_not_bypass() {
        let mut guard = HopGuard::new();
        guard.budget_us = 100;
        let mut state = StageGuardState {
            enabled: true,
            ..Default::default()
        };
        let mut buf = [0.1f32; HOP_SAMPLES];
        let mut slow = SlowStage { sleep_us: 1_000 };
        assert!(guard.run(&mut slow, &mut state, &mut buf, None).is_ok());
        assert!(!state.bypassed);
        assert_eq!(state.consecutive_overruns, 1);
        assert!(buf.iter().all(|&s| s == 0.5));

        let mut fast = SlowStage { sleep_us: 0 };
        assert!(guard.run(&mut fast, &mut state, &mut buf, None).is_ok());
        assert!(!state.bypassed);
        assert_eq!(state.consecutive_overruns, 0);
    }

    #[test]
    fn sustained_budget_overruns_trip_bypass() {
        let mut guard = HopGuard::new();
        guard.budget_us = 100;
        let mut state = StageGuardState {
            enabled: true,
            ..Default::default()
        };
        let mut buf = [0.1f32; HOP_SAMPLES];
        let mut slow = SlowStage { sleep_us: 1_000 };
        for hop in 1..BUDGET_OVERRUN_LIMIT {
            assert!(guard.run(&mut slow, &mut state, &mut buf, None).is_ok());
            assert!(!state.bypassed, "bypassed early on hop {hop}");
            assert_eq!(state.consecutive_overruns, hop);
        }
        let err = guard.run(&mut slow, &mut state, &mut buf, None);
        assert!(matches!(err, Err(StageError::BudgetExceeded(_))));
        assert!(state.bypassed);
        state.clear_bypass();
        assert_eq!(state.consecutive_overruns, 0);
    }
}
