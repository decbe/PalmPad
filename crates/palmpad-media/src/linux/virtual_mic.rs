//! Linux virtual microphone backed by PipeWire (`pw-loopback` + a singleton
//! `pw-cat` output pump).
//!
//! Probing is lazy: constructing the controller only checks that the helper
//! binaries exist. The PipeWire `Audio/Source` node (`palmpad_mic`,
//! "PalmPad 手机麦克风") and the single `pw-cat` writer are started by
//! [`PipeWireVirtualMic::ensure_started`] and stopped by
//! [`PipeWireVirtualMic::stop`], driven by the server's microphone lifecycle.
//!
//! Multiple phone sessions never spawn competing `pw-cat` processes. A single
//! long-lived owner thread owns both helpers, writes one 20 ms frame every tick
//! from a shared soft jitter buffer, fills silence on underrun, and applies
//! 5 ms fades at start/stop/epoch switches so downstream applications see a
//! continuous physical-microphone-like source. Writers carry an `epoch`; a
//! stale epoch (after a device takeover) is silently discarded.
//!
//! Child processes are spawned by the long-lived owner thread and use
//! `PR_SET_PDEATHSIG` so a process crash reaps them. If `pw-cat` exits while
//! the node should stay running it is restarted with 250 ms → 1 s → 3 s
//! backoff, then the node enters `Error`. A non-blocking `flock` on
//! `$XDG_RUNTIME_DIR/palmpad-mic.lock` prevents duplicate default node names
//! when the desktop shell and CLI both run with audio support.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{AudioFormat, AudioSink, MediaError, VirtualMic, VirtualMicNodeState};

/// Default PipeWire `Audio/Source` node name exposed to applications.
pub const VIRTUAL_MIC_SOURCE: &str = "palmpad_mic";
/// Default feed node name that `pw-cat --target` streams PCM into.
pub const VIRTUAL_MIC_FEED: &str = "palmpad_mic_in";
/// Source description shown by PipeWire/PulseAudio device pickers.
pub const VIRTUAL_MIC_DESCRIPTION: &str = "PalmPad 手机麦克风";

/// How long to watch a freshly spawned helper before accepting it as running.
const STARTUP_PROBE: Duration = Duration::from_millis(150);
/// Target pre-buffer depth before starting playback (40 ms).
const TARGET_BUFFER_FRAMES: usize = 2;
/// Hard bound (8 × 20 ms = 160 ms) before dropping the oldest queued frames.
const MAX_QUEUED_FRAMES: usize = 8;
/// Fade-in/out length in samples (5 ms at 48 kHz).
const RAMP_SAMPLES: usize = 240;
/// How often the owner thread checks its children for unexpected exits.
const TICK: Duration = Duration::from_millis(20);

fn command_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn loopback_args(source_name: &str, feed_name: &str, description: &str) -> Vec<String> {
    vec![
        "--name".into(),
        source_name.into(),
        "--channels".into(),
        "1".into(),
        // PipeWire 1.0.x (Ubuntu 24.04) prints `--channel-map` in --help but
        // rejects the long option in getopt_long; the short `-m` works on
        // both 1.0.x and newer PipeWire.
        "-m".into(),
        "[ MONO ]".into(),
        "--capture-props".into(),
        format!(
            "node.name={feed_name} node.description=\"PalmPad 手机麦克风输入\" \
             node.autoconnect=false audio.position=[MONO]"
        ),
        "--playback-props".into(),
        format!(
            "media.class=Audio/Source node.name={source_name} \
             node.description=\"{description}\" audio.position=[MONO]"
        ),
    ]
}

fn feed_args(format: AudioFormat, feed_name: &str, raw_flag: bool) -> Vec<String> {
    let latency_ms = format.frame_ms.max(1);
    let mut args = vec!["--playback".to_owned()];
    if raw_flag {
        args.push("--raw".into());
    }
    args.extend([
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
    ]);
    args
}

/// Ask Linux to SIGKILL the child when the *spawning thread* exits.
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

fn state_code(state: VirtualMicNodeState) -> u8 {
    match state {
        VirtualMicNodeState::Unsupported => 0,
        VirtualMicNodeState::Stopped => 1,
        VirtualMicNodeState::Starting => 2,
        VirtualMicNodeState::Running => 3,
        VirtualMicNodeState::Degraded => 4,
        VirtualMicNodeState::Error => 5,
    }
}

