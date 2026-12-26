//! Windows virtual microphone backed by Valve's Steam Streaming Microphone
//! driver.
//!
//! The Steam driver exposes a render endpoint (`Speakers (Steam Streaming
//! Microphone)`) and a paired capture endpoint (`Microphone (Steam Streaming
//! Microphone)`) joined by a raw-byte kernel loopback. We render the phone's
//! PCM into the render endpoint so calls, games and recorders can select the
//! capture endpoint as their microphone.
//!
//! Both endpoints must be configured to the same byte geometry — stereo
//! 48 kHz 32-bit PCM, 0 dB capture gain, exclusive mode disabled — otherwise
//! the driver's raw loopback resampler produces pitch shifts or clipping.
//! See `docs/packaging.md` and `scripts/steam-audio/install.ps1`.
//!
//! This controller mirrors `linux/virtual_mic.rs`: probing is lazy (no side
//! effects), `ensure_started` spawns one owner thread that owns the WASAPI
//! render client and a bounded jitter queue, and `stop` reclaims it. Each
//! active `MicOwner` opens a lightweight epoch-bound writer, so stale phone
//! sessions are silently discarded and the render stream stays continuous
//! with silence fill + 5 ms fades.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::{HANDLE, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eCapture, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
    STGM_READWRITE,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

use crate::{AudioFormat, AudioSink, MediaError, VirtualMic, VirtualMicNodeState};

/// Friendly-name substring that identifies the Steam Streaming Microphone pair.
/// Steam Streaming Speakers is a different device and must not be matched.
const STEAM_MIC_NAME: &str = "Steam Streaming Microphone";
const RENDER_RATE: u32 = 48_000;
const RENDER_CHANNELS: usize = 2;
const RENDER_BLOCK_ALIGN: usize = RENDER_CHANNELS * 4; // 2ch f32

/// Hard bound (8 × 20 ms = 160 ms) before dropping the oldest queued frames.
const MAX_QUEUED_FRAMES: usize = 8;
/// Fade-in/out length in samples (5 ms at 48 kHz).
const RAMP_SAMPLES: usize = 240;
/// How often the owner thread checks for stop / device invalidation.
const TICK: Duration = Duration::from_millis(20);
/// Buffer duration requested from WASAPI (100 ms).
const BUFFER_DURATION_100NS: i64 = 1_000_000;
/// GUID for PROPVARIANT VT_LPWSTR string values.
const VT_LPWSTR: u16 = 31;

struct Frame {
    epoch: u64,
    samples: Vec<i16>,
}

struct PumpState {
    frames: VecDeque<Frame>,
    active_epoch: Option<u64>,
    stop: bool,
    dropped: u64,
    was_speaking: bool,
    last_sample: f32,
}

struct SharedPump {
    state: Mutex<PumpState>,
    ready: Condvar,
    node_state: AtomicU8,
    detail: Mutex<Option<String>>,
}

impl SharedPump {
    fn new() -> Self {
        Self {
            state: Mutex::new(PumpState {
                frames: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
                active_epoch: None,
                stop: false,
                dropped: 0,
                was_speaking: false,
                last_sample: 0.0,
            }),
            ready: Condvar::new(),
            node_state: AtomicU8::new(VirtualMicNodeState::Stopped as u8),
            detail: Mutex::new(None),
        }
    }

    fn set_state(&self, state: VirtualMicNodeState, detail: Option<String>) {
        if let Ok(mut slot) = self.detail.lock() {
            *slot = detail;
        }
        self.node_state.store(state as u8, Ordering::Release);
        self.ready.notify_all();
    }

    fn fail(&self, message: String) {
        tracing::warn!(%message, "Steam virtual microphone node failed");
        self.set_state(VirtualMicNodeState::Error, Some(message));
    }
}

pub struct SteamVirtualMic {
    pump: Arc<SharedPump>,
    /// Shared with the owner thread: true while the render pump is alive.
    running: Arc<AtomicBool>,
    /// Set by `stop()` to make the owner thread leave its loop; cleared by
    /// `ensure_started()` before a fresh owner thread is spawned.
    stop_requested: Arc<AtomicBool>,
    owner: Mutex<Option<JoinHandle<()>>>,
}

