//! Linux virtual microphone backed by PipeWire (`pw-loopback` + `pw-cat`).
//!
//! The persistent `Audio/Source` node (default `palmpad_mic`, description
//! "PalmPad 手机麦克风") is created once by [`PipeWireVirtualMic::start`] and
//! lives as long as the returned handle. Each phone-mic RTC session opens a
//! short-lived feed: `pw-cat --playback --raw ... -` reads raw s16le PCM from
//! stdin. PipeWire 1.4.x ignores a filename operand in raw mode, so the PCM
//! must go through the pipe (`-`).
//!
//! `write` is non-blocking: frames go into a small bounded queue drained by an
//! owner thread. Backpressure drops the oldest queued frames instead of
//! stalling the RTC pump.
//!
//! Child processes are always spawned by a long-lived owner thread (one for
//! the persistent `pw-loopback`, one per feed for `pw-cat`) and ask Linux to
//! SIGKILL them on parent-thread death (`PR_SET_PDEATHSIG`). `PDEATHSIG` is
//! bound to the *spawning thread*, not the process: spawning from a short-lived
//! tokio blocking-pool thread would kill `pw-cat` when that pool thread goes
//! idle after ~10 s. The owner threads stay alive for the lifetime of the
//! source/feed and kill and reap their child on stop/drop; the kernel signal
//! covers a crash of the whole process. `open()` therefore returns only after
//! the feed's owner thread has spawned and probed `pw-cat`.
//!
//! Limitations: sessions opened concurrently all feed the same `palmpad_mic`
//! source and therefore mix; two processes using the default names (for
//! example the desktop shell and a CLI built with `--features audio`) would
//! create duplicate PipeWire nodes. The 150 ms startup probe only confirms a
//! helper did not exit immediately; later failures surface through
//! `available()` and `write()`.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::{AudioFormat, AudioSink, MediaError, VirtualMic};

/// Default PipeWire `Audio/Source` node name exposed to applications.
pub const VIRTUAL_MIC_SOURCE: &str = "palmpad_mic";
/// Default feed node name that `pw-cat --target` streams PCM into.
pub const VIRTUAL_MIC_FEED: &str = "palmpad_mic_in";
/// Source description shown by PipeWire/PulseAudio device pickers.
pub const VIRTUAL_MIC_DESCRIPTION: &str = "PalmPad 手机麦克风";

/// How long to watch a freshly spawned helper before accepting it as running.
const STARTUP_PROBE: Duration = Duration::from_millis(150);
/// 12 × 20 ms = 240 ms of PCM buffered for the feed writer. Beyond this the
/// oldest frames are dropped so a blocked PipeWire graph cannot add latency or
/// block the RTC pump.
const MAX_QUEUED_FRAMES: usize = 12;
/// How often an owner thread checks whether its child exited on its own.
const OWNER_POLL: Duration = Duration::from_millis(50);

fn command_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn loopback_args(source_name: &str, feed_name: &str) -> Vec<String> {
    vec![
        "--name".into(),
        source_name.into(),
        "--channels".into(),
        "1".into(),
        "--channel-map".into(),
        "[ MONO ]".into(),
        "--capture-props".into(),
        format!(
            "node.name={feed_name} node.description=\"PalmPad 手机麦克风输入\" \
             node.autoconnect=false audio.position=[MONO]"
        ),
        "--playback-props".into(),
        format!(
            "media.class=Audio/Source node.name={source_name} \
             node.description=\"{VIRTUAL_MIC_DESCRIPTION}\" audio.position=[MONO]"
        ),
    ]
}

fn feed_args(format: AudioFormat, feed_name: &str) -> Vec<String> {
    let latency_ms = format.frame_ms.max(1);
    vec![
        "--playback".into(),
        "--raw".into(),
        "--format".into(),
        "s16".into(),
        "--rate".into(),
        format.sample_rate.to_string(),
        "--channels".into(),
        format.channels.to_string(),
        "--latency".into(),
        format!("{latency_ms}ms"),
        "--target".into(),
        feed_name.into(),
        "-".into(),
    ]
}