fn state_from_code(code: u8) -> VirtualMicNodeState {
    match code {
        0 => VirtualMicNodeState::Unsupported,
        2 => VirtualMicNodeState::Starting,
        3 => VirtualMicNodeState::Running,
        4 => VirtualMicNodeState::Degraded,
        5 => VirtualMicNodeState::Error,
        _ => VirtualMicNodeState::Stopped,
    }
}

/// Shared soft jitter buffer between writers and the singleton output pump.
struct PumpState {
    active_epoch: Option<u64>,
    frames: VecDeque<(u64, Vec<i16>)>,
    stop: bool,
    dropped: u64,
}

struct SharedPump {
    state: Mutex<PumpState>,
}

impl SharedPump {
    fn new() -> Self {
        Self {
            state: Mutex::new(PumpState {
                active_epoch: None,
                frames: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
                stop: false,
                dropped: 0,
            }),
        }
    }
}

/// Pure clock producing one 20 ms PCM frame per tick from the shared queue.
/// Kept independent of processes so ramp/silence behavior is unit-testable.
struct PumpClock {
    last_epoch: Option<u64>,
    was_speaking: bool,
    last_sample: i16,
}

impl PumpClock {
    fn new() -> Self {
        Self {
            last_epoch: None,
            was_speaking: false,
            last_sample: 0,
        }
    }

    fn render(&mut self, state: &mut PumpState, frame_len: usize) -> Vec<i16> {
        let mut out = vec![0i16; frame_len];
        let target = state.active_epoch;
        if target != self.last_epoch {
            // Drop frames from the stale epoch; fade out the previous owner's
            // last sample instead of cutting hard to zero.
            state.frames.retain(|(epoch, _)| Some(*epoch) == target);
            self.last_epoch = target;
            if self.was_speaking {
                apply_decay(&mut out, self.last_sample, RAMP_SAMPLES);
                self.was_speaking = false;
                self.last_sample = 0;
                return out;
            }
            self.was_speaking = false;
            self.last_sample = 0;
        }
        if !self.was_speaking && state.frames.len() < TARGET_BUFFER_FRAMES {
            // Pre-buffer two frames (40 ms) before first playback so the
            // opening word does not stutter.
            return out;
        }
        if let Some((epoch, frame)) = state.frames.pop_front() {
            if Some(epoch) == target {
                let copy = frame.len().min(frame_len);
                out[..copy].copy_from_slice(&frame[..copy]);
                if !self.was_speaking {
                    apply_fade_in(&mut out, RAMP_SAMPLES);
                    self.was_speaking = true;
                }
                self.last_sample = *out.last().unwrap_or(&0);
            }
        } else if self.was_speaking {
            // Comfort silence / PLC after a brief underrun.
            apply_decay(&mut out, self.last_sample, RAMP_SAMPLES);
            self.was_speaking = false;
            self.last_sample = 0;
        }
        out
    }
}

fn apply_fade_in(frame: &mut [i16], ramp: usize) {
    let ramp = ramp.min(frame.len()).max(1);
    for (index, sample) in frame[..ramp].iter_mut().enumerate() {
        let gain = (index + 1) as f32 / ramp as f32;
        *sample = (*sample as f32 * gain).round() as i16;
    }
}

fn apply_decay(frame: &mut [i16], last_sample: i16, ramp: usize) {
    let ramp = ramp.min(frame.len()).max(1);
    for (index, sample) in frame[..ramp].iter_mut().enumerate() {
        let gain = (ramp - 1 - index) as f32 / ramp as f32;
        *sample = (last_sample as f32 * gain).round() as i16;
    }
}

fn enqueue_frame(
    pump: &SharedPump,
    epoch: u64,
    samples: &[i16],
    writer_stopped: bool,
) -> Result<(), MediaError> {
    if writer_stopped {
        return Err(MediaError::Device("virtual mic writer stopped".into()));
    }
    if samples.is_empty() {
        return Ok(());
    }
    let mut state = pump.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.stop {
        return Err(MediaError::Device("virtual microphone node stopped".into()));
    }
    if state.active_epoch != Some(epoch) {
        // A stale writer (preempted owner) is silently discarded.
        return Ok(());
    }
    while state.frames.len() >= MAX_QUEUED_FRAMES {
        // Prefer dropping old frames; keep the newest audio timely.
        state.frames.pop_front();
        state.dropped = state.dropped.saturating_add(1);
    }
    state.frames.push_back((epoch, samples.to_vec()));
    Ok(())
}

