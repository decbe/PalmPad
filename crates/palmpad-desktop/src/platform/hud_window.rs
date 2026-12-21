//! The desktop input HUD window: a transparent, borderless overlay that never
//! takes keyboard focus and normally lets every click fall through to the
//! window underneath.
//!
//! Backend strategy (confirmed architecture decision #4):
//! * X11 / XWayland (`DISPLAY` present): full support. Keep-above and
//!   skip-taskbar via EWMH client messages, click-through via an empty XShape
//!   input region, repositioning via XCB `ConfigureWindow`.
//! * Bare Wayland: degraded. GPUI's Wayland backend supports input-region
//!   narrowing (`set_input_region`) so click-through still works, but keep-
//!   above and repositioning are compositor policy; the shell surfaces the
//!   limitation in the settings page instead of pretending otherwise.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Result};
use gpui::{
    prelude::*, px, AnyWindowHandle, App, Bounds, Entity, Pixels, WindowBounds, WindowKind,
    WindowOptions,
};
use palmpad_server::HudPosition;

use crate::platform::{selected_backend, Backend};
use crate::ui::views::hud_overlay::HudOverlayView;

pub const HUD_WIDTH: f32 = 760.0;
pub const HUD_HEIGHT: f32 = 170.0;
/// Fixed interactive card footprint inside the 760×170 transparent window.
/// Keeping these constants in one place lets the view and the XShape input
/// region agree exactly: the card is hoverable/draggable while the rest of
/// the window remains click-through.
pub const HUD_CARD_WIDTH: f32 = 620.0;
pub const HUD_CARD_HEIGHT: f32 = 104.0;
pub const HUD_CARD_BOTTOM_MARGIN: f32 = 18.0;
/// Collapsed idle pill: a much smaller window so an empty HUD does not cover
/// a large desktop area. Centered at the same bottom-centre card anchor.
pub const HUD_COMPACT_WIDTH: f32 = 180.0;
pub const HUD_COMPACT_HEIGHT: f32 = 52.0;
const HUD_CARD_LEFT: f32 = (HUD_WIDTH - HUD_CARD_WIDTH) / 2.0;
const HUD_CARD_TOP: f32 = HUD_HEIGHT - HUD_CARD_BOTTOM_MARGIN - HUD_CARD_HEIGHT;
/// Offset from the expanded window's top-left to the compact window's
/// top-left, keeping the bottom-centre anchor stationary across collapse.
const COMPACT_OFFSET_X: f32 = (HUD_WIDTH - HUD_COMPACT_WIDTH) / 2.0;
const COMPACT_OFFSET_Y: f32 = HUD_HEIGHT - HUD_CARD_BOTTOM_MARGIN - HUD_COMPACT_HEIGHT;
/// Distance of the card's bottom edge from the screen bottom in the default
/// position (logical px), matching the old shell.
pub const HUD_BOTTOM_INSET: f32 = 72.0;
/// The anchor is the card's bottom centre: 60 logical px above the window's
/// bottom edge (the card does not fill the window).
const ANCHOR_FROM_BOTTOM: f32 = 60.0;

/// What the current backend can do for the HUD. The settings page shows what
/// is missing instead of failing silently.
#[derive(Clone, Copy, Debug)]
pub struct HudCapabilities {
    pub click_through: bool,
    pub keep_above: bool,
    pub reposition: bool,
}

impl HudCapabilities {
    pub fn detect() -> Self {
        match selected_backend() {
            Backend::X11 => Self {
                click_through: true,
                keep_above: true,
                reposition: true,
            },
            Backend::Wayland => Self {
                click_through: true,
                keep_above: false,
                reposition: false,
            },
            #[cfg(target_os = "windows")]
            Backend::Windows => Self {
                click_through: true,
                keep_above: true,
                reposition: true,
            },
        }
    }
}

/// Handle around the HUD's GPUI window with the platform surgery attached.
#[derive(Clone)]
pub struct HudWindow {
    handle: AnyWindowHandle,
    view: Entity<HudOverlayView>,
    enabled: Arc<AtomicBool>,
}

