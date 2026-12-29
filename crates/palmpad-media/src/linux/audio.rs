//! Linux audio capture through PipeWire or PulseAudio.
//!
//! `cpal` talks to ALSA, which cannot see a PipeWire/PulseAudio sink's monitor
//! ports; "system audio" therefore fell back to the default microphone. The
//! session's own tools can capture the monitor correctly:
//!
//! * `pw-record -P '{"stream.capture.sink":true}'` links a capture stream to
//!   the default sink's monitor ports (or to `--target` when set);
//! * `parec --device=@DEFAULT_MONITOR@` does the same on PulseAudio.
//!
//! Both write raw `s16le` to stdout. A reader thread drains that into a
//! 250 ms queue, which [`CommandSource::read`] hands to the media lane in
//! whole 20 ms frames.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{AudioFormat, AudioSource as AudioSourceTrait, AudioSourceFactory, MediaError};

/// 250 ms of 48 kHz mono. Bounds end-to-end latency when the socket
/// backpressures; the reader drops the oldest audio instead of replaying a
/// second of stale sound.
const MAX_QUEUE: usize = 12_000;
/// Give `pw-record`/`parec` a moment to reject a missing target before the
/// media lane starts streaming.
const STARTUP_PROBE: Duration = Duration::from_millis(300);
/// How long a read waits for a full frame before reporting an underrun.
const READ_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    PwRecord,
    Parec,
    None,
}

impl Backend {
    fn detect() -> Self {
        if command_in_path("pw-record").is_some() {
            Self::PwRecord
        } else if command_in_path("parec").is_some() {
            Self::Parec
        } else {
            Self::None
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::PwRecord => "pipewire (pw-record)",
            Self::Parec => "pulseaudio (parec)",
            Self::None => "unsupported",
        }
    }
}

