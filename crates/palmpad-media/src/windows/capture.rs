//! Windows monitor capture: DXGI Desktop Duplication with a GDI BitBlt
//! fallback for desktops where duplication cannot be created (for example
//! some remote sessions and virtual display adapters).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HMODULE, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE180,
    DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    IDXGIResource, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    GetDC, GetMonitorInfoW, GetObjectW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAP,
    BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR,
    MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
    REG_DWORD, REG_VALUE_TYPE,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetCursorPos, GetIconInfo, SystemParametersInfoW, CURSORINFO,
    CURSOR_SHOWING, CURSOR_SUPPRESSED, DI_NORMAL, HICON, ICONINFO, SPI_GETMOUSETRAILS,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

use crate::video::convert::{PixelFormat, RawFrame};
use crate::video::cursor::{cursor_placement, CursorBakeState, CURSOR_PATCH_DIM};
use crate::video::VideoCursor;

#[derive(Clone)]
pub(crate) struct MonitorInfo {
    pub(crate) device_name: String,
    pub(crate) rect: RECT,
    pub(crate) primary: bool,
}

impl MonitorInfo {
    fn width(&self) -> u32 {
        (self.rect.right - self.rect.left).max(0) as u32
    }

    fn height(&self) -> u32 {
        (self.rect.bottom - self.rect.top).max(0) as u32
    }

    /// True when both snapshots describe the same monitor with the same
    /// bounds. A mode/resolution change keeps the device name but changes the
    /// rect, and the capture must be rebuilt to follow it.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.device_name.eq_ignore_ascii_case(&other.device_name)
            && self.rect.left == other.rect.left
            && self.rect.top == other.rect.top
            && self.rect.right == other.rect.right
            && self.rect.bottom == other.rect.bottom
    }
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> windows::core::BOOL {
    let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut MONITORINFO).as_bool() {
        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        list.push(MonitorInfo {
            device_name: String::from_utf16_lossy(&info.szDevice[..end]),
            rect: info.monitorInfo.rcMonitor,
            primary: (info.monitorInfo.dwFlags & 1) != 0,
        });
    }
    windows::core::BOOL(1)
}

pub(crate) fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum_proc),
            LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
        );
    }
    monitors
}

/// Pick the primary monitor, or the one named/indexed by
/// `PALMPAD_VIDEO_DISPLAY`.
pub(crate) fn select_monitor() -> Result<MonitorInfo, String> {
    let monitors = enumerate_monitors();
    if monitors.is_empty() {
        // Minimal fallback through the primary monitor handle.
        unsafe {
            let handle = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if handle.0.is_null()
                || !GetMonitorInfoW(handle, &mut info.monitorInfo as *mut MONITORINFO).as_bool()
            {
                return Err("no desktop monitor is available".into());
            }
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let _ = handle;
            return Ok(MonitorInfo {
                device_name: String::from_utf16_lossy(&info.szDevice[..end]),
                rect: info.monitorInfo.rcMonitor,
                primary: true,
            });
        }
    }
    let requested = std::env::var("PALMPAD_VIDEO_DISPLAY").ok();
    if let Some(requested) = requested
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if let Ok(index) = requested.parse::<usize>() {
            if let Some(monitor) = monitors.get(index) {
                return Ok(monitor.clone());
            }
        }
        if let Some(monitor) = monitors
            .iter()
            .find(|monitor| monitor.device_name.eq_ignore_ascii_case(requested))
        {
            return Ok(monitor.clone());
        }
    }
    monitors
        .iter()
        .find(|monitor| monitor.primary)
        .or_else(|| monitors.first())
        .cloned()
        .ok_or_else(|| "no desktop monitor is available".into())
}

pub(crate) fn init_thread_dpi_awareness() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub(crate) fn query_cursor(monitor: &MonitorInfo) -> VideoCursor {
    let mut info = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    let mut point = POINT::default();
    let showing = unsafe {
        GetCursorInfo(&mut info).is_ok()
            && (info.flags.0 & CURSOR_SHOWING.0) != 0
            && (info.flags.0 & CURSOR_SUPPRESSED.0) == 0
    };
    let has_pos = unsafe { GetCursorPos(&mut point).is_ok() };
    let width = monitor.width().max(1) as f32;
    let height = monitor.height().max(1) as f32;
    let inside = point.x >= monitor.rect.left
        && point.y >= monitor.rect.top
        && point.x < monitor.rect.right
        && point.y < monitor.rect.bottom;
    VideoCursor {
        x: ((point.x - monitor.rect.left) as f32 / width).clamp(0.0, 1.0),
        y: ((point.y - monitor.rect.top) as f32 / height).clamp(0.0, 1.0),
        visible: showing && has_pos && inside,
    }
}