struct WriterHandle {
    pump: Arc<SharedPump>,
    epoch: u64,
    format: AudioFormat,
    stopped: bool,
}

impl AudioSink for WriterHandle {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        enqueue_frame(&self.pump, self.epoch, samples, self.stopped)
    }

    fn stop(&mut self) {
        self.stopped = true;
    }

    fn dropped_frames(&self) -> u64 {
        self.pump
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dropped
    }
}

impl Drop for WriterHandle {
    fn drop(&mut self) {
        self.stopped = true;
    }
}

struct ChildPipe {
    child: Child,
    stdin: ChildStdin,
}

impl ChildPipe {
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_cat(feed_name: &str, format: AudioFormat) -> Result<ChildPipe, MediaError> {
    let raw_flag = crate::linux::pw_supports_raw_flag("pw-cat");
    let mut command = Command::new("pw-cat");
    command
        .args(feed_args(format, feed_name, raw_flag))
        .stdin(Stdio::piped())
        .stdout(Stdio::null());
    let mut child = spawn_probed(command, "pw-cat")?;
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(MediaError::Device("pw-cat has no stdin".into()));
    };
    Ok(ChildPipe { child, stdin })
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

fn open_lock_file(path: &Path) -> (bool, Option<File>) {
    let Ok(file) = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
    else {
        return (true, None);
    };
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        (true, Some(file))
    } else {
        (false, None)
    }
}

fn acquire_node_lock() -> (bool, Option<File>) {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    open_lock_file(&dir.join("palmpad-mic.lock"))
}

struct RunningNode {
    stop: Arc<AtomicBool>,
    owner: JoinHandle<()>,
}

/// Lazy PipeWire virtual microphone controller.
pub struct PipeWireVirtualMic {
    supported: bool,
    source_name: String,
    feed_name: String,
    runtime: Mutex<Option<RunningNode>>,
    state: Arc<AtomicU8>,
    detail: Arc<Mutex<Option<String>>>,
    pump: Arc<SharedPump>,
}

impl PipeWireVirtualMic {
    /// Probe capabilities without spawning any helper process.
    pub fn probe() -> Result<Self, MediaError> {
        if command_in_path("pw-loopback").is_none() || command_in_path("pw-cat").is_none() {
            return Err(MediaError::Unsupported);
        }
        Ok(Self {
            supported: true,
            source_name: VIRTUAL_MIC_SOURCE.to_owned(),
            feed_name: VIRTUAL_MIC_FEED.to_owned(),
            runtime: Mutex::new(None),
            state: Arc::new(AtomicU8::new(state_code(VirtualMicNodeState::Stopped))),
            detail: Arc::new(Mutex::new(None)),
            pump: Arc::new(SharedPump::new()),
        })
    }

    /// Legacy eager start: probe + ensure the node is running.
    pub fn start() -> Result<Self, MediaError> {
        let mic = Self::probe()?;
        mic.ensure_started()?;
        Ok(mic)
    }

    /// Legacy test constructor with custom default node names.
    pub fn start_with_names(source_name: &str, feed_name: &str) -> Result<Self, MediaError> {
        let base = Self::probe()?;
        let mic = Self {
            supported: base.supported,
            source_name: source_name.to_owned(),
            feed_name: feed_name.to_owned(),
            runtime: Mutex::new(None),
            state: base.state.clone(),
            detail: base.detail.clone(),
            pump: base.pump.clone(),
        };
        mic.ensure_started()?;
        Ok(mic)
    }

    fn set_state(&self, state: VirtualMicNodeState, detail: Option<String>) {
        *self.detail.lock().unwrap_or_else(|e| e.into_inner()) = detail;
        self.state.store(state_code(state), Ordering::Release);
    }

    fn state(&self) -> VirtualMicNodeState {
        state_from_code(self.state.load(Ordering::Acquire))
    }

