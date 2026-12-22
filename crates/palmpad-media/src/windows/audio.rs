//! Windows system audio capture through WASAPI loopback.
//!
//! Loopback captures whatever the default render endpoint is playing. Each
//! `AudioSource` owns one MTA worker thread and a bounded PCM queue; reads
//! assemble exactly one 20 ms frame before returning so the Opus encoder never
//! sees a partial frame.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{GUID, PWSTR};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

use crate::resample::Resampler;
use crate::{AudioFormat, AudioSource, AudioSourceFactory, MediaError};

const MAX_QUEUE_SAMPLES: usize = 12_000; // 250 ms at 48 kHz mono
const READ_TIMEOUT: Duration = Duration::from_millis(500);
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);
const ROUTE_CHECK_INTERVAL: Duration = Duration::from_millis(250);

/// `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT` without pulling in the Multimedia feature.
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xfffe;

pub(crate) struct WindowsAudioFactory;

impl AudioSourceFactory for WindowsAudioFactory {
    fn name(&self) -> &'static str {
        "WASAPI loopback (Windows system audio)"
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSource>, MediaError> {
        Ok(Box::new(WindowsAudioSource::open(format)?))
    }
}

struct Shared {
    queue: Mutex<VecDeque<i16>>,
    ready: Condvar,
    stop: AtomicBool,
    error: Mutex<Option<String>>,
}

impl Shared {
    fn push(&self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        while queue.len() + samples.len() > MAX_QUEUE_SAMPLES {
            queue.pop_front();
        }
        queue.extend(samples.iter().copied());
        drop(queue);
        self.ready.notify_all();
    }

    fn push_zeros(&self, count: usize) {
        if count == 0 {
            return;
        }
        let mut queue = self.queue.lock().unwrap();
        while queue.len() + count > MAX_QUEUE_SAMPLES {
            queue.pop_front();
        }
        queue.extend(std::iter::repeat_n(0i16, count));
        drop(queue);
        self.ready.notify_all();
    }

    fn fail(&self, message: String) {
        if let Ok(mut error) = self.error.lock() {
            if error.is_none() {
                *error = Some(message);
            }
        }
        self.ready.notify_all();
    }
}

pub(crate) struct WindowsAudioSource {
    format: AudioFormat,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl WindowsAudioSource {
    fn open(format: AudioFormat) -> Result<Self, MediaError> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::with_capacity(MAX_QUEUE_SAMPLES)),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
            error: Mutex::new(None),
        });
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        let worker_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("palmpad-wasapi".into())
            .spawn(move || run_worker(worker_shared, format, init_tx))
            .map_err(|error| MediaError::Device(format!("cannot spawn WASAPI thread: {error}")))?;

        match init_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(())) => Ok(Self {
                format,
                shared,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                shared.stop.store(true, Ordering::Relaxed);
                shared.ready.notify_all();
                let _ = thread.join();
                Err(MediaError::Device(error))
            }
            Err(_) => {
                shared.stop.store(true, Ordering::Relaxed);
                shared.ready.notify_all();
                let _ = thread.join();
                Err(MediaError::Device(
                    "WASAPI loopback did not start in time".into(),
                ))
            }
        }
    }
}

impl AudioSource for WindowsAudioSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&mut self, out: &mut [i16]) -> Result<usize, MediaError> {
        if out.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + READ_TIMEOUT;
        let mut queue = self.shared.queue.lock().unwrap();
        loop {
            if queue.len() >= out.len() {
                for slot in out.iter_mut() {
                    *slot = queue.pop_front().unwrap_or(0);
                }
                return Ok(out.len());
            }
            if self.shared.stop.load(Ordering::Relaxed) {
                return Ok(0);
            }
            if let Ok(error) = self.shared.error.lock() {
                if let Some(message) = error.as_ref() {
                    if queue.is_empty() {
                        return Err(MediaError::Capture(message.clone()));
                    }
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(0);
            }
            let (guard, _timeout) = self
                .shared
                .ready
                .wait_timeout(queue, deadline - now)
                .unwrap();
            queue = guard;
        }
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.ready.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WindowsAudioSource {
    fn drop(&mut self) {
        self.stop();
    }
}

struct ComGuard;

impl ComGuard {
    fn enter() -> Result<Self, String> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(|error| format!("CoInitializeEx: {error}"))?;
        }
        Ok(Self)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

#[derive(Clone, Copy)]
enum SampleKind {
    Float32,
    Pcm16,
    Pcm24,
    Pcm32,
}

struct MixFormat {
    channels: usize,
    rate: u32,
    block_align: usize,
    kind: SampleKind,
    bytes_per_sample: usize,
}

struct OpenedClient {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    device_id: String,
    /// `None` means the client was initialized with the desired 48 kHz mono
    /// s16 format and packets can be copied straight into the queue.
    mix: Option<MixFormat>,
}

fn wide_string(ptr: PWSTR) -> String {
    let text = unsafe { ptr.to_string().unwrap_or_default() };
    unsafe {
        CoTaskMemFree(Some(ptr.0 as *const core::ffi::c_void));
    }
    text
}

fn default_device(enumerator: &IMMDeviceEnumerator) -> Result<(IMMDevice, String), String> {
    let device = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|error| format!("no default render endpoint: {error}"))?
    };
    let id = unsafe {
        device
            .GetId()
            .map(wide_string)
            .map_err(|error| format!("audio endpoint id unavailable: {error}"))?
    };
    Ok((device, id))
}