/// One visible cursor sample for compositing into a captured frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorSample {
    x: i32,
    y: i32,
    hcursor: *mut core::ffi::c_void,
}

impl CursorSample {
    fn key(self) -> (i32, i32, usize) {
        (self.x, self.y, self.hcursor as usize)
    }
}

/// Reads the current cursor handle and screen position, or `None` when the
/// pointer is hidden or suppressed (touch input, full-screen apps, ...).
fn sample_cursor_visible() -> Option<CursorSample> {
    let mut info = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetCursorInfo(&mut info).is_err() {
            return None;
        }
        let flags = info.flags.0;
        if flags & CURSOR_SHOWING.0 == 0 || flags & CURSOR_SUPPRESSED.0 != 0 {
            return None;
        }
        if info.hCursor.0.is_null() {
            return None;
        }
        Some(CursorSample {
            x: info.ptScreenPos.x,
            y: info.ptScreenPos.y,
            hcursor: info.hCursor.0,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct CursorMetrics {
    hotspot_x: i32,
    hotspot_y: i32,
    width: i32,
    height: i32,
}

unsafe fn query_cursor_metrics(hcursor: *mut core::ffi::c_void) -> CursorMetrics {
    let mut info = ICONINFO::default();
    if GetIconInfo(HICON(hcursor), &mut info).is_err() {
        return CursorMetrics::default();
    }
    let mut bitmap = BITMAP::default();
    let mut width = 0i32;
    let mut height = 0i32;
    if !info.hbmColor.0.is_null() {
        if GetObjectW(
            info.hbmColor.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast()),
        ) > 0
        {
            width = bitmap.bmWidth.max(0);
            height = bitmap.bmHeight.abs();
        }
    } else if !info.hbmMask.0.is_null()
        && GetObjectW(
            info.hbmMask.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast()),
        ) > 0
    {
        width = bitmap.bmWidth.max(0);
        // Monochrome cursors store XOR and AND masks stacked vertically.
        height = (bitmap.bmHeight.abs() / 2).max(0);
    }
    if !info.hbmColor.0.is_null() {
        let _ = DeleteObject(info.hbmColor.into());
    }
    if !info.hbmMask.0.is_null() {
        let _ = DeleteObject(info.hbmMask.into());
    }
    let (hotspot_x, hotspot_y) = if info.fIcon.as_bool() && width > 0 && height > 0 {
        (width / 2, height / 2)
    } else {
        (info.xHotspot as i32, info.yHotspot as i32)
    };
    CursorMetrics {
        hotspot_x,
        hotspot_y,
        width,
        height,
    }
}

/// Draws the cursor into a captured frame via a small cached DIB patch.
///
/// DXGI desktop textures and GDI `BitBlt` do not include the hardware cursor;
/// `DrawIconEx` on a 32-bit DIB performs the OS alpha/mask blending for us.
struct CursorPatch {
    mem_dc: Option<HDC>,
    bitmap: Option<HBITMAP>,
    old: Option<HGDIOBJ>,
    bits: *mut core::ffi::c_void,
    cached_handle: usize,
    cached_metrics: CursorMetrics,
}

impl CursorPatch {
    fn new() -> Self {
        Self {
            mem_dc: None,
            bitmap: None,
            old: None,
            bits: std::ptr::null_mut(),
            cached_handle: 0,
            cached_metrics: CursorMetrics::default(),
        }
    }

    unsafe fn metrics(&mut self, hcursor: *mut core::ffi::c_void) -> CursorMetrics {
        let handle = hcursor as usize;
        if handle != 0 && handle == self.cached_handle {
            return self.cached_metrics;
        }
        let metrics = query_cursor_metrics(hcursor);
        if metrics.width > 0 && metrics.height > 0 {
            self.cached_handle = handle;
            self.cached_metrics = metrics;
        }
        metrics
    }

    fn ensure_surface(&mut self) -> bool {
        if self.mem_dc.is_some() && self.bitmap.is_some() && !self.bits.is_null() {
            return true;
        }
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.0.is_null() {
                return false;
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.0.is_null() {
                let _ = ReleaseDC(None, screen_dc);
                return false;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: CURSOR_PATCH_DIM as i32,
                    biHeight: -(CURSOR_PATCH_DIM as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap =
                CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
            let _ = ReleaseDC(None, screen_dc);
            let bitmap = match bitmap {
                Ok(bitmap) if !bits.is_null() => bitmap,
                Ok(_) => {
                    let _ = DeleteDC(mem_dc);
                    return false;
                }
                Err(_) => {
                    let _ = DeleteDC(mem_dc);
                    return false;
                }
            };
            let old = SelectObject(mem_dc, bitmap.into());
            self.mem_dc = Some(mem_dc);
            self.bitmap = Some(bitmap);
            self.old = Some(old);
            self.bits = bits;
            true
        }
    }

    unsafe fn composite(
        &mut self,
        monitor: &MonitorInfo,
        cursor: CursorSample,
        frame: &mut RawFrame,
        rotation_quarter_turns: u8,
        pre_rotation_frame: (u32, u32),
    ) -> bool {
        let metrics = self.metrics(cursor.hcursor);
        if metrics.width <= 0 || metrics.height <= 0 {
            return false;
        }
        let Some(placement) = cursor_placement(
            cursor.x,
            cursor.y,
            (monitor.rect.left, monitor.rect.top),
            (monitor.width(), monitor.height()),
            pre_rotation_frame,
            rotation_quarter_turns,
            (metrics.hotspot_x, metrics.hotspot_y),
            (metrics.width, metrics.height),
        ) else {
            return false;
        };
        if !self.ensure_surface() {
            return false;
        }
        let (Some(dc), Some(_bitmap)) = (self.mem_dc, self.bitmap) else {
            return false;
        };
        if self.bits.is_null() {
            return false;
        }
        let patch_w = placement.patch_width as usize;
        let patch_h = placement.patch_height as usize;
        if patch_w == 0
            || patch_h == 0
            || patch_w > CURSOR_PATCH_DIM as usize
            || patch_h > CURSOR_PATCH_DIM as usize
        {
            return false;
        }
        let frame_stride = frame.stride.max(frame.width as usize * 4);
        if frame.width < 2
            || frame.height < 2
            || frame.data.len() < frame_stride * frame.height as usize
        {
            return false;
        }
        let patch_left = placement.patch_left.max(0) as usize;
        let patch_top = placement.patch_top.max(0) as usize;
        if patch_left + patch_w > frame.width as usize
            || patch_top + patch_h > frame.height as usize
        {
            return false;
        }
        let patch_stride = CURSOR_PATCH_DIM as usize * 4;
        let bits = self.bits as *mut u8;

        // Fill the patch with the desktop pixels under the cursor so
        // DrawIconEx alpha-blends the cursor over the real background.
        for row in 0..patch_h {
            let src_start = (patch_top + row) * frame_stride + patch_left * 4;
            let dst_start = row * patch_stride;
            let src = &frame.data[src_start..src_start + patch_w * 4];
            let dst = std::slice::from_raw_parts_mut(bits.add(dst_start), patch_w * 4);
            match frame.format {
                PixelFormat::Bgra | PixelFormat::Bgrx => {
                    for (source, target) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                    {
                        target[0] = source[0];
                        target[1] = source[1];
                        target[2] = source[2];
                        target[3] = 255;
                    }
                }
                PixelFormat::Rgba | PixelFormat::Rgbx => {
                    for (source, target) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                    {
                        target[0] = source[2];
                        target[1] = source[1];
                        target[2] = source[0];
                        target[3] = 255;
                    }
                }
            }
        }

        if DrawIconEx(
            dc,
            placement.draw_x,
            placement.draw_y,
            HICON(cursor.hcursor),
            placement.draw_width,
            placement.draw_height,
            0,
            None,
            DI_NORMAL,
        )
        .is_err()
        {
            return false;
        }

        // Copy the composited patch back into the packed frame.
        for row in 0..patch_h {
            let src_start = row * patch_stride;
            let dst_start = (patch_top + row) * frame_stride + patch_left * 4;
            let src = std::slice::from_raw_parts(bits.add(src_start), patch_w * 4);
            let dst = &mut frame.data[dst_start..dst_start + patch_w * 4];
            match frame.format {
                PixelFormat::Bgra | PixelFormat::Bgrx => {
                    for (source, target) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                    {
                        target[0] = source[0];
                        target[1] = source[1];
                        target[2] = source[2];
                        target[3] = 255;
                    }
                }
                PixelFormat::Rgba | PixelFormat::Rgbx => {
                    for (source, target) in src
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(dst.as_chunks_mut::<4>().0.iter_mut())
                    {
                        target[0] = source[2];
                        target[1] = source[1];
                        target[2] = source[0];
                        target[3] = 255;
                    }
                }
            }
        }
        true
    }
}

impl Drop for CursorPatch {
    fn drop(&mut self) {
        unsafe {
            if let (Some(dc), Some(old)) = (self.mem_dc.take(), self.old.take()) {
                let _ = SelectObject(dc, old);
            }
            if let Some(bitmap) = self.bitmap.take() {
                let _ = DeleteObject(bitmap.into());
            }
            if let Some(dc) = self.mem_dc.take() {
                let _ = DeleteDC(dc);
            }
        }
        self.bits = std::ptr::null_mut();
    }
}

fn wide_z(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// True when Windows is likely drawing the cursor through DWM (mouse trails
/// or accessibility cursor settings) instead of the hardware pointer plane.
/// Cached briefly so the capture loop does not query the registry per frame.
fn software_cursor_likely() -> bool {
    static ANCHOR: OnceLock<Instant> = OnceLock::new();
    static CACHE_MS: AtomicU64 = AtomicU64::new(0);
    static CACHE_VAL: AtomicBool = AtomicBool::new(false);

    let now = ANCHOR
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis()
        .min(u64::MAX as u128) as u64
        + 1;
    let previous = CACHE_MS.load(Ordering::Relaxed);
    if previous > 0 && now.saturating_sub(previous) < 3_000 {
        return CACHE_VAL.load(Ordering::Relaxed);
    }

    let mut sw = false;
    unsafe {
        let mut trails: i32 = 0;
        if SystemParametersInfoW(
            SPI_GETMOUSETRAILS,
            0,
            Some((&mut trails as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && trails > 1
        {
            sw = true;
        }
        if !sw {
            let subkey = wide_z(r"Software\Microsoft\Accessibility");
            let mut key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                None,
                KEY_QUERY_VALUE,
                &mut key,
            )
            .0 == 0
            {
                let read = |name: &str| -> Option<u32> {
                    let wide = wide_z(name);
                    let mut kind = REG_VALUE_TYPE::default();
                    let mut value = [0u8; 4];
                    let mut length = value.len() as u32;
                    let status = RegQueryValueExW(
                        key,
                        PCWSTR(wide.as_ptr()),
                        None,
                        Some(&mut kind),
                        Some(value.as_mut_ptr()),
                        Some(&mut length),
                    );
                    if status.0 == 0 && kind == REG_DWORD && length == 4 {
                        Some(u32::from_ne_bytes(value))
                    } else {
                        None
                    }
                };
                if read("CursorIndicator").is_some_and(|value| value > 0)
                    || read("CursorSize").is_some_and(|value| value > 1)
                    || read("CursorType").is_some_and(|value| value > 1)
                {
                    sw = true;
                }
                let _ = RegCloseKey(key);
            }
        }
    }
    CACHE_VAL.store(sw, Ordering::Relaxed);
    CACHE_MS.store(now, Ordering::Relaxed);
    sw
}

fn rotation_quarter_turns(rotation: DXGI_MODE_ROTATION) -> u8 {
    if rotation == DXGI_MODE_ROTATION_ROTATE90 {
        1
    } else if rotation == DXGI_MODE_ROTATION_ROTATE180 {
        2
    } else if rotation == DXGI_MODE_ROTATION_ROTATE270 {
        3
    } else {
        0
    }
}

pub(crate) enum CaptureOutcome {
    Frame(RawFrame),
    NoChange,
    Lost,
}

pub(crate) enum DesktopCapture {
    Dxgi(DxgiCapture),
    Gdi(GdiCapture),
}

impl DesktopCapture {
    pub(crate) fn new(monitor: &MonitorInfo) -> Result<Self, String> {
        match DxgiCapture::new(monitor) {
            Ok(capture) => Ok(Self::Dxgi(capture)),
            Err(dxgi_error) => {
                tracing::warn!(%dxgi_error, "DXGI Desktop Duplication unavailable; using GDI capture");
                GdiCapture::new(monitor).map(Self::Gdi)
            }
        }
    }

    pub(crate) fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, String> {
        match self {
            Self::Dxgi(capture) => capture.capture(timeout_ms),
            Self::Gdi(capture) => capture.capture(),
        }
    }
}

pub(crate) struct DxgiCapture {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: IDXGIOutputDuplication,
    staging: Option<ID3D11Texture2D>,
    staging_key: Option<(u32, u32, DXGI_FORMAT)>,
    rotation: DXGI_MODE_ROTATION,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    monitor: MonitorInfo,
    cursor_patch: CursorPatch,
    cursor_bake: CursorBakeState,
    staging_seeded: bool,
    raw_size: (u32, u32),
    overlay_enabled: bool,
    last_cursor_key: Option<(i32, i32, usize)>,
}

fn dxgi_rgb_format(format: DXGI_FORMAT) -> Option<PixelFormat> {
    if format == DXGI_FORMAT_B8G8R8A8_UNORM || format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB {
        Some(PixelFormat::Bgra)
    } else if format == DXGI_FORMAT_R8G8B8A8_UNORM || format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB {
        Some(PixelFormat::Rgba)
    } else {
        None
    }
}

impl DxgiCapture {
    fn new(monitor: &MonitorInfo) -> Result<Self, String> {
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()
                .map_err(|error| format!("CreateDXGIFactory1 failed: {error}"))?;
            let mut matched = None;
            let mut adapter_index = 0u32;
            'adapters: while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
                adapter_index += 1;
                let mut output_index = 0u32;
                while let Ok(output) = adapter.EnumOutputs(output_index) {
                    output_index += 1;
                    let Ok(desc) = output.GetDesc() else {
                        continue;
                    };
                    if !desc.AttachedToDesktop.as_bool() {
                        continue;
                    }
                    let end = desc
                        .DeviceName
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.DeviceName.len());
                    let name = String::from_utf16_lossy(&desc.DeviceName[..end]);
                    let same_name = !monitor.device_name.is_empty()
                        && name.eq_ignore_ascii_case(&monitor.device_name);
                    let same_rect = desc.DesktopCoordinates.left == monitor.rect.left
                        && desc.DesktopCoordinates.top == monitor.rect.top;
                    if same_name || same_rect {
                        matched = Some((adapter, output));
                        break 'adapters;
                    }
                }
            }
            let (adapter, output) =
                matched.ok_or_else(|| "no DXGI output matches the selected monitor".to_owned())?;
            let adapter_base: IDXGIAdapter = adapter
                .cast()
                .map_err(|error| format!("adapter cast failed: {error}"))?;
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|error| format!("output cast failed: {error}"))?;
            let output_desc = output
                .GetDesc()
                .map_err(|error| format!("output GetDesc failed: {error}"))?;

            let mut device_opt: Option<ID3D11Device> = None;
            let mut context_opt: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                Some(&adapter_base),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut device_opt),
                None,
                Some(&mut context_opt),
            )
            .map_err(|error| format!("D3D11CreateDevice(adapter) failed: {error}"))?;
            let device = device_opt.ok_or_else(|| "D3D11 device missing".to_owned())?;
            let context = context_opt.ok_or_else(|| "D3D11 context missing".to_owned())?;
            let duplication = output1
                .DuplicateOutput(&device)
                .map_err(|error| format!("DuplicateOutput failed: {error}"))?;
            let dupl_desc = duplication.GetDesc();
            let format = dupl_desc.ModeDesc.Format;
            let width = dupl_desc.ModeDesc.Width.max(2) & !1;
            let height = dupl_desc.ModeDesc.Height.max(2) & !1;
            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                staging_key: None,
                rotation: output_desc.Rotation,
                width,
                height,
                format,
                monitor: monitor.clone(),
                cursor_patch: CursorPatch::new(),
                cursor_bake: CursorBakeState::default(),
                staging_seeded: false,
                raw_size: (width, height),
                overlay_enabled: true,
                last_cursor_key: None,
            })
        }
    }

    fn ensure_staging(&mut self, texture: &ID3D11Texture2D) -> Result<(), String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        let key = (desc.Width, desc.Height, desc.Format);
        if self.staging_key != Some(key) {
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging: Option<ID3D11Texture2D> = None;
            unsafe {
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                    .map_err(|error| format!("staging texture creation failed: {error}"))?;
            }
            self.staging = staging;
            self.staging_key = Some(key);
            self.staging_seeded = false;
        }
        if dxgi_rgb_format(desc.Format).is_none()
            && desc.Format != DXGI_FORMAT_R10G10B10A2_UNORM
            && desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT
        {
            return Err(format!(
                "unsupported DXGI desktop format {:#x}",
                desc.Format.0
            ));
        }
        Ok(())
    }

    fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, String> {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let acquire = unsafe {
            self.duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource)
        };
        let resource = match acquire {
            Ok(()) => resource.ok_or_else(|| "AcquireNextFrame returned no resource".to_owned())?,
            Err(error) => {
                let code = error.code();
                if code == DXGI_ERROR_WAIT_TIMEOUT {
                    return self.capture_cursor_only();
                }
                if code == DXGI_ERROR_ACCESS_LOST
                    || code == DXGI_ERROR_DEVICE_REMOVED
                    || code == DXGI_ERROR_DEVICE_RESET
                    || code == DXGI_ERROR_SESSION_DISCONNECTED
                {
                    return Ok(CaptureOutcome::Lost);
                }
                return Err(format!("AcquireNextFrame failed: {error}"));
            }
        };
        let no_desktop_present =
            frame_info.LastPresentTime == 0 && frame_info.AccumulatedFrames == 0;
        let result = if no_desktop_present && self.staging_seeded {
            // Pointer-only update: the staging texture still holds the last
            // desktop image, so skip the GPU copy and just composite.
            self.collect_staging_frame()
        } else {
            self.copy_frame(&resource)
        };
        unsafe {
            let _ = self.duplication.ReleaseFrame();
        }
        let mut raw = result?;
        let sample = sample_cursor_visible();
        let sw_cursor_likely = software_cursor_likely();
        let baked = self.cursor_bake.cursor_baked_in_texture(
            frame_info.LastMouseUpdateTime,
            frame_info.PointerPosition.Visible.as_bool(),
            sample.is_some(),
            sw_cursor_likely,
            !no_desktop_present,
        );
        self.overlay_enabled = !baked;
        if self.overlay_enabled {
            if let Some(sample) = sample {
                let pre = self.raw_size;
                let turns = rotation_quarter_turns(self.rotation);
                let _ = unsafe {
                    self.cursor_patch
                        .composite(&self.monitor, sample, &mut raw, turns, pre)
                };
                self.last_cursor_key = Some(sample.key());
            } else {
                self.last_cursor_key = None;
            }
        } else {
            self.last_cursor_key = None;
        }
        Ok(CaptureOutcome::Frame(raw))
    }

    /// Re-emits the cached desktop frame when only the cursor moved (or its
    /// shape / visibility changed) and DXGI timed out instead of presenting.
    fn capture_cursor_only(&mut self) -> Result<CaptureOutcome, String> {
        if !self.staging_seeded || !self.overlay_enabled {
            return Ok(CaptureOutcome::NoChange);
        }
        let sample = sample_cursor_visible();
        let key = sample.map(CursorSample::key);
        if key == self.last_cursor_key {
            return Ok(CaptureOutcome::NoChange);
        }
        let mut raw = self.collect_staging_frame()?;
        if let Some(sample) = sample {
            let pre = self.raw_size;
            let turns = rotation_quarter_turns(self.rotation);
            let _ = unsafe {
                self.cursor_patch
                    .composite(&self.monitor, sample, &mut raw, turns, pre)
            };
            self.last_cursor_key = Some(sample.key());
        } else {
            self.last_cursor_key = None;
        }
        Ok(CaptureOutcome::Frame(raw))
    }

    fn copy_frame(&mut self, resource: &IDXGIResource) -> Result<RawFrame, String> {
        let texture: ID3D11Texture2D = resource
            .cast()
            .map_err(|error| format!("desktop resource is not a texture: {error}"))?;
        self.ensure_staging(&texture)?;
        let Some(staging) = self.staging.as_ref() else {
            return Err("staging texture missing".into());
        };
        unsafe {
            self.context.CopyResource(staging, &texture);
        }
        self.staging_seeded = true;
        self.collect_staging_frame()
    }

    fn collect_staging_frame(&mut self) -> Result<RawFrame, String> {
        let (width, height, format) = self
            .staging_key
            .ok_or_else(|| "staging texture missing".to_owned())?;
        let Some(staging) = self.staging.as_ref() else {
            return Err("staging texture missing".into());
        };
        unsafe {
            let mut mapped =
                windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|error| format!("staging Map failed: {error}"))?;
            let copy_result = (|| -> Result<RawFrame, String> {
                if mapped.pData.is_null() {
                    return Err("staging map returned a null pointer".into());
                }
                let frame = collect_packed(
                    mapped.pData as *const u8,
                    mapped.RowPitch as usize,
                    width,
                    height,
                    format,
                )?;
                if self.rotation == DXGI_MODE_ROTATION_ROTATE90
                    || self.rotation == DXGI_MODE_ROTATION_ROTATE180
                    || self.rotation == DXGI_MODE_ROTATION_ROTATE270
                {
                    Ok(rotate_frame(frame, self.rotation))
                } else {
                    Ok(frame)
                }
            })();
            self.context.Unmap(staging, 0);
            let raw = match copy_result? {
                raw if raw.width >= 2 && raw.height >= 2 => raw,
                _ => return Err("captured frame is too small".into()),
            };
            self.raw_size = (width, height);
            self.width = raw.width;
            self.height = raw.height;
            self.format = format;
            Ok(raw)
        }
    }
}

