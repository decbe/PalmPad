//! Idle-stop supervisor for screen capture.
//!
//! Desktop sharing is enabled either passively by a phone request or manually
//! as a temporary pre-authorization. In both cases, once no viewer is active
//! for the grace period, the capture pipeline is shut down and the desktop
//! config is broadcast so the UI flips back to "off".

use std::sync::Arc;
use std::time::Duration;

use crate::state::AppState;

const TICK: Duration = Duration::from_millis(250);

/// Run until the runtime shuts down, stopping screen capture when its grace
/// deadline expires with no viewer.
pub async fn run(state: Arc<AppState>) {
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        let Some(stopped) = state.try_idle_stop_video() else {
            continue;
        };
        tracing::info!(
            grace_secs = stopped.grace_secs(),
            no_clients = stopped.no_clients,
            "screen capture idle-stopped after grace with no viewer"
        );
        state.audit(
            "video_idle_stop",
            None,
            serde_json::json!({
                "grace_secs": stopped.grace_secs(),
                "no_clients": stopped.no_clients,
            }),
        );
        crate::rtc::on_sharing_changed(&state, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::Device;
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
        assert_eq!(crate::state::VIDEO_NO_CLIENT_GRACE, Duration::from_secs(2));
    }

    #[test]
    fn toctou_concurrent_viewer_is_not_killed() {
        use std::sync::Barrier;
        let video = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state = state_with_video(video.clone());
        state.set_video_grace_periods(Duration::from_millis(10), Duration::from_millis(10));
        let viewer = Device::new("viewer", vec![19u8; 32]);
        let viewer_id = viewer.id.clone();
        state.devices.insert(viewer);
        video.set_enabled(true);
        state.update_video_grace();
        std::thread::sleep(Duration::from_millis(20));

        // Race the expired idle-stop decision against a new viewer request.
        // Whichever acquires the lifecycle lock first, the viewer survives:
        // either it fires after ensure() re-armed grace, or ensure() restarts
        // capture after an idle stop.
        let barrier = Arc::new(Barrier::new(2));
        let stopper = {
            let state = state.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                state.try_idle_stop_video().is_some()
            })
        };
        let device = state.devices.find_by_id(&viewer_id).unwrap();
        barrier.wait();
        assert!(state.ensure_video_sharing(&device));
        let _ = stopper.join();
        assert!(video.status().enabled, "new viewer must not be killed");

        let (_, generation) = state.register_session(&viewer_id, &[19u8; 32]);
        let (cancel, _rx) = tokio::sync::oneshot::channel();
        assert!(state.begin_rtc(
            &viewer_id,
            generation,
            1,
            true,
            false,
            false,
            cancel,
            Default::default(),
        ));
        assert!(state.video_active());
        assert!(state.video_grace_deadline().is_none());
        assert!(video.status().enabled);
        assert!(state.try_idle_stop_video().is_none());
        assert!(video.status().enabled);
    }

    #[tokio::test]
    async fn uses_short_grace_when_no_clients_alive_and_audits_real_period() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let audit_dir =
            std::env::temp_dir().join(format!("palmpad-video-idle-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&audit_dir).unwrap();
        let audit_path = audit_dir.join("audit.jsonl");

        let video = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state = state_with_video(video.clone());
        state.configure_audit(audit_path.clone()).unwrap();
        state.set_video_grace_periods(Duration::from_secs(5), Duration::from_millis(30));
        video.set_enabled(true);
        state.update_video_grace();
        let deadline = state.video_grace_deadline().expect("grace armed");
        assert!(deadline <= std::time::Instant::now() + Duration::from_millis(200));

        let runner = tokio::spawn(run(state.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while video.status().enabled {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("no-client grace should stop capture");
        runner.abort();
        let audit = std::fs::read_to_string(&audit_path).unwrap();
        assert!(audit.contains("\"event\":\"video_idle_stop\""), "{audit}");
        assert!(audit.contains("\"no_clients\":true"), "{audit}");
        assert!(audit.contains("\"grace_secs\":0.03"), "{audit}");

        // With a live control session the normal long grace is used instead.
        let video2 = Arc::new(StubVideo {
            enabled: AtomicBool::new(false),
        });
        let state2 = state_with_video(video2.clone());
        state2.configure_audit(audit_path.clone()).unwrap();
        state2.set_video_grace_periods(Duration::from_millis(30), Duration::from_secs(5));
        video2.set_enabled(true);
        state2.register_session("still-here", &[20u8; 32]);
        state2.update_video_grace();
        let deadline = state2.video_grace_deadline().expect("grace armed");
        assert!(deadline <= std::time::Instant::now() + Duration::from_millis(200));
        let runner2 = tokio::spawn(run(state2.clone()));
        tokio::time::timeout(Duration::from_secs(2), async {
            while video2.status().enabled {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("normal grace should stop capture");
        runner2.abort();
        let audit2 = std::fs::read_to_string(&audit_path).unwrap();
        assert!(audit2.contains("\"no_clients\":false"), "{audit2}");
        assert!(audit2.contains("\"grace_secs\":0.03"), "{audit2}");
        let _ = std::fs::remove_dir_all(&audit_dir);
    }
}