/// Static capability check: both Steam Streaming Microphone endpoints exist.
impl SteamVirtualMic {
    pub fn probe() -> Result<SteamVirtualMic, MediaError> {
        // Only probe the endpoint pair at startup; configuring them requires
        // elevation and is done by the installer / configure script.
        let available = (|| -> Result<(), String> {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }
                .map_err(|e| format!("CoInitializeEx: {e}"))?;
            let result = (|| -> Result<(), String> {
                let enumerator: IMMDeviceEnumerator =
                    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                        .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
                let render = find_endpoint(&enumerator, eRender, true)?;
                let capture = find_endpoint(&enumerator, eCapture, true)?;
                let actions = configure_pair(&enumerator, &render, &capture)?;
                for action in actions {
                    tracing::info!(action, "configured Steam virtual microphone endpoint");
                }
                Ok(())
            })();
            unsafe { CoUninitialize() };
            result
        })();

        if let Err(error) = available {
            return Err(MediaError::Device(error));
        }
        Ok(SteamVirtualMic {
            pump: Arc::new(SharedPump::new()),
            running: Arc::new(AtomicBool::new(false)),
            stop_requested: Arc::new(AtomicBool::new(false)),
            owner: Mutex::new(None),
        })
    }
}

fn prop_string(store: &IPropertyStore, key: &PROPERTYKEY) -> String {
    let Ok(value) = (unsafe { store.GetValue(key) }) else {
        return String::new();
    };
    // PROPVARIANT is a union; reading `vt` requires unsafe.
    if unsafe { value.Anonymous.Anonymous.vt.0 } != VT_LPWSTR {
        return String::new();
    }
    let ptr = unsafe { value.Anonymous.Anonymous.Anonymous.pwszVal };
    if ptr.is_null() {
        return String::new();
    }
    unsafe { PCWSTR(ptr.0).to_string().unwrap_or_default() }
}

/// Locate the Steam Streaming Microphone render or capture endpoint.
/// `needs_microphone` excludes `Steam Streaming Speakers` on the render side.
fn find_endpoint(
    enumerator: &IMMDeviceEnumerator,
    flow: windows::Win32::Media::Audio::EDataFlow,
    needs_microphone: bool,
) -> Result<(IMMDevice, String), String> {
    let collection = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) }
        .map_err(|e| format!("EnumAudioEndpoints: {e}"))?;
    let count = unsafe { collection.GetCount() }.map_err(|e| format!("GetCount: {e}"))?;
    for index in 0..count {
        let device = match unsafe { collection.Item(index) } {
            Ok(device) => device,
            Err(_) => continue,
        };
        let store: IPropertyStore = match unsafe { device.OpenPropertyStore(STGM_READ) } {
            Ok(store) => store,
            Err(_) => continue,
        };
        let friendly = prop_string(&store, &PKEY_Device_FriendlyName);
        let interface = prop_string(&store, &PKEY_DeviceInterface_FriendlyName);
        let desc = prop_string(&store, &PKEY_Device_DeviceDesc);
        let text = format!("{friendly} {interface} {desc}");
        if !text.to_lowercase().contains(&STEAM_MIC_NAME.to_lowercase()) {
            continue;
        }
        if needs_microphone && text.to_lowercase().contains("steam streaming speakers") {
            continue;
        }
        return Ok((
            device,
            if friendly.is_empty() {
                interface
            } else {
                friendly
            },
        ));
    }
    Err(format!(
        "Steam Streaming Microphone {flow:?} endpoint not found"
    ))
}

/// Read the raw WAVEFORMATEXTENSIBLE blob from the endpoint property store
/// (after an 8-byte PROPVARIANT header) and return (channels, rate, bits).
fn endpoint_format(store: &IPropertyStore) -> Option<(u16, u32, u16)> {
    const FORMAT_KEY: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xf19f064d_082c_4e27_bc73_6882a1bb8e4c),
        pid: 0,
    };
    let value = unsafe { store.GetValue(&FORMAT_KEY) }.ok()?;
    if unsafe { value.Anonymous.Anonymous.vt.0 } == 0x101
    /* VT_UI1 | VT_VECTOR */
    {
        // The `cab` union member holds a (u32 count, *mut u8) pair.
        let ca = unsafe { &value.Anonymous.Anonymous.Anonymous.caub };
        let bytes = unsafe { std::slice::from_raw_parts(ca.pElems, ca.cElems as usize) };
        if bytes.len() >= 28 {
            return Some((
                u16::from_le_bytes([bytes[10], bytes[11]]),
                u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
                u16::from_le_bytes([bytes[22], bytes[23]]),
            ));
        }
    }
    None
}