/// Read a mapped desktop texture into a packed frame, converting HDR formats
/// to sRGB 8-bit. `pixels` points at the first pixel of the top row.
fn collect_packed(
    pixels: *const u8,
    source_stride: usize,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<RawFrame, String> {
    let w = width as usize;
    let h = height as usize;
    let bytes = source_stride.saturating_mul(h);
    let src = unsafe { std::slice::from_raw_parts(pixels, bytes) };
    let out_stride = w * 4;
    let mut data = vec![0u8; out_stride * h];
    if let Some(pixel_format) = dxgi_rgb_format(format) {
        for y in 0..h {
            let src_start = y * source_stride;
            let dst_start = y * out_stride;
            data[dst_start..dst_start + out_stride]
                .copy_from_slice(&src[src_start..src_start + out_stride]);
        }
        return Ok(RawFrame {
            width,
            height,
            format: pixel_format,
            stride: out_stride,
            data,
        });
    }
    if format == DXGI_FORMAT_R10G10B10A2_UNORM {
        for y in 0..h {
            let row = &src[y * source_stride..(y + 1) * source_stride];
            for x in 0..w {
                let value = u32::from_le_bytes([
                    row[x * 4],
                    row[x * 4 + 1],
                    row[x * 4 + 2],
                    row[x * 4 + 3],
                ]);
                let r = pq_to_srgb(((value & 0x3ff) as f32) / 1023.0);
                let g = pq_to_srgb((((value >> 10) & 0x3ff) as f32) / 1023.0);
                let b = pq_to_srgb((((value >> 20) & 0x3ff) as f32) / 1023.0);
                let dst = y * out_stride + x * 4;
                data[dst] = r;
                data[dst + 1] = g;
                data[dst + 2] = b;
                data[dst + 3] = 255;
            }
        }
        return Ok(RawFrame {
            width,
            height,
            format: PixelFormat::Rgba,
            stride: out_stride,
            data,
        });
    }
    if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        for y in 0..h {
            let row = &src[y * source_stride..(y + 1) * source_stride];
            for x in 0..w {
                let base = x * 8;
                let r = linear_to_srgb(f16_to_f32(u16::from_le_bytes([row[base], row[base + 1]])));
                let g = linear_to_srgb(f16_to_f32(u16::from_le_bytes([
                    row[base + 2],
                    row[base + 3],
                ])));
                let b = linear_to_srgb(f16_to_f32(u16::from_le_bytes([
                    row[base + 4],
                    row[base + 5],
                ])));
                let dst = y * out_stride + x * 4;
                data[dst] = r;
                data[dst + 1] = g;
                data[dst + 2] = b;
                data[dst + 3] = 255;
            }
        }
        return Ok(RawFrame {
            width,
            height,
            format: PixelFormat::Rgba,
            stride: out_stride,
            data,
        });
    }
    Err(format!("unsupported DXGI format {:#x}", format.0))
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 1) as u32;
    let exp = ((bits >> 10) & 0x1f) as u32;
    let mantissa = (bits & 0x3ff) as u32;
    let value = if exp == 0 {
        if mantissa == 0 {
            0.0
        } else {
            (mantissa as f32) * 2.0f32.powi(-24)
        }
    } else if exp == 31 {
        if mantissa == 0 {
            f32::INFINITY
        } else {
            f32::NAN
        }
    } else {
        (1.0 + mantissa as f32 / 1024.0) * 2.0f32.powi(exp as i32 - 15)
    };
    if sign != 0 {
        -value
    } else {
        value
    }
}