fn describe_mix_format(ptr: *const WAVEFORMATEX) -> Result<MixFormat, String> {
    if ptr.is_null() {
        return Err("WASAPI returned a null mix format".into());
    }
    let base = unsafe { ptr.read_unaligned() };
    if base.nChannels == 0 || base.nSamplesPerSec == 0 || base.nBlockAlign == 0 {
        return Err("WASAPI mix format is invalid".into());
    }
    let bits = base.wBitsPerSample;
    let mut is_float = base.wFormatTag == WAVE_FORMAT_IEEE_FLOAT;
    if base.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG && base.cbSize >= 22 {
        let ext = unsafe { (ptr as *const WAVEFORMATEXTENSIBLE).read_unaligned() };
        let subformat = unsafe { std::ptr::addr_of!(ext.SubFormat).read_unaligned() };
        is_float = subformat == SUBTYPE_IEEE_FLOAT;
    }
    let kind = match (is_float, bits) {
        (true, 32) => SampleKind::Float32,
        (false, 16) => SampleKind::Pcm16,
        (false, 24) => SampleKind::Pcm24,
        (false, 32) => SampleKind::Pcm32,
        _ => {
            return Err(format!(
                "unsupported WASAPI mix format: {} bits, float={is_float}",
                bits
            ))
        }
    };
    Ok(MixFormat {
        channels: base.nChannels as usize,
        rate: base.nSamplesPerSec,
        block_align: base.nBlockAlign as usize,
        kind,
        bytes_per_sample: (bits / 8) as usize,
    })
}

fn open_client(enumerator: &IMMDeviceEnumerator) -> Result<OpenedClient, String> {
    let (device, device_id) = default_device(enumerator)?;
    let client: IAudioClient = unsafe {
        device
            .Activate(CLSCTX_ALL, None)
            .map_err(|error| format!("IAudioClient activation failed: {error}"))?
    };

    // Prefer a direct 48 kHz mono s16 loopback stream; if the endpoint rejects
    // it, fall back to its native mix format and convert in the worker.
    let desired = WAVEFORMATEX {
        wFormatTag: 1,
        nChannels: 1,
        nSamplesPerSec: 48_000,
        nAvgBytesPerSec: 96_000,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    let desired_flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if unsafe {
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                desired_flags,
                400_000,
                0,
                &desired,
                None,
            )
            .is_ok()
    } {
        let capture: IAudioCaptureClient = unsafe { client.GetService() }
            .map_err(|error| format!("IAudioCaptureClient unavailable: {error}"))?;
        unsafe {
            client
                .Start()
                .map_err(|error| format!("WASAPI loopback start failed: {error}"))?;
        }
        return Ok(OpenedClient {
            client,
            capture,
            device_id,
            mix: None,
        });
    }

    let mix_ptr = unsafe {
        client
            .GetMixFormat()
            .map_err(|error| format!("IAudioClient::GetMixFormat failed: {error}"))?
    };
    let mix = describe_mix_format(mix_ptr);
    let init = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            400_000,
            0,
            mix_ptr,
            None,
        )
    };
    unsafe {
        CoTaskMemFree(Some(mix_ptr as *const core::ffi::c_void));
    }
    let mix = mix?;
    init.map_err(|error| format!("WASAPI loopback Initialize(mix format) failed: {error}"))?;
    let capture: IAudioCaptureClient = unsafe { client.GetService() }
        .map_err(|error| format!("IAudioCaptureClient unavailable: {error}"))?;
    unsafe {
        client
            .Start()
            .map_err(|error| format!("WASAPI loopback start failed: {error}"))?;
    }
    Ok(OpenedClient {
        client,
        capture,
        device_id,
        mix: Some(mix),
    })
}

