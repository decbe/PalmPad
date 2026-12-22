//! Orange/gray Apple-minimal design tokens, layered over gpui-component's
//! Theme so every stock control picks the PalmPad palette automatically.
//!
//! The values are the exact ones the WebView shell shipped (style.css), for
//! both the light and dark palettes. gpui-component's `ThemeMode` is binary
//! (Light/Dark); "follow system" is implemented one level up by syncing with
//! the platform appearance instead of a third enum value.

use gpui::{hsla, px, rgb, App, Hsla};
use gpui_kit::component::theme::{Theme, ThemeMode};

/// Type scale, Apple-minimal: seven steps, no one-off sizes. 11 is only for
/// pills and count badges; 12 carries hints and subtitles; 13 is the body
/// size set on the shell root; 40 exists solely for the SAS pairing code.
pub const TEXT_BADGE: f32 = 11.;
pub const TEXT_HINT: f32 = 12.;
pub const TEXT_BODY: f32 = 13.;
pub const TEXT_TITLE: f32 = 15.;
pub const TEXT_HEADLINE: f32 = 17.;
pub const TEXT_PAGE: f32 = 22.;
pub const TEXT_SAS: f32 = 40.;

/// Corner radii: chips and segmented options (SM), rows and buttons (MD =
/// `theme.radius`), inset surfaces like stat tiles (LG), cards and modals
/// (XL = `theme.radius_lg`), pills and progress bars (FULL).
pub const RADIUS_SM: f32 = 8.;
pub const RADIUS_MD: f32 = 10.;
pub const RADIUS_LG: f32 = 14.;
pub const RADIUS_XL: f32 = 18.;
pub const RADIUS_FULL: f32 = 999.;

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

/// The UI font family: bundled Inter for Latin glyphs and digits (see
/// `register_bundled_fonts`), with CJK falling through to the platform's
/// system fonts. Switch to `".SystemUIFont"` here to drop the bundled font.
pub const UI_FONT_FAMILY: &str = "Inter";

/// The resolved monospace family picked by gpui-component's probe (Noto Sans
/// Mono / Liberation Mono / DejaVu Sans Mono on Linux; Menlo / Consolas
/// elsewhere). Use this everywhere mono text is rendered instead of naming a
/// font the machine may not have.
pub fn mono_font_family(cx: &App) -> gpui::SharedString {
    Theme::global(cx).mono_font_family.clone()
}

/// Map the PalmPad palette onto the global gpui-component theme, so stock
/// Buttons / Inputs / Switches / Dialogs all render Apple-minimal orange.
pub fn apply_theme(mode: ThemeMode, cx: &mut App) {
    let dark = matches!(mode, ThemeMode::Dark);
    let p = palette(mode);
    Theme::change(mode, None, cx);
    let theme = Theme::global_mut(cx);
    let colors = &mut theme.colors;
    theme.font_family = UI_FONT_FAMILY.into();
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
    theme.radius = px(RADIUS_MD);
    theme.radius_lg = px(RADIUS_XL);
    theme.shadow = true;
}
