//! Media Foundation H.264 encoder wrapper.
//!
//! Prefers an asynchronous hardware MFT (NVENC/QuickSync/AMF), then a
//! synchronous MFT such as the built-in Microsoft software encoder. Callers
//! fall back to OpenH264 when every MFT candidate fails. Output is always
//! normalised to Annex-B with SPS/PPS ahead of every IDR.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{Interface, GUID};
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonLowLatency, CODECAPI_AVEncCommonMaxBitRate,
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRealTime,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPOpen, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
    IMFMediaBuffer, IMFMediaEventGenerator, IMFMediaType, IMFSample, IMFShutdown, IMFTransform,
    METransformHaveOutput, METransformNeedInput, MFCreateMediaType, MFCreateMemoryBuffer,
    MFCreateSample, MFMediaType_Video, MFStartup, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG,
    MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_INPUT_STREAM_INFO, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_INFO,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MF_EVENT_FLAG_NO_WAIT,
    MF_EVENT_TYPE, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_LOW_LATENCY,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_LEVEL, MF_MT_MPEG2_PROFILE,
    MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_SUBTYPE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK,
    MF_VERSION,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_UI4,
};

use crate::video::bitstream::{self, ParameterSets};
use crate::video::encode::h264_profile_level_idc;
use crate::video::VideoConfig;

const CLSID_MS_H264_ENCODER: GUID = GUID::from_u128(0x6ca50344_051a_4ded_9779_a43305165e35);
const H264_PROFILE_IDC_BASELINE: u32 = 66;

static MF_READY: OnceLock<Result<(), String>> = OnceLock::new();

fn ensure_media_foundation() -> Result<(), String> {
    MF_READY
        .get_or_init(|| unsafe {
            MFStartup(MF_VERSION, 0).map_err(|error| format!("MFStartup failed: {error}"))
        })
        .clone()
}

fn make_variant_u32(val: u32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_UI4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { ulVal: val },
            }),
        },
    }
}

fn make_variant_bool(val: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BOOL,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: if val { VARIANT_TRUE } else { VARIANT_FALSE },
                },
            }),
        },
    }
}

