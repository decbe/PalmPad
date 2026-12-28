//! Quiet-utility design tokens layered over gpui-component's Theme so every
//! stock control picks the PalmPad palette automatically.
//!
//! Appearance (`ThemeMode`) and accent (`AccentTheme`) are two orthogonal
//! dimensions. Semantic colors (ok / warn / danger) are fixed and never follow
//! the accent. Every accent in every mode clears WCAG AA (>= 4.5:1) for both
//! filled-button text and accent text on the page background.

use std::sync::atomic::{AtomicU8, Ordering};

use gpui::{px, rgb, App, Hsla};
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

/// The three restrained, WCAG-AA-verified accent palettes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AccentTheme {
    /// Apple blue — the default (macOS Sequoia / iOS).
    #[default]
    Cupertino,
    /// Graphite monochrome — Linear / Vercel.
    Graphite,
    /// Sage green — Pixel / Notion, easy on the eyes for long sessions.
    Sage,
}

impl AccentTheme {
    pub const ALL: [AccentTheme; 3] = [
        AccentTheme::Cupertino,
        AccentTheme::Graphite,
        AccentTheme::Sage,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AccentTheme::Cupertino => "cupertino",
            AccentTheme::Graphite => "graphite",
            AccentTheme::Sage => "sage",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cupertino" => Some(AccentTheme::Cupertino),
            "graphite" => Some(AccentTheme::Graphite),
            "sage" => Some(AccentTheme::Sage),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AccentTheme::Cupertino => "苹果蓝",
            AccentTheme::Graphite => "石墨黑",
            AccentTheme::Sage => "鼠尾草",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            AccentTheme::Cupertino => "Apple 蓝 · 清澈专业",
            AccentTheme::Graphite => "极致单色 · 克制",
            AccentTheme::Sage => "柔和自然 · 护眼",
        }
    }

    /// The accent solid color, for swatches.
    pub fn swatch(self, dark: bool) -> u32 {
        match (self, dark) {
            (AccentTheme::Cupertino, false) => 0x0066CC,
            (AccentTheme::Cupertino, true) => 0x409CFF,
            (AccentTheme::Graphite, false) => 0x18181B,
            (AccentTheme::Graphite, true) => 0xF4F4F5,
            (AccentTheme::Sage, false) => 0x2D6A5A,
            (AccentTheme::Sage, true) => 0x6FBFA6,
        }
    }
}

/// The palette for one appearance mode and accent theme.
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
    /// Legible accent-colored text on light/dark/soft surfaces.
    pub accent_text: Hsla,
    /// Foreground on a solid accent fill (auto-switches to dark ink in dark mode).
    pub accent_ink: Hsla,
    pub warn: Hsla,
    pub warn_soft: Hsla,
    pub warn_line: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub danger_line: Hsla,
    pub ok: Hsla,
    pub ok_soft: Hsla,
    pub ok_line: Hsla,
    /// Foreground on a solid semantic fill (white in light, dark ink in dark).
    pub on_semantic: Hsla,
    /// Touchpad surface and dot grid.
    pub pad: Hsla,
    pub pad_dot: Hsla,
}

static ACTIVE_ACCENT: AtomicU8 = AtomicU8::new(0);

#[inline]
fn color(hex: u32, alpha: f32) -> Hsla {
    let base: Hsla = rgb(hex).into();
    base.opacity(alpha)
}

