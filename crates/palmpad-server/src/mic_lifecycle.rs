//! Virtual microphone node lifecycle supervisor.
//!
//! Mirrors `video_idle`: the PipeWire node is lazy and starts only when at
//! least one live control session has both the PC `mic` scope and cached
//! client permission (`granted`). When the last qualified client leaves, the
//! node stays alive for a teardown grace (default 20 s) so OBS/Zoom do not
//! lose the device across a short Wi-Fi blip; after the deadline it is
//! stopped and its helper processes/threads are reclaimed.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::state::AppState;

const TICK: Duration = Duration::from_millis(250);

pub async fn run(state: Arc<AppState>) {
    let mut ticker = tokio::time::interval(TICK);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_state = state.mic_node_state_name();
    let mut last_demand_seq = state.mic_demand_seq();
    loop {
        tokio::select! {
            _ = ticker.tick() => {}
            _ = state.mic_demand_changed() => {}
        }
        let current_demand_seq = state.mic_demand_seq();
        let demand_changed = current_demand_seq != last_demand_seq;
        last_demand_seq = current_demand_seq;
        step(&state, demand_changed).await;
        let current = state.mic_node_state_name();
        if current != last_state {
            last_state = current;
            state.broadcast_rtc_config();
        }
    }
}

async fn step(state: &Arc<AppState>, demand_changed: bool) {
    if !state.mic_supported() {
        state.cancel_mic_grace();
        return;
    }
    let Some(mic) = state.virtual_mic() else {
        return;
    };
    if state.should_run_virtual_mic_node() {
        state.cancel_mic_grace();
        if !mic.is_running() && mic.node_state() != palmpad_media::VirtualMicNodeState::Starting {
            // After the bounded helper-restart budget is exhausted the node
            // rests in Error; retry only when demand actually changes instead
            // of hammering `pw-loopback` every tick.
            if matches!(mic.node_state(), palmpad_media::VirtualMicNodeState::Error)
                && !demand_changed
            {
                return;
            }
            let mic_for_start = mic.clone();
            let started = tokio::task::spawn_blocking(move || mic_for_start.ensure_started()).await;
            match started {
                Ok(Ok(())) => {
                    tracing::info!(backend = mic.name(), "virtual microphone node started");
                    state.audit("mic_node_start", None, serde_json::json!({}));
                    state.broadcast_rtc_config();
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "virtual microphone node failed to start");
                    state.audit(
                        "mic_node_error",
                        None,
                        serde_json::json!({ "detail": error.to_string() }),
                    );
                    state.broadcast_rtc_config();
                }
                Err(error) => {
                    tracing::warn!(%error, "virtual microphone start task failed");
                }
            }
        }
        return;
    }
    if !mic.is_running() {
        state.cancel_mic_grace();
        return;
    }
    let Some(deadline) = state.arm_mic_grace() else {
        return;
    };
    if Instant::now() < deadline {
        return;
    }
    // Re-check demand after arming/holding the deadline; a permission grant
    // that raced with the timer cancels teardown.
    if state.should_run_virtual_mic_node() {
        state.cancel_mic_grace();
        return;
    }
    if !state.take_expired_mic_grace(Instant::now()) {
        return;
    }
    let mic_for_stop = mic.clone();
    let stopped = tokio::task::spawn_blocking(move || {
        mic_for_stop.set_active_epoch(None);
        mic_for_stop.stop();
    })
    .await;
    if stopped.is_ok() {
        tracing::info!("virtual microphone node stopped after teardown grace");
        state.audit(
            "mic_node_stop",
            None,
            serde_json::json!({ "grace_secs": state.mic_teardown_grace().as_secs_f64() }),
        );
    }
    state.broadcast_rtc_config();
}

#[cfg(all(test, feature = "audio"))]
mod tests {
    use super::*;
    use crate::devices::{Device, MemoryDeviceStore};
    use crate::pairing::AutoApprover;
    use crate::state::{ClientMicPermission, MicOwner, MicTransport};
    use crate::text::RecordingTextSink;
    use palmpad_input::UnsupportedBackend;
    use palmpad_media::{AudioFormat, AudioSink, MediaError, VirtualMic, VirtualMicNodeState};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;

    #[derive(Default)]
    struct TestMic {
        supported: bool,
        running: AtomicBool,
        starts: AtomicUsize,
        stops: AtomicUsize,
        active_epoch: Mutex<Option<u64>>,
    }

