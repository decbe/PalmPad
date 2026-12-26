//! The desktop input HUD overlay card: what the window itself draws.
//!
//! The HUD stays as a faint translucent bar (5–10% opacity) even without a
//! preview so it remains discoverable and hoverable. Hovering raises its
//! opacity and reveals the drag/lock controls; the card can be dragged
//! directly on the desktop when unlocked. The matching XShape/input region is
//! limited to the card rectangle in `platform::hud_window`, so the rest of the
//! transparent window still passes clicks through.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    div, px, rgb, AnimationExt, Context, Hsla, IntoElement, MouseButton, Render, SpringAnimation,
    SpringConfig, Window,
};
use gpui_kit::component::StyledExt as _;

#[cfg(target_os = "windows")]
use crate::platform::hud_window::HUD_WIDTH;
use crate::platform::hud_window::{HUD_CARD_BOTTOM_MARGIN, HUD_CARD_HEIGHT, HUD_CARD_WIDTH};

const AUTO_HIDE_AFTER: Duration = Duration::from_secs(15);
/// After the pointer leaves an empty HUD, keep it expanded for this long
/// before collapsing to the small idle pill and lowering opacity.
const COLLAPSE_AFTER: Duration = Duration::from_secs(5);
/// Opacity of the collapsed idle pill (within the 5–10% band).
const IDLE_OPACITY: f32 = 0.06;
/// Opacity while expanded after focus loss but before the 5 s collapse timer.
const GRACE_OPACITY: f32 = 0.10;
/// Opacity while a phone draft preview is visible.
const ACTIVE_OPACITY: f32 = 0.88;
/// Opacity while hovered/dragged so the controls are clearly readable.
const HOVER_OPACITY: f32 = 0.97;

/// The card's visual opacity for the current interaction state. Pure function
/// so the 5–10% idle band is unit-tested without a window.
fn card_opacity(empty: bool, hovered: bool, dragging: bool, collapsed: bool) -> f32 {
    if hovered || dragging {
        HOVER_OPACITY
    } else if empty {
        if collapsed {
            IDLE_OPACITY
        } else {
            GRACE_OPACITY
        }
    } else {
        ACTIVE_OPACITY
    }
}

/// Critically damped spring (ω≈19/s) so opacity changes fade smoothly instead
/// of snapping between idle and hover levels.
const OPACITY_SPRING: SpringConfig = SpringConfig::new(360.0, 38.0, 1.0);

fn opacity_spring(target: f32) -> SpringAnimation<f32> {
    SpringAnimation::new(OPACITY_SPRING)
        .to(target)
        .from(0.0)
        .with_epsilon(0.001)
}

pub struct HudOverlayView {
    text: String,
    hovered: bool,
    dragging: bool,
    locked: bool,
    collapsed: bool,
    /// Set after the first render starts the X11 pointer-hover poll.
    pointer_poll_started: bool,
    /// Bumped on every fresh preview so a pending auto-hide task can tell
    /// whether it is still the newest one.
    generation: u64,
    /// Bumped whenever hover/text cancels a pending 5 s collapse.
    collapse_generation: u64,
    /// Coalesces window-layout updates; the newest transition wins.
    layout_generation: u64,
    /// Ignore transient "pointer left" reports while a resize/move lands.
    hover_settle_until: Option<Instant>,
    /// Brief green "已发送" acknowledgement after a preview clears.
    sent_until: Option<Instant>,
}

impl HudOverlayView {
    pub fn new(locked: bool, initial_text: String, collapsed: bool) -> Self {
        Self {
            text: initial_text,
            hovered: false,
            dragging: false,
            locked,
            collapsed,
            pointer_poll_started: false,
            generation: 0,
            collapse_generation: 0,
            layout_generation: 0,
            hover_settle_until: None,
            sent_until: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn collapsed(&self) -> bool {
        self.collapsed
    }

    fn expand_now(&mut self, cx: &mut Context<Self>) {
        self.collapse_generation += 1;
        if self.collapsed {
            self.collapsed = false;
            self.sync_window_layout(cx);
        }
    }

    /// apply the window geometry change after the current GPUI update finishes:
    /// calling handle.update on the HUD window from inside its own event
    /// dispatch would fail with "window not found". The short timer also
    /// coalesces rapid transitions so only the latest target wins.
    fn sync_window_layout(&mut self, cx: &mut Context<Self>) {
        self.layout_generation += 1;
        self.hover_settle_until = Some(Instant::now() + Duration::from_millis(180));
        let generation = self.layout_generation;
        let hud = cx.global::<crate::app::DesktopApp>().hud.clone();
        let Some(hud) = hud else {
            return;
        };
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
            let Ok(collapsed) = view.update(cx, |view, _| {
                (view.layout_generation == generation).then_some(view.collapsed)
            }) else {
                return;
            };
            let Some(collapsed) = collapsed else {
                return;
            };
            cx.update(|cx| hud.apply_collapsed(cx, collapsed));
        })
        .detach();
    }