fn pack_pair(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn set_u32(api: &ICodecAPI, key: *const GUID, value: u32) {
    let variant = make_variant_u32(value);
    unsafe {
        let _ = api.SetValue(key, &variant);
    }
}

fn set_bool(api: &ICodecAPI, key: *const GUID, value: bool) {
    let variant = make_variant_bool(value);
    unsafe {
        let _ = api.SetValue(key, &variant);
    }
}

fn apply_codec_settings(api: &ICodecAPI, fps: u32, bitrate_bps: u32) {
    set_bool(api, &CODECAPI_AVLowLatencyMode, true);
    set_bool(api, &CODECAPI_AVEncCommonLowLatency, true);
    set_bool(api, &CODECAPI_AVEncCommonRealTime, true);
    set_u32(api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    set_bool(api, &CODECAPI_AVEncMPVGOPOpen, false);
    let gop = fps.saturating_mul(2).max(1);
    set_u32(api, &CODECAPI_AVEncMPVGOPSize, gop);
    set_u32(api, &CODECAPI_AVEncCommonMeanBitRate, bitrate_bps);
    set_u32(
        api,
        &CODECAPI_AVEncCommonMaxBitRate,
        bitrate_bps.saturating_add(bitrate_bps / 2),
    );
}

struct SendEventGenerator(IMFMediaEventGenerator);
// SAFETY: the event generator is only used by the dedicated event-pump thread
// (MTA COM), and the interface is documented as free-threaded.
unsafe impl Send for SendEventGenerator {}

pub(crate) struct WindowsMfEncoder {
    transform: IMFTransform,
    activate: Option<IMFActivate>,
    codec_api: Option<ICodecAPI>,
    is_async: bool,
    provides_output: bool,
    events: Option<Receiver<u32>>,
    event_stop: Option<Arc<AtomicBool>>,
    event_thread: Option<JoinHandle<()>>,
    width: u32,
    height: u32,
    stride: usize,
    fps: u32,
    bitrate_bps: u32,
    input_buffer_size: usize,
    output_buffer_size: usize,
    frame_index: i64,
    parameter_sets: ParameterSets,
    hardware: bool,
}

// SAFETY: the encoder is created, used and dropped on one capture worker thread.
unsafe impl Send for WindowsMfEncoder {}

impl WindowsMfEncoder {
    pub(crate) fn new(
        config: &VideoConfig,
        width: u32,
        height: u32,
        bitrate_kbps: u32,
    ) -> Result<Self, String> {
        ensure_media_foundation()?;
        let fps = config.max_fps.clamp(5, 60);
        let bitrate_bps = bitrate_kbps.clamp(200, 20_000).saturating_mul(1000);
        let stride = (width as usize + 15) & !15;
        let (_, _, level_idc) = h264_profile_level_idc(config);

        let mut errors = Vec::new();
        for (flags, hardware) in [
            (
                MFT_ENUM_FLAG(
                    MFT_ENUM_FLAG_HARDWARE.0
                        | MFT_ENUM_FLAG_ASYNCMFT.0
                        | MFT_ENUM_FLAG_SORTANDFILTER.0,
                ),
                true,
            ),
            (
                MFT_ENUM_FLAG(
                    MFT_ENUM_FLAG_HARDWARE.0
                        | MFT_ENUM_FLAG_SYNCMFT.0
                        | MFT_ENUM_FLAG_SORTANDFILTER.0,
                ),
                true,
            ),
            (
                MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_SORTANDFILTER.0),
                false,
            ),
        ] {
            let activations = enumerate_encoders(flags);
            if activations.is_empty() {
                continue;
            }
            for activate in activations {
                match unsafe { activate.ActivateObject::<IMFTransform>() } {
                    Ok(transform) => match Self::init(
                        transform,
                        Some(activate),
                        hardware,
                        config,
                        width,
                        height,
                        stride,
                        fps,
                        bitrate_bps,
                        level_idc,
                    ) {
                        Ok(encoder) => return Ok(encoder),
                        Err(error) => errors.push(error),
                    },
                    Err(error) => {
                        errors.push(format!("ActivateObject failed: {error}"));
                        unsafe {
                            let _ = activate.ShutdownObject();
                        }
                    }
                }
            }
        }

        // The inbox software encoder is not always enumerated, so create it
        // explicitly before giving up on Media Foundation.
        if let Ok(transform) = unsafe {
            CoCreateInstance::<_, IMFTransform>(&CLSID_MS_H264_ENCODER, None, CLSCTX_INPROC_SERVER)
        } {
            match Self::init(
                transform,
                None,
                false,
                config,
                width,
                height,
                stride,
                fps,
                bitrate_bps,
                level_idc,
            ) {
                Ok(encoder) => return Ok(encoder),
                Err(error) => errors.push(error),
            }
        }

        Err(if errors.is_empty() {
            "no Media Foundation H.264 encoder MFT is available".into()
        } else {
            format!(
                "Media Foundation H.264 encoder unavailable: {}",
                errors.join("; ")
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn init(
        transform: IMFTransform,
        activate: Option<IMFActivate>,
        hardware: bool,
        _config: &VideoConfig,
        width: u32,
        height: u32,
        stride: usize,
        fps: u32,
        bitrate_bps: u32,
        level_idc: u8,
    ) -> Result<Self, String> {
        unsafe {
            let mut is_async = false;
            if let Ok(attrs) = transform.GetAttributes() {
                is_async = attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0;
                if is_async {
                    attrs
                        .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                        .map_err(|error| format!("cannot unlock async MFT: {error}"))?;
                }
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }

            // Output type: H.264 Baseline at the level advertised in the SDP.
            let out_type = MFCreateMediaType()
                .map_err(|error| format!("MFCreateMediaType failed: {error}"))?;
            out_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|error| error.to_string())?;
            out_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|error| error.to_string())?;
            out_type
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)
                .map_err(|error| error.to_string())?;
            out_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_pair(width, height))
                .map_err(|error| error.to_string())?;
            out_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_pair(fps, 1))
                .map_err(|error| error.to_string())?;
            out_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|error| error.to_string())?;
            let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, H264_PROFILE_IDC_BASELINE);
            let _ = out_type.SetUINT32(&MF_MT_MPEG2_LEVEL, u32::from(level_idc));
            let _ = out_type.SetUINT32(&MF_LOW_LATENCY, 1);
            let mut output_ok = transform.SetOutputType(0, &out_type, 0).is_ok();
            if !output_ok {
                // Some encoders reject an explicit level; retry without it.
                let _ = out_type.DeleteItem(&MF_MT_MPEG2_LEVEL);
                output_ok = transform.SetOutputType(0, &out_type, 0).is_ok();
            }
            if !output_ok {
                let _ = out_type.DeleteItem(&MF_MT_MPEG2_PROFILE);
                output_ok = transform.SetOutputType(0, &out_type, 0).is_ok();
            }
            if !output_ok {
                return Err("SetOutputType(H.264 Baseline) failed".into());
            }

            let in_type = MFCreateMediaType()
                .map_err(|error| format!("MFCreateMediaType failed: {error}"))?;
            in_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|error| error.to_string())?;
            in_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|error| error.to_string())?;
            in_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_pair(width, height))
                .map_err(|error| error.to_string())?;
            in_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_pair(fps, 1))
                .map_err(|error| error.to_string())?;
            in_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
                .map_err(|error| error.to_string())?;
            let _ = in_type.SetUINT32(&MF_MT_DEFAULT_STRIDE, stride as u32);
            let _ = in_type.SetUINT32(&MF_LOW_LATENCY, 1);
            transform
                .SetInputType(0, &in_type, 0)
                .map_err(|error| format!("SetInputType(NV12 {width}x{height}) failed: {error}"))?;

            let codec_api: Option<ICodecAPI> = transform.cast().ok();
            if let Some(api) = codec_api.as_ref() {
                apply_codec_settings(api, fps, bitrate_bps);
            }

            let mut input_info = MFT_INPUT_STREAM_INFO::default();
            let _ = transform.GetInputStreamInfo(0, &mut input_info);
            let computed_input = stride * (height as usize + height as usize / 2);
            let input_buffer_size = computed_input.max(input_info.cbSize as usize);
            let output_info: MFT_OUTPUT_STREAM_INFO = transform
                .GetOutputStreamInfo(0)
                .map_err(|error| format!("GetOutputStreamInfo failed: {error}"))?;
            let provides_by_flag = (output_info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32))
                != 0;
            let provides_output = is_async || provides_by_flag;
            let output_floor =
                (width as usize * height as usize * 2).clamp(512 * 1024, 8 * 1024 * 1024);
            let output_buffer_size = (output_info.cbSize as usize).max(output_floor);

            let mut parameter_sets = ParameterSets::default();
            if let Ok(current) = transform.GetOutputCurrentType(0) {
                if let Some(blob) = read_blob(&current, &MF_MT_MPEG_SEQUENCE_HEADER) {
                    parameter_sets.ingest_annexb(&blob);
                }
            }

            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);

            let (events, event_stop, event_thread) = if is_async {
                match spawn_event_pump(&transform) {
                    Some((rx, stop, join)) => (Some(rx), Some(stop), Some(join)),
                    None => (None, None, None),
                }
            } else {
                (None, None, None)
            };

            Ok(Self {
                transform,
                activate,
                codec_api,
                is_async,
                provides_output,
                events,
                event_stop,
                event_thread,
                width,
                height,
                stride,
                fps,
                bitrate_bps,
                input_buffer_size,
                output_buffer_size,
                frame_index: 0,
                parameter_sets,
                hardware,
            })
        }
    }

    pub(crate) fn is_hardware(&self) -> bool {
        self.hardware
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn stride(&self) -> usize {
        self.stride
    }

    pub(crate) fn set_bitrate(&mut self, bitrate_kbps: u32) {
        let bitrate_bps = bitrate_kbps.clamp(200, 20_000).saturating_mul(1000);
        if bitrate_bps == self.bitrate_bps {
            return;
        }
        self.bitrate_bps = bitrate_bps;
        if let Some(api) = self.codec_api.as_ref() {
            set_u32(api, &CODECAPI_AVEncCommonMeanBitRate, bitrate_bps);
            set_u32(
                api,
                &CODECAPI_AVEncCommonMaxBitRate,
                bitrate_bps.saturating_add(bitrate_bps / 2),
            );
        }
    }

    fn apply_force_keyframe(&mut self, force: bool) {
        let Some(api) = self.codec_api.as_ref() else {
            return;
        };
        let variant = make_variant_u32(u32::from(force));
        let result = unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant) };
        if result.is_err() {
            let variant = make_variant_bool(force);
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant);
            }
        }
    }

    fn build_input_sample(&self, nv12: &[u8]) -> Result<IMFSample, String> {
        let needed = self.stride * (self.height as usize + self.height as usize / 2);
        if nv12.len() < needed {
            return Err(format!(
                "NV12 frame is shorter than expected ({}, need {needed})",
                nv12.len()
            ));
        }
        unsafe {
            let buffer: IMFMediaBuffer = MFCreateMemoryBuffer(self.input_buffer_size as u32)
                .map_err(|error| format!("MFCreateMemoryBuffer input failed: {error}"))?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buffer
                .Lock(&mut ptr, None, None)
                .map_err(|error| format!("input buffer Lock failed: {error}"))?;
            if ptr.is_null() {
                let _ = buffer.Unlock();
                return Err("input buffer Lock returned null".into());
            }
            std::ptr::copy_nonoverlapping(nv12.as_ptr(), ptr, needed);
            let _ = buffer.Unlock();
            buffer
                .SetCurrentLength(needed as u32)
                .map_err(|error| format!("SetCurrentLength failed: {error}"))?;
            let sample: IMFSample =
                MFCreateSample().map_err(|error| format!("MFCreateSample failed: {error}"))?;
            sample
                .AddBuffer(&buffer)
                .map_err(|error| format!("sample AddBuffer failed: {error}"))?;
            let frame_duration = 10_000_000i64 / i64::from(self.fps.max(1));
            let pts = self.frame_index.saturating_mul(frame_duration);
            let _ = sample.SetSampleTime(pts);
            let _ = sample.SetSampleDuration(frame_duration);
            Ok(sample)
        }
    }

    fn process_one_output(&mut self) -> Result<Option<Vec<u8>>, String> {
        unsafe {
            let alloc_sample = if self.provides_output {
                None
            } else {
                let buffer: IMFMediaBuffer =
                    MFCreateMemoryBuffer(self.output_buffer_size as u32)
                        .map_err(|error| format!("MFCreateMemoryBuffer output failed: {error}"))?;
                let sample: IMFSample = MFCreateSample()
                    .map_err(|error| format!("MFCreateSample output failed: {error}"))?;
                sample
                    .AddBuffer(&buffer)
                    .map_err(|error| format!("output AddBuffer failed: {error}"))?;
                Some(sample)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: ManuallyDrop::new(alloc_sample),
                dwStatus: 0,
                pEvents: ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let result = self.transform.ProcessOutput(0, &mut buffers, &mut status);
            let sample = ManuallyDrop::take(&mut buffers[0].pSample);
            let _events = ManuallyDrop::take(&mut buffers[0].pEvents);
            match result {
                Ok(()) => {
                    let Some(sample) = sample else {
                        return Ok(None);
                    };
                    let buffer = sample
                        .ConvertToContiguousBuffer()
                        .map_err(|error| format!("ConvertToContiguousBuffer failed: {error}"))?;
                    let mut ptr: *mut u8 = std::ptr::null_mut();
                    let mut current = 0u32;
                    buffer
                        .Lock(&mut ptr, None, Some(&mut current))
                        .map_err(|error| format!("output buffer Lock failed: {error}"))?;
                    let data = if ptr.is_null() || current == 0 {
                        Vec::new()
                    } else {
                        std::slice::from_raw_parts(ptr, current as usize).to_vec()
                    };
                    let _ = buffer.Unlock();
                    Ok(Some(data))
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
                Err(error) => Err(format!("MFT ProcessOutput failed: {error}")),
            }
        }
    }

    fn finish_access_unit(
        &mut self,
        outputs: Vec<Vec<u8>>,
        force: bool,
    ) -> Option<(Vec<u8>, bool)> {
        if outputs.is_empty() {
            return None;
        }
        let mut combined = Vec::new();
        for part in outputs {
            combined.extend_from_slice(&part);
        }
        if combined.is_empty() {
            return None;
        }
        let annexb = bitstream::normalize_to_annexb(&combined, 4);
        if annexb.is_empty() {
            return None;
        }
        self.parameter_sets.ingest_annexb(&annexb);
        let is_key = bitstream::is_keyframe_annexb(&annexb) || (force && self.frame_index == 0);
        let prepared = self.parameter_sets.prepare_access_unit(&annexb, is_key);
        self.frame_index = self.frame_index.saturating_add(1);
        Some((prepared, is_key))
    }

    pub(crate) fn encode_nv12(
        &mut self,
        nv12: &[u8],
        force_keyframe: bool,
    ) -> Result<Option<(Vec<u8>, bool)>, String> {
        self.apply_force_keyframe(force_keyframe);
        let sample = self.build_input_sample(nv12)?;
        let mut outputs = Vec::new();
        if self.is_async && self.events.is_some() {
            self.encode_async(&sample, force_keyframe, &mut outputs)?;
        } else {
            unsafe {
                self.transform
                    .ProcessInput(0, &sample, 0)
                    .map_err(|error| format!("MFT ProcessInput failed: {error}"))?;
            }
            for _ in 0..8 {
                match self.process_one_output()? {
                    Some(data) => outputs.push(data),
                    None => break,
                }
            }
        }
        Ok(self.finish_access_unit(outputs, force_keyframe))
    }

    fn encode_async(
        &mut self,
        sample: &IMFSample,
        force_keyframe: bool,
        outputs: &mut Vec<Vec<u8>>,
    ) -> Result<(), String> {
        let Some(events) = self.events.take() else {
            return Err("async MFT has no event channel".into());
        };
        let result = self.encode_async_inner(&events, sample, force_keyframe, outputs);
        self.events = Some(events);
        result
    }

    fn encode_async_inner(
        &mut self,
        events: &Receiver<u32>,
        sample: &IMFSample,
        _force_keyframe: bool,
        outputs: &mut Vec<Vec<u8>>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_millis(150);
        let mut need_input = 0u32;
        let mut have_output = 0u32;
        let mut submitted = false;
        let mut collected = false;
        let mut last_progress = Instant::now();
        loop {
            while let Ok(event_type) = events.try_recv() {
                if event_type == METransformNeedInput.0 as u32 {
                    need_input = need_input.saturating_add(1);
                } else if event_type == METransformHaveOutput.0 as u32 {
                    have_output = have_output.saturating_add(1);
                }
                let _: MF_EVENT_TYPE = MF_EVENT_TYPE(event_type as i32);
            }
            if !submitted && need_input > 0 {
                need_input -= 1;
                unsafe {
                    self.transform
                        .ProcessInput(0, sample, 0)
                        .map_err(|error| format!("async MFT ProcessInput failed: {error}"))?;
                }
                submitted = true;
                last_progress = Instant::now();
            }
            if have_output > 0 {
                have_output -= 1;
                if let Some(data) = self.process_one_output()? {
                    outputs.push(data);
                }
                collected = true;
                last_progress = Instant::now();
                if have_output > 0 {
                    continue;
                }
            }
            if collected && need_input > 0 {
                break;
            }
            if collected && last_progress.elapsed() > Duration::from_millis(3) {
                break;
            }
            if Instant::now() >= deadline {
                if submitted {
                    break;
                }
                // No input credit arrived: leave this frame unsent and let the
                // caller drop it rather than blocking the capture loop.
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(Duration::from_millis(5));
            if let Ok(event_type) = events.recv_timeout(wait) {
                if event_type == METransformNeedInput.0 as u32 {
                    need_input = need_input.saturating_add(1);
                } else if event_type == METransformHaveOutput.0 as u32 {
                    have_output = have_output.saturating_add(1);
                }
            }
        }
        // Drain any outputs already queued for this access unit.
        for _ in 0..4 {
            if have_output == 0 {
                break;
            }
            have_output -= 1;
            if let Some(data) = self.process_one_output()? {
                outputs.push(data);
            }
        }
        Ok(())
    }

    fn shutdown(&mut self) {
        if let Some(stop) = self.event_stop.take() {
            stop.store(true, Ordering::Release);
        }
        if let Some(thread) = self.event_thread.take() {
            let _ = thread.join();
        }
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
            if let Some(activate) = self.activate.take() {
                let _ = activate.ShutdownObject();
            }
        }
    }
}

impl Drop for WindowsMfEncoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_event_pump(
    transform: &IMFTransform,
) -> Option<(Receiver<u32>, Arc<AtomicBool>, JoinHandle<()>)> {
    let generator: IMFMediaEventGenerator = transform.cast().ok()?;
    let generator = SendEventGenerator(generator);
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let handle = std::thread::Builder::new()
        .name("palmpad-mft-events".into())
        .spawn(move || {
            struct ComGuard;
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
            let _com = unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED)
                    .ok()
                    .map(|_| ComGuard)
            };
            let generator = generator;
            while !thread_stop.load(Ordering::Acquire) {
                match unsafe { generator.0.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                    Ok(event) => {
                        let event_type = unsafe { event.GetType() }.unwrap_or(0);
                        if tx.send(event_type).is_err() {
                            break;
                        }
                    }
                    Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(_) => break,
                }
            }
        })
        .ok()?;
    Some((rx, stop, handle))
}

fn enumerate_encoders(flags: MFT_ENUM_FLAG) -> VecDeque<IMFActivate> {
    let mut output = VecDeque::new();
    let registration = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    let result = unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            flags,
            None,
            Some(&registration),
            &mut ptr,
            &mut count,
        )
    };
    if result.is_ok() && !ptr.is_null() {
        unsafe {
            let slice = std::slice::from_raw_parts_mut(ptr, count as usize);
            for slot in slice.iter_mut() {
                if let Some(activate) = slot.take() {
                    output.push_back(activate);
                }
            }
            CoTaskMemFree(Some(ptr as *const c_void));
        }
    }
    output
}

fn read_blob(media_type: &IMFMediaType, key: &GUID) -> Option<Vec<u8>> {
    unsafe {
        let size = media_type.GetBlobSize(key).ok()? as usize;
        if size == 0 {
            return None;
        }
        let mut buffer = vec![0u8; size];
        let mut read = 0u32;
        media_type.GetBlob(key, &mut buffer, Some(&mut read)).ok()?;
        buffer.truncate(read as usize);
        Some(buffer)
    }
}