fn linear_to_srgb(linear: f32) -> u8 {
    if !linear.is_finite() {
        return 0;
    }
    let value = linear.clamp(0.0, 1.0);
    let srgb = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Decode one normalised PQ code value and map 10,000 nits onto SDR white
/// (203 nits) before sRGB encoding.
fn pq_to_srgb(code: f32) -> u8 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 32.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 128.0;
    const C3: f32 = 2392.0 / 128.0;
    let x = code.clamp(0.0, 1.0).powf(1.0 / M2);
    let numerator = (x - C1).max(0.0);
    let denominator = C2 - C3 * x;
    if denominator <= 0.0 {
        return 0;
    }
    let linear = (numerator / denominator).powf(1.0 / M1);
    linear_to_srgb(linear * (10_000.0 / 203.0))
}

fn rotate_frame(frame: RawFrame, rotation: DXGI_MODE_ROTATION) -> RawFrame {
    let w = frame.width as usize;
    let h = frame.height as usize;
    let src = &frame.data;
    let (dst_w, dst_h) = match rotation {
        DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => (h, w),
        _ => (w, h),
    };
    let mut data = vec![0u8; dst_w * dst_h * 4];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match rotation {
                DXGI_MODE_ROTATION_ROTATE90 => (h - 1 - y, x),
                DXGI_MODE_ROTATION_ROTATE180 => (w - 1 - x, h - 1 - y),
                DXGI_MODE_ROTATION_ROTATE270 => (y, w - 1 - x),
                _ => (x, y),
            };
            let src_off = (y * w + x) * 4;
            let dst_off = (dy * dst_w + dx) * 4;
            data[dst_off..dst_off + 4].copy_from_slice(&src[src_off..src_off + 4]);
        }
    }
    RawFrame {
        width: dst_w as u32,
        height: dst_h as u32,
        format: frame.format,
        stride: dst_w * 4,
        data,
    }
}