    struct DummySink(AudioFormat);
    impl AudioSink for DummySink {
        fn format(&self) -> AudioFormat {
            self.0
        }
        fn write(&mut self, _samples: &[i16]) -> Result<(), MediaError> {
            Ok(())
        }
        fn stop(&mut self) {}
    }

    impl VirtualMic for TestMic {
        fn name(&self) -> &'static str {
            "test lazy mic"
        }
        fn supported(&self) -> bool {
            self.supported
        }
        fn available(&self) -> bool {
            self.running.load(Ordering::Relaxed)
        }
        fn node_state(&self) -> VirtualMicNodeState {
            if !self.supported {
                VirtualMicNodeState::Unsupported
            } else if self.running.load(Ordering::Relaxed) {
                VirtualMicNodeState::Running
            } else {
                VirtualMicNodeState::Stopped
            }
        }
        fn ensure_started(&self) -> Result<(), MediaError> {
            if !self.supported {
                return Err(MediaError::Unsupported);
            }
            self.starts.fetch_add(1, Ordering::Relaxed);
            self.running.store(true, Ordering::Relaxed);
            Ok(())
        }
        fn stop(&self) {
            self.stops.fetch_add(1, Ordering::Relaxed);
            self.running.store(false, Ordering::Relaxed);
        }
        fn set_active_epoch(&self, epoch: Option<u64>) {
            *self.active_epoch.lock().unwrap() = epoch;
        }
        fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
            Ok(Box::new(DummySink(format)))
        }
        fn open_writer(
            &self,
            format: AudioFormat,
            _epoch: u64,
        ) -> Result<Box<dyn AudioSink>, MediaError> {
            Ok(Box::new(DummySink(format)))
        }
    }

    fn test_state(mic: Arc<TestMic>) -> Arc<AppState> {
        let state = AppState::new(
            "127.0.0.1",
            12000,
            Arc::new(MemoryDeviceStore::new()),
            Arc::new(UnsupportedBackend),
            Arc::new(RecordingTextSink::new()),
            Arc::new(AutoApprover),
        );
        state.configure_virtual_mic(mic);
        state.set_mic_teardown_grace_period(Duration::from_millis(80));
        state
    }

    async fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        condition()
    }

    #[tokio::test]
    async fn zero_clients_starts_no_node() {
        let mic = Arc::new(TestMic {
            supported: true,
            ..Default::default()
        });
        let state = test_state(mic.clone());
        let runner = tokio::spawn(run(state.clone()));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(!mic.available());
        assert_eq!(mic.starts.load(Ordering::Relaxed), 0);
        runner.abort();
    }

    #[tokio::test]
    async fn scope_without_client_grant_starts_no_node() {
        let mic = Arc::new(TestMic {
            supported: true,
            ..Default::default()
        });
        let state = test_state(mic.clone());
        let device = Device::new("Phone", vec![31u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        state
            .set_scopes(&id, &["text".into(), "mic".into()])
            .unwrap();
        state.register_session(&id, &[31u8; 32]);
        assert_eq!(
            state.client_mic_permission(&id),
            Some(ClientMicPermission::Unknown)
        );
        let runner = tokio::spawn(run(state.clone()));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(!mic.available());
        assert_eq!(mic.starts.load(Ordering::Relaxed), 0);
        runner.abort();
    }

    #[tokio::test]
    async fn starts_on_first_qualified_client_and_stops_after_grace() {
        let mic = Arc::new(TestMic {
            supported: true,
            ..Default::default()
        });
        let state = test_state(mic.clone());
        let device = Device::new("Phone", vec![32u8; 32]);
        let id = device.id.clone();
        state.devices.insert(device);
        state
            .set_scopes(&id, &["text".into(), "mic".into()])
            .unwrap();
        let (_, generation) = state.register_session(&id, &[32u8; 32]);
        let runner = tokio::spawn(run(state.clone()));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!mic.available());
        state.set_client_mic_permission(&id, generation, ClientMicPermission::Granted);
        assert!(
            wait_until(|| mic.available(), Duration::from_secs(2)).await,
            "node should start for a qualified client"
        );
        assert_eq!(mic.starts.load(Ordering::Relaxed), 1);

        // Last qualified client leaves: node stays for grace, then stops.
        assert!(state.unregister_session(&id, generation));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(mic.available(), "node must survive the teardown grace");
        assert!(
            wait_until(|| !mic.available(), Duration::from_secs(2)).await,
            "node should stop after the teardown grace"
        );
        assert_eq!(mic.stops.load(Ordering::Relaxed), 1);
        runner.abort();
    }

    #[tokio::test]
    async fn preemption_hands_lease_to_new_owner() {
        let mic = Arc::new(TestMic {
            supported: true,
            ..Default::default()
        });
        let state = test_state(mic.clone());
        let a = Device::new("Phone A", vec![33u8; 32]);
        let b = Device::new("Phone B", vec![34u8; 32]);
        let aid = a.id.clone();
        let bid = b.id.clone();
        state.devices.insert(a);
        state.devices.insert(b);
        state
            .set_scopes(&aid, &["text".into(), "mic".into()])
            .unwrap();
        state
            .set_scopes(&bid, &["text".into(), "mic".into()])
            .unwrap();
        let (mut a_rx, a_gen) = state.register_session(&aid, &[1u8; 32]);
        let (_, b_gen) = state.register_session(&bid, &[2u8; 32]);
        let epoch_a = state
            .acquire_mic(&aid, a_gen, MicTransport::Rtc, 1)
            .unwrap();
        assert_eq!(mic.active_epoch.lock().unwrap().to_owned(), Some(epoch_a));
        let epoch_b = state.acquire_mic(&bid, b_gen, MicTransport::Ws, 2).unwrap();
        assert!(epoch_b > epoch_a);
        assert_eq!(mic.active_epoch.lock().unwrap().to_owned(), Some(epoch_b));
        assert!(
            matches!(state.mic_owner(), MicOwner::Device { ref device_id, .. } if *device_id == bid)
        );
        assert!(state.mic_owner_matches(&bid, b_gen, MicTransport::Ws, 2));
        assert!(!state.mic_owner_matches(&aid, a_gen, MicTransport::Rtc, 1));
        let mut preempted = None;
        while let Ok(message) = a_rx.try_recv() {
            if let palmpad_core::ControlMessage::MicPreempted(event) = message {
                preempted = Some(event);
            }
        }
        let preempted = preempted.expect("old owner must receive mic_preempted");
        assert_eq!(preempted.by_device_id, bid);
        assert_eq!(preempted.by_device_name, "Phone B");
        runner_cleanup(&state);
    }

    #[tokio::test]
    async fn owner_disconnect_returns_to_silence_without_opening_standby() {
        let mic = Arc::new(TestMic {
            supported: true,
            ..Default::default()
        });
        let state = test_state(mic.clone());
        let a = Device::new("Phone A", vec![35u8; 32]);
        let b = Device::new("Phone B", vec![36u8; 32]);
        let aid = a.id.clone();
        let bid = b.id.clone();
        state.devices.insert(a);
        state.devices.insert(b);
        state
            .set_scopes(&aid, &["text".into(), "mic".into()])
            .unwrap();
        state
            .set_scopes(&bid, &["text".into(), "mic".into()])
            .unwrap();
        let (_, a_gen) = state.register_session(&aid, &[3u8; 32]);
        let (_, b_gen) = state.register_session(&bid, &[4u8; 32]);
        state.set_client_mic_permission(&bid, b_gen, ClientMicPermission::Granted);
        state.set_client_mic_permission(&aid, a_gen, ClientMicPermission::Granted);
        state
            .acquire_mic(&aid, a_gen, MicTransport::Rtc, 1)
            .unwrap();
        assert!(
            matches!(state.mic_owner(), MicOwner::Device { ref device_id, .. } if *device_id == aid)
        );
        assert_eq!(state.mic_standby_count(), 1);

        // Owner leaves; standby B must stay silent and not be auto-promoted.
        assert!(state.unregister_session(&aid, a_gen));
        assert_eq!(state.mic_owner(), MicOwner::Free);
        assert_eq!(*mic.active_epoch.lock().unwrap(), None);
        assert!(!state.mic_owner_matches(&bid, b_gen, MicTransport::Ws, 2));
        assert_eq!(state.mic_standby_count(), 1);
        // B is still qualified, so the node remains available for instant tap.
        assert!(state.should_run_virtual_mic_node());
    }

    fn runner_cleanup(_state: &Arc<AppState>) {}
}
