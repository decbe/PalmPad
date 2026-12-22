//! App shortcuts: the phone's quick-launch row, picked here from installed
//! desktop apps with a hard quota of 12.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::assets::{app_icon, letter_badge};
use crate::ui::components::{card, card_hint, card_title};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::Palette;

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    // Rescan when the page opens or the user asks for it; apps installed
    // since startup appear without restarting the shell.
    if shell.apps.is_none() {
        shell.rescan_apps(cx);
    }
    if shell.apps_search.is_none() {
        shell.apps_search =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("按名称或 ID 过滤…")));
    }

    let quota = palmpad_server::settings::APP_SHORTCUT_MAX;
    let selected_count = shell
        .apps
        .as_ref()
        .map(|state| state.selected.len())
        .unwrap_or(0);
    let search = shell
        .apps_search
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
        .to_lowercase();

    let mut grid = div()
        .id("apps-grid")
        .grid()
        .grid_cols(if layout.narrow { 1 } else { 2 })
        .gap(px(10.))
        .max_h(px(560.))
        .overflow_y_scroll();
    let mut shown = 0usize;
    let (discovered, selected_ids) = shell
        .apps
        .as_ref()
        .map(|state| (state.discovered.clone(), state.selected.clone()))
        .unwrap_or_default();
    {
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
            grid = grid.child(app_tile(app, selected, quota, cx, p));
        }
    }
    if shown == 0 {
        grid = grid.child(
            div()
                .col_span_full()
                .py(px(28.))
                .text_center()
                .text_color(p.muted)
                .text_size(px(crate::ui::theme::TEXT_BODY))
                .child(if search.is_empty() && shell.apps_view == AppsView::All {
                    "没有找到应用"
                } else {
                    "没有匹配的应用"
                }),
        );
    }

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
                                .text_size(px(12.))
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
                                    .bg(if selected_count >= quota {
                                        p.danger
                                    } else {
                                        p.accent
                                    }),
                            ),
                        ),
                ),
        )
        .child(card_hint("改动立即推送到手机快捷栏", p))
        .when(shell.apps_error.is_some(), |card| {
            card.child(
                div()
                    .text_size(px(12.))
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
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_1()
                        .child(
                            div()
                                .id("apps-view-all")
                                .cursor_pointer()
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(crate::ui::theme::RADIUS_MD))
                                .text_size(px(12.))
                                .when(shell.apps_view == AppsView::All, |tab| {
                                    tab.bg(p.accent_soft).text_color(p.accent)
                                })
                                .when(shell.apps_view != AppsView::All, |tab| {
                                    tab.bg(p.fill).text_color(p.ink_2)
                                })
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(|shell, _, _, cx| {
                                        shell.apps_view = AppsView::All;
                                        cx.notify();
                                    }),
                                )
                                .child("全部"),
                        )
                        .child(
                            div()
                                .id("apps-view-selected")
                                .cursor_pointer()
                                .px(px(12.))
                                .py(px(6.))
                                .rounded(px(crate::ui::theme::RADIUS_MD))
                                .text_size(px(12.))
                                .when(shell.apps_view == AppsView::Selected, |tab| {
                                    tab.bg(p.accent_soft).text_color(p.accent)
                                })
                                .when(shell.apps_view != AppsView::Selected, |tab| {
                                    tab.bg(p.fill).text_color(p.ink_2)
                                })
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(|shell, _, _, cx| {
                                        shell.apps_view = AppsView::Selected;
                                        cx.notify();
                                    }),
                                )
                                .child("仅看已选"),
                        ),
                )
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

fn app_tile(
    app: &palmpad_input::AppEntry,
    selected: bool,
    quota: usize,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let id = app.id.clone();
    let badge: gpui::AnyElement = app_icon(&app.id, app.icon.as_ref())
        .map(|image| {
            div()
                .size(px(28.))
                .rounded(px(crate::ui::theme::RADIUS_SM))
                .child(
                    gpui::img(image)
                        .size(px(28.))
                        .object_fit(gpui::ObjectFit::Contain),
                )
                .into_any_element()
        })
        .unwrap_or_else(|| letter_badge(&app.name, p.fill, p.ink_2).into_any_element());

    div()
        .id(gpui::ElementId::Name(format!("app-{}", app.id).into()))
        .cursor_pointer()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .p(px(10.))
        .rounded(px(crate::ui::theme::RADIUS_MD))
        .when(selected, |tile| tile.bg(p.accent_soft))
        .when(!selected, |tile| tile.bg(p.surface).hover(|s| s.bg(p.fill)))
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
                .min_w_0()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(p.ink)
                        .overflow_hidden()
                        .child(app.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(crate::ui::theme::TEXT_BADGE))
                        .text_color(p.muted)
                        .font_family(mono_font_family(cx))
                        .overflow_hidden()
                        .child(app.id.clone()),
                ),
        )
        .when(selected, |tile| {
            tile.child(
                div()
                    .ml_auto()
                    .text_color(p.accent)
                    .text_size(px(14.))
                    .child(
                        gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Check)
                            .size(px(14.))
                            .text_color(p.accent),
                    ),
            )
        })
        .into_any_element()
}

fn toggle_app(shell: &mut ShellView, id: &str, quota: usize, cx: &mut Context<ShellView>) {
    let Some(state) = shell.apps.as_mut() else {
        return;
    };
    if let Some(position) = state.selected.iter().position(|selected| selected == id) {
        state.selected.remove(position);
    } else {
        if state.selected.len() >= quota {
            shell.apps_error =
                Some("最多只能固定 12 个应用快捷方式，请先取消一个后再添加。".to_string());
            cx.notify();
            return;
        }
        shell.apps_error = None;
        state.selected.push(id.to_string());
    }
    let selected = state.selected.clone();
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
