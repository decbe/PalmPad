#![allow(dead_code)]
//! Cursor compositing geometry and "already baked into the texture" tracking.
//!
//! Windows DXGI Desktop Duplication and GDI `BitBlt` capture the desktop
//! without the mouse cursor: it lives on a separate hardware pointer plane (or
//! is drawn on top by DWM). The capture backend therefore has to draw it into
//! the frame itself, the same way the Linux PipeWire backend composites the
//! portal cursor sprite. This module holds the arithmetic so it can be tested
//! without a Windows host.

/// Largest cursor patch we composite. Larger cursors (accessibility sizes)
/// generally also mean DWM renders the cursor into the desktop texture.
pub(crate) const CURSOR_PATCH_DIM: u32 = 256;

/// Tracks whether DXGI renders the cursor into the desktop texture.
///
/// A normal Windows desktop draws the cursor on the hardware pointer plane, so
/// the duplicated texture does not contain it and the host must draw it.
/// Software cursor modes (mouse trails, accessibility cursor size / indicator
/// / type) make DWM draw the cursor into the desktop instead; drawing it again
/// would show two cursors. DXGI's `LastMouseUpdateTime` / `PointerPosition`
/// tell us which mode is active.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CursorBakeState {
    saw_hw_pointer: bool,
    sw_cursor_observed: bool,
    sw_hidden_streak: u8,
}

impl CursorBakeState {
    /// Folds one DXGI frame's pointer metadata into the state and reports
    /// whether the cursor is already part of the desktop texture.
    pub(crate) fn cursor_baked_in_texture(
        &mut self,
        last_mouse_update: i64,
        pointer_visible: bool,
        cursor_showing: bool,
        sw_cursor_likely: bool,
        desktop_present: bool,
    ) -> bool {
        if last_mouse_update != 0 {
            if pointer_visible {
                self.saw_hw_pointer = true;
                self.sw_cursor_observed = false;
                self.sw_hidden_streak = 0;
            } else if cursor_showing {
                if sw_cursor_likely {
                    self.saw_hw_pointer = false;
                    self.sw_cursor_observed = true;
                    self.sw_hidden_streak = 2;
                } else if desktop_present {
                    self.sw_hidden_streak = self.sw_hidden_streak.saturating_add(1);
                    if self.sw_hidden_streak >= 2 {
                        self.saw_hw_pointer = false;
                        self.sw_cursor_observed = true;
                    }
                }
            } else {
                self.sw_hidden_streak = 0;
            }
        }
        // `SendInput` and cross-adapter virtual displays can leave
        // `LastMouseUpdateTime == 0` without baking the cursor in.
        let hw_pointer_visible =
            self.saw_hw_pointer || (!self.sw_cursor_observed && !sw_cursor_likely);
        cursor_showing && !hw_pointer_visible
    }
}

/// Where the cursor bitmap lands in a captured frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CursorPlacement {
    /// Top-left of the clipped patch in the output frame.
    pub(crate) patch_left: i32,
    pub(crate) patch_top: i32,
    pub(crate) patch_width: u32,
    pub(crate) patch_height: u32,
    /// Icon origin relative to the patch origin; negative when clipped.
    pub(crate) draw_x: i32,
    pub(crate) draw_y: i32,
    /// Explicit icon size for `DrawIconEx`; 0 keeps the native size.
    pub(crate) draw_width: i32,
    pub(crate) draw_height: i32,
}

fn scale_coord(value: i64, from: u32, to: u32) -> i64 {
    if from == 0 || from == to {
        return value;
    }
    let num = value * i64::from(to);
    (num + i64::from(from) / 2).div_euclid(i64::from(from))
}

