//! Small business-level components shared by the five pages: cards, status
//! pills, stat tiles. Base controls come straight from gpui-component.

use gpui::prelude::*;
use gpui::{div, px, IntoElement};
use gpui_kit::component::StyledExt as _;

use crate::ui::theme::{
    Palette, RADIUS_FULL, RADIUS_LG, RADIUS_MD, RADIUS_SM, RADIUS_XL, TEXT_BADGE, TEXT_BODY,
    TEXT_HEADLINE, TEXT_HINT, TEXT_PAGE, TEXT_TITLE,
};

/// A small Lucide icon followed by a short label, tinted with `color` — used
/// for inline status feedback (copied / synced) that used to be a `✓` glyph.
pub fn icon_text(
    icon: gpui_kit::assets::IconName,
    label: impl Into<String>,
    color: gpui::Hsla,
    icon_size: f32,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .text_color(color)
        .child(
            gpui_kit::component::Icon::new(icon)
                .size(px(icon_size))
                .text_color(color),
        )
        .child(label.into())
}

/// A rounded surface with the card look (radius XL, 20px padding).
pub fn card(p: &Palette) -> gpui::Div {
    div()
        .rounded(px(RADIUS_XL))
        .bg(p.surface)
        .border_1()
        .border_color(p.line)
        .p(px(20.))
}

/// A section title inside a card.
pub fn card_title(text: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_size(px(TEXT_TITLE))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(p.ink)
        .child(text.to_string())
}

/// The small muted line under a section title.
pub fn card_hint(text: &str, p: &Palette) -> impl IntoElement {
    div()
        .text_size(px(TEXT_HINT))
        .text_color(p.muted)
        .child(text.to_string())
}

/// Status pill (online / controlling / expiry), tiny rounded label.
pub fn pill(text: impl Into<String>, bg: gpui::Hsla, fg: gpui::Hsla) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(4.))
        .rounded(gpui::px(RADIUS_FULL))
        .bg(bg)
        .text_color(fg)
        .text_size(px(TEXT_BADGE))
        .child(text.into())
}

/// A compact segmented control: choices sit inside one rounded track, with
/// the active option highlighted in the accent soft tint. Generic over the
/// view so settings and device pages share one implementation.
pub fn segmented<T: 'static>(
    id: &'static str,
    options: &[(&'static str, &'static str, bool)],
    p: &Palette,
    cx: &mut gpui::Context<T>,
    on_pick: fn(&mut T, &'static str, &mut gpui::Context<T>),
) -> gpui::AnyElement {
    let mut group = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(RADIUS_MD))
        .bg(p.fill)
        .border_1()
        .border_color(p.line);
    for (key, text, active) in options {
        group = group.child(
            div()
                .id(gpui::ElementId::Name(format!("{id}-{key}").into()))
                .cursor_pointer()
                .px(px(14.))
                .py(px(6.))
                .rounded(px(RADIUS_SM))
                .text_size(px(TEXT_BODY))
                .when(*active, |option| {
                    option
                        .bg(p.accent_soft)
                        .text_color(p.accent)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!*active, |option| {
                    option.text_color(p.ink_2).hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener({
                        let key = *key;
                        move |view, _, _, cx| on_pick(view, key, cx)
                    }),
                )
                .child(text.to_string()),
        );
    }
    group.into_any_element()
}

/// One metric tile of the overview grid: big value + caption. Longer values
/// step down in type size so a two-line wrap never breaks the 2×2 grid.
pub fn stat_tile(value: impl Into<String>, caption: impl Into<String>, p: &Palette) -> gpui::Div {
    let value = value.into();
    let value_size = if value.chars().count() > 8 {
        TEXT_HEADLINE
    } else {
        TEXT_PAGE
    };
    div()
        .v_flex()
        .min_w_0()
        .gap_1()
        .rounded(px(RADIUS_LG))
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
                .text_size(px(TEXT_HINT))
                .line_height(px(17.))
                .text_color(p.muted)
                .child(caption.into()),
        )
}
