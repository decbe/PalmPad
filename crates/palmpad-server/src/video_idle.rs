//! Idle-stop supervisor for screen capture.
//!
//! Desktop sharing is enabled either passively by a phone request or manually
//! as a temporary pre-authorization. In both cases, once no viewer is active
//! for the grace period, the capture pipeline is shut down and the desktop
//! config is broadcast so the UI flips back to "off".

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::state::AppState;

const TICK: Duration = Duration::from_millis(250);

/// Run until the runtime shuts down, stopping screen capture when its grace
/// deadline expires with no viewer.
pub async fn run(state: Arc<AppState>) {
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let Some(deadline) = state.video_grace_deadline() else {
            continue;
        };
        if Instant::now() < deadline {
            continue;
        }
        if state.video_active() {
            state.cancel_video_grace();
            continue;
        }
        // Clear the deadline first: this is a one-shot action, never a retry
        // loop (e.g. if a backend refuses to disable).
        state.cancel_video_grace();
        if let Some(backend) = state.video_backend() {
            backend.set_enabled(false);
        }
        tracing::info!("screen capture idle-stopped after grace with no viewer");
        state.audit(
            "video_idle_stop",
            None,
            serde_json::json!({ "grace_secs": 10 }),
        );
        crate::rtc::on_sharing_changed(&state, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::MemoryDeviceStore;
    use crate::pairing::AutoApprover;
    use crate::state::VIDEO_IDLE_GRACE;
    use crate::text::RecordingTextSink;
    use palmpad_input::UnsupportedBackend;
    use palmpad_media::video::{EncodedVideoFrame, VideoBackend, VideoStatus};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct StubVideo {
        enabled: AtomicBool,
    }

    impl VideoBackend for StubVideo {
        fn status(&self) -> VideoStatus {
            VideoStatus {
                available: true,
                enabled: self.enabled.load(Ordering::Relaxed),
                capturing: self.enabled.load(Ordering::Relaxed),
                detail: None,
                width: 1920,
                height: 1080,
                max_width: 1920,
                max_height: 1080,
                fps: 30,
                bitrate_kbps: 2000,
            }
        }
        fn set_enabled(&self, enabled: bool) {
            self.enabled.store(enabled, Ordering::Relaxed);
        }
        fn frames(&self) -> tokio::sync::watch::Receiver<Option<Arc<EncodedVideoFrame>>> {
            let (_, rx) = tokio::sync::watch::channel(None);
            rx
        }
        fn request_keyframe(&self) {}
        fn set_bitrate(&self, _bitrate_kbps: u32) {}
    }

    fn state_with_video(video: Arc<StubVideo>) -> Arc<AppState> {
        let state = AppState::new(
            "127.0.0.1",
            12000,
            Arc::new(MemoryDeviceStore::new()),
            Arc::new(UnsupportedBackend),
            Arc::new(RecordingTextSink::new()),
            Arc::new(AutoApprover),
        );
        state.configure_video(video);
        state
    }

    #[tokio::test]
    async fn stops_enabled_capture_after_grace_expires() {
        let video = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state = state_with_video(video.clone());
        state.set_video_grace_period(Duration::from_millis(20));
        video.set_enabled(true);
        state.update_video_grace();
        assert!(state.video_grace_deadline().is_some());

        let runner = tokio::spawn(run(state.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while video.status().enabled {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("capture should idle-stop");
        runner.abort();
        assert!(!video.status().enabled);
        assert!(state.video_grace_deadline().is_none());
    }

    #[tokio::test]
    async fn does_not_stop_while_a_viewer_is_active() {
        let video = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state = state_with_video(video.clone());
        state.set_video_grace_period(Duration::from_millis(20));
        video.set_enabled(true);
        state.update_video_grace();
        let (_, generation) = state.register_session("device-1", &[7u8; 32]);
        let (cancel, _rx) = tokio::sync::oneshot::channel();
        state.begin_rtc(
            "device-1",
            generation,
            1,
            true,
            false,
            false,
            cancel,
            Default::default(),
        );
        assert!(state.video_grace_deadline().is_none());

        let runner = tokio::spawn(run(state.clone()));
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(video.status().enabled);
        runner.abort();
    }

    #[tokio::test]
    async fn re_arms_grace_when_the_last_viewer_leaves() {
        let video = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state = state_with_video(video.clone());
        state.set_video_grace_period(Duration::from_millis(30));
        video.set_enabled(true);
        state.update_video_grace();
        let (_, generation) = state.register_session("device-1", &[7u8; 32]);
        let (cancel, _rx) = tokio::sync::oneshot::channel();
        state.begin_rtc(
            "device-1",
            generation,
            1,
            true,
            false,
            false,
            cancel,
            Default::default(),
        );
        state.finish_rtc("device-1", 1);
        assert!(state.video_grace_deadline().is_some());

        let runner = tokio::spawn(run(state.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while video.status().enabled {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("capture should idle-stop after the viewer leaves");
        runner.abort();
    }

    #[test]
    fn grace_period_defaults_to_ten_seconds() {
        assert_eq!(VIDEO_IDLE_GRACE, Duration::from_secs(10));
    }
}
