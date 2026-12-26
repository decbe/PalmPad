//! App shortcuts: the phone's quick-launch row, picked here from installed
//! desktop apps with a hard quota of 12. Pinned order is edited in a compact
//! tray at the top; the app grid scrolls with the page (no nested scroll).

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::assets::app_icon;
use crate::ui::components::{card, card_hint, card_title, empty_state};
use crate::ui::theme::{
    mono_font_family, Palette, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY, TEXT_HINT,
};

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    if shell.apps.is_none() {
        shell.rescan_apps(cx);
    }
    if shell.apps_search.is_none() {
        shell.apps_search =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("按名称或 ID 过滤…")));
    }

    let quota = palmpad_server::settings::APP_SHORTCUT_MAX;
    let (discovered, selected_ids) = shell
        .apps
        .as_ref()
        .map(|state| (state.discovered.clone(), state.selected.clone()))
        .unwrap_or_default();
    let selected_count = selected_ids.len();
    let quota_full = selected_count >= quota;
    let search = shell
        .apps_search
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
        .to_lowercase();

    // Pinned tray: order here is what the phone's quick bar shows.
    let mut tray = div().flex().flex_row().items_center().flex_wrap().gap_2();
    if selected_ids.is_empty() {
        tray = tray.child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child("还没有固定应用，从下方列表点选后即可在手机上快速启动"),
        );
    }
    for (index, id) in selected_ids.iter().enumerate() {
        let app = discovered.iter().find(|app| &app.id == id);
        let name = app
            .map(|app| app.name.clone())
            .unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string());
        let icon = app.and_then(|app| app.icon.clone());
        tray = tray.child(pinned_chip(
            index,
            id,
            &name,
            icon.as_ref(),
            selected_ids.len(),
            cx,
            p,
        ));
    }

    let cols = if layout.narrow && layout.content_width < 520. {
        1
    } else if layout.content_width >= 900. {
        3
    } else {
        2
    };
    let mut grid = div().id("apps-grid").grid().grid_cols(cols).gap(px(10.));
    let mut shown = 0usize;
    for app in &discovered {
        let selected = selected_ids.iter().any(|id| id == &app.id);
        if shell.apps_view == AppsView::Selected && !selected {
            continue;
        }
        if !search.is_empty()
            && !app.name.to_lowercase().contains(&search)
            && !app.id.to_lowercase().contains(&search)
        {
            continue;
        }
        shown += 1;
        grid = grid.child(app_tile(app, selected, quota_full, quota, cx, p));
    }
    if shown == 0 {
        grid = grid.child(div().col_span_full().py(px(24.)).child(empty_state(
            gpui_kit::assets::IconName::LayoutGrid,
            if discovered.is_empty() {
                "没有找到可用应用"
            } else {
                "没有匹配的应用"
            },
            if search.is_empty() && shell.apps_view == AppsView::All {
                "安装 .desktop 应用后点击「刷新列表」"
            } else {
                "调整搜索词或切回全部"
            },
            None,
            p,
        )));
    }

    let view_tabs = div()
        .flex()
        .flex_row()
        .gap_1()
        .child(view_tab(
            "全部",
            shell.apps_view == AppsView::All,
            "apps-view-all",
            cx,
            p,
        ))
        .child(view_tab(
            "仅看已选",
            shell.apps_view == AppsView::Selected,
            "apps-view-selected",
            cx,
            p,
        ));

    card(p)
        .v_flex()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(card_title("应用快捷方式", p))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child(format!("{selected_count} / {quota} 个已选")),
                        )
                        .child(
                            div().w(px(96.)).h(px(4.)).rounded_full().bg(p.fill).child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(
                                        (selected_count as f32 / quota as f32).min(1.),
                                    ))
                                    .rounded_full()
                                    .bg(if quota_full { p.danger } else { p.accent }),
                            ),
                        ),
                ),
        )
        .child(card_hint(
            "改动立即推送到手机快捷栏；上方顺序就是手机上的排列顺序",
            p,
        ))
        .child(
            card(p)
                .v_flex()
                .gap_2()
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child("手机快捷栏顺序"),
                )
                .child(tray),
        )
        .when(shell.apps_error.is_some(), |card| {
            card.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(RADIUS_SM))
                    .bg(p.danger_soft)
                    .text_size(px(TEXT_HINT))
                    .text_color(p.danger)
                    .child(shell.apps_error.clone().unwrap_or_default()),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .items_center()
                .flex_wrap()
                .child(view_tabs)
                .child(
                    Input::new(shell.apps_search.as_ref().unwrap())
                        .flex_1()
                        .min_w(px(160.))
                        .max_w(px(320.)),
                )
                .child(
                    Button::new("refresh-apps")
                        .label("刷新列表")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.rescan_apps(cx);
                        })),
                ),
        )
        .child(grid)
        .into_any_element()
}

