//! Small business-level components shared by the six pages: cards, status
//! pills, stat tiles, settings rows with progressive-disclosure help, nav
//! rows, modal overlays and topbar buttons. Base controls come straight
//! from gpui-component.

use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, ElementId, FontWeight, IntoElement, MouseButton};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::StyledExt as _;

use crate::ui::motion::fade_in;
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

/// One muted hint line ending in an ⓘ toggle; the longer operational details
/// expand below on a spring (Apple-style progressive disclosure). `hint` must
/// read as a single short line; everything longer belongs in `details`.
pub fn help_disclosure<T: 'static>(
    id: &'static str,
    hint: &str,
    details: &[&str],
    open: bool,
    p: &Palette,
    cx: &mut Context<T>,
    on_toggle: fn(&mut T, &'static str, &mut Context<T>),
) -> gpui::Div {
    let details_list = details
        .iter()
        .map(|line| {
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(6.))
                .text_size(px(TEXT_HINT))
                .line_height(px(17.))
                .text_color(p.ink_2)
                .child(div().text_color(p.muted).child("·"))
                .child(div().min_w_0().child(line.to_string()))
        })
        .rev()
        .fold(div().v_flex().gap_1(), |col, item| col.child(item));
    help_disclosure_custom(
        id,
        hint,
        open,
        p,
        cx,
        on_toggle,
        details_list.into_any_element(),
    )
}

/// [`help_disclosure`] with an arbitrary expandable payload — for content
/// that isn't a plain bullet list (monospace paths, dynamic values).
pub fn help_disclosure_custom<T: 'static>(
    id: &'static str,
    hint: &str,
    open: bool,
    p: &Palette,
    cx: &mut Context<T>,
    on_toggle: fn(&mut T, &'static str, &mut Context<T>),
    content: AnyElement,
) -> gpui::Div {
    let icon_color = if open { p.accent } else { p.muted };
    let head = div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(2.))
        .child(
            div()
                .flex_1()
                .text_size(px(TEXT_HINT))
                .line_height(px(17.))
                .text_color(p.muted)
                .child(hint.to_string()),
        )
        .child(
            div()
                .id(ElementId::Name(format!("{id}-toggle").into()))
                .cursor_pointer()
                .p(px(2.))
                .rounded(px(RADIUS_SM))
                .hover(|s| s.bg(p.fill))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _, cx| on_toggle(view, id, cx)),
                )
                .child(
                    gpui_kit::component::Icon::new(IconName::Info)
                        .size(px(14.))
                        .text_color(icon_color),
                ),
        );
    div().v_flex().gap_1().child(head).child(
        Collapsible::new()
            .open(open)
            .motion_id(ElementId::Name(format!("{id}-details").into()))
            .content(content),
    )
}

/// A full-width settings row: label + hint on the left, control on the right.
/// Wraps the control onto its own line on narrow windows.
pub fn setting_row(
    title: &'static str,
    hint: &'static str,
    control: AnyElement,
    p: &Palette,
) -> AnyElement {
    setting_row_inner(title, div().child(hint_text(hint, p)), control, p).into_any_element()
}

/// Like [`setting_row`], but the hint ends in an ⓘ toggle and `details`
/// expand on demand — for rows whose explanation needs more than one line.
pub fn setting_row_help<T: 'static>(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    details: &[&'static str],
    open: bool,
    control: AnyElement,
    p: &Palette,
    cx: &mut Context<T>,
    on_toggle: fn(&mut T, &'static str, &mut Context<T>),
) -> AnyElement {
    setting_row_inner(
        title,
        help_disclosure(id, hint, details, open, p, cx, on_toggle),
        control,
        p,
    )
    .into_any_element()
}

fn setting_row_inner(
    title: &'static str,
    hint: gpui::Div,
    control: AnyElement,
    p: &Palette,
) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .flex_wrap()
        .py(px(2.))
        .child(
            div()
                .v_flex()
                .gap(px(3.))
                .flex_1()
                .min_w(px(180.))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(title),
                )
                .child(hint),
        )
        .child(control)
}