fn sample_to_f32(bytes: &[u8], kind: SampleKind) -> f32 {
    match kind {
        SampleKind::Float32 => {
            if bytes.len() < 4 {
                return 0.0;
            }
            f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
        }
        SampleKind::Pcm16 => {
            if bytes.len() < 2 {
                return 0.0;
            }
            f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0
        }
        SampleKind::Pcm24 => {
            if bytes.len() < 3 {
                return 0.0;
            }
            let raw = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
            raw as f32 / 8_388_608.0
        }
        SampleKind::Pcm32 => {
            if bytes.len() < 4 {
                return 0.0;
            }
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
    }
}

fn convert_packet(
    data: &[u8],
    frames: usize,
    mix: &MixFormat,
    resampler: &mut Resampler,
) -> Vec<i16> {
    let mut mono = Vec::with_capacity(frames);
    for frame in 0..frames {
        let base = frame * mix.block_align;
        if base + mix.block_align > data.len() {
            break;
        }
        let mut sum = 0.0f32;
        for channel in 0..mix.channels {
            let offset = base + channel * mix.bytes_per_sample;
            let end = (offset + mix.bytes_per_sample).min(data.len());
            if offset < end {
                sum += sample_to_f32(&data[offset..end], mix.kind);
            }
        }
        let sample = (sum / mix.channels as f32).clamp(-1.0, 1.0);
        mono.push((sample * 32767.0).round() as i16);
    }
    resampler.process(&mono)
}

fn run_worker(shared: Arc<Shared>, format: AudioFormat, init_tx: mpsc::Sender<Result<(), String>>) {
    let _com = match ComGuard::enter() {
        Ok(guard) => guard,
        Err(error) => {
            let _ = init_tx.send(Err(error));
            return;
        }
    };
    let enumerator: IMMDeviceEnumerator =
        match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
            Ok(value) => value,
            Err(error) => {
                let _ = init_tx.send(Err(format!("MMDeviceEnumerator creation failed: {error}")));
                return;
            }
        };

    let mut opened = match open_client(&enumerator) {
        Ok(client) => {
            let _ = init_tx.send(Ok(()));
            client
        }
        Err(error) => {
            let _ = init_tx.send(Err(error));
            return;
        }
    };

    let target_rate = format.sample_rate.max(1);
    let mut last_route_check = Instant::now();
    let mut consecutive_open_failures = 0u32;

    'device: loop {
        if shared.stop.load(Ordering::Relaxed) {
            unsafe {
                let _ = opened.client.Stop();
            }
            break;
        }
        let mix = opened.mix.take();
        let mut resampler = Resampler::new(
            mix.as_ref().map(|mix| mix.rate).unwrap_or(48_000),
            target_rate,
        );
        let mut stream_broken = false;

        loop {
            if shared.stop.load(Ordering::Relaxed) {
                unsafe {
                    let _ = opened.client.Stop();
                };
                break 'device;
            }
            if last_route_check.elapsed() >= ROUTE_CHECK_INTERVAL {
                last_route_check = Instant::now();
                if let Ok((_, current_id)) = default_device(&enumerator) {
                    if !opened.device_id.is_empty() && current_id != opened.device_id {
                        unsafe {
                            let _ = opened.client.Stop();
                        }
                        break;
                    }
                }
            }

            let mut got_packet = false;
            loop {
                let next = match unsafe { opened.capture.GetNextPacketSize() } {
                    Ok(size) => size,
                    Err(_) => {
                        stream_broken = true;
                        break;
                    }
                };
                if next == 0 {
                    break;
                }
                got_packet = true;
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                if unsafe {
                    opened
                        .capture
                        .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                }
                .is_err()
                {
                    stream_broken = true;
                    break;
                }
                let frames_usize = frames as usize;
                let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                if frames_usize > 0 {
                    match mix.as_ref() {
                        None => {
                            if silent || data_ptr.is_null() {
                                shared.push_zeros(frames_usize);
                            } else {
                                let samples = unsafe {
                                    std::slice::from_raw_parts(data_ptr as *const i16, frames_usize)
                                };
                                shared.push(samples);
                            }
                        }
                        Some(mix) => {
                            if silent || data_ptr.is_null() {
                                let out_frames = ((frames_usize as u64 * target_rate as u64)
                                    / mix.rate.max(1) as u64)
                                    .max(1)
                                    as usize;
                                shared.push_zeros(out_frames);
                            } else {
                                let bytes_len = frames_usize.saturating_mul(mix.block_align);
                                let raw =
                                    unsafe { std::slice::from_raw_parts(data_ptr, bytes_len) };
                                let converted =
                                    convert_packet(raw, frames_usize, mix, &mut resampler);
                                shared.push(&converted);
                            }
                        }
                    }
                }
                if unsafe { opened.capture.ReleaseBuffer(frames) }.is_err() {
                    stream_broken = true;
                    break;
                }
            }

            if stream_broken {
                unsafe {
                    let _ = opened.client.Stop();
                }
                break;
            }
            if !got_packet {
                std::thread::sleep(Duration::from_millis(8));
            }
        }

        // Reopen the current default render endpoint after invalidation or a
        // device switch. Bounded retries surface a persistent failure instead
        // of spinning silently.
        let mut reopened = None;
        for _ in 0..20 {
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
            match open_client(&enumerator) {
                Ok(client) => {
                    consecutive_open_failures = 0;
                    reopened = Some(client);
                    break;
                }
                Err(error) => {
                    consecutive_open_failures = consecutive_open_failures.saturating_add(1);
                    if consecutive_open_failures >= 20 {
                        shared.fail(format!("WASAPI loopback lost the output device: {error}"));
                        break;
                    }
                }
            }
        }
        match reopened {
            Some(client) => opened = client,
            None => {
                if !shared.stop.load(Ordering::Relaxed) {
                    shared.fail("WASAPI loopback ended without an output device".into());
                }
                break;
            }
        }
        let _ = &mix;
        continue 'device;
    }

    unsafe {
        let _ = opened.client.Stop();
    }
}