fn view_tab(
    label: &'static str,
    active: bool,
    id: &'static str,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    div()
        .id(id)
        .cursor_pointer()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(RADIUS_MD))
        .text_size(px(TEXT_HINT))
        .when(active, |tab| {
            tab.bg(p.accent_soft)
                .text_color(p.accent_text)
                .font_weight(gpui::FontWeight::MEDIUM)
        })
        .when(!active, |tab| {
            tab.bg(p.fill)
                .text_color(p.ink_2)
                .hover(|s| s.bg(p.surface_3))
        })
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |shell, _, _, cx| {
                shell.apps_view = if label == "全部" {
                    AppsView::All
                } else {
                    AppsView::Selected
                };
                cx.notify();
            }),
        )
        .child(label)
        .into_any_element()
}

fn app_badge(
    name: &str,
    id: &str,
    icon: Option<&String>,
    size: f32,
    p: &Palette,
) -> gpui::AnyElement {
    if let Some(image) = app_icon(id, icon) {
        return div()
            .size(px(size))
            .rounded(px(RADIUS_SM))
            .child(
                gpui::img(image)
                    .size(px(size))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element();
    }
    let (bg, fg) = hash_colors(id, p);
    let letter = name.chars().next().unwrap_or('?').to_string();
    div()
        .size(px(size))
        .rounded(px(RADIUS_SM))
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.46))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(letter)
        .into_any_element()
}

fn hash_colors(id: &str, p: &Palette) -> (gpui::Hsla, gpui::Hsla) {
    let hash = id
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    match hash % 4 {
        0 => (p.accent_soft, p.accent_text),
        1 => (p.ok_soft, p.ok),
        2 => (p.warn_soft, p.warn),
        _ => (p.surface_3, p.ink_2),
    }
}

fn pinned_chip(
    index: usize,
    id: &str,
    name: &str,
    icon: Option<&String>,
    len: usize,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let remove_id = id.to_owned();
    let can_left = index > 0;
    let can_right = index + 1 < len;
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .pl(px(6.))
        .pr(px(4.))
        .py(px(4.))
        .rounded(px(RADIUS_MD))
        .bg(p.fill)
        .border_1()
        .border_color(p.line)
        .child(app_badge(name, id, icon, 24., p))
        .child(
            div()
                .max_w(px(96.))
                .overflow_hidden()
                .text_size(px(TEXT_HINT))
                .text_color(p.ink)
                .child(name.to_string()),
        )
        .child(
            div()
                .id(gpui::ElementId::Name(format!("pin-left-{index}").into()))
                .size(px(24.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .when(can_left, |btn| {
                    btn.cursor_pointer()
                        .hover(|s| s.bg(p.surface_3))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |shell, _, _, cx| {
                                move_selected(shell, index, -1, cx);
                            }),
                        )
                })
                .when(!can_left, |btn| btn.opacity(0.25))
                .child(
                    gpui_kit::component::Icon::new(gpui_kit::assets::IconName::ChevronLeft)
                        .size(px(12.))
                        .text_color(p.muted),
                ),
        )
        .child(
            div()
                .id(gpui::ElementId::Name(format!("pin-right-{index}").into()))
                .size(px(24.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .when(can_right, |btn| {
                    btn.cursor_pointer()
                        .hover(|s| s.bg(p.surface_3))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |shell, _, _, cx| {
                                move_selected(shell, index, 1, cx);
                            }),
                        )
                })
                .when(!can_right, |btn| btn.opacity(0.25))
                .child(
                    gpui_kit::component::Icon::new(gpui_kit::assets::IconName::ChevronRight)
                        .size(px(12.))
                        .text_color(p.muted),
                ),
        )
        .child(
            div()
                .id(gpui::ElementId::Name(format!("pin-remove-{index}").into()))
                .cursor_pointer()
                .size(px(24.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.text_color(p.danger))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| {
                        remove_selected(shell, &remove_id, cx);
                    }),
                )
                .child(
                    gpui_kit::component::Icon::new(gpui_kit::assets::IconName::CircleX)
                        .size(px(13.))
                        .text_color(p.muted),
                ),
        )
        .into_any_element()
}

