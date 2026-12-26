//! Toplevel window control that GPUI's public API does not expose: hide
//! (unmap), show + raise + focus (map + `_NET_ACTIVE_WINDOW`), and minimize
//! state queries — the tray-hide behaviour of the console window depends on
//! it.
//!
//! X11 (the primary backend, including XWayland) gets full support. Bare
//! Wayland toplevels are compositor policy; there we degrade and say so —
//! the console keeps close-to-exit behaviour instead.

#[cfg(target_os = "linux")]
use anyhow::{anyhow, Result};

/// Whether an X11 window id still exists on the server. GPUI can keep its
/// internal handle after the X window was force-destroyed, so liveness checks
/// must ask the X server rather than trust the handle alone.
#[cfg(target_os = "linux")]
pub fn x11_window_exists(window_id: u32) -> bool {
    use x11rb::protocol::xproto::ConnectionExt as _;
    let Ok((conn, _screen)) = x11rb::connect(None) else {
        // Without an X connection there is nothing to verify; assume the
        // window is still there so a transient X failure does not recreate it.
        return true;
    };
    let exists = match conn.get_window_attributes(window_id) {
        Ok(cookie) => cookie.reply().is_ok(),
        Err(_) => true,
    };
    exists
}

/// Whether the X server currently gives the keyboard to one of `window_ids`.
/// Reads `_NET_ACTIVE_WINDOW` (the EWMH truth the WM maintains) instead of
/// toolkit-local caches, which go stale when a window is unmapped or its
/// focus events are missed. `None` means X11 could not be asked (no display,
/// connection failure): callers keep their previous answer instead of
/// flipping the guard on a transient error.
#[cfg(target_os = "linux")]
pub fn x11_active_is_one_of(window_ids: &[u32]) -> Option<bool> {
    use std::sync::Mutex;
    use std::sync::OnceLock;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::rust_connection::RustConnection;

    // One connection for the process: the focus watchdog calls this several
    // times a second, and reconnecting + interning the atom each time costs
    // multiple synchronous round trips. Rebuild lazily if the display goes
    // away (e.g. X server restart).
    struct Cached {
        conn: RustConnection,
        screen: usize,
        active_atom: u32,
    }
    static CACHE: OnceLock<Mutex<Option<Cached>>> = OnceLock::new();
    let slot = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().ok()?;

    let rebuild = || -> Option<Cached> {
        let (conn, screen) = x11rb::connect(None).ok()?;
        let atom = conn
            .intern_atom(false, b"_NET_ACTIVE_WINDOW")
            .ok()?
            .reply()
            .ok()?
            .atom;
        Some(Cached {
            conn,
            screen,
            active_atom: atom,
        })
    };
    let need_rebuild = guard.is_none();
    if need_rebuild {
        *guard = rebuild();
    }
    let cached = guard.as_ref()?;
    let root = cached.conn.setup().roots.get(cached.screen)?.root;
    let reply = cached
        .conn
        .get_property(
            false,
            root,
            cached.active_atom,
            x11rb::protocol::xproto::AtomEnum::WINDOW,
            0,
            1,
        )
        .ok()?
        .reply();
    let reply = match reply {
        Ok(reply) => reply,
        Err(_) => {
            // Stale connection (X server restart): drop and rebuild once.
            *guard = rebuild();
            let cached = guard.as_ref()?;
            let root = cached.conn.setup().roots.get(cached.screen)?.root;
            cached
                .conn
                .get_property(
                    false,
                    root,
                    cached.active_atom,
                    x11rb::protocol::xproto::AtomEnum::WINDOW,
                    0,
                    1,
                )
                .ok()?
                .reply()
                .ok()?
        }
    };
    let active = reply.value32()?.next()?;
    // A zero active window (no focus) never belongs to us.
    if active == 0 {
        return Some(false);
    }
    Some(window_ids.contains(&active))
}