/// Ask Linux to SIGKILL the child when the *spawning thread* exits.
///
/// Callers must invoke [`spawn_probed`] from a long-lived owner thread; see
/// the module documentation.
#[cfg(target_os = "linux")]
fn install_parent_death_signal(command: &mut Command) {
    use std::os::unix::process::CommandExt;

    extern "C" {
        fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
    }
    const PR_SET_PDEATHSIG: i32 = 1;
    const SIGKILL: u64 = 9;

    // SAFETY: `pre_exec` only runs async-signal-safe `prctl` between fork and
    // exec; the closure allocates nothing.
    unsafe {
        command.pre_exec(|| {
            let result = prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0);
            if result == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
}

fn drain_stderr(mut stderr: impl Read) {
    let mut buffer = [0u8; 512];
    while matches!(stderr.read(&mut buffer), Ok(read) if read > 0) {}
}

/// Spawn a helper on the calling (long-lived owner) thread, probe it for the
/// startup window and arrange stderr draining. `PDEATHSIG` binds to the calling
/// thread, so never call this from a short-lived pool thread.
fn spawn_probed(mut command: Command, label: &str) -> Result<Child, MediaError> {
    install_parent_death_signal(&mut command);
    command.stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| MediaError::Device(format!("cannot start {label}: {error}")))?;
    std::thread::sleep(STARTUP_PROBE);
    match child.try_wait() {
        Ok(Some(status)) => {
            let mut detail = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut detail);
            }
            let detail = detail.trim();
            Err(MediaError::Device(if detail.is_empty() {
                format!("{label} exited ({status})")
            } else {
                format!("{label} exited ({status}): {detail}")
            }))
        }
        Ok(None) => {
            if let Some(stderr) = child.stderr.take() {
                let _ = std::thread::Builder::new()
                    .name(format!("{label}-stderr"))
                    .spawn(move || drain_stderr(stderr));
            }
            Ok(child)
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(MediaError::Device(format!(
                "{label} status check failed: {error}"
            )))
        }
    }
}

/// Persistent PipeWire virtual microphone source (`Audio/Source`).
pub struct PipeWireVirtualMic {
    alive: Arc<AtomicBool>,
    source_name: String,
    feed_name: String,
    stop: Mutex<Option<mpsc::SyncSender<()>>>,
    owner: Mutex<Option<JoinHandle<()>>>,
}

impl PipeWireVirtualMic {
    /// Start the persistent source using the default PalmPad node names.
    pub fn start() -> Result<Self, MediaError> {
        Self::start_with_names(VIRTUAL_MIC_SOURCE, VIRTUAL_MIC_FEED)
    }

    fn start_with_names(source_name: &str, feed_name: &str) -> Result<Self, MediaError> {
        if command_in_path("pw-loopback").is_none() || command_in_path("pw-cat").is_none() {
            return Err(MediaError::Unsupported);
        }
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), MediaError>>(1);
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(1);
        let alive = Arc::new(AtomicBool::new(false));
        let owner_alive = alive.clone();
        let source_owned = source_name.to_owned();
        let feed_owned = feed_name.to_owned();
        let owner = std::thread::Builder::new()
            .name("palmpad-mic-loopback".into())
            .spawn(move || {
                let mut command = Command::new("pw-loopback");
                command
                    .args(loopback_args(&source_owned, &feed_owned))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null());
                let mut child = match spawn_probed(command, "pw-loopback") {
                    Ok(child) => child,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                owner_alive.store(true, Ordering::Relaxed);
                if ready_tx.send(Ok(())).is_err() {
                    let _ = child.kill();
                    let _ = child.wait();
                    owner_alive.store(false, Ordering::Relaxed);
                    return;
                }
                loop {
                    match stop_rx.recv_timeout(OWNER_POLL) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                    match child.try_wait() {
                        Ok(Some(_)) | Err(_) => break,
                        Ok(None) => {}
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                owner_alive.store(false, Ordering::Relaxed);
            })
            .map_err(|error| MediaError::Device(format!("cannot start loopback owner: {error}")))?;

        let ready = match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(ready) => ready,
            Err(_) => {
                let _ = stop_tx.send(());
                let _ = owner.join();
                return Err(MediaError::Device(
                    "pw-loopback owner thread did not start".into(),
                ));
            }
        };
        match ready {
            Ok(()) => Ok(Self {
                alive,
                source_name: source_name.to_owned(),
                feed_name: feed_name.to_owned(),
                stop: Mutex::new(Some(stop_tx)),
                owner: Mutex::new(Some(owner)),
            }),
            Err(error) => {
                let _ = owner.join();
                Err(error)
            }
        }
    }