    /// The PipeWire node name applications select as a microphone.
    pub fn source_name(&self) -> &str {
        &self.source_name
    }
}

struct OwnerArgs {
    source_name: String,
    feed_name: String,
    format: AudioFormat,
    stop: Arc<AtomicBool>,
    state: Arc<AtomicU8>,
    detail: Arc<Mutex<Option<String>>>,
    pump: Arc<SharedPump>,
}

fn owner_main(args: OwnerArgs, ready: std::sync::mpsc::SyncSender<Result<(), MediaError>>) {
    let OwnerArgs {
        source_name,
        feed_name,
        format,
        stop,
        state,
        detail,
        pump,
    } = args;
    let set_state = |next: VirtualMicNodeState, detail_text: Option<String>| {
        *detail.lock().unwrap_or_else(|e| e.into_inner()) = detail_text;
        state.store(state_code(next), Ordering::Release);
    };

    {
        let mut guard = pump.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.stop = false;
        guard.frames.clear();
        guard.dropped = 0;
    }

    // One lock guard or suffixed names avoid duplicate default nodes.
    let (primary_free, lock_file) = acquire_node_lock();
    let (source, feed, description) = if primary_free {
        (source_name, feed_name, VIRTUAL_MIC_DESCRIPTION.to_owned())
    } else {
        let pid = std::process::id();
        (
            format!("{source_name}_{pid}"),
            format!("{feed_name}_{pid}"),
            format!("{VIRTUAL_MIC_DESCRIPTION} ({pid})"),
        )
    };
    let _lock = lock_file;

    let mut command = Command::new("pw-loopback");
    command
        .args(loopback_args(&source, &feed, &description))
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    let mut loopback = match spawn_probed(command, "pw-loopback") {
        Ok(child) => child,
        Err(error) => {
            set_state(VirtualMicNodeState::Error, Some(error.to_string()));
            let _ = ready.send(Err(error));
            return;
        }
    };
    set_state(VirtualMicNodeState::Starting, None);

    let frame_samples = format.samples_per_frame().max(1);
    let mut clock = PumpClock::new();
    let mut restarts = 0usize;
    let mut ready_sent = false;
    let result: Result<(), String> = 'pump: loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        let mut cat = match spawn_cat(&feed, format) {
            Ok(cat) => cat,
            Err(error) => {
                break Err(error.to_string());
            }
        };
        set_state(VirtualMicNodeState::Running, None);
        let cat_started = Instant::now();
        let mut first_ready = true;
        let mut next_tick = Instant::now();
        let last_write_error: Option<String>;
        loop {
            if stop.load(Ordering::Relaxed) {
                cat.kill();
                break 'pump Ok(());
            }
            if pump.state.lock().unwrap_or_else(|e| e.into_inner()).stop {
                cat.kill();
                break 'pump Ok(());
            }
            match loopback.try_wait() {
                Ok(Some(status)) => {
                    cat.kill();
                    break 'pump Err(format!("pw-loopback exited ({status})"));
                }
                Err(error) => {
                    cat.kill();
                    break 'pump Err(format!("pw-loopback status failed: {error}"));
                }
                Ok(None) => {}
            }
            let frame = {
                let mut guard = pump.state.lock().unwrap_or_else(|e| e.into_inner());
                clock.render(&mut guard, frame_samples)
            };
            let mut bytes = Vec::with_capacity(frame.len() * 2);
            for sample in &frame {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            if let Err(error) = cat.stdin.write_all(&bytes) {
                last_write_error = Some(error.to_string());
                cat.kill();
                break;
            }
            if first_ready {
                first_ready = false;
                ready_sent = true;
                let _ = ready.send(Ok(()));
            }
            match cat.child.try_wait() {
                Ok(Some(status)) => {
                    cat.kill();
                    last_write_error = Some(format!("pw-cat exited ({status})"));
                    break;
                }
                Err(error) => {
                    cat.kill();
                    last_write_error = Some(format!("pw-cat status failed: {error}"));
                    break;
                }
                Ok(None) => {}
            }
            next_tick += TICK;
            let now = Instant::now();
            if next_tick + Duration::from_millis(40) < now {
                next_tick = now;
            }
            sleep_interruptible(&stop, next_tick.saturating_duration_since(now));
        }

        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        // Unexpected pw-cat exit: restart with 250 ms → 1 s → 3 s backoff.
        if cat_started.elapsed() >= Duration::from_secs(10) {
            restarts = 0;
        }
        if restarts >= 3 {
            break Err(last_write_error.unwrap_or_else(|| "pw-cat exited".into()));
        }
        let backoff = [250u64, 1_000, 3_000][restarts.min(2)];
        let detail_text = last_write_error.unwrap_or_else(|| "pw-cat exited".into());
        set_state(
            VirtualMicNodeState::Degraded,
            Some(format!("{detail_text}; restarting in {backoff}ms")),
        );
        restarts += 1;
        sleep_interruptible(&stop, Duration::from_millis(backoff));
    };

    let _ = loopback.kill();
    let _ = loopback.wait();
    {
        let mut guard = pump.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.stop = true;
        guard.frames.clear();
        guard.active_epoch = None;
    }
    match result {
        Ok(()) => {
            if !ready_sent {
                let _ = ready.send(Err(MediaError::Device(
                    "virtual microphone stopped before starting".into(),
                )));
            }
            set_state(VirtualMicNodeState::Stopped, None);
        }
        Err(error) => {
            eprintln!("palmpad virtual microphone node failed: {error}");
            if !ready_sent {
                let _ = ready.send(Err(MediaError::Device(error.clone())));
            }
            set_state(VirtualMicNodeState::Error, Some(error));
        }
    }
}