fn command_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Arguments for `pw-record`, split out so the sink-monitor wiring can be
/// tested without a live audio server.
fn pw_record_args(target: Option<&str>, raw_flag: bool, channels: u8) -> Vec<String> {
    let mut args = vec![
        "--rate".into(),
        "48000".into(),
        "--channels".into(),
        channels.to_string(),
        "--format".into(),
        "s16".into(),
        "--latency".into(),
        "20ms".into(),
    ];
    // PipeWire 1.4 wraps stdout in sndfile/WAV unless --raw is passed;
    // PipeWire 1.0.x (Ubuntu 24.04) always writes raw PCM and rejects --raw.
    if raw_flag {
        args.push("--raw".into());
    }
    if let Some(target) = target {
        args.push("--target".into());
        args.push(target.into());
    }
    // Ask PipeWire to connect the capture stream to the sink's monitor ports
    // instead of its input ports. There is no microphone mode.
    args.push("-P".into());
    args.push(r#"{"stream.capture.sink":true}"#.into());
    // "-" means raw PCM on stdout.
    args.push("-".into());
    args
}

fn parec_args(target: Option<&str>, channels: u8) -> Vec<String> {
    let mut args = vec![
        "--format=s16le".into(),
        "--rate=48000".into(),
        format!("--channels={channels}"),
        "--latency-msec=20".into(),
        "--raw".into(),
    ];
    let device = target.unwrap_or("@DEFAULT_MONITOR@");
    args.push(format!("--device={device}"));
    args
}

pub struct CommandSource {
    format: AudioFormat,
    buffer: Arc<Mutex<VecDeque<i16>>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    reader: Option<JoinHandle<()>>,
    errors: Arc<Mutex<VecDeque<String>>>,
}

impl CommandSource {
    /// Open the system-audio capture. The helper writes raw PCM to stdout; a
    /// missing target fails here with its own stderr instead of silence.
    pub fn open(format: AudioFormat) -> Result<Self, MediaError> {
        let backend = Backend::detect();
        let target = std::env::var("PALMPAD_AUDIO_DEVICE")
            .ok()
            .filter(|value| !value.trim().is_empty());

        let mut command = match backend {
            Backend::PwRecord => {
                let mut command = Command::new("pw-record");
                let raw_flag = crate::linux::pw_supports_raw_flag("pw-record");
                command.args(pw_record_args(target.as_deref(), raw_flag, format.channels));
                command
            }
            Backend::Parec => {
                let mut command = Command::new("parec");
                command.args(parec_args(target.as_deref(), format.channels));
                command
            }
            Backend::None => {
                return Err(MediaError::Device(
                    "no audio capture backend: install pipewire-bin (pw-record) or \
                     pulseaudio-utils (parec)"
                        .into(),
                ))
            }
        };
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| MediaError::Device(format!("cannot start audio capture: {error}")))?;

        // A bad `PALMPAD_AUDIO_DEVICE` makes the helper exit immediately.
        // Surface its stderr instead of streaming silence.
        std::thread::sleep(STARTUP_PROBE);
        if let Ok(Some(status)) = child.try_wait() {
            let mut detail = String::new();
            if let Some(mut stderr) = child.stderr.take() {
                let _ = stderr.read_to_string(&mut detail);
            }
            let detail = detail.trim();
            return Err(MediaError::Device(if detail.is_empty() {
                format!("audio capture exited ({status})")
            } else {
                format!("audio capture exited ({status}): {detail}")
            }));
        }

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| MediaError::Device("audio capture has no stdout".into()))?;
        let stderr = child.stderr.take();
        let buffer = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_QUEUE)));
        let stop = Arc::new(AtomicBool::new(false));
        let errors = Arc::new(Mutex::new(VecDeque::with_capacity(8)));

        let reader_buffer = buffer.clone();
        let reader_stop = stop.clone();
        let reader = match std::thread::Builder::new()
            .name("palmpad-audio".into())
            .spawn(move || drain_stdout(stdout, reader_buffer, reader_stop))
        {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(MediaError::Device(error.to_string()));
            }
        };

        if let Some(stderr) = stderr {
            let sink = errors.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("palmpad-audio-log".into())
                .spawn(move || drain_stderr(stderr, sink, stop))
                .ok();
        }

        Ok(Self {
            format,
            buffer,
            stop,
            child: Arc::new(Mutex::new(Some(child))),
            reader: Some(reader),
            errors,
        })
    }
}

