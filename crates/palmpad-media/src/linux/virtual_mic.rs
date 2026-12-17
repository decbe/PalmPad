//! Linux virtual microphone backed by PipeWire (`pw-loopback` + `pw-cat`).
//!
//! The persistent `Audio/Source` node (default `palmpad_mic`, description
//! "PalmPad 手机麦克风") is created once by [`PipeWireVirtualMic::start`] and
//! lives as long as the returned handle. Each phone-mic RTC session opens a
//! short-lived feed: `pw-cat --playback --raw ... -` reads raw s16le PCM from
//! stdin. PipeWire 1.4.x ignores a filename operand in raw mode, so the PCM
//! must go through the pipe (`-`).
//!
//! `write` is non-blocking: frames go into a small bounded queue drained by a
//! writer thread. Backpressure drops the oldest queued frames instead of
//! stalling the RTC pump. Child processes request SIGKILL on parent death
//! (`PR_SET_PDEATHSIG`) and are killed explicitly on stop/drop.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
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

/// Ask Linux to SIGKILL the child if the spawning process dies. This closes
/// the "desktop crashed with SIGKILL / segfault" leak where Drop never runs.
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

fn spawn_checked(mut command: Command, label: &str) -> Result<Child, MediaError> {
    install_parent_death_signal(&mut command);
    let mut child = command
        .stderr(Stdio::piped())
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
    child: Mutex<Option<Child>>,
    source_name: String,
    feed_name: String,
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
        let mut command = Command::new("pw-loopback");
        command
            .args(loopback_args(source_name, feed_name))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        let child = spawn_checked(command, "pw-loopback")?;
        Ok(Self {
            child: Mutex::new(Some(child)),
            source_name: source_name.to_owned(),
            feed_name: feed_name.to_owned(),
        })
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
        let Ok(mut child) = self.child.lock() else {
            return false;
        };
        match child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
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
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        let mut child = spawn_checked(command, "pw-cat")?;
        let Some(stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(MediaError::Device("pw-cat has no stdin".into()));
        };
        let child = Arc::new(Mutex::new(Some(child)));
        let state = Arc::new((
            Mutex::new(FeedState {
                frames: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
                stop: false,
                error: None,
                dropped: 0,
            }),
            Condvar::new(),
        ));
        let writer_state = state.clone();
        let writer = std::thread::Builder::new()
            .name("palmpad-mic-feed".into())
            .spawn(move || feed_writer(stdin, writer_state))
            .map_err(|error| {
                let mut guard = child.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(mut child) = guard.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                MediaError::Device(format!("cannot start feed writer: {error}"))
            })?;
        Ok(Box::new(PipeWireFeed {
            format,
            state,
            child,
            writer: Some(writer),
        }))
    }
}

impl Drop for PipeWireVirtualMic {
    fn drop(&mut self) {
        let child = self
            .child
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct FeedState {
    frames: VecDeque<Vec<i16>>,
    stop: bool,
    error: Option<String>,
    dropped: u64,
}

fn feed_writer(mut stdin: impl Write, state: Arc<(Mutex<FeedState>, Condvar)>) {
    let (lock, wake) = &*state;
    loop {
        let frame = {
            let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
            loop {
                if guard.stop || guard.error.is_some() {
                    break None;
                }
                if let Some(frame) = guard.frames.pop_front() {
                    break Some(frame);
                }
                guard = wake.wait(guard).unwrap_or_else(|error| error.into_inner());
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
}

struct PipeWireFeed {
    format: AudioFormat,
    state: Arc<(Mutex<FeedState>, Condvar)>,
    child: Arc<Mutex<Option<Child>>>,
    writer: Option<JoinHandle<()>>,
}

impl PipeWireFeed {
    fn check_child(&self) -> Result<(), MediaError> {
        let mut guard = self.child.lock().unwrap_or_else(|error| error.into_inner());
        match guard.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(None) => Ok(()),
                Ok(Some(status)) => Err(MediaError::Device(format!(
                    "virtual mic feed exited ({status})"
                ))),
                Err(error) => Err(MediaError::Device(format!(
                    "virtual mic feed status failed: {error}"
                ))),
            },
            None => Err(MediaError::Device("virtual mic feed stopped".into())),
        }
    }
}

impl AudioSink for PipeWireFeed {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        self.check_child()?;
        if samples.is_empty() {
            return Ok(());
        }
        let (lock, wake) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(error) = &guard.error {
            return Err(MediaError::Device(format!(
                "virtual mic feed write failed: {error}"
            )));
        }
        if guard.stop {
            return Err(MediaError::Device("virtual mic feed stopped".into()));
        }
        while guard.frames.len() >= MAX_QUEUED_FRAMES {
            guard.frames.pop_front();
            guard.dropped = guard.dropped.saturating_add(1);
        }
        guard.frames.push_back(samples.to_vec());
        wake.notify_one();
        Ok(())
    }

    fn stop(&mut self) {
        {
            let (lock, wake) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|error| error.into_inner());
            guard.stop = true;
            guard.frames.clear();
            wake.notify_all();
        }
        let child = self
            .child
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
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
}
