#![allow(dead_code)]
//! Shared software H.264 encoder setup and keyframe-request bookkeeping.
//!
//! Linux's portal pipeline uses this directly; macOS and Windows use it as the
//! software fallback when their hardware encoder is unavailable.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Level,
    Profile, RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVBuffer;
use openh264::OpenH264API;

use super::convert::RawFrame;
use super::VideoConfig;

pub(crate) struct EncoderState {
    pub(crate) encoder: Encoder,
    pub(crate) bitrate_kbps: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) created: Instant,
}

pub(crate) fn h264_level_for_cap(width: u32, height: u32) -> Level {
    if width > 1920 || height > 1080 {
        Level::Level_5_0
    } else if width > 1280 || height > 720 {
        Level::Level_4_0
    } else {
        Level::Level_3_1
    }
}

/// Constrained Baseline profile-level-id bytes (`42 c0 <level_idc>`) matching
/// `palmpad_webrtc::h264_profile_level_id_for_size`. Hardware encoders must be
/// configured from the same cap so their SPS agrees with the SDP answer.
pub(crate) fn h264_profile_level_idc(config: &VideoConfig) -> (u8, u8, u8) {
    let level = if config.max_width > 1920 || config.max_height > 1080 {
        0x32
    } else if config.max_width > 1280 || config.max_height > 720 {
        0x28
    } else {
        0x1f
    };
    (0x42, 0xc0, level)
}

pub(crate) fn build_encoder(
    config: &VideoConfig,
    bitrate_kbps: u32,
    _width: u32,
    _height: u32,
) -> Result<Encoder, String> {
    build_encoder_with_threads(config, bitrate_kbps, 0)
}

pub(crate) fn build_encoder_with_threads(
    config: &VideoConfig,
    bitrate_kbps: u32,
    threads: u16,
) -> Result<Encoder, String> {
    let level = h264_level_for_cap(config.max_width, config.max_height);
    let encoder_config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(bitrate_kbps.saturating_mul(1000)))
        .max_frame_rate(FrameRate::from_hz(config.max_fps as f32))
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .profile(Profile::Baseline)
        .level(level)
        .complexity(Complexity::Low)
        .skip_frames(true)
        .adaptive_quantization(false)
        .background_detection(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(config.max_fps.max(1)))
        .num_threads(threads)
        .vui(VuiConfig::bt709());
    Encoder::with_api_config(OpenH264API::from_source(), encoder_config)
        .map_err(|error| error.to_string())
}

/// Encode one I420 frame, optionally forcing an IDR. Returns the Annex-B
/// bitstream and whether it is a keyframe.
pub(crate) fn encode_i420(
    encoder: &mut Encoder,
    yuv: Vec<u8>,
    width: u32,
    height: u32,
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), String> {
    if force_keyframe {
        encoder.force_intra_frame();
    }
    let buffer = YUVBuffer::from_vec(yuv, width as usize, height as usize);
    let bitstream = encoder.encode(&buffer).map_err(|error| error.to_string())?;
    let keyframe = matches!(bitstream.frame_type(), FrameType::IDR | FrameType::I);
    Ok((bitstream.to_vec(), keyframe))
}

/// Pick the frame to encode when a keyframe is requested. A static screen
/// produces no new capture buffer, so reuse the cached frame if present;
/// without a cache, keep the request latched until a real frame arrives.
pub(crate) fn frame_for_keyframe(
    incoming: RawFrame,
    requested: bool,
    cached: Option<Arc<RawFrame>>,
) -> RawFrame {
    if requested {
        if let Some(frame) = cached {
            return (*frame).clone();
        }
    }
    incoming
}

/// Clear exactly the keyframe requests the encoder has just satisfied.
/// Requests arriving during the encode stay pending for the next frame.
pub(crate) fn acknowledge_keyframe_requests(counter: &AtomicU32, consumed: u32) -> bool {
    loop {
        let current = counter.load(Ordering::Relaxed);
        let remaining = current.saturating_sub(consumed);
        match counter.compare_exchange_weak(
            current,
            remaining,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return remaining > 0,
            Err(_) => continue,
        }
    }
}

pub(crate) fn bitrate_changed(previous: u32, next: u32) -> bool {
    if previous == 0 {
        return true;
    }
    let diff = previous.abs_diff(next);
    diff * 100 / previous.max(1) >= 20
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_level_matches_webrtc_cap_policy() {
        let small = VideoConfig {
            max_width: 1280,
            max_height: 720,
            ..VideoConfig::default()
        };
        let hd = VideoConfig {
            max_width: 1920,
            max_height: 1080,
            ..VideoConfig::default()
        };
        let qhd = VideoConfig::default();
        assert_eq!(h264_profile_level_idc(&small), (0x42, 0xc0, 0x1f));
        assert_eq!(h264_profile_level_idc(&hd), (0x42, 0xc0, 0x28));
        assert_eq!(h264_profile_level_idc(&qhd), (0x42, 0xc0, 0x32));
    }

    #[test]
    fn bitrate_changes_only_after_twenty_percent() {
        assert!(bitrate_changed(0, 1000));
        assert!(bitrate_changed(1000, 1250));
        assert!(!bitrate_changed(1000, 1150));
    }
}