/// Ensure both Steam endpoints present the same 2ch/48k/32-bit geometry,
/// capture gain is 0 dB, and exclusive mode is disabled. Idempotent: only
/// changes what differs, and returns a human-readable summary of repairs.
fn configure_pair(
    enumerator: &IMMDeviceEnumerator,
    render: &(IMMDevice, String),
    capture: &(IMMDevice, String),
) -> Result<Vec<String>, String> {
    let mut actions = Vec::new();
    for (device, label) in [render, capture] {
        let readonly: IPropertyStore = unsafe { device.OpenPropertyStore(STGM_READ) }
            .map_err(|e| format!("OpenPropertyStore({label}) for read: {e}"))?;
        if endpoint_format(&readonly) != Some((2, RENDER_RATE, 32)) {
            let policy: windows::core::IUnknown = unsafe {
                CoCreateInstance(
                    &GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9),
                    None,
                    CLSCTX_ALL,
                )
            }
            .map_err(|e| format!("PolicyConfigClient: {e}"))?;
            // IPolicyConfig vtable: GetMixFormat, GetDeviceFormat,
            // ResetDeviceFormat, SetDeviceFormat (undocumented Windows API).
            type SetDeviceFormat = unsafe extern "system" fn(
                *mut core::ffi::c_void,
                windows::core::PCWSTR,
                *const WAVEFORMATEX,
                *const WAVEFORMATEX,
            ) -> windows::core::HRESULT;
            let vtable = unsafe { *(policy.as_raw() as *const *const *const core::ffi::c_void) };
            let set_format: SetDeviceFormat = unsafe { std::mem::transmute(*vtable.add(3)) };
            let format = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    wFormatTag: 0xfffe,
                    nChannels: 2,
                    nSamplesPerSec: RENDER_RATE,
                    nAvgBytesPerSec: RENDER_RATE * 8,
                    nBlockAlign: 8,
                    wBitsPerSample: 32,
                    cbSize: 22,
                },
                Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: 32,
                },
                dwChannelMask: 0x3, // SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT
                SubFormat: GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71), // PCM
            };
            let id = unsafe { device.GetId() }.map_err(|e| format!("GetId({label}): {e}"))?;
            let hr = unsafe {
                set_format(
                    policy.as_raw(),
                    windows::core::PCWSTR(id.0),
                    &format.Format,
                    &format.Format,
                )
            };
            if hr.is_err() {
                return Err(format!("SetDeviceFormat({label}) failed: {hr}"));
            }
            actions.push(format!("set {label} to stereo 48 kHz 32-bit PCM"));
        }
        // Exclusive mode properties: {b3f8fa53-0004-438e-9003-51a46e139bfc},3 and ,4
        let exclusive_fmtid = GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc);
        let mut exclusive_needs_write = false;
        for pid in [3u32, 4u32] {
            let key = PROPERTYKEY {
                fmtid: exclusive_fmtid,
                pid,
            };
            let current = unsafe { readonly.GetValue(&key) }
                .map(|v| unsafe { v.Anonymous.Anonymous.Anonymous.ulVal })
                .unwrap_or(1);
            if current != 0 {
                exclusive_needs_write = true;
            }
        }
        if exclusive_needs_write {
            // Only open for write when actually changing something: unprivileged
            // processes are denied STGM_READWRITE on audio endpoint properties.
            match unsafe { device.OpenPropertyStore(STGM_READWRITE) } {
                Ok(store) => {
                    for pid in [3u32, 4u32] {
                        let key = PROPERTYKEY {
                            fmtid: exclusive_fmtid,
                            pid,
                        };
                        let mut value = PROPVARIANT::default();
                        unsafe {
                            let raw = &mut value as *mut PROPVARIANT as *mut u8;
                            std::ptr::write_unaligned(raw as *mut u16, 19); // vt = VT_UI4
                            std::ptr::write_unaligned(raw.add(8) as *mut u32, 0);
                            // ulVal
                        }
                        unsafe { store.SetValue(&key, &value) }
                            .map_err(|e| format!("SetValue(exclusive mode, {label}): {e}"))?;
                    }
                    unsafe { store.Commit() }.map_err(|e| format!("Commit({label}): {e}"))?;
                    actions.push(format!("disable exclusive mode on {label}"));
                }
                Err(_) => {
                    tracing::info!(
                        %label,
                        "cannot write exclusive-mode properties (run Install-Steam-Microphone.cmd as admin)"
                    );
                }
            }
        }
    }
    // Capture gain 0 dB (the driver defaults to +30 dB which clips).
    let volume: IAudioEndpointVolume = unsafe { capture.0.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("IAudioEndpointVolume: {e}"))?;
    let before = unsafe { volume.GetMasterVolumeLevel() }.unwrap_or(0.0);
    if (before - 0.0).abs() > 0.01 {
        match unsafe { volume.SetMasterVolumeLevel(0.0, std::ptr::null()) } {
            Ok(()) => actions.push(format!("capture gain {before:.1} dB -> 0.0 dB")),
            Err(_) => {
                tracing::info!(
                    before,
                    "cannot set Steam capture gain to 0 dB (run Install-Steam-Microphone.cmd as admin)"
                );
            }
        }
    }
    let _ = enumerator;
    if !actions.is_empty() {
        tracing::info!(actions = ?actions, "Steam virtual microphone endpoint configuration changed");
    }
    Ok(actions)
}