    /// The PipeWire node name applications select as a microphone.
    pub fn source_name(&self) -> &str {
        &self.source_name
    }
}

impl VirtualMic for PipeWireVirtualMic {
    fn name(&self) -> &'static str {
        "pipewire (pw-loopback)"
    }

    fn available(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
        if !self.available() {
            return Err(MediaError::Device(
                "virtual microphone source is not running".into(),
            ));
        }
        if format.sample_rate == 0 || format.channels == 0 {
            return Err(MediaError::Device("invalid audio format".into()));
        }
        let mut command = Command::new("pw-cat");
        command
            .args(feed_args(format, &self.feed_name))
            .stdout(Stdio::null());
        let feed = open_feed_with_command(command, "pw-cat", format)?;
        Ok(Box::new(feed))
    }
}

impl Drop for PipeWireVirtualMic {
    fn drop(&mut self) {
        if let Ok(mut stop) = self.stop.lock() {
            if let Some(tx) = stop.take() {
                let _ = tx.send(());
            }
        }
        if let Ok(mut owner) = self.owner.lock() {
            if let Some(handle) = owner.take() {
                let _ = handle.join();
            }
        }
        self.alive.store(false, Ordering::Relaxed);
    }
}

struct FeedState {
    frames: VecDeque<Vec<i16>>,
    stop: bool,
    error: Option<String>,
    exited: Option<String>,
    dropped: u64,
}

impl FeedState {
    fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
            stop: false,
            error: None,
            exited: None,
            dropped: 0,
        }
    }
}

type SharedFeedState = Arc<(Mutex<FeedState>, Condvar)>;

fn enqueue_frame(state: &SharedFeedState, samples: &[i16]) -> Result<(), MediaError> {
    let (lock, wake) = &**state;
    let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
    if guard.stop {
        return Err(MediaError::Device("virtual mic feed stopped".into()));
    }
    if let Some(exited) = &guard.exited {
        return Err(MediaError::Device(exited.clone()));
    }
    if let Some(error) = &guard.error {
        return Err(MediaError::Device(format!(
            "virtual mic feed write failed: {error}"
        )));
    }
    if samples.is_empty() {
        return Ok(());
    }
    while guard.frames.len() >= MAX_QUEUED_FRAMES {
        guard.frames.pop_front();
        guard.dropped = guard.dropped.saturating_add(1);
    }
    guard.frames.push_back(samples.to_vec());
    wake.notify_one();
    Ok(())
}