fn drain_stdout(mut stdout: impl Read, buffer: Arc<Mutex<VecDeque<i16>>>, stop: Arc<AtomicBool>) {
    let mut bytes = [0u8; 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match stdout.read(&mut bytes) {
            Ok(0) => break,
            Ok(read) => {
                let mut samples = Vec::with_capacity(read / 2);
                for pair in bytes[..read].as_chunks::<2>().0 {
                    samples.push(i16::from_le_bytes(*pair));
                }
                if samples.is_empty() {
                    continue;
                }
                if let Ok(mut queue) = buffer.lock() {
                    // Drop the oldest audio instead of growing without bound.
                    while queue.len() + samples.len() > MAX_QUEUE {
                        queue.pop_front();
                    }
                    queue.extend(samples);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn drain_stderr(stderr: impl Read, errors: Arc<Mutex<VecDeque<String>>>, stop: Arc<AtomicBool>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(mut errors) = errors.lock() {
            if errors.len() == 8 {
                errors.pop_front();
            }
            errors.push_back(line);
        }
    }
}

impl AudioSourceTrait for CommandSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, MediaError> {
        let deadline = Instant::now() + READ_TIMEOUT;
        loop {
            {
                let mut queue = self
                    .buffer
                    .lock()
                    .map_err(|_| MediaError::Capture("audio buffer poisoned".into()))?;
                if queue.len() >= out.len() {
                    for slot in out.iter_mut() {
                        *slot = queue.pop_front().unwrap_or(0);
                    }
                    return Ok(out.len());
                }
            }
            if self.stop.load(Ordering::Relaxed) {
                return Ok(0);
            }
            let exited = self
                .child
                .lock()
                .ok()
                .and_then(|mut child| child.as_mut().and_then(|child| child.try_wait().ok()))
                .flatten();
            if let Some(status) = exited {
                let detail = self
                    .errors
                    .lock()
                    .ok()
                    .map(|errors| errors.iter().cloned().collect::<Vec<_>>().join("; "))
                    .unwrap_or_default();
                return Err(MediaError::Capture(if detail.is_empty() {
                    format!("audio capture exited ({status})")
                } else {
                    format!("audio capture exited ({status}): {detail}")
                }));
            }
            if Instant::now() >= deadline {
                // Underrun. Returning a short frame would make Opus reject the
                // packet, so report zero and let the caller retry.
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut child) = self.child.lock() {
            if let Some(mut child) = child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for CommandSource {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Opens `pw-record`/`parec` capture devices for the media lane.
pub struct CommandAudioFactory {
    backend: Backend,
}

impl CommandAudioFactory {
    pub fn detect() -> Self {
        Self {
            backend: Backend::detect(),
        }
    }
}

impl AudioSourceFactory for CommandAudioFactory {
    fn name(&self) -> &'static str {
        self.backend.name()
    }

    fn available(&self) -> bool {
        self.backend != Backend::None
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSourceTrait>, MediaError> {
        Ok(Box::new(CommandSource::open(format)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_capture_asks_for_the_sink_monitor() {
        let args = pw_record_args(None, true, 1);
        assert!(args.iter().any(|arg| arg.contains("stream.capture.sink")));
        assert!(args.iter().any(|arg| arg == "--raw"));
        assert_eq!(args.last().map(String::as_str), Some("-"));
        let legacy = pw_record_args(None, false, 1);
        assert!(!legacy.iter().any(|arg| arg == "--raw"));
        assert_eq!(legacy.last().map(String::as_str), Some("-"));
        retains_channels(&args, 1);
    }

    #[test]
    fn capture_channels_follow_the_requested_format() {
        let args = pw_record_args(None, true, 2);
        retains_channels(&args, 2);
        let args = parec_args(None, 2);
        retains_channels(&args, 2);
    }

    fn retains_channels(args: &[String], channels: u8) {
        let expected = channels.to_string();
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--channels", expected.as_str()])
                || args
                    .iter()
                    .any(|arg| arg.as_str() == format!("--channels={channels}"))
        );
    }

    #[test]
    fn explicit_target_is_forwarded_to_both_backends() {
        let args = pw_record_args(Some("alsa_output.example"), true, 1);
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--target", "alsa_output.example"]));

        let args = parec_args(Some("alsa_output.example"), 1);
        assert!(args.iter().any(|arg| arg == "--device=alsa_output.example"));
    }

    #[test]
    fn parec_defaults_to_monitor_for_system_audio() {
        let args = parec_args(None, 1);
        assert!(args.iter().any(|arg| arg == "--device=@DEFAULT_MONITOR@"));
    }

    #[test]
    #[ignore = "needs a live PipeWire/PulseAudio session with audio playing on the default sink"]
    fn live_system_capture_returns_audible_samples() {
        let mut source = CommandSource::open(AudioFormat::VOICE).unwrap();
        let mut out = vec![0i16; 960];
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut peak = 0i32;
        while Instant::now() < deadline {
            let read = source.read(&mut out).unwrap();
            assert!(read == 0 || read == out.len(), "partial read: {read}");
            peak = peak.max(
                out[..read]
                    .iter()
                    .map(|sample| i32::from(*sample).abs())
                    .max()
                    .unwrap_or(0),
            );
            if peak > 200 {
                break;
            }
        }
        source.stop();
        assert!(peak > 200, "no audible system audio captured (peak {peak})");
    }
}