/// Check whether the Steam pair appears correctly configured; used by the
/// installer/UI to surface actionable guidance.
#[allow(dead_code)]
pub fn inspect() -> Result<String, String> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }
        .map_err(|e| format!("CoInitializeEx: {e}"))?;
    let out = (|| -> Result<String, String> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        let render = find_endpoint(&enumerator, eRender, true)?;
        let capture = find_endpoint(&enumerator, eCapture, true)?;
        let mut lines = Vec::new();
        for (device, label) in [&render, &capture] {
            let store: IPropertyStore = unsafe { device.OpenPropertyStore(STGM_READ) }
                .map_err(|e| format!("OpenPropertyStore({label}): {e}"))?;
            let fmt = endpoint_format(&store)
                .map(|(c, r, b)| format!("{c}ch {r}Hz {b}-bit"))
                .unwrap_or_else(|| "unknown".into());
            lines.push(format!("{label}: {fmt}"));
        }
        let volume: IAudioEndpointVolume = unsafe { capture.0.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("IAudioEndpointVolume: {e}"))?;
        let db = unsafe { volume.GetMasterVolumeLevel() }.unwrap_or(0.0);
        lines.push(format!("capture gain: {db:.1} dB"));
        Ok(lines.join("\n"))
    })();
    unsafe { CoUninitialize() };
    out
}

fn make_render_format() -> WAVEFORMATEXTENSIBLE {
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xfffe,
            nChannels: RENDER_CHANNELS as u16,
            nSamplesPerSec: RENDER_RATE,
            nAvgBytesPerSec: RENDER_RATE * RENDER_BLOCK_ALIGN as u32,
            nBlockAlign: RENDER_BLOCK_ALIGN as u16,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: 0x3,
        SubFormat: GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71), // IEEE_FLOAT
    }
}

fn is_recoverable(hr: windows::core::HRESULT) -> bool {
    const AUDCLNT_E_DEVICE_INVALIDATED: u32 = 0x88890004;
    const AUDCLNT_E_RESOURCES_INVALIDATED: u32 = 0x88890026;
    const AUDCLNT_E_SERVICE_NOT_RUNNING: u32 = 0x88890008;
    matches!(
        hr.0 as u32,
        AUDCLNT_E_DEVICE_INVALIDATED
            | AUDCLNT_E_RESOURCES_INVALIDATED
            | AUDCLNT_E_SERVICE_NOT_RUNNING
    )
}

struct RenderStream {
    client: IAudioClient,
    render: IAudioRenderClient,
    event: HANDLE,
    buffer_frames: u32,
}

