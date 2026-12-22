#![allow(dead_code)]
//! C ABI exposed by `native/macos_capture.m`.

use std::ffi::c_void;

pub(crate) const ERR_PERMISSION: i32 = -4;
pub(crate) const ERR_UNSUPPORTED: i32 = -6;

extern "C" {
    pub(crate) fn pm_mac_last_error() -> *const std::ffi::c_char;
    pub(crate) fn pm_mac_screen_capture_preflight() -> i32;
    pub(crate) fn pm_mac_request_screen_capture() -> i32;
    pub(crate) fn pm_mac_video_available() -> i32;
    pub(crate) fn pm_mac_audio_available() -> i32;
    pub(crate) fn pm_mac_main_display() -> u32;
    pub(crate) fn pm_mac_display_id_at(index: u32) -> u32;
    pub(crate) fn pm_mac_display_pixel_size(
        display_id: u32,
        width: *mut u32,
        height: *mut u32,
    ) -> i32;
    pub(crate) fn pm_mac_cursor(
        display_id: u32,
        x: *mut f32,
        y: *mut f32,
        visible: *mut i32,
    ) -> i32;

    pub(crate) fn pm_mac_video_start(
        display_id: u32,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_bps: u32,
        level_idc: u32,
    ) -> i32;
    pub(crate) fn pm_mac_video_stop();
    pub(crate) fn pm_mac_video_is_active() -> i32;
    pub(crate) fn pm_mac_video_take_frame(
        after_seq: u32,
        out_w: *mut u32,
        out_h: *mut u32,
        out_seq: *mut u32,
        out_key: *mut i32,
        out_data: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    pub(crate) fn pm_mac_video_set_bitrate(bitrate_bps: u32);
    pub(crate) fn pm_mac_video_request_keyframe();
    pub(crate) fn pm_mac_free(ptr: *mut c_void);

    pub(crate) fn pm_mac_audio_start(target_rate: u32, out_handle: *mut *mut c_void) -> i32;
    pub(crate) fn pm_mac_audio_stop(handle: *mut c_void);
    pub(crate) fn pm_mac_audio_pop(handle: *mut c_void, out: *mut i16, max_samples: usize)
        -> usize;
    pub(crate) fn pm_mac_audio_is_running(handle: *mut c_void) -> i32;
}

pub(crate) fn last_error() -> String {
    unsafe {
        let ptr = pm_mac_last_error();
        if ptr.is_null() {
            return "unknown macOS capture error".to_owned();
        }
        std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}