/// Spawn the feed's `pw-cat` on a dedicated owner thread, wait for the startup
/// probe, then keep reading the bounded PCM queue. The owner thread also polls
/// the child for unexpected exits and kills/reaps it on stop or error.
fn open_feed_with_command(
    mut command: Command,
    label: &'static str,
    format: AudioFormat,
) -> Result<PipeWireFeed, MediaError> {
    command.stdin(Stdio::piped()).stdout(Stdio::null());
    let state: SharedFeedState = Arc::new((Mutex::new(FeedState::new()), Condvar::new()));
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), MediaError>>(1);
    let state_thread = state.clone();
    let slot_thread = child_slot.clone();
    let writer = std::thread::Builder::new()
        .name("palmpad-mic-feed".into())
        .spawn(move || {
            let mut child = match spawn_probed(command, label) {
                Ok(child) => child,
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                    return;
                }
            };
            let Some(stdin) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                let _ = ready_tx.send(Err(MediaError::Device(format!("{label} has no stdin"))));
                return;
            };
            *slot_thread
                .lock()
                .unwrap_or_else(|error| error.into_inner()) = Some(child);
            if ready_tx.send(Ok(())).is_err() {
                cleanup_feed_child(&slot_thread);
                return;
            }
            feed_writer(stdin, state_thread, slot_thread);
        })
        .map_err(|error| MediaError::Device(format!("cannot start feed owner: {error}")))?;

    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(PipeWireFeed {
            format,
            state,
            child: child_slot,
            writer: Some(writer),
        }),
        Ok(Err(error)) => {
            let _ = writer.join();
            Err(error)
        }
        Err(_) => {
            {
                let (lock, wake) = &*state;
                let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
                guard.stop = true;
                wake.notify_all();
            }
            cleanup_feed_child(&child_slot);
            let _ = writer.join();
            Err(MediaError::Device(format!(
                "{label} owner thread did not start"
            )))
        }
    }
}

fn cleanup_feed_child(slot: &Arc<Mutex<Option<Child>>>) {
    let child = slot
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn feed_writer(
    mut stdin: impl Write,
    state: SharedFeedState,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let (lock, wake) = &*state;
    loop {
        let frame = {
            let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
            loop {
                if guard.stop || guard.error.is_some() || guard.exited.is_some() {
                    break None;
                }
                if let Some(frame) = guard.frames.pop_front() {
                    break Some(frame);
                }
                let child_exit = {
                    let mut child_guard =
                        child_slot.lock().unwrap_or_else(|error| error.into_inner());
                    match child_guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => Some(format!("virtual mic feed exited ({status})")),
                            Err(error) => Some(format!("virtual mic feed status failed: {error}")),
                            Ok(None) => None,
                        },
                        None => Some("virtual mic feed stopped".into()),
                    }
                };
                if let Some(message) = child_exit {
                    guard.exited = Some(message);
                    wake.notify_all();
                    break None;
                }
                let (next, _) = wake
                    .wait_timeout(guard, OWNER_POLL)
                    .unwrap_or_else(|error| error.into_inner());
                guard = next;
            }
        };
        let Some(frame) = frame else {
            break;
        };
        let mut bytes = Vec::with_capacity(frame.len() * 2);
        for sample in frame {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        if let Err(error) = stdin.write_all(&bytes) {
            let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
            if !guard.stop {
                guard.error = Some(error.to_string());
            }
            wake.notify_all();
            break;
        }
    }
    drop(stdin);
    cleanup_feed_child(&child_slot);
}

struct PipeWireFeed {
    format: AudioFormat,
    state: SharedFeedState,
    child: Arc<Mutex<Option<Child>>>,
    writer: Option<JoinHandle<()>>,
}

impl AudioSink for PipeWireFeed {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        enqueue_frame(&self.state, samples)
    }

    fn stop(&mut self) {
        {
            let (lock, wake) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
            guard.stop = true;
            guard.frames.clear();
            wake.notify_all();
        }
        {
            let mut guard = self.child.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(child) = guard.as_mut() {
                let _ = child.kill();
            }
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }

    fn dropped_frames(&self) -> u64 {
        let (lock, _) = &*self.state;
        lock.lock()
            .unwrap_or_else(|error| error.into_inner())
            .dropped
    }
}

