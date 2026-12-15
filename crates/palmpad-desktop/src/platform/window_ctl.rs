//! Toplevel window control that GPUI's public API does not expose: hide
//! (unmap), show + raise + focus (map + `_NET_ACTIVE_WINDOW`), and minimize
//! state queries — the tray-hide behaviour of the console window depends on
//! it.
//!
//! X11 (the primary backend, including XWayland) gets full support. Bare
//! Wayland toplevels are compositor policy; there we degrade and say so —
//! the console keeps close-to-exit behaviour instead.

use anyhow::{anyhow, Result};

pub fn current_backend() -> crate::platform::Backend {
    crate::platform::selected_backend()
}

/// Hide (unmap) a toplevel. On XWayland the window keeps its state; the
/// process keeps running (tray-resident shell).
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

fn atom(conn: &x11rb::rust_connection::RustConnection, name: &str) -> Result<u32> {
    use x11rb::protocol::xproto::ConnectionExt as _;
    Ok(conn
        .intern_atom(false, name.as_bytes())
        .map_err(|e| anyhow!("{e}"))?
        .reply()
        .map_err(|e| anyhow!("{e}"))?
        .atom)
}

/// The X11 window id behind a GPUI window, if the platform exposes one.
pub fn raw_window_id(window: &gpui::Window) -> Option<u32> {
    let handle = raw_window_handle::HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        raw_window_handle::RawWindowHandle::Xcb(xcb) => Some(xcb.window.get()),
        raw_window_handle::RawWindowHandle::Xlib(xlib) => Some(xlib.window as u32),
        _ => None,
    }
}

/// Hide the window passed directly to a close callback. Using the live
/// `Window` reference avoids re-entering `AnyWindowHandle::update` while
/// GPUI is already handling that window's close request.
pub fn hide_current(window: &gpui::Window) -> bool {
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

/// Hide the window behind this GPUI handle. Returns `false` when the current
/// backend cannot hide toplevels (bare Wayland) or the X11 call fails.
pub fn hide(handle: gpui::AnyWindowHandle, cx: &mut gpui::App) -> bool {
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

/// Show + raise + focus the window behind this GPUI handle. Returns `false`
/// when the handle no longer points to a live window (so callers can recreate
/// it); mapping failure on X11 is logged but still counts as a live handle.
pub fn show_and_focus(handle: gpui::AnyWindowHandle, cx: &mut gpui::App) -> bool {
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

/// Map the window without sending `_NET_ACTIVE_WINDOW`, so restoring the HUD
/// never steals keyboard focus from the user's text field.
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
                if current_backend() != crate::platform::Backend::Wayland {
                    if let Some(id) = raw_window_id(window) {
                        if let Err(error) = map_window_only(id) {
                            tracing::warn!(%error, "cannot map the input HUD window");
                        }
                    }
                }
            })
            .ok();
    } else {
        hide(handle, cx);
    }
}