fn app_tile(
    app: &palmpad_input::AppEntry,
    selected: bool,
    quota_full: bool,
    quota: usize,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let id = app.id.clone();
    let dimmed = quota_full && !selected;
    let badge = app_badge(&app.name, &app.id, app.icon.as_ref(), 36., p);
    let short_desc = app
        .id
        .rsplit('.')
        .next()
        .map(|tail| tail.to_string())
        .unwrap_or_else(|| app.id.clone());

    div()
        .id(gpui::ElementId::Name(format!("app-{}", app.id).into()))
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .p(px(10.))
        .rounded(px(RADIUS_LG))
        .border_1()
        .border_color(if selected { p.accent } else { p.line })
        .when(selected, |tile| tile.bg(p.accent_soft))
        .when(!selected, |tile| tile.bg(p.surface).hover(|s| s.bg(p.fill)))
        .when(dimmed, |tile| tile.opacity(0.45))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |shell, _, _, cx| {
                toggle_app(shell, &id, quota, cx);
            }),
        )
        .child(badge)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .overflow_hidden()
                        .child(app.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .font_family(mono_font_family(cx))
                        .overflow_hidden()
                        .child(short_desc),
                ),
        )
        .when(selected, |tile| {
            tile.child(
                gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Check)
                    .size(px(15.))
                    .text_color(p.accent_text),
            )
        })
        .into_any_element()
}

fn toggle_app(shell: &mut ShellView, id: &str, quota: usize, cx: &mut Context<ShellView>) {
    let Some(state) = shell.apps.as_mut() else {
        return;
    };
    let mut selected = state.selected.clone();
    if let Some(position) = selected.iter().position(|entry| entry == id) {
        selected.remove(position);
        shell.apps_error = None;
    } else {
        if selected.len() >= quota {
            shell.apps_error =
                Some("最多只能固定 12 个应用快捷方式，请先取消一个后再添加。".to_string());
            cx.notify();
            return;
        }
        shell.apps_error = None;
        selected.push(id.to_string());
    }
    save_selected(shell, selected, cx);
}

fn move_selected(shell: &mut ShellView, index: usize, delta: isize, cx: &mut Context<ShellView>) {
    let Some(state) = shell.apps.as_mut() else {
        return;
    };
    let mut selected = state.selected.clone();
    let target = index as isize + delta;
    if target < 0 || target as usize >= selected.len() {
        return;
    }
    selected.swap(index, target as usize);
    shell.apps_error = None;
    save_selected(shell, selected, cx);
}

fn remove_selected(shell: &mut ShellView, id: &str, cx: &mut Context<ShellView>) {
    let Some(state) = shell.apps.as_mut() else {
        return;
    };
    let mut selected = state.selected.clone();
    selected.retain(|entry| entry != id);
    shell.apps_error = None;
    save_selected(shell, selected, cx);
}

fn save_selected(shell: &mut ShellView, selected: Vec<String>, cx: &mut Context<ShellView>) {
    if let Some(state) = shell.apps.as_mut() {
        state.selected = selected.clone();
    }
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    let mut settings = desktop.shell.settings();
    settings.apps = selected;
    let settings = match desktop.shell.store_settings(settings) {
        Ok(settings) => settings,
        Err(error) => {
            shell.error = Some(error);
            return;
        }
    };
    desktop
        .shell
        .app_state
        .configure_apps(palmpad_server::AppRegistry::new(
            palmpad_input::platform_app_control(),
            &settings.apps,
        ));
    desktop
        .shell
        .app_state
        .broadcast(palmpad_core::ControlMessage::AppList(
            palmpad_core::AppList {
                apps: desktop.shell.app_state.app_list(),
            },
        ));
    cx.notify();
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppsView {
    All,
    Selected,
}