impl VirtualMic for PipeWireVirtualMic {
    fn name(&self) -> &'static str {
        "pipewire (pw-loopback)"
    }

    fn supported(&self) -> bool {
        self.supported
    }

    fn available(&self) -> bool {
        self.is_running()
    }

    fn node_state(&self) -> VirtualMicNodeState {
        self.state()
    }

    fn ensure_started(&self) -> Result<(), MediaError> {
        let mut runtime = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        if runtime.is_some() {
            if self.state() != VirtualMicNodeState::Error {
                return Ok(());
            }
            // The owner thread already exited after exhausting its restart
            // budget; reap it before spawning a fresh node for new demand.
            if let Some(dead) = runtime.take() {
                let _ = dead.owner.join();
            }
        }
        if !self.supported {
            self.set_state(VirtualMicNodeState::Unsupported, None);
            return Err(MediaError::Unsupported);
        }
        self.set_state(VirtualMicNodeState::Starting, None);
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), MediaError>>(1);
        let args = OwnerArgs {
            source_name: self.source_name.clone(),
            feed_name: self.feed_name.clone(),
            format: AudioFormat::VOICE,
            stop: stop.clone(),
            state: self.state.clone(),
            detail: self.detail.clone(),
            pump: self.pump.clone(),
        };
        let owner = std::thread::Builder::new()
            .name("palmpad-mic-owner".into())
            .spawn(move || owner_main(args, ready_tx))
            .map_err(|error| {
                self.set_state(
                    VirtualMicNodeState::Error,
                    Some(format!("cannot start mic owner: {error}")),
                );
                MediaError::Device(format!("cannot start mic owner: {error}"))
            })?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {
                *runtime = Some(RunningNode { stop, owner });
                Ok(())
            }
            Ok(Err(error)) => {
                let _ = owner.join();
                *runtime = None;
                Err(error)
            }
            Err(_) => {
                stop.store(true, Ordering::Relaxed);
                let _ = owner.join();
                *runtime = None;
                let error = MediaError::Device("virtual microphone owner did not start".into());
                self.set_state(VirtualMicNodeState::Error, Some(error.to_string()));
                Err(error)
            }
        }
    }

    fn stop(&self) {
        let mut runtime = self.runtime.lock().unwrap_or_else(|e| e.into_inner());
        let Some(node) = runtime.take() else {
            return;
        };
        node.stop.store(true, Ordering::Relaxed);
        {
            let mut guard = self.pump.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            guard.frames.clear();
            guard.active_epoch = None;
        }
        let _ = node.owner.join();
        if self.state() != VirtualMicNodeState::Error {
            self.set_state(VirtualMicNodeState::Stopped, None);
        }
    }

    fn set_active_epoch(&self, epoch: Option<u64>) {
        let mut guard = self.pump.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.active_epoch == epoch {
            return;
        }
        guard.active_epoch = epoch;
        guard
            .frames
            .retain(|(frame_epoch, _)| Some(*frame_epoch) == epoch);
    }

    fn detail(&self) -> Option<String> {
        self.detail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
        let epoch = {
            let mut guard = self.pump.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.active_epoch.is_none() {
                guard.active_epoch = Some(0);
            }
            guard.active_epoch.unwrap_or(0)
        };
        self.open_writer(format, epoch)
    }

    fn open_writer(
        &self,
        format: AudioFormat,
        epoch: u64,
    ) -> Result<Box<dyn AudioSink>, MediaError> {
        if format.sample_rate == 0 || format.channels == 0 {
            return Err(MediaError::Device("invalid audio format".into()));
        }
        if !self.is_running() {
            return Err(MediaError::Device(
                "virtual microphone source is not running".into(),
            ));
        }
        Ok(Box::new(WriterHandle {
            pump: self.pump.clone(),
            epoch,
            format,
            stopped: false,
        }))
    }
}