pub fn palette(mode: ThemeMode, accent: AccentTheme) -> Palette {
    let dark = matches!(mode, ThemeMode::Dark);
    // Neutral surface ladder: Apple greys for every accent.
    let (bg, surface, fill, surface_3, ink, ink_2, muted, line_a, line2_a, pad, pad_dot) = if dark {
        (
            0x0B0B0C, 0x1C1C1E, 0x2C2C2E, 0x3A3A3C, 0xF5F5F7, 0xC7C7CC, 0x8E8E93, 0.10, 0.20,
            0x121418, 0x2A2F3A,
        )
    } else {
        (
            0xF5F5F7, 0xFFFFFF, 0xF2F2F7, 0xE5E5EA, 0x1D1D1F, 0x48484A, 0x6E6E73, 0.10, 0.20,
            0xECEEF2, 0xCFD5DF,
        )
    };

    // Fixed semantic colors, independent of the accent.
    let (
        ok,
        ok_soft_a,
        ok_line_a,
        warn,
        warn_soft_a,
        warn_line_a,
        danger,
        danger_soft_a,
        danger_line_a,
    ) = if dark {
        (
            0x34C759, 0.14, 0.30, 0xF5B82E, 0.14, 0.30, 0xFF5C52, 0.14, 0.30,
        )
    } else {
        (
            0x16794B, 0.10, 0.24, 0xA16207, 0.10, 0.24, 0xC81E1E, 0.08, 0.22,
        )
    };

    // Accent tokens per theme × mode.
    let (accent_hex, hover_hex, text_hex, ink_hex, soft_rgb, soft_a) = match (accent, dark) {
        (AccentTheme::Cupertino, false) => (0x0066CC, 0x0055B3, 0x0055B3, 0xFFFFFF, 0x0066CC, 0.10),
        (AccentTheme::Cupertino, true) => (0x409CFF, 0x66B2FF, 0x66B2FF, 0x0A0A0C, 0x409CFF, 0.16),
        (AccentTheme::Graphite, false) => (0x18181B, 0x27272A, 0x18181B, 0xFFFFFF, 0x18181B, 0.08),
        (AccentTheme::Graphite, true) => (0xF4F4F5, 0xE4E4E7, 0xE4E4E7, 0x09090B, 0xF4F4F5, 0.14),
        (AccentTheme::Sage, false) => (0x2D6A5A, 0x235347, 0x235347, 0xFFFFFF, 0x2D6A5A, 0.10),
        (AccentTheme::Sage, true) => (0x6FBFA6, 0x8ED1BC, 0x8ED1BC, 0x0B1613, 0x6FBFA6, 0.16),
    };

    let line_rgb = if dark { 0xFFFFFF } else { 0x3C3C43 };
    let semantic_ink = if dark {
        rgb(0x0A0A0C).into()
    } else {
        rgb(0xFFFFFF).into()
    };

    Palette {
        bg: rgb(bg).into(),
        surface: rgb(surface).into(),
        fill: rgb(fill).into(),
        surface_3: rgb(surface_3).into(),
        ink: rgb(ink).into(),
        ink_2: rgb(ink_2).into(),
        muted: rgb(muted).into(),
        line: color(line_rgb, line_a),
        line_2: color(line_rgb, line2_a),
        accent: rgb(accent_hex).into(),
        accent_hover: rgb(hover_hex).into(),
        accent_soft: color(soft_rgb, soft_a),
        accent_text: rgb(text_hex).into(),
        accent_ink: rgb(ink_hex).into(),
        warn: rgb(warn).into(),
        warn_soft: color(warn, warn_soft_a),
        warn_line: color(warn, warn_line_a),
        danger: rgb(danger).into(),
        danger_soft: color(danger, danger_soft_a),
        danger_line: color(danger, danger_line_a),
        ok: rgb(ok).into(),
        ok_soft: color(ok, ok_soft_a),
        ok_line: color(ok, ok_line_a),
        on_semantic: semantic_ink,
        pad: rgb(pad).into(),
        pad_dot: rgb(pad_dot).into(),
    }
}

