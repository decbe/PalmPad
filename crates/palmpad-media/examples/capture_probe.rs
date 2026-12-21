//! Manual macOS/Windows capture probe.
//!
//! Prints the platform audio/video backend state, opens the system-audio
//! source for a few frames (reporting peak level), starts screen capture and
//! writes the encoded Annex-B access units to a file. Useful when debugging a
//! host without a phone attached.
//!
//! Usage: capture_probe [output.h264] [seconds]

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() {
    use std::io::Write;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let output = args
        .first()
        .cloned()
        .unwrap_or_else(|| "palmpad_capture_probe.h264".to_owned());
    let seconds: u64 = args
        .get(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);

    let factory = palmpad_media::platform_audio();
    println!(
        "audio backend: {} (available={})",
        factory.name(),
        factory.available()
    );
    if factory.available() {
        match factory.open(palmpad_media::AudioFormat::VOICE) {
            Ok(mut source) => {
                let mut frame = vec![0i16; palmpad_media::AudioFormat::VOICE.samples_per_frame()];
                let deadline = Instant::now() + Duration::from_secs(2);
                let mut peak = 0i32;
                let mut frames = 0u32;
                while Instant::now() < deadline && frames < 25 {
                    match source.read(&mut frame) {
                        Ok(read) if read > 0 => {
                            frames += 1;
                            peak = peak.max(
                                frame[..read]
                                    .iter()
                                    .map(|sample| i32::from(*sample).abs())
                                    .max()
                                    .unwrap_or(0),
                            );
                        }
                        Ok(_) => std::thread::sleep(Duration::from_millis(5)),
                        Err(error) => {
                            println!("audio read failed: {error}");
                            break;
                        }
                    }
                }
                println!("audio frames={frames} peak={peak}");
                source.stop();
            }
            Err(error) => println!("audio open failed: {error}"),
        }
    }

    let config = palmpad_media::video::VideoConfig {
        max_width: 1280,
        max_height: 720,
        max_fps: 30,
        bitrate_kbps: 4000,
    };
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let backend =
        palmpad_media::video::platform_video_backend(config, runtime.handle().clone(), None);
    let status = backend.status();
    println!(
        "video backend: available={} enabled={} detail={:?}",
        status.available, status.enabled, status.detail
    );
    if !status.available {
        return;
    }
    backend.set_enabled(true);
    let mut frames = backend.frames();
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut file = std::fs::File::create(&output).expect("create output file");
    let mut count = 0u32;
    let mut keyframes = 0u32;
    let mut bytes = 0usize;
    let mut last_seq = u64::MAX;
    let mut stage = 0u8;
    let mut stage_started = Instant::now();
    while Instant::now() < deadline {
        let current: Option<Arc<palmpad_media::video::EncodedVideoFrame>> =
            (*frames.borrow_and_update()).clone();
        if let Some(frame) = current {
            if frame.seq != last_seq {
                last_seq = frame.seq;
                file.write_all(&frame.data).expect("write frame");
                count += 1;
                if frame.keyframe {
                    keyframes += 1;
                }
                bytes += frame.data.len();
                stage_started = Instant::now();
                if count == 1 {
                    stage = 1;
                } else if count == 2 {
                    stage = 2;
                } else if count >= 3 {
                    break;
                }
            }
        }
        // Drive the static-screen paths: first a PLI-style keyframe request,
        // then a bitrate change, then another keyframe request. Each must make
        // the backend emit a fresh access unit without a desktop change.
        if stage_started.elapsed() >= Duration::from_millis(400) {
            match stage {
                1 => {
                    println!("requesting keyframe on a static screen");
                    backend.request_keyframe();
                    stage = 10;
                    stage_started = Instant::now();
                }
                2 => {
                    println!("changing bitrate to 2000 kbps and requesting a keyframe");
                    backend.set_bitrate(2000);
                    backend.request_keyframe();
                    stage = 20;
                    stage_started = Instant::now();
                }
                10 | 20 if stage_started.elapsed() >= Duration::from_secs(3) => {
                    println!("no frame arrived after stage {stage}");
                    break;
                }
                _ => {}
            }
        }
        if frames.has_changed().is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = backend.status();
    println!(
        "captured frames={count} keyframes={keyframes} bytes={bytes} status={}x{} capturing={} detail={:?}",
        status.width, status.height, status.capturing, status.detail
    );
    backend.set_enabled(false);
    println!("wrote {output}");
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("capture_probe is only meaningful on macOS and Windows");
}