impl HudWindow {
    /// Open the HUD window. Mapped once at startup and never unmapped again:
    /// re-mapping a toplevel makes the compositor hand it keyboard focus,
    /// which would steal the user's Ctrl+V from the target text field. Show /
    /// hide only flip the card's opacity inside the window (plus a real
    /// unmap when the user turns the HUD off in settings).
    pub async fn open(
        cx: &mut gpui::AsyncApp,
        stored: Option<HudPosition>,
        locked: bool,
        initial_text: String,
    ) -> Result<Self> {
        let initial_text_empty = initial_text.trim().is_empty();
        let options = WindowOptions {
            titlebar: None,
            focus: false,
            show: true,
            kind: WindowKind::Normal,
            is_movable: true,
            is_resizable: false,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            // No server-side decorations: a WM titlebar would add a visible
            // strip (and a close button) above the transparent card.
            window_decorations: Some(gpui::WindowDecorations::Client),
            app_id: Some("PalmPad".into()),
            ..WindowOptions::default()
        };
        let view_slot: std::rc::Rc<std::cell::RefCell<Option<Entity<HudOverlayView>>>> =
            Default::default();
        let slot = view_slot.clone();
        let window_task = cx.update(|cx| {
            let collapsed = initial_text_empty;
            let bounds = initial_bounds(cx, stored, collapsed);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..options
            };
            // No gpui-component Root here: the HUD draws its own transparent
            // card, and Root would paint an opaque theme background over it.
            let initial_text = initial_text;
            cx.open_window(options, move |_window, cx| {
                let view: Entity<HudOverlayView> =
                    cx.new(|_| HudOverlayView::new(locked, initial_text, collapsed));
                *slot.borrow_mut() = Some(view.clone());
                view
            })
        });
        let window = window_task
            .await
            .map_err(|error| anyhow!("cannot create input HUD: {error}"))?;
        let handle: AnyWindowHandle = window.into();
        let view = view_slot
            .borrow()
            .clone()
            .ok_or_else(|| anyhow!("HUD root view missing"))?;
        let hud = Self {
            handle,
            view: view.clone(),
            enabled: Arc::new(AtomicBool::new(true)),
        };
        cx.update(|cx| {
            let _ = handle.update(cx, |_, window, cx| {
                // The HUD is not a normal application window: WM close
                // requests (Alt+F4, panel close, close helpers) must not
                // destroy its handle. Disabling uses unmap instead.
                window.on_window_should_close(cx, |_window, _cx| {
                    tracing::info!("ignoring close request for the input HUD window");
                    false
                });
                apply_startup_flags(window, initial_text_empty);
            });
        });
        Ok(hud)
    }

    pub fn handle(&self) -> AnyWindowHandle {
        self.handle
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Mirror a fresh phone draft (or an empty string on commit success).
    pub fn set_text(&self, cx: &mut App, text: String) {
        self.view.update(cx, |hud, cx| hud.set_text(text, cx));
    }

    /// Current preview text, preserved across a HUD window recreation.
    pub fn current_text(&self, cx: &App) -> String {
        self.view.read(cx).text().to_string()
    }

    /// Whether the GPUI handle still points at a live X11 window. GPUI can
    /// keep its internal handle after the X window was force-destroyed, so
    /// also verify the raw window id exists on X11.
    pub fn is_alive(&self, cx: &mut App) -> bool {
        super::window_ctl::window_alive(self.handle, cx)
    }

    /// Toggle the desktop HUD. Enabling maps the window without stealing
    /// focus and reapplies the card input region/topmost flags; disabling
    /// truly unmaps it. Returns an error when the window handle is stale so
    /// the app can recreate the window instead of surfacing "window not found".
    pub fn set_enabled(&self, cx: &mut App, enabled: bool) -> Result<()> {
        self.enabled.store(enabled, Ordering::SeqCst);
        self.view.update(cx, |hud, cx| {
            hud.set_text(String::new(), cx);
            if enabled {
                hud.collapse_if_empty(cx);
            }
        });
        if enabled {
            super::window_ctl::hud_set_window_visible(self.handle, cx, true);
            let collapsed = self.view.read(cx).collapsed();
            self.handle
                .update(cx, |_, window, _| apply_startup_flags(window, collapsed))
                .map_err(|error| anyhow!("input HUD window unavailable: {error}"))?;
        } else {
            super::window_ctl::hud_set_window_visible(self.handle, cx, false);
        }
        Ok(())
    }

    /// Reassert keep-above/skip-taskbar and the card input region. Called on
    /// map and periodically from the app refresh loop; silently ignores a
    /// stale handle because the lifecycle poll owns recovery.
    pub fn assert_topmost(&self, cx: &mut App) {
        if let Err(error) = self.handle.update(cx, |_, window, _| {
            #[cfg(target_os = "linux")]
            if let Some(id) = super::window_ctl::raw_window_id(window) {
                if let Err(error) = x11::ensure_topmost(id) {
                    tracing::debug!(%error, "cannot reassert input HUD topmost state");
                }
            }
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = super::window_ctl::raw_hwnd(window) {
                if let Err(error) = win::ensure_topmost(hwnd) {
                    tracing::debug!(%error, "cannot reassert input HUD topmost state");
                }
            }
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            {
                let _ = window;
            }
        }) {
            tracing::debug!(%error, "input HUD handle is unavailable while reasserting topmost");
        }
    }

    /// Resize/move the HUD between the expanded card and the compact idle
    /// pill while keeping the bottom-centre anchor stationary. The actual
    /// current window geometry determines the offset direction so repeated
    /// or coalesced transitions are idempotent.
    pub fn apply_collapsed(&self, cx: &mut App, collapsed: bool) {
        let (w_new, h_new) = window_size_logical(collapsed);
        let result = self.handle.update(cx, |_, window, _| {
            #[cfg(target_os = "linux")]
            let scale = window.scale_factor();
            #[cfg(target_os = "linux")]
            let off_x = (COMPACT_OFFSET_X * scale).round() as i32;
            #[cfg(target_os = "linux")]
            let off_y = (COMPACT_OFFSET_Y * scale).round() as i32;
            #[cfg(target_os = "linux")]
            if let Some(id) = super::window_ctl::raw_window_id(window) {
                if let Some((pos_x, pos_y, cur_w, cur_h)) = x11::window_geometry(id) {
                    let compact_w = (HUD_COMPACT_WIDTH * scale).round().max(1.) as u32;
                    let compact_h = (HUD_COMPACT_HEIGHT * scale).round().max(1.) as u32;
                    let currently_compact = cur_w <= compact_w + 2 && cur_h <= compact_h + 2;
                    if currently_compact == collapsed {
                        apply_startup_flags(window, collapsed);
                        return;
                    }
                    let (nx, ny) = if collapsed {
                        (pos_x + off_x, pos_y + off_y)
                    } else {
                        (pos_x - off_x, pos_y - off_y)
                    };
                    // Use GPUI's resize so its cached content size tracks the
                    // new dimensions; ConfigureNotify from a resize ignores
                    // the origin, so move the toplevel separately afterwards.
                    window.resize(gpui::size(px(w_new), px(h_new)));
                    if let Err(error) = x11::move_window(id, nx, ny) {
                        tracing::warn!(%error, "cannot move the input HUD window");
                    }
                    apply_startup_flags(window, collapsed);
                    return;
                }
            }
            #[cfg(target_os = "windows")]
            if let Some(hwnd) = super::window_ctl::raw_hwnd(window) {
                let scale = window.scale_factor().max(0.01);
                let compact_w = (HUD_COMPACT_WIDTH * scale).round().max(1.) as u32;
                let compact_h = (HUD_COMPACT_HEIGHT * scale).round().max(1.) as u32;
                let expanded_w = (HUD_WIDTH * scale).round().max(1.) as u32;
                let expanded_h = (HUD_HEIGHT * scale).round().max(1.) as u32;
                if let Some((pos_x, pos_y, cur_w, cur_h)) = win::client_geometry(hwnd) {
                    // The HWND client area can include GPUI's frame inset, so
                    // compare against whichever of the two known sizes is
                    // closer instead of an exact compact match.
                    let currently_compact = cur_w.abs_diff(compact_w)
                        < cur_w.abs_diff(expanded_w)
                        && cur_h.abs_diff(compact_h) < cur_h.abs_diff(expanded_h);
                    if currently_compact == collapsed {
                        apply_startup_flags(window, collapsed);
                        return;
                    }
                    let off_x = (COMPACT_OFFSET_X * scale).round() as i32;
                    let off_y = (COMPACT_OFFSET_Y * scale).round() as i32;
                    let (nx, ny) = if collapsed {
                        (pos_x + off_x, pos_y + off_y)
                    } else {
                        (pos_x - off_x, pos_y - off_y)
                    };
                    window.resize(gpui::size(px(w_new), px(h_new)));
                    if let Err(error) = win::move_window_client(hwnd, nx, ny) {
                        tracing::warn!(%error, "cannot move the input HUD window");
                    }
                    apply_startup_flags(window, collapsed);
                    return;
                }
            }
            window.resize(gpui::size(px(w_new), px(h_new)));
            apply_startup_flags(window, collapsed);
        });
        if let Err(error) = result {
            tracing::warn!(%error, "cannot update the input HUD window layout");
        }
    }

    /// The window's top-left corner in physical pixels, when known.
    pub fn physical_position(&self, cx: &mut App) -> Option<HudPosition> {
        self.handle
            .update(cx, |_, window, _| {
                #[cfg(target_os = "windows")]
                {
                    // On Windows HudPosition is stored in GPUI logical units so
                    // it matches display bounds and `initial_bounds`.
                    let scale = window.scale_factor().max(0.01);
                    let hwnd = super::window_ctl::raw_hwnd(window)?;
                    let (x, y) = win::client_position(hwnd)?;
                    return Some(HudPosition {
                        x: (x as f32 / scale).round() as i32,
                        y: (y as f32 / scale).round() as i32,
                    });
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let scale = window.scale_factor();
                    match window.window_bounds() {
                        WindowBounds::Windowed(bounds) => Some(HudPosition {
                            x: (f32::from(bounds.origin.x) * scale) as i32,
                            y: (f32::from(bounds.origin.y) * scale) as i32,
                        }),
                        _ => None,
                    }
                }
            })
            .ok()
            .flatten()
    }

    /// A stored position is usable when the part of the window that actually
    /// paints the card (its bottom centre) still lands on a connected
    /// monitor. This catches unplugged monitors and resolution changes.
    pub fn position_visible(cx: &App, pos: &HudPosition) -> bool {
        let anchor = card_anchor(pos);
        #[cfg(target_os = "linux")]
        if let Some(monitors) = x11::monitors() {
            return anchor_in_monitors(anchor, &monitors);
        }
        cx.displays()
            .iter()
            .any(|display| point_in_rect(anchor, display.bounds().origin, display.bounds().size))
    }

    /// Apply the stored position when still on screen, else bottom-centre of
    /// the primary display. The position is applied twice — at once and after
    /// the compositor has finished framing the freshly mapped window, which
    /// can otherwise overwrite the initial ConfigureWindow request.
    pub fn place(&self, cx: &mut App, stored: Option<HudPosition>) {
        let target = match stored {
            Some(pos) if Self::position_visible(cx, &pos) => Some((pos.x, pos.y)),
            other => {
                if let Some(pos) = other {
                    tracing::warn!(?pos, "input HUD position is off-screen; using the default");
                }
                default_position(cx).map(|pos| (pos.x, pos.y))
            }
        };
        let Some((base_x, base_y)) = target else {
            return;
        };
        let collapsed = self.view.read(cx).collapsed();
        let (x, y) = if collapsed {
            (
                base_x + COMPACT_OFFSET_X as i32,
                base_y + COMPACT_OFFSET_Y as i32,
            )
        } else {
            (base_x, base_y)
        };
        self.move_to(cx, x, y);
        let handle = self.handle;
        let view = self.view.clone();
        cx.spawn(async move |cx| {
            // The first pass runs right after open/map; the later passes win
            // any race with the compositor finishing its initial placement.
            for delay in [160u64, 700] {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay))
                    .await;
                cx.update(|cx| {
                    // Re-derive from the live collapsed state: hovering during
                    // the startup grace period may have expanded the HUD.
                    let collapsed_now = view.read(cx).collapsed();
                    let (tx, ty) = if collapsed_now {
                        (
                            base_x + COMPACT_OFFSET_X as i32,
                            base_y + COMPACT_OFFSET_Y as i32,
                        )
                    } else {
                        (base_x, base_y)
                    };
                    let _ = handle.update(cx, |_, window, _| {
                        #[cfg(target_os = "linux")]
                        if let Some(id) = super::window_ctl::raw_window_id(window) {
                            if let Err(error) = x11::move_window(id, tx, ty) {
                                tracing::debug!(%error, "cannot re-apply the input HUD position");
                            }
                        }
                        #[cfg(target_os = "windows")]
                        if let Some(hwnd) = super::window_ctl::raw_hwnd(window) {
                            let scale = window.scale_factor().max(0.01);
                            let px_x = (tx as f32 * scale).round() as i32;
                            let px_y = (ty as f32 * scale).round() as i32;
                            if let Err(error) = win::move_window_client(hwnd, px_x, px_y) {
                                tracing::debug!(%error, "cannot re-apply the input HUD position");
                            }
                        }
                        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                        {
                            let _ = window;
                            let _ = (tx, ty);
                        }
                    });
                });
            }
        })
        .detach();
    }

    /// Move the window. GPUI exposes no toplevel-position setter, so this
    /// goes through the platform directly: X11 `ConfigureWindow` (physical
    /// px). On bare Wayland the compositor owns positions; the call degrades
    /// to a warning there.
    fn move_to(&self, cx: &mut App, x: i32, y: i32) {
        self.handle
            .update(cx, |_, window, _| {
                #[cfg(target_os = "linux")]
                {
                    if let Some(id) = super::window_ctl::raw_window_id(window) {
                        if let Err(error) = x11::move_window(id, x, y) {
                            tracing::warn!(%error, "cannot move the input HUD");
                        }
                        return;
                    }
                    tracing::debug!("input HUD position control unavailable on this backend");
                }
                #[cfg(target_os = "windows")]
                {
                    if let Some(hwnd) = super::window_ctl::raw_hwnd(window) {
                        let scale = window.scale_factor().max(0.01);
                        let px_x = (x as f32 * scale).round() as i32;
                        let px_y = (y as f32 * scale).round() as i32;
                        if let Err(error) = win::move_window_client(hwnd, px_x, px_y) {
                            tracing::warn!(%error, "cannot move the input HUD");
                        }
                        return;
                    }
                    tracing::debug!("input HUD position control unavailable on this backend");
                }
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                {
                    let _ = (window, x, y);
                }
            })
            .ok();
    }
}