impl Drop for PipeWireFeed {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn loopback_creates_a_mono_source_and_feed() {
        let args = loopback_args("palmpad_mic", "palmpad_mic_in");
        assert!(args
            .iter()
            .any(|arg| arg.contains("node.name=palmpad_mic_in")));
        assert!(args
            .iter()
            .any(|arg| arg.contains("media.class=Audio/Source")));
        assert!(args.iter().any(|arg| arg.contains("PalmPad 手机麦克风")));
        assert!(args
            .iter()
            .any(|arg| arg.contains("node.autoconnect=false")));
        assert!(!args.iter().any(|arg| arg.contains("node.autoconnect=true")));
    }

    #[test]
    fn feed_uses_raw_stdin_and_the_feed_node() {
        let args = feed_args(AudioFormat::VOICE, "palmpad_mic_in");
        assert!(args.iter().any(|arg| arg == "--raw"));
        assert!(args.iter().any(|arg| arg == "s16"));
        assert!(args.iter().any(|arg| arg == "48000"));
        assert!(args.iter().any(|arg| arg == "1"));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--target", "palmpad_mic_in"]));
        assert_eq!(args.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn backlog_drops_the_oldest_frames_and_rejects_after_stop() {
        let state: SharedFeedState = Arc::new((Mutex::new(FeedState::new()), Condvar::new()));
        let total = MAX_QUEUED_FRAMES + 5;
        for index in 0..total {
            enqueue_frame(&state, &[index as i16; 4]).unwrap();
        }
        {
            let guard = state.0.lock().unwrap();
            assert_eq!(guard.frames.len(), MAX_QUEUED_FRAMES);
            assert_eq!(guard.dropped, 5);
            assert_eq!(guard.frames.front().unwrap()[0], 5);
            assert_eq!(guard.frames.back().unwrap()[0], (total - 1) as i16);
        }
        {
            let mut guard = state.0.lock().unwrap();
            guard.stop = true;
        }
        let error = enqueue_frame(&state, &[1; 4]).unwrap_err();
        assert!(error.to_string().contains("stopped"), "{error}");

        let exited: SharedFeedState = Arc::new((Mutex::new(FeedState::new()), Condvar::new()));
        exited.0.lock().unwrap().exited = Some("virtual mic feed exited (signal: 9)".into());
        let error = enqueue_frame(&exited, &[1; 4]).unwrap_err();
        assert!(error.to_string().contains("exited"), "{error}");

        let failed: SharedFeedState = Arc::new((Mutex::new(FeedState::new()), Condvar::new()));
        failed.0.lock().unwrap().error = Some("broken pipe".into());
        let error = enqueue_frame(&failed, &[1; 4]).unwrap_err();
        assert!(error.to_string().contains("broken pipe"), "{error}");
    }

    #[test]
    fn feed_child_is_owned_by_a_long_lived_thread() {
        let (tx, rx) = mpsc::sync_channel::<PipeWireFeed>(1);
        let starter = std::thread::Builder::new()
            .name("short-lived-starter".into())
            .spawn(move || {
                let mut command = Command::new("sleep");
                command.arg("2");
                let feed = open_feed_with_command(command, "fake-pw-cat", AudioFormat::VOICE)
                    .expect("open fake feed");
                tx.send(feed).expect("hand feed back");
            })
            .expect("spawn starter");
        let mut feed = rx.recv().expect("receive feed");
        starter.join().expect("starter finished");
        // The starting thread is gone. PDEATHSIG bound to it would have killed
        // the child; the dedicated owner thread keeps it alive.
        std::thread::sleep(Duration::from_millis(300));
        feed.write(&vec![0i16; 960])
            .expect("owner thread keeps the child alive");
        feed.stop();
        let error = feed.write(&vec![0i16; 960]).unwrap_err();
        assert!(error.to_string().contains("stopped"), "{error}");
    }

    #[test]
    fn feed_reports_an_unexpected_child_exit() {
        let mut command = Command::new("sleep");
        command.arg("0.4");
        let mut feed = open_feed_with_command(command, "fake-pw-cat", AudioFormat::VOICE)
            .expect("open fake feed");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let exited = feed.state.0.lock().unwrap().exited.is_some();
            if exited || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            feed.state.0.lock().unwrap().exited.is_some(),
            "owner thread should notice child exit"
        );
        let error = feed.write(&vec![0i16; 960]).unwrap_err();
        assert!(error.to_string().contains("exited"), "{error}");
        feed.stop();
    }

    #[test]
    #[ignore = "needs a live PipeWire session with pw-loopback, pw-cat and pw-record"]
    fn live_virtual_mic_plays_a_tone() {
        use std::io::Read;
        use std::process::Command;

        let suffix = std::process::id();
        let source = format!("palmpad_mic_test_{suffix}");
        let feed = format!("palmpad_mic_test_in_{suffix}");
        let mic = PipeWireVirtualMic::start_with_names(&source, &feed).expect("start virtual mic");
        assert!(mic.available());
        let mut sink = mic.open(AudioFormat::VOICE).expect("open feed");

        let mut recorder = Command::new("pw-record")
            .args([
                "--raw",
                "--format",
                "s16",
                "--rate",
                "48000",
                "--channels",
                "1",
                "--target",
                &source,
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn pw-record");
        let mut stdout = recorder.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stdout.read_to_end(&mut bytes);
            bytes
        });

        std::thread::sleep(Duration::from_millis(250));
        let frame = AudioFormat::VOICE.samples_per_frame();
        let mut phase = 0.0f32;
        let step = 440.0 * 2.0 * std::f32::consts::PI / 48_000.0;
        for _ in 0..40 {
            let samples: Vec<i16> = (0..frame)
                .map(|_| {
                    let value = (phase.sin() * 12_000.0) as i16;
                    phase = (phase + step) % (2.0 * std::f32::consts::PI);
                    value
                })
                .collect();
            sink.write(&samples).expect("write feed");
            std::thread::sleep(Duration::from_millis(20));
        }
        sink.stop();
        let _ = recorder.kill();
        let _ = recorder.wait();
        let bytes = reader.join().unwrap();
        drop(mic);

        let (pairs, _) = bytes.as_chunks::<2>();
        let samples: Vec<i16> = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
        assert!(!samples.is_empty(), "pw-record captured no samples");
        let rms = (samples
            .iter()
            .map(|&s| f64::from(s) * f64::from(s))
            .sum::<f64>()
            / samples.len() as f64)
            .sqrt();
        assert!(rms > 1_000.0, "virtual mic tone too quiet: rms={rms:.1}");
    }

    #[test]
    #[ignore = "needs live PipeWire and waits >12s to outlive tokio's blocking-pool idle timeout"]
    fn live_virtual_mic_survives_blocking_pool_idle_timeout() {
        let suffix = std::process::id();
        let source = format!("palmpad_mic_keep_{suffix}");
        let feed = format!("palmpad_mic_keep_in_{suffix}");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("tokio runtime");
        // Both start and open run on short-lived spawn_blocking threads, as the
        // server does. The owner threads must outlive the pool's idle timeout.
        let mic = Arc::new(runtime.block_on(async {
            let source = source.clone();
            let feed = feed.clone();
            tokio::task::spawn_blocking(move || {
                PipeWireVirtualMic::start_with_names(&source, &feed)
            })
            .await
            .expect("start task")
            .expect("start virtual mic")
        }));
        let mic_for_open = mic.clone();
        let mut sink = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || mic_for_open.open(AudioFormat::VOICE))
                .await
                .expect("open task")
                .expect("open feed")
        });
        let frame = vec![0i16; AudioFormat::VOICE.samples_per_frame()];
        let started = Instant::now();
        let mut written = 0usize;
        while started.elapsed() < Duration::from_millis(12_500) {
            sink.write(&frame)
                .expect("virtual mic feed died before 12s");
            written += 1;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(written > 500, "expected >10s of frames, wrote {written}");
        assert!(mic.available(), "pw-loopback should still be alive");
        sink.stop();
        drop(mic);
        drop(runtime);
    }
}
