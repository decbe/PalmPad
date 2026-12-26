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
        .shadow(vec![gpui::BoxShadow {
            color: gpui::black().opacity(0.035),
            offset: gpui::point(px(0.), px(1.)),
            blur_radius: px(3.),
            spread_radius: px(0.),
            inset: false,
        }])
        .p(px(20.))
}

/// A muted 11px group heading above a set of rows or cards (Apple Settings
/// style section label).
pub fn section_label(text: &str, p: &Palette) -> gpui::Div {
    div()
        .px(px(4.))
        .text_size(px(TEXT_BADGE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.muted)
        .child(text.to_string())
}

/// Hairline divider used between settings rows and card sections.
pub fn divider(p: &Palette) -> gpui::Div {
    div().h(px(1.)).w_full().bg(p.line)
}

/// Shared empty state: icon + title + hint + optional action button.
pub fn empty_state(
    icon: IconName,
    title: &str,
    hint: &str,
    action: Option<AnyElement>,
    p: &Palette,
) -> gpui::Div {
    div()
        .v_flex()
        .items_center()
        .gap_3()
        .py(px(36.))
        .w_full()
        .child(
            div()
                .size(px(44.))
                .rounded_full()
                .bg(p.fill)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_kit::component::Icon::new(icon)
                        .size(px(20.))
                        .text_color(p.muted),
                ),
        )
        .child(
            div()
                .text_size(px(TEXT_TITLE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title.to_string()),
        )
        .child(
            div()
                .max_w(px(360.))
                .text_center()
                .text_size(px(TEXT_HINT))
                .line_height(px(18.))
                .text_color(p.muted)
                .child(hint.to_string()),
        )
        .children(action)
}

/// The unified PalmPad brand mark derived from `brand/palmpad.svg`: a rounded
/// tile holding the screen outline, eye dot and three bars, tinted by the
/// active accent.
pub fn brand_mark(p: &Palette, size: f32) -> gpui::Div {
    let scale = size / 28.;
    div()
        .size(px(size))
        .rounded(px(RADIUS_SM * scale))
        .bg(p.accent_soft)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .relative()
                .w(px(18. * scale))
                .h(px(17. * scale))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(18. * scale))
                        .h(px(12. * scale))
                        .rounded(px(4. * scale))
                        .border(px(2. * scale))
                        .border_color(p.accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(3.6 * scale)).rounded_full().bg(p.accent)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(3. * scale))
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(1.6 * scale))
                        .child(
                            div()
                                .w(px(2.2 * scale))
                                .h(px(4. * scale))
                                .rounded_full()
                                .bg(p.accent)
                                .opacity(0.55),
                        )
                        .child(
                            div()
                                .w(px(2.2 * scale))
                                .h(px(6. * scale))
                                .rounded_full()
                                .bg(p.accent),
                        )
                        .child(
                            div()
                                .w(px(2.2 * scale))
                                .h(px(4. * scale))
                                .rounded_full()
                                .bg(p.accent)
                                .opacity(0.55),
                        ),
                ),
        )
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
    segmented_with_fill(id, options, p, cx, on_pick, false)
}

/// Like [`segmented`], but stretches across the full container width with
/// every option sharing the width equally.
pub fn segmented_fill<T: 'static>(
    id: &'static str,
    options: &[(&'static str, &'static str, bool)],
    p: &Palette,
    cx: &mut gpui::Context<T>,
    on_pick: fn(&mut T, &'static str, &mut gpui::Context<T>),
) -> gpui::AnyElement {
    segmented_with_fill(id, options, p, cx, on_pick, true)
}

fn segmented_with_fill<T: 'static>(
    id: &'static str,
    options: &[(&'static str, &'static str, bool)],
    p: &Palette,
    cx: &mut gpui::Context<T>,
    on_pick: fn(&mut T, &'static str, &mut gpui::Context<T>),
    fill: bool,
) -> gpui::AnyElement {
    let mut group = div()
        .flex()
        .flex_row()
        .items_center()
        .when(!fill, |group| group.flex_wrap())
        .when(fill, |group| group.w_full())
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
                .when(fill, |option| option.flex_1().flex().justify_center())
                .when(*active, |option| {
                    option
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.line)
                        .text_color(p.accent_text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .shadow(vec![gpui::BoxShadow {
                            color: gpui::black().opacity(0.08),
                            offset: gpui::point(px(0.), px(1.)),
                            blur_radius: px(3.),
                            spread_radius: px(0.),
                            inset: false,
                        }])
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
    let icon_color = if open { p.accent_text } else { p.muted };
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
    hint: impl Into<String>,
    control: AnyElement,
    p: &Palette,
) -> AnyElement {
    let hint = hint.into();
    let hint_div = div()
        .text_size(px(TEXT_HINT))
        .line_height(px(17.))
        .text_color(p.muted)
        .child(hint);
    setting_row_inner(title, hint_div, control, p).into_any_element()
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
    let ink = if active { p.accent_text } else { p.ink_2 };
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
                .text_color(p.accent_text)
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
        .when(active, |item| {
            item.bg(p.accent_soft).text_color(p.accent_text)
        })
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
/// radius XL, the usual elevated shadow).
/// `content` holds title, body and action rows; clicks are swallowed so the
/// page behind is never hit. Use [`modal_overlay_dismiss`] when clicking the
/// backdrop should cancel a non-blocking confirmation.
pub fn modal_overlay(id: &'static str, p: &Palette, content: gpui::Div) -> AnyElement {
    modal_overlay_inner(id, p, content, None)
}

/// [`modal_overlay`] with a dismissible backdrop.
pub fn modal_overlay_dismiss<F>(
    id: &'static str,
    p: &Palette,
    content: gpui::Div,
    on_dismiss: F,
) -> AnyElement
where
    F: Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
{
    modal_overlay_inner(id, p, content, Some(Box::new(on_dismiss)))
}

type ModalDismiss = Box<dyn Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App)>;

fn modal_overlay_inner(
    id: &'static str,
    p: &Palette,
    content: gpui::Div,
    on_dismiss: Option<ModalDismiss>,
) -> AnyElement {
    let _ = id;
    let backdrop = div()
        .absolute()
        .inset_0()
        .bg(gpui::black().opacity(0.35))
        .flex()
        .items_center()
        .justify_center();
    let backdrop = match on_dismiss {
        Some(handler) => backdrop.on_mouse_down(MouseButton::Left, handler),
        None => backdrop.on_mouse_down(MouseButton::Left, |_, _, _| {}),
    };
    backdrop
        .child(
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
        )
        .into_any_element()
}

/// A modal title line (16 px semibold), shared by every overlay.
pub fn modal_title(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.to_string())
}