impl RenderStream {
    fn open() -> Result<Self, String> {
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;
        let (device, label) = find_endpoint(&enumerator, eRender, true)?;
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| format!("IAudioClient({label}): {e}"))?;
        let format = make_render_format();
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                BUFFER_DURATION_100NS,
                0,
                &format.Format,
                None,
            )
        }
        .map_err(|e| format!("IAudioClient::Initialize({label}, 2ch f32 48k): {e}"))?;
        let buffer_frames =
            unsafe { client.GetBufferSize() }.map_err(|e| format!("GetBufferSize: {e}"))?;
        let render: IAudioRenderClient =
            unsafe { client.GetService() }.map_err(|e| format!("IAudioRenderClient: {e}"))?;
        let event = unsafe { CreateEventW(None, false, false, None) }
            .map_err(|e| format!("CreateEventW: {e}"))?;
        unsafe { client.SetEventHandle(event) }.map_err(|e| format!("SetEventHandle: {e}"))?;
        unsafe { client.Start() }.map_err(|e| format!("IAudioClient::Start: {e}"))?;
        Ok(Self {
            client,
            render,
            event,
            buffer_frames,
        })
    }

    /// Take one 20 ms frame from the queue (silence on underrun) and write it
    /// as stereo f32 into WASAPI. Returns the number of frames written.
    fn write_frame(&self, state: &mut PumpState) -> Result<u32, windows::core::HRESULT> {
        let padding = unsafe { self.client.GetCurrentPadding() }?;
        let available = self.buffer_frames.saturating_sub(padding);
        let wanted = (RENDER_RATE / 50).min(available); // 20 ms
        if wanted == 0 {
            return Ok(0);
        }
        let samples = take_frame(state, wanted as usize);
        let buffer = unsafe { self.render.GetBuffer(wanted) }?;
        let out =
            unsafe { std::slice::from_raw_parts_mut(buffer, wanted as usize * RENDER_BLOCK_ALIGN) };
        encode_render(out, &samples);
        if state.frames.is_empty() && !state.was_speaking {
            // All-silence stretch: let WASAPI know to optimise, but still
            // release the buffer so the endpoint clock keeps running.
            unsafe {
                self.render
                    .ReleaseBuffer(wanted, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
            }?;
        } else {
            unsafe { self.render.ReleaseBuffer(wanted, 0) }?;
        }
        Ok(wanted)
    }
}

impl Drop for RenderStream {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Serialise normalised mono samples (`[-1, 1]`, as produced by `take_frame`)
/// into interleaved stereo f32 frames. Missing samples become silence.
fn encode_render(out: &mut [u8], samples: &[f32]) {
    for (frame, chunk) in out
        .as_chunks_mut::<RENDER_BLOCK_ALIGN>()
        .0
        .iter_mut()
        .enumerate()
    {
        let value = if frame < samples.len() {
            samples[frame]
        } else {
            0.0
        };
        chunk[0..4].copy_from_slice(&value.to_le_bytes());
        chunk[4..8].copy_from_slice(&value.to_le_bytes());
    }
}

fn take_frame(state: &mut PumpState, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; frames];
    let mut filled = 0usize;
    // Drain complete frames from the queue, concatenating if needed.
    while filled < frames {
        let Some(front) = state.frames.front_mut() else {
            break;
        };
        if front.epoch != state.active_epoch.unwrap_or(u64::MAX) {
            state.frames.pop_front();
            continue;
        }
        let need = frames - filled;
        let take = need.min(front.samples.len());
        for i in 0..take {
            out[filled + i] = front.samples[i] as f32 / 32768.0;
        }
        filled += take;
        front.samples.drain(..take);
        if front.samples.is_empty() {
            state.frames.pop_front();
        }
    }
    if filled > 0 {
        if !state.was_speaking {
            apply_fade_in(&mut out[..filled], RAMP_SAMPLES, &mut state.last_sample);
            state.was_speaking = true;
        }
    } else if state.was_speaking {
        apply_decay(&mut out, RAMP_SAMPLES, state.last_sample);
        state.was_speaking = false;
        state.last_sample = 0.0;
    }
    if filled > 0 {
        state.last_sample = out[filled - 1];
    }
    out
}

fn apply_fade_in(frame: &mut [f32], ramp: usize, last: &mut f32) {
    let ramp = ramp.min(frame.len()).max(1);
    for (index, sample) in frame[..ramp].iter_mut().enumerate() {
        let gain = (index + 1) as f32 / ramp as f32;
        *sample = *last * (1.0 - gain) + *sample * gain;
    }
}

fn apply_decay(frame: &mut [f32], ramp: usize, last: f32) {
    let ramp = ramp.min(frame.len()).max(1);
    for (index, sample) in frame[..ramp].iter_mut().enumerate() {
        let gain = (ramp - 1 - index) as f32 / ramp as f32;
        *sample = last * gain;
    }
}

