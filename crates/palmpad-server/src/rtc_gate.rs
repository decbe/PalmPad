//! H.264 reference-chain protection for the RTC video sender.
//!
//! The capture backend publishes encoded frames through a latest-only `watch`
//! channel. When the sender falls behind (for example during a scroll burst),
//! intermediate frames are coalesced away. Forwarding a P-frame whose
//! references were never sent corrupts the browser decoder until the next IDR,
//! so the RTC sender must track the backend sequence and drop non-keyframes
//! until an IDR arrives.

use std::time::{Duration, Instant};

/// Minimum interval between backend keyframe requests (same as the WS
/// fallback in `media.rs`). A browser can send several PLI/FIR packets for one
/// decoder stall; coalescing them avoids a forced-IDR storm.
pub const KEYFRAME_REQUEST_INTERVAL: Duration = Duration::from_millis(500);

/// What the RTC sender should do with one received backend frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDecision {
    /// Write the frame to the RTC track, then call [`RtcFrameGate::commit_sent`]
    /// only if the write succeeded.
    Send,
    /// Do not send this frame. `request_keyframe` is true when the encoder
    /// should be asked for a fresh IDR (rate-limited by [`KeyframeThrottle`]).
    Drop { request_keyframe: bool },
}

/// Tracks the H.264 reference chain across coalesced backend frames.
#[derive(Debug)]
pub struct RtcFrameGate {
    last_seq: Option<u64>,
    need_keyframe: bool,
    sent_first_frame: bool,
}

impl Default for RtcFrameGate {
    fn default() -> Self {
        Self::new()
    }
}

impl RtcFrameGate {
    pub fn new() -> Self {
        Self {
            last_seq: None,
            need_keyframe: true,
            sent_first_frame: false,
        }
    }

    /// Classify one frame produced by the backend.
    pub fn on_frame(&mut self, seq: u64, keyframe: bool) -> FrameDecision {
        if self.need_keyframe {
            if keyframe {
                return FrameDecision::Send;
            }
            return FrameDecision::Drop {
                request_keyframe: true,
            };
        }
        let contiguous = self
            .last_seq
            .is_some_and(|last| seq == last.wrapping_add(1));
        if keyframe || contiguous {
            return FrameDecision::Send;
        }
        // The watch channel replaced one or more frames with this P-frame.
        // Its references were never sent, so wait for an IDR instead.
        self.need_keyframe = true;
        self.last_seq = None;
        FrameDecision::Drop {
            request_keyframe: true,
        }
    }

    /// Record that `seq` was successfully handed to the RTC writer.
    pub fn commit_sent(&mut self, seq: u64) {
        self.last_seq = Some(seq);
        self.need_keyframe = false;
        self.sent_first_frame = true;
    }

    /// Record that writing the frame failed; the next frame must be an IDR.
    pub fn on_send_failed(&mut self) {
        self.need_keyframe = true;
        self.last_seq = None;
    }

    /// Reset after ICE connects: pre-connect frames are not part of the new
    /// decoder's reference chain.
    pub fn reset_for_connect(&mut self) {
        self.last_seq = None;
        self.need_keyframe = true;
        self.sent_first_frame = false;
    }

    pub fn sent_first_frame(&self) -> bool {
        self.sent_first_frame
    }

    pub fn needs_keyframe(&self) -> bool {
        self.need_keyframe
    }
}

/// Rate limiter for backend keyframe requests.
#[derive(Debug, Default)]
pub struct KeyframeThrottle {
    last_request: Option<Instant>,
}

impl KeyframeThrottle {
    pub fn new() -> Self {
        Self { last_request: None }
    }

    /// Ask to request a keyframe if the interval has elapsed.
    pub fn request(&mut self, now: Instant) -> bool {
        if self
            .last_request
            .is_some_and(|last| now.saturating_duration_since(last) < KEYFRAME_REQUEST_INTERVAL)
        {
            return false;
        }
        self.last_request = Some(now);
        true
    }