/// The card's bottom-centre anchor in physical pixels — what must stay on a
/// monitor for a stored position to be usable.
fn card_anchor(pos: &HudPosition) -> (i32, i32) {
    (
        pos.x + HUD_WIDTH as i32 / 2,
        pos.y + HUD_HEIGHT as i32 - ANCHOR_FROM_BOTTOM as i32,
    )
}

fn point_in_rect(point: (i32, i32), origin: gpui::Point<Pixels>, size: gpui::Size<Pixels>) -> bool {
    let ox = f32::from(origin.x) as i32;
    let oy = f32::from(origin.y) as i32;
    let w = f32::from(size.width) as i32;
    let h = f32::from(size.height) as i32;
    point.0 >= ox && point.0 < ox + w && point.1 >= oy && point.1 < oy + h
}

/// Bottom-centre inside one monitor rectangle `(x, y, width, height)` in
/// physical pixels.
fn default_position_in(monitor: (i32, i32, i32, i32)) -> HudPosition {
    let (mx, my, mw, mh) = monitor;
    HudPosition {
        x: mx + (mw - HUD_WIDTH as i32) / 2,
        y: my + mh - HUD_HEIGHT as i32 - HUD_BOTTOM_INSET as i32,
    }
}

/// One connected monitor in the X11 coordinate space (physical pixels).
#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[allow(dead_code)]
    pub primary: bool,
}