impl Drop for PipeWireVirtualMic {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_creates_a_mono_source_and_feed() {
        let args = loopback_args("palmpad_mic", "palmpad_mic_in", VIRTUAL_MIC_DESCRIPTION);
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
        // PipeWire 1.0.x rejects the --channel-map long option.
        assert!(args.iter().any(|arg| arg == "-m"));
        assert!(!args.iter().any(|arg| arg == "--channel-map"));
    }

    #[test]
    fn feed_uses_raw_stdin_and_the_feed_node() {
        let args = feed_args(AudioFormat::VOICE, "palmpad_mic_in", true);
        assert!(args.iter().any(|arg| arg == "--raw"));
        assert!(args.iter().any(|arg| arg == "s16"));
        assert!(args.iter().any(|arg| arg == "48000"));
        assert!(args.iter().any(|arg| arg == "1"));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--target", "palmpad_mic_in"]));
        assert_eq!(args.last().map(String::as_str), Some("-"));

        // PipeWire 1.0.x rejects --raw and streams raw PCM for `-` directly.
        let legacy = feed_args(AudioFormat::VOICE, "palmpad_mic_in", false);
        assert!(!legacy.iter().any(|arg| arg == "--raw"));
        assert_eq!(legacy.last().map(String::as_str), Some("-"));
    }

    #[test]
    fn probe_does_not_spawn_when_helpers_exist() {
        // Only validates the state machine invariant: a fresh probe is Stopped.
        // If helpers are missing this environment is Unsupported; both are
        // non-running states.
        if let Ok(mic) = PipeWireVirtualMic::probe() {
            assert!(!mic.is_running());
            assert!(matches!(
                mic.node_state(),
                VirtualMicNodeState::Stopped | VirtualMicNodeState::Unsupported
            ));
        }
    }