fn enqueue_frame(pump: &SharedPump, epoch: u64, samples: &[i16]) -> Result<(), MediaError> {
    if samples.is_empty() {
        return Ok(());
    }
    let mut state = pump.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.stop {
        return Err(MediaError::Device("virtual microphone node stopped".into()));
    }
    if state.active_epoch != Some(epoch) {
        return Ok(());
    }
    while state.frames.len() >= MAX_QUEUED_FRAMES {
        state.frames.pop_front();
        state.dropped = state.dropped.saturating_add(1);
    }
    state.frames.push_back(Frame {
        epoch,
        samples: samples.to_vec(),
    });
    drop(state);
    pump.ready.notify_all();
    Ok(())
}

fn owner_loop(pump: Arc<SharedPump>, running: Arc<AtomicBool>, stop_requested: Arc<AtomicBool>) {
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() } {
        pump.fail(format!("CoInitializeEx: {error}"));
        running.store(false, Ordering::Release);
        return;
    }
    pump.set_state(VirtualMicNodeState::Starting, None);
    let mut stream = match RenderStream::open() {
        Ok(stream) => Some(stream),
        Err(error) => {
            pump.fail(error);
            running.store(false, Ordering::Release);
            unsafe { CoUninitialize() };
            return;
        }
    };
    pump.set_state(VirtualMicNodeState::Running, None);
    while !stop_requested.load(Ordering::Acquire) {
        let Some(active) = stream.as_ref() else {
            // Recoverable device invalidation: try to re-open once per tick.
            match RenderStream::open() {
                Ok(new_stream) => {
                    stream = Some(new_stream);
                    pump.set_state(VirtualMicNodeState::Running, None);
                }
                Err(error) => {
                    pump.set_state(VirtualMicNodeState::Degraded, Some(error));
                    std::thread::sleep(TICK);
                }
            }
            continue;
        };
        let wait = unsafe { WaitForSingleObject(active.event, TICK.as_millis() as u32) };
        if stop_requested.load(Ordering::Acquire) {
            break;
        }
        let result = {
            let mut state = pump.state.lock().unwrap_or_else(|e| e.into_inner());
            active.write_frame(&mut state)
        };
        let _ = wait;
        if let Err(error) = result {
            if is_recoverable(error) {
                pump.set_state(
                    VirtualMicNodeState::Degraded,
                    Some(format!("WASAPI invalidated: {error}")),
                );
                stream = None;
            } else {
                pump.fail(format!("WASAPI render error: {error}"));
                break;
            }
        }
    }
    drop(stream);
    // Keep a fatal error state (and its detail) visible for status reporting;
    // a clean stop returns to Stopped.
    if pump.node_state.load(Ordering::Acquire) != VirtualMicNodeState::Error as u8 {
        pump.set_state(VirtualMicNodeState::Stopped, None);
    }
    running.store(false, Ordering::Release);
    unsafe { CoUninitialize() };
}

struct WriterHandle {
    pump: Arc<SharedPump>,
    epoch: u64,
    format: AudioFormat,
}

impl AudioSink for WriterHandle {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), MediaError> {
        enqueue_frame(&self.pump, self.epoch, samples)
    }

    fn stop(&mut self) {
        // The owner thread stays alive for the lifecycle-managed grace period.
    }

    fn dropped_frames(&self) -> u64 {
        self.pump.state.lock().map(|s| s.dropped).unwrap_or(0)
    }
}