/// Whether a HUD anchor `(x, y)` falls inside any of the given monitor
/// rectangles.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn anchor_in_monitors(anchor: (i32, i32), monitors: &[MonitorRect]) -> bool {
    monitors.iter().any(|m| {
        point_in_rect(
            anchor,
            gpui::point(px(m.x as f32), px(m.y as f32)),
            gpui::size(px(m.width as f32), px(m.height as f32)),
        )
    })
}

/// Bottom-centre on the primary display, `HUD_BOTTOM_INSET` above the edge —
/// the position the HUD has always used before it became movable.
fn default_position(cx: &App) -> Option<HudPosition> {
    #[cfg(target_os = "linux")]
    if let Some(monitors) = x11::monitors() {
        if let Some(primary) = monitors
            .iter()
            .find(|m| m.primary)
            .or_else(|| monitors.first())
        {
            return Some(default_position_in((
                primary.x,
                primary.y,
                primary.width,
                primary.height,
            )));
        }
    }
    let display = cx.displays().into_iter().next()?;
    let bounds = display.bounds();
    Some(default_position_in((
        f32::from(bounds.origin.x) as i32,
        f32::from(bounds.origin.y) as i32,
        f32::from(bounds.size.width) as i32,
        f32::from(bounds.size.height) as i32,
    )))
}

/// Logical window size for the expanded card or the compact idle pill.
pub fn window_size_logical(collapsed: bool) -> (f32, f32) {
    if collapsed {
        (HUD_COMPACT_WIDTH, HUD_COMPACT_HEIGHT)
    } else {
        (HUD_WIDTH, HUD_HEIGHT)
    }
}

fn initial_bounds(cx: &App, stored: Option<HudPosition>, collapsed: bool) -> Bounds<Pixels> {
    let default_origin = || {
        default_position(cx)
            .map(|pos| gpui::point(px(pos.x as f32), px(pos.y as f32)))
            .unwrap_or_else(|| gpui::point(px(100.), px(100.)))
    };
    let expanded_origin = match stored {
        Some(pos) if HudWindow::position_visible(cx, &pos) => {
            gpui::point(px(pos.x as f32), px(pos.y as f32))
        }
        Some(pos) => {
            tracing::warn!(?pos, "input HUD position is off-screen; using the default");
            default_origin()
        }
        None => default_origin(),
    };
    let origin = if collapsed {
        gpui::point(
            px(f32::from(expanded_origin.x) + COMPACT_OFFSET_X),
            px(f32::from(expanded_origin.y) + COMPACT_OFFSET_Y),
        )
    } else {
        expanded_origin
    };
    let (width, height) = window_size_logical(collapsed);
    Bounds {
        origin,
        size: gpui::size(px(width), px(height)),
    }
}