/// Whether the GPUI handle still points at a live window. On X11 this also
/// verifies the raw window id, which is what makes a destroyed console window
/// detectable before `show_and_focus` silently fails.
pub fn window_alive(handle: gpui::AnyWindowHandle, cx: &mut gpui::App) -> bool {
    let mut raw = None;
    let handle_ok = handle
        .update(cx, |_, window, _| {
            raw = raw_window_id(window);
        })
        .is_ok();
    if !handle_ok {
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Some(id) = raw {
        return x11_window_exists(id);
    }
    let _ = raw;
    true
}

/// Whether the platform lets an application place its own toplevels. Bare
/// Wayland does not: the compositor owns window positions, so a rectangle
/// sampled there describes a position the window never had and must not be
/// persisted over one saved under X11.
pub fn can_place_windows() -> bool {
    #[cfg(target_os = "windows")]
    {
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        current_backend() != crate::platform::Backend::Wayland
    }
}

/// A logical console rectangle clamped so it stays reachable on the display
/// it is about to open on. `display` is `(x, y, width, height)` in logical
/// pixels (GPUI's display bounds). A saved rectangle from an unplugged monitor
/// is pulled back inside the current screen; one smaller than the console
/// minimum is grown, unless the screen itself is smaller.
pub fn clamp_console_rect(
    saved: palmpad_server::WindowRect,
    display: (f32, f32, f32, f32),
    min: (f32, f32),
) -> palmpad_server::WindowRect {
    let (display_x, display_y, display_w, display_h) = display;
    let width = saved.width.max(min.0).min(display_w.max(0.));
    let height = saved.height.max(min.1).min(display_h.max(0.));
    let max_x = display_x + (display_w - width).max(0.);
    let max_y = display_y + (display_h - height).max(0.);
    palmpad_server::WindowRect {
        x: saved.x.clamp(display_x, max_x),
        y: saved.y.clamp(display_y, max_y),
        width,
        height,
    }
}

/// Give the X11 toplevel the console's logical minimum size. GPUI's X11
/// backend writes `window_min_size` straight into `WM_NORMAL_HINTS`, which the
/// window manager treats as physical pixels; on a 2x display that would halve
/// the usable minimum. Called once after the window exists, when the scale
/// factor is known. Other backends already use logical units.
#[cfg(target_os = "linux")]
pub fn apply_min_size(window: &gpui::Window, logical_width: f32, logical_height: f32) {
    if current_backend() == crate::platform::Backend::Wayland {
        return;
    }
    let Some(raw) = raw_window_id(window) else {
        return;
    };
    let scale = window.scale_factor().max(1.);
    let min_width = (logical_width * scale).round() as i32;
    let min_height = (logical_height * scale).round() as i32;
    let result = (|| -> Result<()> {
        use x11rb::connection::Connection as _;
        let (conn, _screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
        let existing = x11rb::properties::WmSizeHints::get_normal_hints(&conn, raw)
            .map_err(|e| anyhow!("{e}"))?
            .reply()
            .map_err(|e| anyhow!("{e}"))?
            .unwrap_or_default();
        let mut hints = existing;
        hints.min_size = Some((min_width, min_height));
        hints
            .set_normal_hints(&conn, raw)
            .map_err(|e| anyhow!("{e}"))?
            .check()
            .map_err(|e| anyhow!("{e}"))?;
        conn.flush().map_err(|e| anyhow!("{e}"))?;
        Ok(())
    })();
    if let Err(error) = result {
        tracing::debug!(%error, "cannot update the console minimum size");
    }
}

/// Move and resize a hidden or visible X11 toplevel. Bounds are logical, so
/// they are multiplied by the window's scale factor before hitting X11.
#[cfg(target_os = "linux")]
pub fn apply_console_rect(
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::App,
    rect: palmpad_server::WindowRect,
) {
    if current_backend() == crate::platform::Backend::Wayland {
        return;
    }
    let _ = handle.update(cx, |_, window, _| {
        let Some(id) = raw_window_id(window) else {
            return;
        };
        let scale = window.scale_factor().max(0.01);
        let x = (rect.x * scale).round() as i32;
        let y = (rect.y * scale).round() as i32;
        let width = (rect.width * scale).round().max(1.) as u32;
        let height = (rect.height * scale).round().max(1.) as u32;
        let result = (|| -> Result<()> {
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::ConnectionExt as _;
            let (conn, _screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
            conn.configure_window(
                id,
                &x11rb::protocol::xproto::ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(width)
                    .height(height),
            )
            .map_err(|e| anyhow!("{e}"))?
            .check()
            .map_err(|e| anyhow!("{e}"))?;
            conn.flush().map_err(|e| anyhow!("{e}"))?;
            Ok(())
        })();
        if let Err(error) = result {
            tracing::warn!(%error, "cannot restore the console window geometry");
        }
    });
}

pub fn current_backend() -> crate::platform::Backend {
    crate::platform::selected_backend()
}

/// Hide (unmap) a toplevel. On XWayland the window keeps its state; the
/// process keeps running (tray-resident shell).
#[cfg(target_os = "linux")]
pub fn hide_window(raw_window_id: u32) -> Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    let (conn, _screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
    tracing::debug!(window = raw_window_id, "unmapping X11 window");
    conn.unmap_window(raw_window_id)
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
    conn.flush().map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// Map the window again and ask the WM to raise + focus it, mirroring the
/// old shell's `show -> unminimize -> activate` sequence.
#[cfg(target_os = "linux")]
pub fn show_window(raw_window_id: u32) -> Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    let (conn, screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
    let root = conn.setup().roots[screen].root;
    conn.map_window(raw_window_id)
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
    // _NET_ACTIVE_WINDOW client message: data.l[0]=1 (toolkit), [2]=0 (no source indication)
    let net_active = atom(&conn, "_NET_ACTIVE_WINDOW")?;
    let data = x11rb::protocol::xproto::ClientMessageData::from([1, 0, 0, 0, 0]);
    let ev = x11rb::protocol::xproto::ClientMessageEvent::new(32, raw_window_id, net_active, data);
    conn.send_event(
        false,
        root,
        x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_NOTIFY
            | x11rb::protocol::xproto::EventMask::SUBSTRUCTURE_REDIRECT,
        ev,
    )
    .map_err(|e| anyhow!("{e}"))?
    .check()
    .map_err(|e| anyhow!("{e}"))?;
    conn.flush().map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn atom(conn: &x11rb::rust_connection::RustConnection, name: &str) -> Result<u32> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    Ok(conn
        .intern_atom(false, name.as_bytes())
        .map_err(|e| anyhow!("{e}"))?
        .reply()
        .map_err(|e| anyhow!("{e}"))?
        .atom)
}

/// The X11 window id behind a GPUI window, if the platform exposes one. On
/// non-X11 platforms (Windows) no GPUI window is an X11 toplevel, so callers
/// treat `None` as "no platform window control" — which is the honest answer.
#[cfg(target_os = "linux")]
pub fn raw_window_id(window: &gpui::Window) -> Option<u32> {
    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Xcb(xcb) => Some(xcb.window.get()),
        raw_window_handle::RawWindowHandle::Xlib(xlib) => Some(xlib.window as u32),
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn raw_window_id(_window: &gpui::Window) -> Option<u32> {
    None
}

/// The Win32 HWND behind a GPUI window (Windows only).
#[cfg(target_os = "windows")]
pub fn raw_hwnd(window: &gpui::Window) -> Option<isize> {
    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

/// Give a custom-titlebar window resize grips along all four edges.
///
/// With `hide_title_bar` GPUI only hit-tests the top edge itself; the other
/// edges fall to `DefWindowProcW`, whose resize frame sits in the invisible
/// border outside the client area. A DirectComposition window has no
/// redirection surface there, so Windows 10 never routes those points to the
/// window. Returning resize hit codes for points just inside the client edges
/// makes every side and corner draggable.
#[cfg(target_os = "windows")]
pub fn install_resize_borders(window: &gpui::Window) {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GetClientRect, IsZoomed, SetWindowLongPtrW, GWLP_WNDPROC,
        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLOSE, HTLEFT, HTMAXBUTTON, HTMINBUTTON, HTRIGHT,
        HTTOP, HTTOPLEFT, HTTOPRIGHT, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME,
        WM_NCDESTROY, WM_NCHITTEST,
    };

    type Proc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

    static ORIGINALS: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();

    unsafe extern "system" fn resize_borders_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let key = hwnd as isize;
        let original = ORIGINALS
            .get()
            .and_then(|map| map.lock().ok().and_then(|map| map.get(&key).copied()));
        let call_original = |msg: u32, wparam: WPARAM, lparam: LPARAM| -> LRESULT {
            match original {
                Some(original) => {
                    let original: Proc = std::mem::transmute(original);
                    CallWindowProcW(Some(original), hwnd, msg, wparam, lparam)
                }
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        };

        let result = if msg == WM_NCHITTEST {
            let result = call_original(msg, wparam, lparam);
            let hit = result as u32;
            let is_caption_button = matches!(hit, HTCLOSE | HTMAXBUTTON | HTMINBUTTON);
            if is_caption_button || IsZoomed(hwnd) != 0 {
                result
            } else {
                let mut client_rect: RECT = std::mem::zeroed();
                let mut origin = POINT { x: 0, y: 0 };
                if GetClientRect(hwnd, &mut client_rect) == 0
                    || ClientToScreen(hwnd, &mut origin) == 0
                {
                    result
                } else {
                    let x = (lparam as i16) as i32;
                    let y = ((lparam >> 16) as i16) as i32;
                    let client_right = origin.x + client_rect.right;
                    let client_bottom = origin.y + client_rect.bottom;
                    let dpi = GetDpiForWindow(hwnd);
                    let band_x = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let band_y = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    if x < origin.x || x >= client_right || y < origin.y || y >= client_bottom {
                        result
                    } else {
                        let left = x - origin.x < band_x;
                        let right = client_right - 1 - x < band_x;
                        let top = y - origin.y < band_y;
                        let bottom = client_bottom - 1 - y < band_y;
                        let edge = match (left, right, top, bottom) {
                            (true, _, true, _) => Some(HTTOPLEFT),
                            (_, true, true, _) => Some(HTTOPRIGHT),
                            (true, _, _, true) => Some(HTBOTTOMLEFT),
                            (_, true, _, true) => Some(HTBOTTOMRIGHT),
                            (true, _, _, _) => Some(HTLEFT),
                            (_, true, _, _) => Some(HTRIGHT),
                            (_, _, true, _) => Some(HTTOP),
                            (_, _, _, true) => Some(HTBOTTOM),
                            _ => None,
                        };
                        edge.map_or(result, |edge| edge as isize)
                    }
                }
            }
        } else {
            call_original(msg, wparam, lparam)
        };

        if msg == WM_NCDESTROY {
            if let Some(map) = ORIGINALS.get() {
                if let Ok(mut map) = map.lock() {
                    map.remove(&key);
                }
            }
        }
        result
    }

    let Some(raw) = raw_hwnd(window) else {
        return;
    };
    let map = ORIGINALS.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = map.lock() else {
        return;
    };
    if map.contains_key(&raw) {
        return;
    }
    let proc_ptr = resize_borders_proc as *const () as usize as isize;
    let previous = unsafe { SetWindowLongPtrW(raw as HWND, GWLP_WNDPROC, proc_ptr) };
    if previous != 0 && previous != proc_ptr {
        map.insert(raw, previous);
    }
}

/// Hide the window passed directly to a close callback. Using the live
/// `Window` reference avoids re-entering `AnyWindowHandle::update` while
/// GPUI is already handling that window's close request.
pub fn hide_current(window: &gpui::Window) -> bool {
    #[cfg(target_os = "linux")]
    {
        if current_backend() == crate::platform::Backend::Wayland {
            tracing::info!("bare Wayland cannot hide windows; keeping the console visible");
            return false;
        }
        let raw = raw_window_id(window);
        let result = raw
            .ok_or_else(|| anyhow!("no X11 window id"))
            .and_then(hide_window);
        match result {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "cannot hide the console window");
                false
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        let Some(hwnd) = raw_hwnd(window) else {
            return false;
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe { ShowWindow(hwnd as _, SW_HIDE) };
        true
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = window;
        false
    }
}

/// Hide the window behind this GPUI handle. Returns `false` when the current
/// backend cannot hide toplevels (bare Wayland) or the X11 call fails.
pub fn hide(handle: gpui::AnyWindowHandle, cx: &mut gpui::App) -> bool {
    #[cfg(target_os = "windows")]
    {
        handle
            .update(cx, |_, window, _| {
                let Some(hwnd) = raw_hwnd(window) else {
                    return false;
                };
                use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
                unsafe { ShowWindow(hwnd as _, SW_HIDE) };
                true
            })
            .unwrap_or(false)
    }
    #[cfg(target_os = "linux")]
    {
        if current_backend() == crate::platform::Backend::Wayland {
            tracing::info!("bare Wayland cannot hide windows; keeping the console visible");
            return false;
        }
        match handle.update(cx, |_, window, _| hide_current(window)) {
            Ok(hidden) => hidden,
            Err(error) => {
                tracing::warn!(%error, "cannot update the window while hiding it");
                false
            }
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (handle, cx);
        false
    }
}

/// Show + raise + focus the window behind this GPUI handle. Returns `false`
/// when the handle no longer points to a live window (so callers can recreate
/// it); mapping failure on X11 is logged but still counts as a live handle.
pub fn show_and_focus(handle: gpui::AnyWindowHandle, cx: &mut gpui::App) -> bool {
    #[cfg(target_os = "windows")]
    {
        handle
            .update(cx, |_, window, _| {
                if let Some(hwnd) = raw_hwnd(window) {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
                        SW_SHOW,
                    };
                    unsafe {
                        if IsIconic(hwnd as _) != 0 {
                            ShowWindow(hwnd as _, SW_RESTORE);
                        } else if IsWindowVisible(hwnd as _) == 0 {
                            ShowWindow(hwnd as _, SW_SHOW);
                        }
                        SetForegroundWindow(hwnd as _);
                    }
                }
                window.activate_window();
            })
            .is_ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "linux")]
        if current_backend() != crate::platform::Backend::Wayland {
            handle
                .update(cx, |_, window, _| {
                    if let Some(id) = raw_window_id(window) {
                        if let Err(error) = show_window(id) {
                            tracing::warn!(%error, "cannot map the console window through X11");
                        }
                    }
                })
                .ok();
        }
        // Always ask GPUI to activate as well: on Wayland that is the only lever,
        // on X11 it syncs gpui's own activation state.
        handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    }
}

/// Map the window without sending `_NET_ACTIVE_WINDOW`, so restoring the HUD
/// never steals keyboard focus from the user's text field.
#[cfg(target_os = "linux")]
fn map_window_only(raw_window_id: u32) -> Result<()> {
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::ConnectionExt as _;
    let (conn, _screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
    conn.map_window(raw_window_id)
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
    conn.flush().map_err(|e| anyhow!("{e}"))?;
    Ok(())
}

/// The HUD-specific helper: show maps without focusing (the HUD sets its own
/// card input region and topmost state right after), hide unmaps the window.
pub fn hud_set_window_visible(handle: gpui::AnyWindowHandle, cx: &mut gpui::App, visible: bool) {
    if visible {
        handle
            .update(cx, |_, window, _| {
                #[cfg(target_os = "linux")]
                if current_backend() != crate::platform::Backend::Wayland {
                    if let Some(id) = raw_window_id(window) {
                        if let Err(error) = map_window_only(id) {
                            tracing::warn!(%error, "cannot map the input HUD window");
                        }
                    }
                }
                #[cfg(target_os = "windows")]
                if let Some(hwnd) = raw_hwnd(window) {
                    crate::platform::hud_window::win::show_no_activate(hwnd);
                }
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                let _ = window;
            })
            .ok();
    } else {
        hide(handle, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_console_rect;
    use palmpad_server::WindowRect;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn an_unplugged_second_monitor_is_pulled_back_on_screen() {
        // Saved at x=2600 on a monitor that is gone; the current screen is
        // 1920x1080.
        let clamped = clamp_console_rect(
            rect(2600., 300., 980., 700.),
            (0., 0., 1920., 1080.),
            (560., 480.),
        );
        assert_eq!(clamped.x, 940.);
        assert_eq!(clamped.y, 300.);
        assert_eq!((clamped.width, clamped.height), (980., 700.));
    }

    #[test]
    fn a_saved_window_larger_than_the_screen_shrinks_to_fit() {
        let clamped = clamp_console_rect(
            rect(0., 0., 2560., 1440.),
            (0., 0., 1366., 768.),
            (560., 480.),
        );
        assert_eq!((clamped.width, clamped.height), (1366., 768.));
        assert_eq!((clamped.x, clamped.y), (0., 0.));
    }

    #[test]
    fn a_too_small_saved_window_grows_to_the_minimum() {
        let clamped = clamp_console_rect(
            rect(200., 100., 300., 200.),
            (0., 0., 1920., 1080.),
            (560., 480.),
        );
        assert_eq!((clamped.width, clamped.height), (560., 480.));
        assert_eq!((clamped.x, clamped.y), (200., 100.));
    }

    #[test]
    fn negative_origins_of_a_left_monitor_are_respected() {
        // A monitor left of the primary has negative x; a window there must
        // not be dragged to the primary's zero.
        let clamped = clamp_console_rect(
            rect(-1800., 100., 900., 700.),
            (-1920., 0., 1920., 1080.),
            (560., 480.),
        );
        assert_eq!(clamped.x, -1800.);
        assert_eq!((clamped.width, clamped.height), (900., 700.));
    }

    #[test]
    fn a_screen_smaller_than_the_minimum_wins() {
        let clamped =
            clamp_console_rect(rect(0., 0., 980., 700.), (0., 0., 400., 300.), (560., 480.));
        assert_eq!((clamped.width, clamped.height), (400., 300.));
        assert_eq!((clamped.x, clamped.y), (0., 0.));
    }
}