impl Palette {
    /// The palette for the currently active appearance and accent.
    pub fn current(cx: &App) -> Palette {
        let index = ACTIVE_ACCENT.load(Ordering::Relaxed) as usize;
        let accent = AccentTheme::ALL.get(index).copied().unwrap_or_default();
        palette(Theme::global(cx).mode, accent)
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

/// Map the PalmPad palette onto every gpui-component `ThemeColor` token.
///
/// Only fields assigned here follow the active appearance and accent; any
/// token left alone keeps the stock gpui-component default (e.g. the default
/// scrollbar thumb, slider bar, switch track or list/tab fills), which is why
/// controls such as the scrollbar used to stay on the default palette when
/// the theme changed.
pub fn apply_palette(colors: &mut gpui_kit::component::theme::ThemeColor, p: &Palette, dark: bool) {
    let transparent = gpui::transparent_black();
    let overlay = if dark {
        gpui::black().opacity(0.2)
    } else {
        gpui::black().opacity(0.05)
    };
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
    // gpui-component buttons read their own button_* tokens, not the generic
    // primary/secondary colors.
    colors.button = p.fill;
    colors.button_hover = p.surface_3;
    colors.button_active = p.surface_3;
    colors.button_foreground = p.ink;
    colors.button_primary = p.accent;
    colors.button_primary_hover = p.accent_hover;
    colors.button_primary_active = p.accent_hover;
    colors.button_primary_foreground = p.accent_ink;
    colors.button_secondary = p.fill;
    colors.button_secondary_hover = p.surface_3;
    colors.button_secondary_active = p.surface_3;
    colors.button_secondary_foreground = p.ink;
    colors.button_danger = p.danger;
    colors.button_danger_hover = p.danger.opacity(0.9);
    colors.button_danger_active = p.danger.opacity(0.85);
    colors.button_danger_foreground = p.on_semantic;
    colors.button_warning = p.warn;
    colors.button_warning_hover = p.warn.opacity(0.9);
    colors.button_warning_active = p.warn.opacity(0.85);
    colors.button_warning_foreground = p.on_semantic;
    colors.button_success = p.ok;
    colors.button_success_hover = p.ok.opacity(0.9);
    colors.button_success_active = p.ok.opacity(0.85);
    colors.button_success_foreground = p.on_semantic;
    colors.button_info = p.accent;
    colors.button_info_hover = p.accent_hover;
    colors.button_info_active = p.accent_hover;
    colors.button_info_foreground = p.accent_ink;
    colors.accent = p.accent_soft;
    colors.accent_foreground = p.accent_text;
    colors.danger = p.danger;
    colors.danger_hover = p.danger.opacity(0.9);
    colors.danger_active = p.danger.opacity(0.85);
    colors.danger_foreground = p.on_semantic;
    colors.success = p.ok;
    colors.success_hover = p.ok.opacity(0.9);
    colors.success_active = p.ok.opacity(0.85);
    colors.success_foreground = p.on_semantic;
    colors.warning = p.warn;
    colors.warning_hover = p.warn.opacity(0.9);
    colors.warning_active = p.warn.opacity(0.85);
    colors.warning_foreground = p.on_semantic;
    colors.info = p.accent;
    colors.info_hover = p.accent_hover;
    colors.info_active = p.accent_hover;
    colors.info_foreground = p.accent_ink;
    // `input` is the Input/Select border token (the background comes from
    // `input_background()` derived from `background`).
    colors.input = p.line;
    colors.caret = p.accent;
    colors.selection = p.accent_soft;
    colors.link = p.accent_text;
    colors.link_hover = p.accent_hover;
    colors.link_active = p.accent_hover;
    // Scrollbar: transparent track, neutral thumb that follows light/dark.
    colors.scrollbar = transparent;
    colors.scrollbar_thumb = p.muted.opacity(0.55);
    colors.scrollbar_thumb_hover = p.muted.opacity(0.8);
    // Sliders, switches, progress bars.
    colors.slider_bar = p.accent;
    colors.slider_thumb = p.accent_ink;
    colors.switch = p.surface_3;
    colors.switch_thumb = p.surface;
    colors.progress_bar = p.accent;
    colors.skeleton = p.fill;
    // Lists, tables, tabs and collapsible surfaces.
    colors.list = p.surface;
    colors.list_hover = p.fill;
    colors.list_active = p.accent_soft;
    colors.list_active_border = p.accent;
    colors.list_even = p.surface;
    colors.list_head = p.fill;
    colors.list_highlight_foreground = p.accent_text;
    colors.table = p.surface;
    colors.table_hover = p.fill;
    colors.table_active = p.accent_soft;
    colors.table_active_border = p.accent;
    colors.table_even = p.surface;
    colors.table_head = p.fill;
    colors.table_head_foreground = p.muted;
    colors.table_foot = p.fill;
    colors.table_foot_foreground = p.muted;
    colors.table_row_border = p.line;
    colors.tab = p.bg;
    colors.tab_active = p.surface;
    colors.tab_active_foreground = p.ink;
    colors.tab_bar = p.bg;
    colors.tab_bar_segmented = p.fill;
    colors.tab_foreground = p.ink_2;
    colors.accordion = p.bg;
    colors.group_box = p.fill;
    colors.group_box_foreground = p.ink;
    colors.description_list_label = p.fill;
    colors.description_list_label_foreground = p.ink_2;
    colors.drag_border = p.accent.opacity(0.65);
    colors.drop_target = p.accent_soft;
    colors.overlay = overlay;
    colors.window_border = p.line;
    colors.title_bar = if dark { p.surface } else { p.bg };
    colors.title_bar_border = p.line;
    colors.status_bar = p.surface;
    colors.status_bar_border = p.line;
    colors.sidebar = if dark { p.surface } else { p.bg };
    colors.sidebar_foreground = p.ink;
    colors.sidebar_border = p.line;
    colors.sidebar_accent = p.accent_soft;
    colors.sidebar_accent_foreground = p.accent_text;
    colors.sidebar_primary = p.accent;
    colors.sidebar_primary_foreground = p.accent_ink;
    // Base chart / color primitives.
    colors.red = p.danger;
    colors.red_light = p.danger.opacity(0.8);
    colors.green = p.ok;
    colors.green_light = p.ok.opacity(0.8);
    colors.blue = p.accent;
    colors.blue_light = p.accent.opacity(0.8);
    colors.yellow = p.warn;
    colors.yellow_light = p.warn.opacity(0.8);
    colors.magenta = p.accent_hover;
    colors.magenta_light = p.accent_hover.opacity(0.8);
    colors.cyan = p.ok;
    colors.cyan_light = p.ok.opacity(0.8);
    colors.chart_1 = p.accent;
    colors.chart_2 = p.accent_hover;
    colors.chart_3 = p.ok;
    colors.chart_4 = p.warn;
    colors.chart_5 = p.danger;
    colors.chart_bullish = p.ok;
    colors.chart_bearish = p.danger;
    colors.chart_grid = p.line;
}

/// Map the PalmPad palette onto the global gpui-component theme, so stock
/// Buttons / Inputs / Switches / Dialogs / scrollbars all render with the
/// active accent and appearance.
pub fn apply_theme(mode: ThemeMode, accent: AccentTheme, cx: &mut App) {
    let index = AccentTheme::ALL
        .iter()
        .position(|item| *item == accent)
        .unwrap_or(0);
    ACTIVE_ACCENT.store(index as u8, Ordering::Relaxed);
    let dark = matches!(mode, ThemeMode::Dark);
    let p = palette(mode, accent);
    Theme::change(mode, None, cx);
    // Use Theme::update rather than mutating colors through global_mut: the
    // component tokens (buttons, inputs, scrollbar, ...) are derived from
    // colors and only reconcile through the update path.
    Theme::update(cx, |theme| {
        apply_palette(&mut theme.colors, &p, dark);
        theme.font_family = UI_FONT_FAMILY.into();
        theme.radius = px(RADIUS_MD);
        theme.radius_lg = px(RADIUS_XL);
        theme.shadow = true;
    });
}

#[cfg(test)]
mod tests {
    use super::{palette, AccentTheme, ThemeMode};

    /// Relative luminance (WCAG 2.x) of a packed 0xRRGGBB color.
    fn luminance(hex: u32) -> f64 {
        let channel = |shift: u32| {
            let value = f64::from((hex >> shift) & 0xFF) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// (bg, accent, accent_text, accent_ink, ok, warn, danger)
    fn tokens(accent: AccentTheme, dark: bool) -> (u32, u32, u32, u32, u32, u32, u32) {
        match (accent, dark) {
            (AccentTheme::Cupertino, false) => (
                0xF5F5F7, 0x0066CC, 0x0055B3, 0xFFFFFF, 0x16794B, 0xA16207, 0xC81E1E,
            ),
            (AccentTheme::Cupertino, true) => (
                0x0B0B0C, 0x409CFF, 0x66B2FF, 0x0A0A0C, 0x34C759, 0xF5B82E, 0xFF5C52,
            ),
            (AccentTheme::Graphite, false) => (
                0xF5F5F7, 0x18181B, 0x18181B, 0xFFFFFF, 0x16794B, 0xA16207, 0xC81E1E,
            ),
            (AccentTheme::Graphite, true) => (
                0x0B0B0C, 0xF4F4F5, 0xE4E4E7, 0x09090B, 0x34C759, 0xF5B82E, 0xFF5C52,
            ),
            (AccentTheme::Sage, false) => (
                0xF5F5F7, 0x2D6A5A, 0x235347, 0xFFFFFF, 0x16794B, 0xA16207, 0xC81E1E,
            ),
            (AccentTheme::Sage, true) => (
                0x0B0B0C, 0x6FBFA6, 0x8ED1BC, 0x0B1613, 0x34C759, 0xF5B82E, 0xFF5C52,
            ),
        }
    }

    #[test]
    fn every_accent_clears_wcag_aa_for_button_and_text() {
        for accent in AccentTheme::ALL {
            for dark in [false, true] {
                let (bg, accent_hex, text, ink, ok, warn, danger) = tokens(accent, dark);
                let label = format!("{} dark={dark}", accent.as_str());
                assert!(
                    contrast(accent_hex, ink) >= 4.5,
                    "{label}: button text contrast {}",
                    contrast(accent_hex, ink)
                );
                assert!(
                    contrast(text, bg) >= 4.5,
                    "{label}: accent text contrast {}",
                    contrast(text, bg)
                );
                let semantic_ink = if dark { 0x0A0A0C } else { 0xFFFFFF };
                for (name, hex) in [("ok", ok), ("warn", warn), ("danger", danger)] {
                    assert!(
                        contrast(hex, semantic_ink) >= 4.5,
                        "{label}: {name} fill contrast {}",
                        contrast(hex, semantic_ink)
                    );
                    assert!(
                        contrast(hex, bg) >= 4.5,
                        "{label}: {name} text contrast {}",
                        contrast(hex, bg)
                    );
                }
            }
        }
    }

    #[test]
    fn accent_round_trips_and_defaults_to_cupertino() {
        assert_eq!(AccentTheme::default(), AccentTheme::Cupertino);
        for accent in AccentTheme::ALL {
            assert_eq!(AccentTheme::parse(accent.as_str()), Some(accent));
        }
        assert_eq!(AccentTheme::parse("orange"), None);
    }

    #[test]
    fn semantic_colors_do_not_change_with_accent() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let first = palette(mode, AccentTheme::Cupertino);
            for accent in AccentTheme::ALL {
                let next = palette(mode, accent);
                assert_eq!(first.ok, next.ok);
                assert_eq!(first.warn, next.warn);
                assert_eq!(first.danger, next.danger);
            }
        }
    }

    #[test]
    fn palette_maps_component_tokens_for_both_modes() {
        use super::apply_palette;
        use gpui_kit::component::theme::{ThemeColor, ThemeMode};
        let mut light = ThemeColor::default();
        let mut dark = ThemeColor::default();
        let pl = palette(ThemeMode::Light, AccentTheme::Cupertino);
        let pd = palette(ThemeMode::Dark, AccentTheme::Cupertino);
        apply_palette(&mut light, &pl, false);
        apply_palette(&mut dark, &pd, true);
        assert_eq!(light.scrollbar_thumb, pl.muted.opacity(0.55));
        assert_eq!(dark.scrollbar_thumb, pd.muted.opacity(0.55));
        assert_ne!(light.scrollbar_thumb, dark.scrollbar_thumb);
        assert_eq!(light.slider_bar, pl.accent);
        assert_eq!(dark.slider_bar, pd.accent);
        assert_eq!(light.input, pl.line);
        assert_eq!(dark.input, pd.line);
        assert_ne!(light.input, dark.input);
        assert_eq!(light.switch, pl.surface_3);
        assert_eq!(dark.switch, pd.surface_3);
        assert_eq!(light.switch_thumb, pl.surface);
        assert_eq!(light.tab_active, pl.surface);
        assert_eq!(dark.tab_active, pd.surface);
        assert_eq!(light.list_hover, pl.fill);
        assert_eq!(light.progress_bar, pl.accent);
        assert_eq!(dark.drop_target, pd.accent_soft);
        assert_eq!(light.title_bar, pl.bg);
        assert_eq!(dark.title_bar, pd.surface);
        assert_eq!(light.sidebar, pl.bg);
        assert_eq!(dark.sidebar, pd.surface);
    }

    #[test]
    fn ok_no_longer_shares_the_accent() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let p = palette(mode, AccentTheme::Cupertino);
            assert_ne!(p.ok, p.accent, "ok must not share the accent");
        }
    }
}
