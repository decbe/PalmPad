//! Orange/gray Apple-minimal design tokens, layered over gpui-component's
//! Theme so every stock control picks the PalmPad palette automatically.
//!
//! The values are the exact ones the WebView shell shipped (style.css), for
//! both the light and dark palettes. gpui-component's `ThemeMode` is binary
//! (Light/Dark); "follow system" is implemented one level up by syncing with
//! the platform appearance instead of a third enum value.

use gpui::{hsla, px, rgb, App, Hsla};
use gpui_kit::component::theme::{Theme, ThemeMode};

/// The palette for one appearance mode.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Hsla,
    pub surface: Hsla,
    pub fill: Hsla,
    pub surface_3: Hsla,
    pub ink: Hsla,
    pub ink_2: Hsla,
    pub muted: Hsla,
    pub line: Hsla,
    pub line_2: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub accent_ink: Hsla,
    pub warn: Hsla,
    pub warn_soft: Hsla,
    pub warn_line: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub danger_line: Hsla,
    pub ok: Hsla,
}

pub fn palette(mode: ThemeMode) -> Palette {
    let dark = matches!(mode, ThemeMode::Dark);
    if dark {
        Palette {
            bg: rgb(0x0b0b0c).into(),
            surface: rgb(0x1c1c1e).into(),
            fill: rgb(0x2c2c2e).into(),
            surface_3: rgb(0x3a3a3c).into(),
            ink: rgb(0xf5f5f7).into(),
            ink_2: rgb(0xc7c7cc).into(),
            muted: rgb(0x8e8e93).into(),
            line: hsla(0., 0., 0.335, 0.36),
            line_2: hsla(0., 0., 0.335, 0.6),
            accent: rgb(0xff9f0a).into(),
            accent_hover: rgb(0xffb340).into(),
            accent_soft: hsla(0.105, 1., 0.525, 0.16),
            accent_ink: rgb(0xffffff).into(),
            warn: rgb(0xffd60a).into(),
            warn_soft: hsla(0.128, 1., 0.575, 0.14),
            warn_line: hsla(0.128, 1., 0.575, 0.3),
            danger: rgb(0xff453a).into(),
            danger_soft: hsla(0.012, 0.9, 0.61, 0.14),
            danger_line: hsla(0.012, 0.9, 0.61, 0.32),
            ok: rgb(0xff9f0a).into(),
        }
    } else {
        Palette {
            bg: rgb(0xf5f5f7).into(),
            surface: rgb(0xffffff).into(),
            fill: rgb(0xf2f2f7).into(),
            surface_3: rgb(0xe5e5ea).into(),
            ink: rgb(0x1d1d1f).into(),
            ink_2: rgb(0x48484a).into(),
            muted: rgb(0x6e6e73).into(),
            line: hsla(0., 0., 0.247, 0.12),
            line_2: hsla(0., 0., 0.247, 0.24),
            accent: rgb(0xea580c).into(),
            accent_hover: rgb(0xc2410c).into(),
            accent_soft: hsla(0.053, 0.9, 0.484, 0.12),
            accent_ink: rgb(0xffffff).into(),
            warn: rgb(0xb45309).into(),
            warn_soft: hsla(0.072, 0.9, 0.371, 0.1),
            warn_line: hsla(0.072, 0.9, 0.371, 0.26),
            danger: rgb(0xd70015).into(),
            danger_soft: hsla(0.983, 1., 0.42, 0.09),
            danger_line: hsla(0.983, 1., 0.42, 0.24),
            ok: rgb(0xea580c).into(),
        }
    }
}

impl Palette {
    /// The palette for the currently active appearance.
    pub fn current(cx: &App) -> Palette {
        palette(Theme::global(cx).mode)
    }
}

/// Map the PalmPad palette onto the global gpui-component theme, so stock
/// Buttons / Inputs / Switches / Dialogs all render Apple-minimal orange.
pub fn apply_theme(mode: ThemeMode, cx: &mut App) {
    let dark = matches!(mode, ThemeMode::Dark);
    let p = palette(mode);
    Theme::change(mode, None, cx);
    let theme = Theme::global_mut(cx);
    let colors = &mut theme.colors;
    colors.background = p.bg;
    colors.foreground = p.ink;
    colors.popover = p.surface;
    colors.popover_foreground = p.ink;
    colors.secondary = p.fill;
    colors.secondary_hover = p.surface_3;
    colors.secondary_active = p.surface_3;
    colors.secondary_foreground = p.ink;
    colors.border = p.line;
    colors.ring = p.accent;
    colors.muted = p.fill;
    colors.muted_foreground = p.muted;
    colors.primary = p.accent;
    colors.primary_hover = p.accent_hover;
    colors.primary_active = p.accent_hover;
    colors.primary_foreground = p.accent_ink;
    colors.accent = p.accent_soft;
    colors.accent_foreground = p.accent;
    colors.danger = p.danger;
    colors.danger_hover = p.danger.opacity(0.9);
    colors.danger_foreground = p.accent_ink;
    colors.success = p.ok;
    colors.success_foreground = p.accent_ink;
    colors.warning = p.warn;
    colors.warning_foreground = p.accent_ink;
    colors.input = p.surface;
    colors.caret = p.accent;
    colors.selection = p.accent_soft;
    colors.link = p.accent_hover;
    colors.title_bar = if dark { p.surface } else { p.bg };
    colors.sidebar = if dark { p.surface } else { p.bg };
    colors.sidebar_foreground = p.ink;
    colors.sidebar_border = p.line;
    colors.sidebar_accent = p.accent_soft;
    colors.sidebar_accent_foreground = p.accent;
    theme.radius = px(10.);
    theme.radius_lg = px(18.);
    theme.shadow = true;
}