/// Logical rectangle of the interactive card (expanded window: 620×104 at
/// bottom centre; compact window: the whole 180×52 pill).
pub fn card_bounds_logical(collapsed: bool) -> Bounds<Pixels> {
    if collapsed {
        Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: gpui::size(px(HUD_COMPACT_WIDTH), px(HUD_COMPACT_HEIGHT)),
        }
    } else {
        Bounds {
            origin: gpui::point(px(HUD_CARD_LEFT), px(HUD_CARD_TOP)),
            size: gpui::size(px(HUD_CARD_WIDTH), px(HUD_CARD_HEIGHT)),
        }
    }
}

/// Physical pixel rectangle passed to XShape (window-relative).
pub fn card_rect_physical(scale: f32, collapsed: bool) -> (i32, i32, u32, u32) {
    let bounds = card_bounds_logical(collapsed);
    (
        (f32::from(bounds.origin.x) * scale).round() as i32,
        (f32::from(bounds.origin.y) * scale).round() as i32,
        (f32::from(bounds.size.width) * scale).round().max(1.) as u32,
        (f32::from(bounds.size.height) * scale).round().max(1.) as u32,
    )
}

/// Per-mapping platform setup: transparent borderless overlay, input region
/// matching only the card (so hover/drag works while the surrounding window
/// remains click-through), keep-above, and skip-taskbar.
fn apply_startup_flags(window: &mut gpui::Window, collapsed: bool) {
    #[cfg(target_os = "linux")]
    let scale = window.scale_factor();
    let card = card_bounds_logical(collapsed);
    // Wayland (and GPUI's own bookkeeping) use the logical card rectangle.
    window.set_input_region(Some(&[card]));
    #[cfg(target_os = "linux")]
    let (rx, ry, rw, rh) = card_rect_physical(scale, collapsed);
    let raw = match raw_window_handle::HasWindowHandle::window_handle(&*window) {
        Ok(handle) => handle.as_raw(),
        Err(error) => {
            tracing::warn!(%error, "cannot read the HUD raw window handle");
            return;
        }
    };
    match raw {
        #[cfg(target_os = "linux")]
        raw_window_handle::RawWindowHandle::Xcb(xcb) => {
            if let Err(error) = x11::apply_startup(xcb.window.get(), rx, ry, rw, rh) {
                tracing::warn!(%error, "cannot apply HUD X11 flags");
            }
        }
        #[cfg(target_os = "linux")]
        raw_window_handle::RawWindowHandle::Xlib(xlib) => {
            if let Err(error) = x11::apply_startup(xlib.window as u32, rx, ry, rw, rh) {
                tracing::warn!(%error, "cannot apply HUD X11 flags");
            }
        }
        #[cfg(target_os = "windows")]
        raw_window_handle::RawWindowHandle::Win32(win32) => {
            let scale = window.scale_factor().max(0.01);
            let (rx, ry, rw, rh) = card_rect_physical(scale, collapsed);
            let radius = if collapsed { 16.0 } else { 18.0 };
            let corner = (radius * 2.0 * scale).round().max(1.) as i32;
            if let Err(error) = win::apply_startup(win32.hwnd.get(), (rx, ry, rw, rh), corner) {
                tracing::warn!(%error, "cannot apply HUD Windows flags");
            }
        }
        // Wayland: no keep-above/reposition for plain toplevels; the input
        // region above is the best available lever.
        _ => {}
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod x11 {
    use anyhow::{anyhow, Result};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::*;
    use x11rb::rust_connection::RustConnection;

    fn connect() -> Result<(RustConnection, usize)> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| anyhow!("x11 connect: {e}"))?;
        Ok((conn, screen))
    }

    fn atom(conn: &RustConnection, name: &str) -> Result<u32> {
        Ok(conn
            .intern_atom(false, name.as_bytes())
            .map_err(|e| anyhow!("{e}"))?
            .reply()
            .map_err(|e| anyhow!("{e}"))?
            .atom)
    }

    /// Ask the WM to keep the window above others and out of the taskbar.
    fn ewmh_state(
        conn: &RustConnection,
        root: Window,
        win: Window,
        prop: &str,
        add: bool,
    ) -> Result<()> {
        let net_wm_state = atom(conn, "_NET_WM_STATE")?;
        let target = atom(conn, prop)?;
        // Persist the complete state list for WMs that only read it at map
        // time. Preserve the other atoms instead of overwriting them (e.g.
        // ABOVE must survive the following SKIP_TASKBAR call).
        let mut states: Vec<u32> = conn
            .get_property(false, win, net_wm_state, AtomEnum::ATOM, 0, u32::MAX)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().map(|values| values.collect()))
            .unwrap_or_default();
        states.retain(|state| *state != 0 && *state != target);
        if add {
            states.push(target);
        }
        x11rb::wrapper::ConnectionExt::change_property32(
            conn,
            PropMode::REPLACE,
            win,
            net_wm_state,
            AtomEnum::ATOM,
            &states,
        )
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
        // And send the state-change message for running WMs.
        let data = ClientMessageData::from([if add { 1 } else { 0 }, target, 0, 0, 0]);
        let ev = ClientMessageEvent::new(32, win, net_wm_state, data);
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
            ev,
        )
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    /// Connected monitors in physical pixels, from RandR 1.5 monitors.
    /// `None` when the X server or connection cannot answer; callers fall
    /// back to GPUI's display bounds.
    #[cfg(target_os = "linux")]
    pub fn monitors() -> Option<Vec<super::MonitorRect>> {
        use x11rb::protocol::randr::ConnectionExt as _;
        let (conn, screen) = connect().ok()?;
        let root = conn.setup().roots[screen].root;
        let reply = conn.randr_get_monitors(root, true).ok()?.reply().ok()?;
        let monitors: Vec<super::MonitorRect> = reply
            .monitors
            .iter()
            .map(|m| super::MonitorRect {
                x: i32::from(m.x),
                y: i32::from(m.y),
                width: i32::from(m.width),
                height: i32::from(m.height),
                primary: m.primary,
            })
            .collect();
        if monitors.is_empty() {
            None
        } else {
            Some(monitors)
        }
    }

    /// Keep-above + skip-taskbar + card-sized input region, right after mapping.
    pub fn apply_startup(
        window_id: u32,
        rect_x: i32,
        rect_y: i32,
        rect_width: u32,
        rect_height: u32,
    ) -> Result<()> {
        let (conn, screen) = connect()?;
        let root = conn.setup().roots[screen].root;
        let win = window_id;
        use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
        use x11rb::protocol::xproto::ClipOrdering;
        // Belt-and-suspenders: _MOTIF_WM_HINTS decorations = 0, so a WM
        // never adds a titlebar/close button above the transparent overlay.
        let motif = atom(&conn, "_MOTIF_WM_HINTS")?;
        x11rb::wrapper::ConnectionExt::change_property32(
            &conn,
            PropMode::REPLACE,
            win,
            motif,
            motif,
            &[1 << 1, 0, 0, 0, 0],
        )
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("{e}"))?;
        conn.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            win,
            0,
            0,
            &[Rectangle {
                x: rect_x.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                y: rect_y.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                width: rect_width.min(u32::from(u16::MAX)) as u16,
                height: rect_height.min(u32::from(u16::MAX)) as u16,
            }],
        )
        .map_err(|e| anyhow!("{e}"))?
        .check()
        .map_err(|e| anyhow!("shape: {e}"))?;
        ewmh_state(&conn, root, win, "_NET_WM_STATE_ABOVE", true)?;
        ewmh_state(&conn, root, win, "_NET_WM_STATE_SKIP_TASKBAR", true)?;
        conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
            .map_err(|e| anyhow!("{e}"))?
            .check()
            .map_err(|e| anyhow!("{e}"))?;
        conn.flush().map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    /// Reassert keep-above/skip-taskbar and stack the HUD above other windows
    /// without generating focus changes or `_NET_ACTIVE_WINDOW`.
    pub fn ensure_topmost(window_id: u32) -> Result<()> {
        let (conn, screen) = connect()?;
        let root = conn.setup().roots[screen].root;
        let win = window_id;
        ewmh_state(&conn, root, win, "_NET_WM_STATE_ABOVE", true)?;
        ewmh_state(&conn, root, win, "_NET_WM_STATE_SKIP_TASKBAR", true)?;
        conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
            .map_err(|e| anyhow!("{e}"))?
            .check()
            .map_err(|e| anyhow!("{e}"))?;
        conn.flush().map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }

    /// Whether the X11 window id still exists on the server.
    pub fn window_exists(window_id: u32) -> bool {
        super::super::window_ctl::x11_window_exists(window_id)
    }

    /// Whether the pointer is currently over the HUD card rectangle (root
    /// coordinates vs. the window's root position). `None` means the window
    /// vanished or X11 could not answer.
    pub fn pointer_over_card(window_id: u32, rect: (i32, i32, u32, u32)) -> Option<bool> {
        let (conn, screen) = connect().ok()?;
        let root = conn.setup().roots[screen].root;
        // Unmapped (HUD disabled) windows never receive pointer input.
        let attrs = conn.get_window_attributes(window_id).ok()?.reply().ok()?;
        if attrs.map_state != MapState::VIEWABLE {
            return Some(false);
        }
        let pointer = conn.query_pointer(root).ok()?.reply().ok()?;
        let window = conn
            .translate_coordinates(window_id, root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        if !pointer.same_screen || !window.same_screen {
            return Some(false);
        }
        let px = i32::from(pointer.root_x);
        let py = i32::from(pointer.root_y);
        let wx = i32::from(window.dst_x);
        let wy = i32::from(window.dst_y);
        let (rx, ry, rw, rh) = rect;
        Some(px >= wx + rx && py >= wy + ry && px < wx + rx + rw as i32 && py < wy + ry + rh as i32)
    }

    /// Root-relative position of the toplevel in physical pixels, read after
    /// a drag finishes.
    pub fn window_position(window_id: u32) -> Option<super::HudPosition> {
        let (conn, screen) = connect().ok()?;
        let root = conn.setup().roots[screen].root;
        let reply = conn
            .translate_coordinates(window_id, root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        if !reply.same_screen {
            return None;
        }
        Some(super::HudPosition {
            x: i32::from(reply.dst_x),
            y: i32::from(reply.dst_y),
        })
    }

    /// Whether the primary mouse button is currently held (used to detect
    /// when a WM-driven window move has ended).
    pub fn pointer_button1_down() -> Option<bool> {
        let (conn, screen) = connect().ok()?;
        let root = conn.setup().roots[screen].root;
        let reply = conn.query_pointer(root).ok()?.reply().ok()?;
        Some(u16::from(reply.mask) & u16::from(KeyButMask::BUTTON1) != 0)
    }

    /// Root-relative top-left and size of a toplevel in physical pixels.
    pub fn window_geometry(window_id: u32) -> Option<(i32, i32, u32, u32)> {
        let (conn, screen) = connect().ok()?;
        let root = conn.setup().roots[screen].root;
        let translated = conn
            .translate_coordinates(window_id, root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        if !translated.same_screen {
            return None;
        }
        let geometry = conn.get_geometry(window_id).ok()?.reply().ok()?;
        Some((
            i32::from(translated.dst_x),
            i32::from(translated.dst_y),
            u32::from(geometry.width),
            u32::from(geometry.height),
        ))
    }

    /// Move the toplevel (physical pixels).
    pub fn move_window(window_id: u32, x: i32, y: i32) -> Result<()> {
        let (conn, _screen) = connect()?;
        conn.configure_window(window_id, &ConfigureWindowAux::new().x(x).y(y))
            .map_err(|e| anyhow!("{e}"))?
            .check()
            .map_err(|e| anyhow!("{e}"))?;
        conn.flush().map_err(|e| anyhow!("{e}"))?;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub(crate) mod win {
    use anyhow::{anyhow, Result};
    use palmpad_server::HudPosition;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_NCRENDERING_POLICY,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMNCRP_DISABLED, DWM_WINDOW_CORNER_PREFERENCE,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        ClientToScreen, CreateRoundRectRgn, DeleteObject, SetWindowRgn,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect, SetWindowPos,
        SetWindowLongPtrW, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE, WS_BORDER,
        WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };

    fn hwnd(value: isize) -> HWND {
        value as HWND
    }

    /// Client-area top-left in physical screen pixels.
    pub fn client_position(window: isize) -> Option<(i32, i32)> {
        let mut point = POINT { x: 0, y: 0 };
        let ok = unsafe { ClientToScreen(hwnd(window), &mut point) };
        (ok != 0).then_some((point.x, point.y))
    }

    /// Client origin + client size in physical pixels.
    pub fn client_geometry(window: isize) -> Option<(i32, i32, u32, u32)> {
        let (x, y) = client_position(window)?;
        let mut rect = RECT::default();
        let ok = unsafe { GetClientRect(hwnd(window), &mut rect) };
        if ok == 0 {
            return None;
        }
        Some((
            x,
            y,
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    }

    /// Client-area top-left converted back to logical units (what GPUI
    /// display bounds and HudPosition use on Windows).
    pub fn window_position(window: isize, scale: f32) -> Option<HudPosition> {
        let scale = scale.max(0.01);
        let (x, y) = client_position(window)?;
        Some(HudPosition {
            x: (x as f32 / scale).round() as i32,
            y: (y as f32 / scale).round() as i32,
        })
    }

    /// Move the window so its client-area top-left lands at `(x, y)` in
    /// physical screen pixels.
    pub fn move_window_client(window: isize, x: i32, y: i32) -> Result<()> {
        let w = hwnd(window);
        let mut rect = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            if GetWindowRect(w, &mut rect) == 0 {
                return Err(anyhow!("GetWindowRect failed"));
            }
            if ClientToScreen(w, &mut origin) == 0 {
                return Err(anyhow!("ClientToScreen failed"));
            }
            let off_x = origin.x - rect.left;
            let off_y = origin.y - rect.top;
            let ok = SetWindowPos(
                w,
                HWND_TOPMOST,
                x - off_x,
                y - off_y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE,
            );
            if ok == 0 {
                return Err(anyhow!("SetWindowPos failed"));
            }
        }
        Ok(())
    }

    /// Clip the window (rendering, shadow and hit testing) to the card's
    /// rounded rectangle so the rest of the transparent window is truly
    /// click-through and no outer frame is painted.
    fn set_card_region(window: isize, card: (i32, i32, u32, u32), corner: i32) -> Result<()> {
        let (cx, cy, cw, ch) = card;
        if cw == 0 || ch == 0 {
            return Err(anyhow!("empty HUD card region"));
        }
        let w = hwnd(window);
        let mut wrect = RECT::default();
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            if GetWindowRect(w, &mut wrect) == 0 {
                return Err(anyhow!("GetWindowRect failed"));
            }
            if ClientToScreen(w, &mut origin) == 0 {
                return Err(anyhow!("ClientToScreen failed"));
            }
            let off_x = origin.x - wrect.left;
            let off_y = origin.y - wrect.top;
            let left = off_x + cx;
            let top = off_y + cy;
            let right = left + cw as i32;
            let bottom = top + ch as i32;
            let rgn = CreateRoundRectRgn(left, top, right, bottom, corner.max(1), corner.max(1));
            if rgn.is_null() {
                return Err(anyhow!("CreateRoundRectRgn failed"));
            }
            if SetWindowRgn(w, rgn, 1) == 0 {
                DeleteObject(rgn as _);
                return Err(anyhow!("SetWindowRgn failed"));
            }
        }
        Ok(())
    }

    /// Borderless, transparent, no-activate tool window clipped to the card.
    pub fn apply_startup(window: isize, card: (i32, i32, u32, u32), corner: i32) -> Result<()> {
        let w = hwnd(window);
        unsafe {
            let style = GetWindowLongPtrW(w, GWL_STYLE) as u32;
            let style = (style
                & !(WS_CAPTION
                    | WS_THICKFRAME
                    | WS_SYSMENU
                    | WS_MINIMIZEBOX
                    | WS_MAXIMIZEBOX
                    | WS_BORDER
                    | WS_DLGFRAME))
                | WS_POPUP;
            SetWindowLongPtrW(w, GWL_STYLE, style as isize);
            let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
            let ex = (ex & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE))
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_NOACTIVATE;
            SetWindowLongPtrW(w, GWL_EXSTYLE, ex as isize);
            SetWindowPos(
                w,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            // DWM otherwise draws a frame/shadow around the full transparent
            // 760x170 window, which looks like an extra translucent window.
            let nc = DWMNCRP_DISABLED;
            DwmSetWindowAttribute(
                w,
                DWMWA_NCRENDERING_POLICY as u32,
                &nc as *const _ as *const _,
                4,
            );
            let no_border: u32 = 0xFFFF_FFFE;
            DwmSetWindowAttribute(
                w,
                DWMWA_BORDER_COLOR as u32,
                &no_border as *const _ as *const _,
                4,
            );
            // Windows 11 would otherwise round the popup's own frame corners,
            // leaving faint corner arcs outside the card region.
            let no_round: DWM_WINDOW_CORNER_PREFERENCE = 1; // DWMWCP_DONOTROUND
            DwmSetWindowAttribute(
                w,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &no_round as *const _ as *const _,
                4,
            );
        }
        set_card_region(window, card, corner)
    }

    pub fn ensure_topmost(window: isize) -> Result<()> {
        let w = hwnd(window);
        unsafe {
            let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
            let ex = ex | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            SetWindowLongPtrW(w, GWL_EXSTYLE, ex as isize);
            let ok = SetWindowPos(
                w,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            if ok == 0 {
                return Err(anyhow!("SetWindowPos failed"));
            }
        }
        Ok(())
    }

    pub fn show_no_activate(window: isize) {
        let w = hwnd(window);
        unsafe {
            ShowWindow(w, SW_SHOWNOACTIVATE);
            SetWindowPos(
                w,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Primary mouse button held, read globally so dragging keeps working
    /// even when the pointer leaves the HUD card.
    pub fn pointer_button_down() -> bool {
        unsafe { (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0 }
    }

    pub fn cursor_position() -> Option<(i32, i32)> {
        let mut point = POINT { x: 0, y: 0 };
        let ok = unsafe { GetCursorPos(&mut point) };
        (ok != 0).then_some((point.x, point.y))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        anchor_in_monitors, card_anchor, card_bounds_logical, card_rect_physical,
        default_position_in, point_in_rect, window_size_logical, MonitorRect, ANCHOR_FROM_BOTTOM,
        HUD_CARD_BOTTOM_MARGIN, HUD_CARD_HEIGHT, HUD_CARD_WIDTH, HUD_COMPACT_HEIGHT,
        HUD_COMPACT_WIDTH, HUD_HEIGHT, HUD_WIDTH,
    };
    use gpui::{point, px, size};
    use palmpad_server::HudPosition;

    #[test]
    fn the_default_position_is_bottom_centre_of_the_monitor() {
        let pos = default_position_in((0, 0, 1920, 1080));
        assert_eq!(pos.x, 580);
        assert_eq!(pos.y, 1080 - 170 - 72);
        let secondary = default_position_in((1920, 0, 1920, 1080));
        assert_eq!(secondary.x, 1920 + 580);
        assert_eq!(secondary.y, 1080 - 170 - 72);
    }

    #[test]
    fn the_card_input_region_matches_the_visible_card() {
        let logical = card_bounds_logical(false);
        assert_eq!(
            f32::from(logical.origin.x),
            (HUD_WIDTH - HUD_CARD_WIDTH) / 2.
        );
        assert_eq!(
            f32::from(logical.origin.y),
            HUD_HEIGHT - HUD_CARD_BOTTOM_MARGIN - HUD_CARD_HEIGHT
        );
        assert_eq!(f32::from(logical.size.width), HUD_CARD_WIDTH);
        assert_eq!(f32::from(logical.size.height), HUD_CARD_HEIGHT);
        assert_eq!(
            card_rect_physical(1.0, false),
            (
                f32::from(logical.origin.x) as i32,
                f32::from(logical.origin.y) as i32,
                HUD_CARD_WIDTH as u32,
                HUD_CARD_HEIGHT as u32
            )
        );
        let scaled = card_rect_physical(2.0, false);
        assert_eq!(scaled.0, f32::from(logical.origin.x) as i32 * 2);
        assert_eq!(scaled.2, HUD_CARD_WIDTH as u32 * 2);
        assert_eq!(scaled.3, HUD_CARD_HEIGHT as u32 * 2);
    }

    #[test]
    fn the_collapsed_pill_is_smaller_and_fills_its_window() {
        assert_eq!(
            window_size_logical(true),
            (HUD_COMPACT_WIDTH, HUD_COMPACT_HEIGHT)
        );
        assert_eq!(window_size_logical(false), (HUD_WIDTH, HUD_HEIGHT));
        let compact = card_bounds_logical(true);
        assert_eq!(f32::from(compact.origin.x), 0.);
        assert_eq!(f32::from(compact.origin.y), 0.);
        assert_eq!(f32::from(compact.size.width), HUD_COMPACT_WIDTH);
        assert_eq!(f32::from(compact.size.height), HUD_COMPACT_HEIGHT);
        assert_eq!(
            card_rect_physical(1.0, true),
            (0, 0, HUD_COMPACT_WIDTH as u32, HUD_COMPACT_HEIGHT as u32)
        );
        // The compact pill sits inside the expanded card's bottom-centre
        // footprint, so hover expansion is seamless.
        let expanded = card_bounds_logical(false);
        assert!(f32::from(compact.size.width) < f32::from(expanded.size.width));
        assert!(f32::from(compact.size.height) < f32::from(expanded.size.height));
    }

    #[test]
    fn monitor_visibility_checks_the_card_anchor() {
        let primary = MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            primary: true,
        };
        let secondary = MonitorRect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
            primary: false,
        };
        let monitors = [primary, secondary];
        assert!(anchor_in_monitors((960, 960), &monitors));
        assert!(anchor_in_monitors((1920 + 960, 960), &monitors));
        // Anchor on a monitor that is no longer connected.
        assert!(!anchor_in_monitors((1920 + 960, 960), &monitors[..1]));
        assert!(!anchor_in_monitors((5000, 100), &monitors));
    }

    #[test]
    fn the_anchor_is_the_card_bottom_centre() {
        let anchor = card_anchor(&HudPosition { x: 0, y: 0 });
        assert_eq!(anchor.0, HUD_WIDTH as i32 / 2);
        assert_eq!(anchor.1, HUD_HEIGHT as i32 - ANCHOR_FROM_BOTTOM as i32);
    }

    #[test]
    fn anchors_on_any_connected_display_are_visible() {
        let display_origin = point(px(1920.), px(0.));
        let display_size = size(px(1920.), px(1080.));
        let inside = point(px(1920. + 380.), px(500.));
        assert!(point_in_rect(
            (f32::from(inside.x) as i32, f32::from(inside.y) as i32),
            display_origin,
            display_size
        ));
        let off_screen = (100, 100);
        assert!(!point_in_rect(off_screen, display_origin, display_size));
    }
}
