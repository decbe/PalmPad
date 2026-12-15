//! Small business-level components shared by the five pages: cards, status
//! pills, stat tiles. Base controls come straight from gpui-component.

use gpui::prelude::*;
use gpui::{div, px, IntoElement};
use gpui_kit::component::StyledExt as _;

use crate::ui::theme::Palette;

/// A rounded surface with the card look (radius 18, 20px padding).
pub fn card(p: &Palette) -> gpui::Div {
    div()
        .rounded(px(18.))
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .p(px(20.))
}

/// A section title inside a card.
pub fn card_title(text: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_size(px(15.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(p.ink)
        .child(text.to_string())
}

/// The small muted line under a section title.
pub fn card_hint(text: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(p.muted)
        .child(text.to_string())
}

/// Status pill (online / controlling / expiry), tiny rounded label.
pub fn pill(text: impl Into<String>, bg: gpui::Hsla, fg: gpui::Hsla) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(4.))
        .rounded(gpui::px(999.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.))
        .child(text.into())
}

/// One metric tile of the overview grid: big value + caption. Longer values
/// step down in type size so a two-line wrap never breaks the 2×2 grid.
pub fn stat_tile(value: impl Into<String>, caption: impl Into<String>, p: &Palette) -> gpui::Div {
    let value = value.into();
    let value_size = match value.chars().count() {
        0..=5 => 26.,
        6..=10 => 22.,
        _ => 18.,
    };
    div()
        .v_flex()
        .min_w_0()
        .gap_1()
        .rounded(px(14.))
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .px(px(16.))
        .py(px(14.))
        .child(
            div()
                .text_size(px(value_size))
                .line_height(px(value_size + 6.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(value),
        )
        .child(
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.muted)
                .child(caption.into()),
        )
}
