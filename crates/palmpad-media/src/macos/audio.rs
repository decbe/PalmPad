//! macOS system-audio capture through a dedicated ScreenCaptureKit stream.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::{AudioFormat, AudioSource, AudioSourceFactory, MediaError};

use super::ffi;

static PERMISSION_REQUESTED: AtomicBool = AtomicBool::new(false);

pub(crate) struct MacAudioFactory;

impl AudioSourceFactory for MacAudioFactory {
    fn name(&self) -> &'static str {
        "ScreenCaptureKit (macOS system audio)"
    }

    fn available(&self) -> bool {
        unsafe { ffi::pm_mac_audio_available() != 0 }
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSource>, MediaError> {
        Ok(Box::new(MacAudioSource::open(format)?))
    }
}

pub(crate) struct MacAudioSource {
    format: AudioFormat,
    handle: *mut c_void,
    stop: AtomicBool,
    pending: VecDeque<i16>,
}

// SAFETY: the native handle is an Objective-C object whose methods are called
// only from this source (serialized by the server's capture mutex).
unsafe impl Send for MacAudioSource {}

impl MacAudioSource {
    fn open(format: AudioFormat) -> Result<Self, MediaError> {
        if unsafe { ffi::pm_mac_audio_available() } == 0 {
            return Err(MediaError::Unsupported);
        }
        if format.channels != 1 {
            return Err(MediaError::Capture(
                "macOS system audio capture only supports mono output".into(),
            ));
        }
        if unsafe { ffi::pm_mac_screen_capture_preflight() } == 0 {
            if !PERMISSION_REQUESTED.swap(true, Ordering::Relaxed) {
                unsafe {
                    ffi::pm_mac_request_screen_capture();
                }
            }
            if unsafe { ffi::pm_mac_screen_capture_preflight() } == 0 {
                return Err(MediaError::Capture(
                    "需要「屏幕录制」权限：系统设置 → 隐私与安全性 → 屏幕录制，授权后重新启动 PalmPad".into(),
                ));
            }
        }
        let mut handle: *mut c_void = std::ptr::null_mut();
        let result = unsafe { ffi::pm_mac_audio_start(format.sample_rate, &mut handle) };
        if result != 0 || handle.is_null() {
            let error = ffi::last_error();
            return Err(match result {
                ffi::ERR_PERMISSION => MediaError::Capture(
                    "需要「屏幕录制」权限：系统设置 → 隐私与安全性 → 屏幕录制，授权后重新启动 PalmPad".into(),
                ),
                ffi::ERR_UNSUPPORTED => MediaError::Unsupported,
                _ => MediaError::Capture(format!("macOS system audio unavailable: {error}")),
            });
        }
        Ok(Self {
            format,
            handle,
            stop: AtomicBool::new(false),
            pending: VecDeque::with_capacity(4096),
        })
    }
}

impl AudioSource for MacAudioSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, MediaError> {
        if out.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        while self.pending.len() < out.len() {
            if self.stop.load(Ordering::Relaxed) || self.handle.is_null() {
                return Ok(0);
            }
            let mut buffer = [0i16; 1024];
            let count =
                unsafe { ffi::pm_mac_audio_pop(self.handle, buffer.as_mut_ptr(), buffer.len()) };
            if count > 0 {
                self.pending.extend(buffer[..count].iter().copied());
                continue;
            }
            if unsafe { ffi::pm_mac_audio_is_running(self.handle) } == 0 {
                let error = ffi::last_error();
                return Err(MediaError::Capture(if error.is_empty() {
                    "macOS system audio capture stopped".into()
                } else {
                    error
                }));
            }
            if Instant::now() >= deadline {
                return Ok(0);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        for slot in out.iter_mut() {
            *slot = self.pending.pop_front().unwrap_or(0);
        }
        Ok(out.len())
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if !self.handle.is_null() {
            unsafe {
                ffi::pm_mac_audio_stop(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

impl Drop for MacAudioSource {
    fn drop(&mut self) {
        self.stop();
    }
}