    /// When the HUD is (re)enabled without any preview, start as the compact
    /// pill immediately instead of showing the empty expanded grace card.
    pub fn collapse_if_empty(&mut self, cx: &mut Context<Self>) {
        if self.text.trim().is_empty() && !self.collapsed {
            self.collapse_generation += 1;
            self.collapsed = true;
            self.sync_window_layout(cx);
        }
    }

    fn schedule_collapse(&mut self, cx: &mut Context<Self>) {
        if self.collapsed || self.dragging || self.hovered || !self.text.trim().is_empty() {
            tracing::debug!(collapsed = self.collapsed, dragging = self.dragging, hovered = self.hovered, text = %self.text, "collapse not scheduled");
            return;
        }
        tracing::debug!("scheduling input HUD collapse in 5s");
        self.collapse_generation += 1;
        let generation = self.collapse_generation;
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(COLLAPSE_AFTER).await;
            view.update(cx, |view, cx| {
                if view.collapse_generation != generation
                    || view.collapsed
                    || view.dragging
                    || view.hovered
                    || !view.text.trim().is_empty()
                {
                    tracing::debug!(
                        generation,
                        current = view.collapse_generation,
                        collapsed = view.collapsed,
                        dragging = view.dragging,
                        hovered = view.hovered,
                        "collapse timer ignored"
                    );
                    return;
                }
                tracing::debug!("collapsing idle input HUD");
                view.collapsed = true;
                view.sync_window_layout(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A fresh draft preview (or an empty string on commit success).
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        if self.text == text {
            return;
        }
        let was_empty = self.text.trim().is_empty();
        self.text = text;
        let empty = self.text.trim().is_empty();
        if !was_empty && empty {
            self.sent_until = Some(Instant::now() + Duration::from_millis(600));
        }
        if !empty {
            self.collapse_generation += 1;
            if self.collapsed {
                self.collapsed = false;
                self.sync_window_layout(cx);
            }
        } else if !self.collapsed && !self.dragging && !self.hovered {
            self.schedule_collapse(cx);
        }
        if empty || self.dragging {
            cx.notify();
            return;
        }
        // Restart the auto-hide countdown: a stalled connection or an
        // abandoned draft must not sit on the desktop forever.
        self.generation += 1;
        let generation = self.generation;
        cx.spawn(async move |hud, cx| {
            cx.background_executor().timer(AUTO_HIDE_AFTER).await;
            hud.update(cx, |hud, cx| {
                if hud.generation == generation && !hud.dragging {
                    hud.text.clear();
                    hud.schedule_collapse(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn set_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.hovered == hovered {
            return;
        }
        tracing::debug!(
            hovered,
            collapsed = self.collapsed,
            "input HUD hover changed"
        );
        self.hovered = hovered;
        if hovered {
            self.expand_now(cx);
        } else if self.text.trim().is_empty() && !self.dragging && !self.collapsed {
            self.schedule_collapse(cx);
        }
        cx.notify();
    }

    /// Hide the desktop HUD and persist the off switch. Runs after the
    /// current event dispatch: disabling updates this same view (clear text,
    /// collapse), which must not happen re-entrantly from its own listener.
    fn close_hud(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |_view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                if let Err(error) = crate::app::apply_input_hud_enabled(cx, false) {
                    tracing::warn!(%error, "cannot disable the input HUD from its close button");
                }
            });
        })
        .detach();
    }

    fn toggle_locked(&mut self, cx: &mut Context<Self>) {
        self.locked = !self.locked;
        let locked = self.locked;
        let result = {
            let desktop = cx.global_mut::<crate::app::DesktopApp>();
            let mut settings = desktop.shell.settings();
            settings.input_hud.locked = locked;
            desktop.shell.store_settings(settings)
        };
        if let Err(error) = result {
            tracing::warn!(%error, "cannot persist the input HUD lock state");
        }
        cx.notify();
    }

    fn begin_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked || self.dragging {
            return;
        }
        if self.collapsed {
            self.expand_now(cx);
        }
        let raw_id = crate::platform::window_ctl::raw_window_id(window);
        #[cfg(target_os = "linux")]
        let start_position = raw_id.and_then(crate::platform::hud_window::x11::window_position);
        #[cfg(target_os = "windows")]
        let hwnd = crate::platform::window_ctl::raw_hwnd(window);
        #[cfg(target_os = "windows")]
        let scale = window.scale_factor().max(0.01);
        #[cfg(target_os = "windows")]
        let start_position: Option<palmpad_server::HudPosition> = None;
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let start_position = None;
        #[cfg(not(target_os = "windows"))]
        window.start_window_move();
        self.dragging = true;
        cx.notify();
        cx.spawn(async move |view, cx| {
            // Give the WM time to grab the pointer, then wait until Button1 is
            // released. A timeout guarantees the state cannot stick if the
            // compositor moves the window through a different path.
            let deadline = Instant::now() + Duration::from_secs(60);
            // Give the WM time to grab the pointer (X11), then wait until
            // Button1 is released. A timeout guarantees the state cannot stick
            // if the compositor moves the window through a different path.
            #[cfg(target_os = "linux")]
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            #[cfg(target_os = "windows")]
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            #[cfg(target_os = "windows")]
            let mut drag_anchor: Option<(palmpad_server::HudPosition, (i32, i32))> = None;
            loop {
                let still_dragging = view.update(cx, |view, _| view.dragging).unwrap_or(false);
                if !still_dragging {
                    break;
                }
                #[cfg(target_os = "linux")]
                let held = raw_id.is_some()
                    && crate::platform::hud_window::x11::pointer_button1_down().unwrap_or(false);
                #[cfg(target_os = "windows")]
                let held = {
                    // GPUI's start_window_move is a no-op on Windows, so move
                    // the window with the cursor while the button is held. The
                    // anchor is taken after a possible compact->expanded
                    // layout move so the first frame does not jump.
                    if drag_anchor.is_none() {
                        // Wait for a compact->expanded resize to finish so the
                        // anchor is the expanded card origin, not the pill's.
                        let expanded = hwnd
                            .and_then(crate::platform::hud_window::win::client_geometry)
                            .is_some_and(|(_, _, width, _)| {
                                width as f32 + 2.0 >= HUD_WIDTH * scale
                            });
                        if expanded {
                            let origin = hwnd.and_then(|handle| {
                                crate::platform::hud_window::win::window_position(handle, scale)
                            });
                            let cursor = crate::platform::hud_window::win::cursor_position();
                            if let (Some(origin), Some(cursor)) = (origin, cursor) {
                                drag_anchor = Some((origin, cursor));
                            }
                        }
                    }
                    if let (Some(handle), Some((origin, cursor_start))) = (hwnd, drag_anchor) {
                        if let Some((cursor_x, cursor_y)) =
                            crate::platform::hud_window::win::cursor_position()
                        {
                            let px_x = (origin.x as f32 * scale).round() as i32
                                + (cursor_x - cursor_start.0);
                            let px_y = (origin.y as f32 * scale).round() as i32
                                + (cursor_y - cursor_start.1);
                            let _ = crate::platform::hud_window::win::move_window_client(
                                handle, px_x, px_y,
                            );
                        }
                    }
                    crate::platform::hud_window::win::pointer_button_down()
                };
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                let held = false;
                if !held || Instant::now() >= deadline {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
            #[cfg(target_os = "windows")]
            let start_position = drag_anchor.map(|(origin, _)| origin).or(start_position);
            view.update(cx, |view, cx| view.finish_drag(raw_id, start_position, cx))
                .ok();
        })
        .detach();
    }

    fn finish_drag(
        &mut self,
        raw_id: Option<u32>,
        start_position: Option<palmpad_server::HudPosition>,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        #[cfg(target_os = "linux")]
        let position = raw_id
            .and_then(crate::platform::hud_window::x11::window_position)
            .or_else(|| {
                let hud = cx.global::<crate::app::DesktopApp>().hud.clone();
                hud.and_then(|hud| hud.physical_position(&mut *cx))
            });
        #[cfg(target_os = "windows")]
        let position = {
            let _ = raw_id;
            let hud = cx.global::<crate::app::DesktopApp>().hud.clone();
            hud.and_then(|hud| hud.physical_position(&mut *cx))
        };
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let position = {
            let _ = raw_id;
            None
        };
        if let Some(pos) = position {
            // A click without movement must not turn the default position into
            // a persisted custom one.
            let moved = start_position != Some(pos);
            if moved && crate::platform::hud_window::HudWindow::position_visible(&*cx, &pos) {
                let desktop = cx.global_mut::<crate::app::DesktopApp>();
                let mut settings = desktop.shell.settings();
                if settings.input_hud.position != Some(pos) {
                    settings.input_hud.position = Some(pos);
                    if let Err(error) = desktop.shell.store_settings(settings) {
                        tracing::warn!(%error, "cannot persist the input HUD position");
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(id) = raw_id {
            let _ = crate::platform::hud_window::x11::ensure_topmost(id);
        }
        #[cfg(target_os = "windows")]
        {
            let hud = cx.global::<crate::app::DesktopApp>().hud.clone();
            if let Some(hud) = hud {
                hud.assert_topmost(&mut *cx);
            }
        }
        if self.text.trim().is_empty() && !self.hovered {
            self.schedule_collapse(cx);
        }
        cx.notify();
    }
}

impl Default for HudOverlayView {
    fn default() -> Self {
        Self::new(false, String::new(), false)
    }
}

impl Render for HudOverlayView {
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.pointer_poll_started {
            self.pointer_poll_started = true;
            // GPUI's X11 Enter/Leave delivery is not reliable with an XShape
            // input region, so poll the pointer against the current card
            // rectangle. This also detects hover on the compact pill to
            // expand it, and clears hover when the pointer leaves.
            #[cfg(target_os = "linux")]
            if let Some(raw_id) = crate::platform::window_ctl::raw_window_id(window) {
                let scale = window.scale_factor();
                cx.spawn(async move |view, cx| loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(90))
                        .await;
                    let Ok(collapsed) = view.update(cx, |view, _| view.collapsed) else {
                        break;
                    };
                    let rect = crate::platform::hud_window::card_rect_physical(scale, collapsed);
                    let Some(hovered) =
                        crate::platform::hud_window::x11::pointer_over_card(raw_id, rect)
                    else {
                        // Unmapping (HUD disabled) can make the coordinate
                        // lookup fail temporarily; only stop once the raw
                        // window is really gone.
                        if !crate::platform::hud_window::x11::window_exists(raw_id) {
                            break;
                        }
                        continue;
                    };
                    let alive = view
                        .update(cx, |view, cx| view.set_hovered(hovered, cx))
                        .is_ok();
                    if !alive {
                        break;
                    }
                })
                .detach();
            }
        }

        let empty = self.text.trim().is_empty();
        let opacity = card_opacity(empty, self.hovered, self.dragging, self.collapsed);
        let locked = self.locked;
        let p = crate::ui::theme::Palette::current(cx);
        let hover_bg = Hsla {
            h: 0.615,
            s: 0.045,
            l: 0.082,
            a: 0.85,
        };
        let just_sent = self.sent_until.is_some_and(|until| Instant::now() < until);

        if self.collapsed {
            // Compact 180×52 pill filling its small window; stays faint and
            // expands on hover via the pointer poll / on_hover listener.
            #[cfg_attr(target_os = "linux", allow(unused_mut))]
            let mut compact = div()
                .id("hud-compact")
                .size_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap_2()
                .rounded(px(16.))
                .bg(hover_bg)
                .border_1()
                .border_color(gpui::Hsla::from(rgb(0xffffff)).opacity(0.12))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| view.begin_drag(window, cx)),
                )
                .child(div().size(px(6.)).rounded_full().bg(p.ok))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(gpui::Hsla::from(rgb(0x9a9aa0)))
                        .child("PalmPad"),
                );
            // On X11 the pointer poll is authoritative (GPUI hover events
            // are unreliable with an XShape input region).
            #[cfg(not(target_os = "linux"))]
            {
                compact = compact.on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                    view.set_hovered(*hovered, cx);
                }));
            }
            let root = div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(compact);
            return root
                .with_spring("hud-opacity", opacity_spring(opacity), |element, value| {
                    element.opacity(value)
                })
                .into_any_element();
        }

        let show_controls = self.hovered || self.dragging;
        let border = if self.dragging {
            p.accent.opacity(0.65)
        } else if self.hovered {
            gpui::Hsla::from(rgb(0xffffff)).opacity(0.24)
        } else {
            gpui::Hsla::from(rgb(0xffffff)).opacity(0.12)
        };

        let label = if just_sent {
            "已发送 ✓"
        } else if self.dragging {
            "拖动中 · 松开保存位置"
        } else if locked && self.hovered {
            "位置已锁定 · 点击解锁"
        } else if self.hovered {
            "按住卡片拖动调整位置"
        } else if !empty {
            "手机输入中…"
        } else {
            "实时输入预览"
        };
        let body = if !empty {
            self.text.clone()
        } else if self.hovered || self.dragging {
            if locked {
                "位置已锁定，点击右上角解锁后可拖动".to_string()
            } else {
                "按住卡片拖动到想要的位置".to_string()
            }
        } else {
            String::new()
        };

        let mut header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("hud-drag-head")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .when(!locked, |drag| drag.cursor_pointer())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, window, cx| view.begin_drag(window, cx)),
                    )
                    .child(div().size(px(6.)).rounded_full().bg(if just_sent {
                        p.ok
                    } else {
                        p.accent
                    }))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(if just_sent {
                                p.ok
                            } else {
                                gpui::Hsla::from(rgb(0x9a9aa0))
                            })
                            .child(label),
                    ),
            );
        if show_controls {
            header = header.child(
                div()
                    .id("hud-lock")
                    .cursor_pointer()
                    .flex_none()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .bg(if locked {
                        p.accent.opacity(0.22)
                    } else {
                        gpui::Hsla::from(rgb(0xffffff)).opacity(0.12)
                    })
                    .text_color(if locked {
                        p.accent
                    } else {
                        gpui::Hsla::from(rgb(0xe5e5ea))
                    })
                    .text_size(px(10.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| view.toggle_locked(cx)),
                    )
                    .child(if locked { "解锁" } else { "锁定" }),
            );
            header = header.child(
                div()
                    .id("hud-close")
                    .cursor_pointer()
                    .flex_none()
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(7.))
                    .bg(gpui::Hsla::from(rgb(0xffffff)).opacity(0.12))
                    .text_color(gpui::Hsla::from(rgb(0xe5e5ea)))
                    .text_size(px(10.))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| view.close_hud(cx)),
                    )
                    .child("关闭"),
            );
        }

        let mut card = div()
            .id("hud-card")
            .v_flex()
            .w(px(HUD_CARD_WIDTH))
            .h(px(HUD_CARD_HEIGHT))
            .gap_1()
            .px(px(20.))
            .py(px(12.))
            .rounded(px(18.))
            .bg(hover_bg)
            .border_1()
            .border_color(border);
        #[cfg(not(target_os = "linux"))]
        {
            card = card.on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                view.set_hovered(*hovered, cx);
            }));
        }
        if self.dragging {
            card = card.border_dashed();
        }
        card = card.child(header).child(
            div()
                .id("hud-drag-body")
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .justify_end()
                .when(!locked, |drag| drag.cursor_pointer())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| view.begin_drag(window, cx)),
                )
                .child(
                    div()
                        .text_size(px(19.))
                        .text_color(rgb(0xf4f6fa))
                        .line_height(px(26.))
                        .child(body),
                ),
        );

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .pb(px(HUD_CARD_BOTTOM_MARGIN))
            .child(card);
        root.with_spring("hud-opacity", opacity_spring(opacity), |element, value| {
            element.opacity(value)
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{card_opacity, ACTIVE_OPACITY, GRACE_OPACITY, HOVER_OPACITY, IDLE_OPACITY};

    #[test]
    fn idle_hud_is_transparent_but_visible() {
        let collapsed = card_opacity(true, false, false, true);
        assert_eq!(collapsed, IDLE_OPACITY);
        let grace = card_opacity(true, false, false, false);
        assert_eq!(grace, GRACE_OPACITY);
        assert!((0.05..=0.10).contains(&collapsed));
        assert!((0.05..=0.10).contains(&grace));
        // Collapsing after the 5 s grace lowers opacity further.
        assert!(collapsed < grace);
    }

    #[test]
    fn preview_and_hover_raise_opacity() {
        assert_eq!(card_opacity(false, false, false, false), ACTIVE_OPACITY);
        assert_eq!(card_opacity(true, true, false, true), HOVER_OPACITY);
        assert_eq!(card_opacity(false, false, true, false), HOVER_OPACITY);
        assert!(card_opacity(true, false, false, true) < card_opacity(false, false, false, false));
        assert!(card_opacity(false, false, false, false) < card_opacity(true, true, false, false));
    }
}