fn hint_text(hint: &'static str, p: &Palette) -> gpui::Div {
    div()
        .text_size(px(TEXT_HINT))
        .line_height(px(17.))
        .text_color(p.muted)
        .child(hint)
}

/// One sidebar nav row: icon + label + optional trailing badge. `index` and
/// `on_select` follow the segmented-control pattern so pages keep their own
/// listener wiring without component-level coupling.
#[allow(clippy::too_many_arguments)]
pub fn nav_row<T: 'static>(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    index: usize,
    active: bool,
    badge: Option<AnyElement>,
    p: &Palette,
    cx: &mut Context<T>,
    on_select: fn(&mut T, usize, &mut Context<T>),
) -> AnyElement {
    let ink = if active { p.accent } else { p.ink_2 };
    div()
        .id(ElementId::Name(format!("nav-{id}").into()))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(38.))
        .px(px(12.))
        .rounded(px(RADIUS_MD))
        .text_size(px(TEXT_BODY))
        .cursor_pointer()
        .when(active, |item| {
            item.bg(p.accent_soft)
                .text_color(p.accent)
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |item| {
            item.hover(|s| s.bg(p.fill)).text_color(p.ink_2)
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, _, _, cx| on_select(view, index, cx)),
        )
        .child(
            div()
                .w(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_kit::component::Icon::new(icon)
                        .size(px(16.))
                        .text_color(ink),
                ),
        )
        .child(label.to_string())
        .children(badge)
        .into_any_element()
}

/// One compact (top tab bar) nav chip, shown when the sidebar is hidden.
pub fn compact_nav_chip<T: 'static>(
    label: &'static str,
    index: usize,
    active: bool,
    p: &Palette,
    cx: &mut Context<T>,
    on_select: fn(&mut T, usize, &mut Context<T>),
) -> AnyElement {
    div()
        .id(ElementId::Name(format!("ctab-{label}").into()))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(RADIUS_SM))
        .text_size(px(TEXT_HINT))
        .cursor_pointer()
        .when(active, |item| item.bg(p.accent_soft).text_color(p.accent))
        .when(!active, |item| item.hover(|s| s.bg(p.fill)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, _, _, cx| on_select(view, index, cx)),
        )
        .child(label.to_string())
        .into_any_element()
}

/// An icon-only topbar action; the tooltip carries the Chinese label (bare
/// divs cannot have tooltips in gpui-component, so topbar actions must be
/// real Buttons).
pub fn icon_button(id: &'static str, icon: IconName, tooltip: &'static str) -> Button {
    Button::new(ElementId::Name(id.into()))
        .icon(icon)
        .tooltip(tooltip)
        .tooltip_placement(gpui_kit::component::Placement::Bottom)
}

/// A labelled topbar action with a leading icon and tooltip.
pub fn label_button(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    tooltip: &'static str,
) -> Button {
    Button::new(ElementId::Name(id.into()))
        .label(label)
        .icon(icon)
        .tooltip(tooltip)
        .tooltip_placement(gpui_kit::component::Placement::Bottom)
}

/// The shared modal frame: dimmed backdrop + centered surface card (440 px,
/// radius XL, the usual elevated shadow) fading in with a subtle rise.
/// `content` holds title, body and action rows; clicks on the backdrop and
/// the card itself are swallowed so the page behind is never hit.
pub fn modal_overlay(id: &'static str, p: &Palette, content: gpui::Div) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .bg(gpui::black().opacity(0.35))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, |_, _, _| {})
        .child(fade_in(
            ElementId::Name(format!("{id}-card").into()),
            div()
                .w_full()
                .max_w(px(440.))
                .mx(px(24.))
                .v_flex()
                .gap_3()
                .rounded(px(RADIUS_XL))
                .bg(p.surface)
                .p(px(24.))
                .shadow(vec![gpui::BoxShadow {
                    color: gpui::black().opacity(0.18),
                    offset: gpui::point(px(0.), px(12.)),
                    blur_radius: px(32.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .child(content),
        ))
        .into_any_element()
}

/// A modal title line (16 px semibold), shared by every overlay.
pub fn modal_title(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.to_string())
}