pub(crate) struct GdiCapture {
    monitor: MonitorInfo,
    cursor_patch: CursorPatch,
}

impl GdiCapture {
    fn new(monitor: &MonitorInfo) -> Result<Self, String> {
        if monitor.width() < 2 || monitor.height() < 2 {
            return Err("selected monitor has no usable area".into());
        }
        Ok(Self {
            monitor: monitor.clone(),
            cursor_patch: CursorPatch::new(),
        })
    }

    fn capture(&mut self) -> Result<CaptureOutcome, String> {
        let width = self.monitor.width();
        let height = self.monitor.height();
        if width < 2 || height < 2 {
            return Err("selected monitor has no usable area".into());
        }
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.0.is_null() {
                return Err("GetDC failed".into());
            }
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.0.is_null() {
                let _ = ReleaseDC(None, screen_dc);
                return Err("CreateCompatibleDC failed".into());
            }
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                Some(screen_dc),
                &mut info as *mut BITMAPINFO,
                DIB_RGB_COLORS,
                &mut bits,
                None,
                0,
            );
            let bitmap = match bitmap {
                Ok(bitmap) if !bits.is_null() => bitmap,
                Ok(_) => {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                    return Err("CreateDIBSection returned null bits".into());
                }
                Err(error) => {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                    return Err(format!("CreateDIBSection failed: {error}"));
                }
            };
            let old = SelectObject(mem_dc, bitmap.into());
            let blt = BitBlt(
                mem_dc,
                0,
                0,
                width as i32,
                height as i32,
                Some(screen_dc),
                self.monitor.rect.left,
                self.monitor.rect.top,
                SRCCOPY | CAPTUREBLT,
            );
            SelectObject(mem_dc, old);
            let result = match blt {
                Ok(()) => {
                    let len = width as usize * height as usize * 4;
                    let data = std::slice::from_raw_parts(bits as *const u8, len).to_vec();
                    let mut frame = RawFrame {
                        width,
                        height,
                        format: PixelFormat::Bgra,
                        stride: width as usize * 4,
                        data,
                    };
                    if let Some(sample) = sample_cursor_visible() {
                        let pre = (frame.width, frame.height);
                        self.cursor_patch
                            .composite(&self.monitor, sample, &mut frame, 0, pre);
                    }
                    Ok(CaptureOutcome::Frame(frame))
                }
                Err(error) => Err(format!("BitBlt failed: {error}")),
            };
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_swaps_axes_for_quarter_turns() {
        let frame = RawFrame {
            width: 2,
            height: 3,
            format: PixelFormat::Bgra,
            stride: 8,
            data: (0..24u8).collect(),
        };
        let rotated = rotate_frame(frame.clone(), DXGI_MODE_ROTATION_ROTATE90);
        assert_eq!((rotated.width, rotated.height), (3, 2));
        assert_eq!(rotated.data.len(), 24);
        let rotated = rotate_frame(frame, DXGI_MODE_ROTATION_ROTATE180);
        assert_eq!((rotated.width, rotated.height), (2, 3));
    }

    #[test]
    fn pq_and_sc_rgb_helpers_produce_sdr_range() {
        assert_eq!(pq_to_srgb(0.0), 0);
        assert!(pq_to_srgb(0.58) > 40);
        assert_eq!(linear_to_srgb(0.0), 0);
        assert_eq!(linear_to_srgb(1.0), 255);
        assert!((f16_to_f32(0x3c00) - 1.0).abs() < 1e-3);
    }
}