    /// Record an unconditional request (connect-time IDR) and restart the
    /// throttle window.
    pub fn force(&mut self, now: Instant) {
        self.last_request = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send(gate: &mut RtcFrameGate, seq: u64, keyframe: bool) {
        assert_eq!(gate.on_frame(seq, keyframe), FrameDecision::Send);
        gate.commit_sent(seq);
    }

    #[test]
    fn first_p_frame_is_dropped_until_idr() {
        let mut gate = RtcFrameGate::new();
        assert_eq!(
            gate.on_frame(0, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        assert!(!gate.sent_first_frame());
        assert!(gate.needs_keyframe());

        assert_eq!(gate.on_frame(1, true), FrameDecision::Send);
        gate.commit_sent(1);
        assert!(gate.sent_first_frame());
        assert!(!gate.needs_keyframe());
    }

    #[test]
    fn contiguous_p_frames_are_sent() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, 10, true);
        assert_send(&mut gate, 11, false);
        assert_send(&mut gate, 12, false);
        assert!(gate.sent_first_frame());
        assert!(!gate.needs_keyframe());
    }

    #[test]
    fn coalesced_gap_drops_p_frames_until_idr() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, 0, true);
        // seq 1 was overwritten in the watch channel; seq 2 references it.
        assert_eq!(
            gate.on_frame(2, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        assert!(gate.needs_keyframe());
        // Still waiting for the IDR: later P-frames must not be forwarded.
        assert_eq!(
            gate.on_frame(3, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        // An IDR is self-contained and resets the chain.
        assert_send(&mut gate, 4, true);
        assert!(!gate.needs_keyframe());
        assert_send(&mut gate, 5, false);
    }

    #[test]
    fn gap_with_keyframe_is_sendable() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, 0, true);
        assert_send(&mut gate, 7, true);
        assert_send(&mut gate, 8, false);
    }

    #[test]
    fn send_failure_requires_a_new_idr() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, 0, true);
        assert_eq!(gate.on_frame(1, false), FrameDecision::Send);
        gate.on_send_failed();
        assert!(gate.needs_keyframe());
        assert_eq!(
            gate.on_frame(2, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        assert_send(&mut gate, 3, true);
        assert_send(&mut gate, 4, false);

        // A failed first IDR must not mark the stream as started.
        let mut first = RtcFrameGate::new();
        assert_eq!(first.on_frame(0, true), FrameDecision::Send);
        first.on_send_failed();
        assert!(!first.sent_first_frame());
        assert!(first.needs_keyframe());
        assert_eq!(
            first.on_frame(1, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        assert_send(&mut first, 2, true);
        assert!(first.sent_first_frame());
    }

    #[test]
    fn connect_reset_requires_a_fresh_idr() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, 5, true);
        gate.reset_for_connect();
        assert!(!gate.sent_first_frame());
        assert!(gate.needs_keyframe());
        // Even the numerically next P-frame is not contiguous with the new
        // decoder's reference chain.
        assert_eq!(
            gate.on_frame(6, false),
            FrameDecision::Drop {
                request_keyframe: true
            }
        );
        assert_send(&mut gate, 7, true);
        assert!(gate.sent_first_frame());
    }

    #[test]
    fn sequence_wrap_is_contiguous() {
        let mut gate = RtcFrameGate::new();
        assert_send(&mut gate, u64::MAX, true);
        assert_eq!(gate.on_frame(0, false), FrameDecision::Send);
        gate.commit_sent(0);
        assert!(!gate.needs_keyframe());
    }

    #[test]
    fn keyframe_throttle_rate_limits_and_forces() {
        let base = Instant::now();
        let mut throttle = KeyframeThrottle::new();
        assert!(throttle.request(base));
        assert!(!throttle.request(base + Duration::from_millis(499)));
        assert!(throttle.request(base + Duration::from_millis(500)));

        let forced = base + Duration::from_secs(1);
        throttle.force(forced);
        assert!(!throttle.request(forced + Duration::from_millis(499)));
        assert!(throttle.request(forced + Duration::from_millis(500)));
    }
}