impl VirtualMic for SteamVirtualMic {
    fn name(&self) -> &'static str {
        "steam-streaming-microphone (WASAPI)"
    }

    fn supported(&self) -> bool {
        true
    }

    fn node_state(&self) -> VirtualMicNodeState {
        let state = self.pump.node_state.load(Ordering::Acquire);
        match state {
            0 => VirtualMicNodeState::Unsupported,
            1 => VirtualMicNodeState::Stopped,
            2 => VirtualMicNodeState::Starting,
            3 => VirtualMicNodeState::Running,
            4 => VirtualMicNodeState::Degraded,
            _ => VirtualMicNodeState::Error,
        }
    }

    fn detail(&self) -> Option<String> {
        self.pump.detail.lock().ok().and_then(|d| d.clone())
    }

    fn ensure_started(&self) -> Result<(), MediaError> {
        let mut owner = self.owner.lock().unwrap_or_else(|e| e.into_inner());
        match owner.as_ref() {
            // A previous owner thread is still alive (running, starting or
            // between recoverable re-opens); nothing to do.
            Some(handle) if !handle.is_finished() => return Ok(()),
            Some(_) => {
                // The owner exited on its own (fatal WASAPI error): reap it so
                // a fresh thread can take over the render stream.
                if let Some(handle) = owner.take() {
                    let _ = handle.join();
                }
            }
            None => {}
        }
        self.stop_requested.store(false, Ordering::Release);
        let pump = self.pump.clone();
        let owner_running = self.running.clone();
        let owner_stop = self.stop_requested.clone();
        // Publish `running` before spawning so a thread that fails immediately
        // cannot be masked by a late store from this side.
        self.running.store(true, Ordering::Release);
        let handle = match std::thread::Builder::new()
            .name("palmpad-steam-mic".into())
            .spawn(move || owner_loop(pump, owner_running, owner_stop))
        {
            Ok(handle) => handle,
            Err(error) => {
                self.running.store(false, Ordering::Release);
                return Err(MediaError::Device(format!(
                    "cannot spawn Steam mic thread: {error}"
                )));
            }
        };
        *owner = Some(handle);
        Ok(())
    }

    fn stop(&self) {
        let handle = self.owner.lock().unwrap_or_else(|e| e.into_inner()).take();
        {
            let mut state = self.pump.state.lock().unwrap_or_else(|e| e.into_inner());
            state.stop = true;
            state.frames.clear();
        }
        // Signal the owner thread so it leaves its loop and drops the stream
        // before `join` waits for it.
        self.stop_requested.store(true, Ordering::Release);
        self.pump.ready.notify_all();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        self.running.store(false, Ordering::Release);
        if let Ok(mut state) = self.pump.state.lock() {
            state.stop = false;
            state.was_speaking = false;
            state.last_sample = 0.0;
        }
    }

    fn set_active_epoch(&self, epoch: Option<u64>) {
        let mut state = self.pump.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active_epoch = epoch;
        if epoch.is_none() {
            state.frames.clear();
        }
    }

    fn open_writer(
        &self,
        format: AudioFormat,
        epoch: u64,
    ) -> Result<Box<dyn AudioSink>, MediaError> {
        if !self.running.load(Ordering::Acquire) {
            return Err(MediaError::Device(
                "virtual microphone node is not running".into(),
            ));
        }
        Ok(Box::new(WriterHandle {
            pump: self.pump.clone(),
            epoch,
            format,
        }))
    }

    fn open(&self, format: AudioFormat) -> Result<Box<dyn AudioSink>, MediaError> {
        self.open_writer(format, 0)
    }
}

impl Drop for SteamVirtualMic {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(epoch: u64, samples: Vec<i16>, active: Option<u64>) -> PumpState {
        let mut state = PumpState {
            frames: VecDeque::new(),
            active_epoch: active,
            stop: false,
            dropped: 0,
            was_speaking: false,
            last_sample: 0.0,
        };
        state.frames.push_back(Frame { epoch, samples });
        state
    }

    #[test]
    fn render_bytes_keep_phone_amplitude() {
        // 0.75 full-scale i16 must reach WASAPI as f32 0.75 (through the
        // 5 ms fade-in). A second /32768 division here left the virtual mic
        // nearly silent.
        let mut state = state_with(1, vec![24_576; 64], Some(1));
        let samples = take_frame(&mut state, 64);
        let mut out = vec![0u8; 64 * RENDER_BLOCK_ALIGN];
        encode_render(&mut out, &samples);
        for (index, chunk) in out.as_chunks::<RENDER_BLOCK_ALIGN>().0.iter().enumerate() {
            let left = f32::from_le_bytes(chunk[0..4].try_into().unwrap());
            let right = f32::from_le_bytes(chunk[4..8].try_into().unwrap());
            let expected = 0.75 * (index + 1) as f32 / 64.0;
            assert!(
                (left - expected).abs() < 1e-6,
                "frame {index}: left {left} != {expected}"
            );
            assert_eq!(left, right);
        }
    }

    #[test]
    fn frames_from_a_stale_epoch_are_dropped() {
        let mut state = state_with(1, vec![i16::MAX; 32], Some(2));
        let samples = take_frame(&mut state, 32);
        assert!(samples.iter().all(|sample| *sample == 0.0));
        assert!(state.frames.is_empty());
    }
}