    #[test]
    fn pumper_outputs_silence_and_applies_ramp() {
        let mut state = PumpState {
            active_epoch: Some(7),
            frames: VecDeque::new(),
            stop: false,
            dropped: 0,
        };
        let mut clock = PumpClock::new();
        // Silence while idle.
        let idle = clock.render(&mut state, 960);
        assert_eq!(idle.len(), 960);
        assert!(idle.iter().all(|&sample| sample == 0));

        // Queue two frames (the 40 ms pre-buffer); fade-in must start near zero
        // and ramp smoothly without a step from the previous silence.
        let frame = vec![12_000i16; 960];
        state.frames.push_back((7, frame.clone()));
        state.frames.push_back((7, frame));
        let first = clock.render(&mut state, 960);
        assert_eq!(first.len(), 960);
        assert!(
            first[0].abs() < 100,
            "fade-in starts near zero: {}",
            first[0]
        );
        assert!(first[1] >= first[0], "fade-in is monotonic");
        assert_eq!(*first.last().unwrap(), 12_000);
        let full = clock.render(&mut state, 960);
        assert_eq!(full[0], 12_000, "second buffered frame is full volume");

        // Underrun: decay to zero smoothly with no hard cut from the last sample.
        let decay = clock.render(&mut state, 960);
        assert!(decay[0].abs() > 10_000, "decay starts from last level");
        assert_eq!(decay[RAMP_SAMPLES - 1], 0);
        assert!(decay[RAMP_SAMPLES..].iter().all(|&sample| sample == 0));
        for pair in decay[..RAMP_SAMPLES].windows(2) {
            assert!(
                (i32::from(pair[0]) - i32::from(pair[1])).abs() < 200,
                "no step discontinuity during decay"
            );
        }
        let silence = clock.render(&mut state, 960);
        assert!(silence.iter().all(|&sample| sample == 0));

        // Epoch switch: stale frames are dropped, old level fades out, new
        // owner fades in on the following tick.
        state.frames.push_back((7, vec![9_000; 960]));
        state.frames.push_back((7, vec![9_000; 960]));
        let speaking = clock.render(&mut state, 960);
        assert_eq!(*speaking.last().unwrap(), 9_000);
        state.confirm_epoch(8);
        state.frames.push_back((7, vec![5_000; 960]));
        state.frames.push_back((8, vec![-8_000; 960]));
        state.frames.push_back((8, vec![-8_000; 960]));
        let fade_out = clock.render(&mut state, 960);
        assert!(fade_out[0].abs() > 7_000);
        assert_eq!(fade_out[RAMP_SAMPLES - 1], 0);
        assert!(state.frames.iter().all(|(epoch, _)| *epoch == 8));
        let fade_in = clock.render(&mut state, 960);
        assert!(fade_in[0].abs() < 100);
        assert_eq!(*fade_in.last().unwrap(), -8_000);
        assert_eq!(state.frames.len(), 1);
    }

    impl PumpState {
        fn confirm_epoch(&mut self, epoch: u64) {
            self.active_epoch = Some(epoch);
        }
    }

    #[test]
    fn enqueue_drops_oldest_and_discards_stale_epoch() {
        let pump = SharedPump::new();
        pump.state.lock().unwrap().active_epoch = Some(3);
        let total = MAX_QUEUED_FRAMES + 5;
        for index in 0..total {
            enqueue_frame(&pump, 3, &[index as i16; 4], false).unwrap();
        }
        {
            let guard = pump.state.lock().unwrap();
            assert_eq!(guard.frames.len(), MAX_QUEUED_FRAMES);
            assert_eq!(guard.dropped, 5);
            assert_eq!(guard.frames.front().unwrap().1[0], 5);
            assert_eq!(guard.frames.back().unwrap().1[0], (total - 1) as i16);
        }
        // Stale epoch writes are silently dropped without error.
        enqueue_frame(&pump, 2, &[99; 4], false).unwrap();
        assert_eq!(pump.state.lock().unwrap().frames.len(), MAX_QUEUED_FRAMES);
        // Stopped writer/node reports errors instead of panicking.
        let error = enqueue_frame(&pump, 3, &[1; 4], true).unwrap_err();
        assert!(error.to_string().contains("writer stopped"), "{error}");
        pump.state.lock().unwrap().stop = true;
        let error = enqueue_frame(&pump, 3, &[1; 4], false).unwrap_err();
        assert!(error.to_string().contains("node stopped"), "{error}");
    }

    #[test]
    fn node_lock_is_exclusive_across_file_handles() {
        let dir =
            std::env::temp_dir().join(format!("palmpad-mic-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lock");
        let (first_free, first) = open_lock_file(&path);
        assert!(first_free && first.is_some());
        let (second_free, _second) = open_lock_file(&path);
        assert!(
            !second_free,
            "a second process must not take the default node name"
        );
        drop(first);
        let (third_free, _third) = open_lock_file(&path);
        assert!(third_free, "lock is released when the owner handle drops");
        let _ = std::fs::remove_dir_all(&dir);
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
        assert!(mic.is_running());
        let mut sink = mic.open(AudioFormat::VOICE).expect("open feed");

        let mut record_args: Vec<&str> = Vec::new();
        if crate::linux::pw_supports_raw_flag("pw-record") {
            record_args.push("--raw");
        }
        record_args.extend([
            "--format",
            "s16",
            "--rate",
            "48000",
            "--channels",
            "1",
            "--target",
            &source,
            "-",
        ]);
        let mut recorder = Command::new("pw-record")
            .args(&record_args)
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
}