/// Maps the cursor tip from virtual-desktop screen coordinates into the
/// post-rotation frame and clips the cursor bitmap against the frame edge.
///
/// `pre_rotation_frame` is the captured texture size before any display
/// rotation is applied, so scaled captures scale the cursor and hotspot with
/// the desktop. `rotation_quarter_turns` uses the same clockwise quarter-turn
/// convention as `rotate_frame` (1 = 90°).
#[allow(clippy::too_many_arguments)]
pub(crate) fn cursor_placement(
    cursor_x: i32,
    cursor_y: i32,
    monitor_origin: (i32, i32),
    monitor_size: (u32, u32),
    pre_rotation_frame: (u32, u32),
    rotation_quarter_turns: u8,
    hotspot: (i32, i32),
    cursor_size: (i32, i32),
) -> Option<CursorPlacement> {
    if monitor_size.0 == 0
        || monitor_size.1 == 0
        || pre_rotation_frame.0 == 0
        || pre_rotation_frame.1 == 0
        || cursor_size.0 <= 0
        || cursor_size.1 <= 0
    {
        return None;
    }
    let pre_w = i64::from(pre_rotation_frame.0);
    let pre_h = i64::from(pre_rotation_frame.1);

    // Tip in the (possibly scaled) texture before rotation.
    let rel_x = i64::from(cursor_x) - i64::from(monitor_origin.0);
    let rel_y = i64::from(cursor_y) - i64::from(monitor_origin.1);
    let tip_x = scale_coord(rel_x, monitor_size.0, pre_rotation_frame.0);
    let tip_y = scale_coord(rel_y, monitor_size.1, pre_rotation_frame.1);

    let scaled = monitor_size != pre_rotation_frame;
    let (icon_w, icon_h) = if scaled {
        (
            i32::try_from(scale_coord(
                i64::from(cursor_size.0),
                monitor_size.0,
                pre_rotation_frame.0,
            ))
            .ok()?
            .max(1),
            i32::try_from(scale_coord(
                i64::from(cursor_size.1),
                monitor_size.1,
                pre_rotation_frame.1,
            ))
            .ok()?
            .max(1),
        )
    } else {
        cursor_size
    };
    let (hot_x, hot_y) = if scaled {
        (
            i32::try_from(scale_coord(
                i64::from(hotspot.0),
                monitor_size.0,
                pre_rotation_frame.0,
            ))
            .ok()?
            .clamp(0, icon_w - 1),
            i32::try_from(scale_coord(
                i64::from(hotspot.1),
                monitor_size.1,
                pre_rotation_frame.1,
            ))
            .ok()?
            .clamp(0, icon_h - 1),
        )
    } else {
        hotspot
    };

    let rot = rotation_quarter_turns % 4;
    let (out_w, out_h) = match rot {
        1 | 3 => (pre_h, pre_w),
        _ => (pre_w, pre_h),
    };
    let (tx, ty) = match rot {
        0 => (tip_x, tip_y),
        1 => (pre_h - 1 - tip_y, tip_x),
        2 => (pre_w - 1 - tip_x, pre_h - 1 - tip_y),
        _ => (tip_y, pre_w - 1 - tip_x),
    };
    let draw_x = tx - i64::from(hot_x);
    let draw_y = ty - i64::from(hot_y);

    let left = draw_x.max(0);
    let top = draw_y.max(0);
    let right = (draw_x + i64::from(icon_w)).min(out_w);
    let bottom = (draw_y + i64::from(icon_h)).min(out_h);
    if right <= left || bottom <= top {
        return None;
    }
    let patch_width = u32::try_from(right - left).ok()?;
    let patch_height = u32::try_from(bottom - top).ok()?;
    if patch_width > CURSOR_PATCH_DIM || patch_height > CURSOR_PATCH_DIM {
        return None;
    }

    Some(CursorPlacement {
        patch_left: i32::try_from(left).ok()?,
        patch_top: i32::try_from(top).ok()?,
        patch_width,
        patch_height,
        draw_x: i32::try_from(draw_x - left).ok()?,
        draw_y: i32::try_from(draw_y - top).ok()?,
        draw_width: if scaled && icon_w != cursor_size.0 {
            icon_w
        } else {
            0
        },
        draw_height: if scaled && icon_h != cursor_size.1 {
            icon_h
        } else {
            0
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_to_one_places_the_hotspot_at_the_cursor_tip() {
        let p = cursor_placement(
            100,
            50,
            (0, 0),
            (1920, 1080),
            (1920, 1080),
            0,
            (1, 1),
            (32, 32),
        )
        .unwrap();
        assert_eq!(p.patch_left, 99);
        assert_eq!(p.patch_top, 49);
        assert_eq!((p.patch_width, p.patch_height), (32, 32));
        assert_eq!((p.draw_x, p.draw_y), (0, 0));
        assert_eq!((p.draw_width, p.draw_height), (0, 0));
    }

    #[test]
    fn negative_monitor_origins_are_relative_to_that_monitor() {
        let p = cursor_placement(
            -1900,
            100,
            (-1920, 0),
            (1920, 1080),
            (1920, 1080),
            0,
            (1, 1),
            (32, 32),
        )
        .unwrap();
        assert_eq!((p.patch_left, p.patch_top), (19, 99));
    }

    #[test]
    fn a_cursor_crossing_the_frame_edge_is_clipped() {
        let p = cursor_placement(
            0,
            0,
            (0, 0),
            (1920, 1080),
            (1920, 1080),
            0,
            (1, 1),
            (32, 32),
        )
        .unwrap();
        assert_eq!((p.patch_left, p.patch_top), (0, 0));
        assert_eq!((p.patch_width, p.patch_height), (31, 31));
        assert_eq!((p.draw_x, p.draw_y), (-1, -1));
    }

    #[test]
    fn a_cursor_fully_outside_the_frame_is_skipped() {
        assert!(cursor_placement(
            -100,
            -100,
            (0, 0),
            (1920, 1080),
            (1920, 1080),
            0,
            (1, 1),
            (32, 32),
        )
        .is_none());
    }

    #[test]
    fn quarter_turns_map_the_tip_and_frame_dimensions() {
        let p = cursor_placement(10, 20, (0, 0), (100, 50), (100, 50), 1, (0, 0), (8, 8)).unwrap();
        // 90° clockwise: (x, y) -> (height - 1 - y, x) = (50 - 1 - 20, 10).
        assert_eq!((p.patch_left, p.patch_top), (29, 10));
        assert_eq!((p.draw_x, p.draw_y), (0, 0));

        let p = cursor_placement(10, 20, (0, 0), (100, 50), (100, 50), 3, (0, 0), (8, 8)).unwrap();
        // 270°: (x, y) -> (y, width - 1 - x) = (20, 89).
        assert_eq!((p.patch_left, p.patch_top), (20, 89));
    }

    #[test]
    fn downscaled_frames_scale_cursor_and_hotspot() {
        let p = cursor_placement(
            900,
            600,
            (0, 0),
            (1920, 1080),
            (1280, 720),
            0,
            (2, 2),
            (32, 32),
        )
        .unwrap();
        assert_eq!((p.patch_left, p.patch_top), (599, 399));
        assert_eq!((p.patch_width, p.patch_height), (21, 21));
        assert_eq!((p.draw_x, p.draw_y), (0, 0));
        assert_eq!((p.draw_width, p.draw_height), (21, 21));
    }

    #[test]
    fn hardware_cursor_is_not_baked_by_default() {
        let mut state = CursorBakeState::default();
        assert!(!state.cursor_baked_in_texture(0, false, true, false, true));
    }

    #[test]
    fn software_cursor_mode_is_baked_unless_a_hardware_pointer_appears() {
        let mut state = CursorBakeState::default();
        assert!(state.cursor_baked_in_texture(0, false, true, true, true));
        // A real pointer update with `Visible` flips back to the hardware plane.
        assert!(!state.cursor_baked_in_texture(1, true, true, true, true));
        // Two hidden-pointer desktop updates mean DWM is drawing the cursor.
        assert!(!state.cursor_baked_in_texture(2, false, true, false, true));
        assert!(state.cursor_baked_in_texture(3, false, true, false, true));
    }
}
