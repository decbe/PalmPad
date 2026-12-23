//! Device management: compact KPI strip, single-row toolbar, grouped scope
//! toggles on each card, an overflow menu for low-frequency actions and the
//! revoke confirmation modal.

use gpui::prelude::*;
use gpui::{div, px, Anchor, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::components::{
    card, card_hint, card_title, empty_state, modal_overlay_dismiss, modal_title, pill, segmented,
};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::{
    Palette, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY, TEXT_HINT, TEXT_TITLE,
};

/// The nine scopes a phone can hold, in display order (server contract).
const SCOPES: [&str; 9] = [
    "text", "pointer", "files", "audio", "mic", "asr", "video", "apps", "commands",
];

#[cfg(test)]
const SCOPE_LABELS: [(&str, &str); 9] = [
    ("text", "文本"),
    ("pointer", "指针键盘"),
    ("files", "文件"),
    ("audio", "音频"),
    ("mic", "麦克风"),
    ("asr", "语音识别"),
    ("video", "屏幕视频"),
    ("apps", "应用"),
    ("commands", "命令"),
];

/// Scope groups shown on each device card.
const SCOPE_GROUPS: [(&str, &[(&str, &str)]); 3] = [
    (
        "输入",
        &[
            ("text", "文本"),
            ("pointer", "指针键盘"),
            ("commands", "命令"),
        ],
    ),
    (
        "媒体",
        &[
            ("audio", "音频"),
            ("mic", "麦克风"),
            ("asr", "语音识别"),
            ("video", "屏幕视频"),
        ],
    ),
    ("协同", &[("files", "文件"), ("apps", "应用")]),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DeviceFilter {
    #[default]
    All,
    Online,
    Offline,
    Revoked,
}

impl DeviceFilter {
    fn parse(key: &str) -> Self {
        match key {
            "online" => DeviceFilter::Online,
            "offline" => DeviceFilter::Offline,
            "revoked" => DeviceFilter::Revoked,
            _ => DeviceFilter::All,
        }
    }
}

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    if shell.device_search.is_none() {
        shell.device_search =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("按名称或 ID 搜索设备…")));
    }

    let all = all_devices(cx);
    let retention_days = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.settings().devices.revoked_retention_days
    };
    let search = shell
        .device_search
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default();
    let search = search.to_lowercase();
    let filter = shell.device_filter;
    let matches = |device: &palmpad_server::Device| {
        search.is_empty()
            || device.name.to_lowercase().contains(&search)
            || device.id.to_lowercase().contains(&search)
    };

    let active_total = all
        .iter()
        .filter(|(_, device)| !device.revoked && matches(device))
        .collect::<Vec<_>>();
    let visible: Vec<&DeviceEntry> = active_total
        .iter()
        .copied()
        .filter(|(summary, _)| match filter {
            DeviceFilter::All | DeviceFilter::Revoked => filter == DeviceFilter::All,
            DeviceFilter::Online => summary_online(summary),
            DeviceFilter::Offline => !summary_online(summary),
        })
        .collect();
    let revoked_matched: Vec<&DeviceEntry> = all
        .iter()
        .filter(|(_, device)| device.revoked && matches(device))
        .collect();
    let show_revoked_section = filter == DeviceFilter::All || filter == DeviceFilter::Revoked;

    let lease_info = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let owner = state.control_state();
        (
            matches!(owner, palmpad_server::state::ControlOwner::Device(_)),
            state.control_owner_display(),
        )
    };

    let online = all
        .iter()
        .filter(|(summary, device)| !device.revoked && summary_online(summary))
        .count();
    let paired = all.iter().filter(|(_, device)| !device.revoked).count();
    let total = all.len();

    let mut list = div().v_flex().gap(px(12.));
    let mut rendered_active = 0usize;
    for (summary, device) in &visible {
        rendered_active += 1;
        list = list.child(device_card(
            summary_online(summary),
            device,
            retention_days,
            cx,
            p,
        ));
    }

    if rendered_active == 0 && show_revoked_section && filter != DeviceFilter::Revoked {
        if total == 0 {
            list = list.child(empty_state(
                gpui_kit::assets::IconName::MonitorSmartphone,
                "还没有配对的手机",
                "打开概览页扫描二维码，配对后会显示在这里。",
                Some(
                    Button::new("empty-go-pairing")
                        .label("去扫码配对")
                        .primary()
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.set_tab(super::shell::Tab::Overview, cx);
                        }))
                        .into_any_element(),
                ),
                p,
            ));
        } else {
            list = list.child(empty_state(
                gpui_kit::assets::IconName::Search,
                "没有匹配的设备",
                "当前搜索或状态筛选没有结果，可以清空筛选后重试。",
                Some(
                    Button::new("clear-device-filter")
                        .label("清空筛选")
                        .on_click(cx.listener(|shell, _, window, cx| {
                            shell.device_filter = DeviceFilter::All;
                            shell.device_search = Some(cx.new(|cx| {
                                InputState::new(window, cx).placeholder("按名称或 ID 搜索设备…")
                            }));
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
                p,
            ));
        }
    } else if filter == DeviceFilter::Revoked && revoked_matched.is_empty() {
        list = list.child(empty_state(
            gpui_kit::assets::IconName::Search,
            "没有已撤销的设备",
            "被撤销的设备会在这里保留一段时间，便于确认记录。",
            None,
            p,
        ));
    }

    // Revoked devices are collapsed at the bottom so they never drown the
    // active list. The filter "已撤销" expands them directly.
    if show_revoked_section && !revoked_matched.is_empty() {
        let expanded = shell.device_revoked_expanded || filter == DeviceFilter::Revoked;
        if filter != DeviceFilter::Revoked {
            let count = revoked_matched.len();
            list = list.child(
                div()
                    .id("revoked-devices-toggle")
                    .cursor_pointer()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .pt(px(4.))
                    .px(px(4.))
                    .py(px(6.))
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .hover(|s| s.text_color(p.ink_2))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|shell, _, _, cx| {
                            shell.device_revoked_expanded = !shell.device_revoked_expanded;
                            cx.notify();
                        }),
                    )
                    .child(
                        gpui_kit::component::Icon::new(if expanded {
                            gpui_kit::assets::IconName::ChevronDown
                        } else {
                            gpui_kit::assets::IconName::ChevronRight
                        })
                        .size(px(13.))
                        .text_color(p.muted),
                    )
                    .child(format!("已撤销设备（{count}）")),
            );
        }
        if expanded {
            for (summary, device) in &revoked_matched {
                list = list.child(device_card(
                    summary_online(summary),
                    device,
                    retention_days,
                    cx,
                    p,
                ));
            }
        }
    }

    let retention_label = match retention_days {
        0 => "永久保留",
        3 => "3 天后清理",
        _ => "7 天后清理",
    };

    let filter_seg = segmented(
        "device-filter",
        &[
            ("all", "全部", filter == DeviceFilter::All),
            ("online", "在线", filter == DeviceFilter::Online),
            ("offline", "离线", filter == DeviceFilter::Offline),
            ("revoked", "已撤销", filter == DeviceFilter::Revoked),
        ],
        p,
        cx,
        set_device_filter,
    );

    div()
        .v_flex()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_row()
                .items_stretch()
                .gap(px(10.))
                .flex_wrap()
                .child(kpi_tile(format!("{paired}"), "已配对", p))
                .child(kpi_tile(format!("{online}"), "在线", p))
                .child(kpi_tile(
                    lease_info.1,
                    if lease_info.0 {
                        "控制权 · 手机控制中"
                    } else {
                        "控制权"
                    },
                    p,
                )),
        )
        .child(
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
                        .child(card_title("设备列表", p))
                        .child(card_hint("点权限标签即时生效，撤销会立刻断开该手机", p)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            Input::new(shell.device_search.as_ref().unwrap())
                                .flex_1()
                                .min_w(px(160.))
                                .max_w(px(280.)),
                        )
                        .child(filter_seg)
                        .child(
                            div().ml_auto().child(
                                Popover::new("device-retention-menu")
                                    .anchor(Anchor::BottomRight)
                                    .trigger(
                                        Button::new("device-retention-trigger")
                                            .ghost()
                                            .label(format!("清理策略 · {retention_label}")),
                                    )
                                    .content(move |_, _, cx| retention_menu(cx)),
                            ),
                        ),
                )
                .child(list),
        )
        .into_any_element()
}

fn kpi_tile(value: impl Into<String>, label: &str, p: &Palette) -> gpui::Div {
    let value = value.into();
    let size = if value.chars().count() > 6 { 15. } else { 20. };
    card(p)
        .flex_1()
        .min_w(px(120.))
        .v_flex()
        .gap(px(2.))
        .px(px(14.))
        .py(px(12.))
        .child(
            div()
                .text_size(px(size))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(value),
        )
        .child(
            div()
                .text_size(px(TEXT_HINT))
                .text_color(p.muted)
                .child(label.to_string()),
        )
}

type DeviceEntry = (serde_json::Value, palmpad_server::Device);

fn summary_online(summary: &serde_json::Value) -> bool {
    summary["online"].as_bool().unwrap_or(false)
}

/// All devices, online first then most recently seen.
fn all_devices(cx: &mut Context<ShellView>) -> Vec<DeviceEntry> {
    let desktop = cx.global::<crate::app::DesktopApp>();
    let state = &desktop.shell.app_state;
    let mut devices: Vec<DeviceEntry> = state
        .devices
        .all()
        .into_iter()
        .map(|device| (palmpad_server::device_summary(state, &device), device))
        .collect();
    devices.sort_by(|(left, _), (right, _)| sort_devices_for_ui(left, right));
    devices
}

/// Online first, then most recently seen. Public for tests.
pub fn sort_devices_for_ui(
    left: &serde_json::Value,
    right: &serde_json::Value,
) -> std::cmp::Ordering {
    let left_online = left["online"].as_bool().unwrap_or(false) as u8;
    let right_online = right["online"].as_bool().unwrap_or(false) as u8;
    right_online.cmp(&left_online).then_with(|| {
        let left_seen = left["last_seen"].as_u64().unwrap_or(0);
        let right_seen = right["last_seen"].as_u64().unwrap_or(0);
        right_seen.cmp(&left_seen)
    })
}

fn set_device_filter(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    shell.device_filter = DeviceFilter::parse(key);
    shell.device_revoked_expanded = shell.device_filter == DeviceFilter::Revoked;
    cx.notify();
}

fn retention_menu(cx: &mut gpui::Context<gpui_kit::component::popover::PopoverState>) -> gpui::Div {
    let view = cx
        .try_global::<crate::app::DesktopApp>()
        .and_then(|d| d.shell_view.clone());
    let current = cx
        .try_global::<crate::app::DesktopApp>()
        .map(|d| d.shell.settings().devices.revoked_retention_days)
        .unwrap_or(7);
    let p = Palette::current(cx);
    let mut menu = div().v_flex().gap(px(2.)).p(px(6.)).w(px(190.));
    for (key, label) in [
        ("3", "已撤销记录保留 3 天"),
        ("7", "已撤销记录保留 7 天"),
        ("0", "永久保留已撤销记录"),
    ] {
        let days = key.parse::<u64>().unwrap_or(7);
        let active = days == current;
        menu = menu.child(
            Button::new(gpui::ElementId::Name(format!("retention-{key}").into()))
                .label(label)
                .ghost()
                .when(active, |btn| btn.primary())
                .on_click({
                    let view = view.clone();
                    move |_, _, cx| {
                        if let Some(view) = &view {
                            view.update(cx, |shell, cx| {
                                set_revoked_retention(shell, key, cx);
                            });
                        }
                    }
                }),
        );
    }
    let _ = p;
    menu
}

fn device_card(
    online: bool,
    device: &palmpad_server::Device,
    retention_days: u64,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::Div {
    let revoked = device.revoked;
    let (status_text, status_bg, status_fg) = if revoked {
        (
            revoked_status_at(device, retention_days, unix_now()),
            p.danger_soft,
            p.danger,
        )
    } else if online {
        ("在线".to_string(), p.ok_soft, p.ok)
    } else {
        ("离线".to_string(), p.fill, p.muted)
    };
    let controlling = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.app_state.control_owner().as_deref() == Some(device.id.as_str())
    };

    let avatar_bg = if revoked {
        p.danger_soft
    } else if online {
        p.ok_soft
    } else {
        p.fill
    };
    let avatar_fg = if revoked {
        p.danger
    } else if online {
        p.ok
    } else {
        p.muted
    };
    let avatar = div()
        .relative()
        .size(px(38.))
        .rounded(px(RADIUS_MD))
        .bg(avatar_bg)
        .text_color(avatar_fg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(16.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(device.name.chars().next().unwrap_or('?').to_string())
        .when(online && !revoked, |avatar| {
            avatar.child(
                div()
                    .absolute()
                    .bottom(px(-1.))
                    .right(px(-1.))
                    .size(px(11.))
                    .rounded_full()
                    .bg(p.ok)
                    .border_2()
                    .border_color(p.surface),
            )
        });

    let short_id: String = device.id.chars().take(6).collect();
    let id_clone = device.id.clone();
    let name_clone = device.name.clone();
    let menu_id = device.id.clone();
    let menu_name = device.name.clone();
    let card_id = device.id.clone();
    let menu = if revoked {
        None
    } else {
        Some(
            Popover::new(gpui::ElementId::Name(
                format!("device-menu-{menu_id}").into(),
            ))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new(gpui::ElementId::Name(
                    format!("device-more-{card_id}").into(),
                ))
                .ghost()
                .icon(gpui_kit::assets::IconName::Ellipsis),
            )
            .content(move |_, _, cx| device_menu(cx, &menu_id, &menu_name)),
        )
    };

    let mut scope_rows = div().v_flex().gap_2();
    for (group_name, scopes) in SCOPE_GROUPS {
        let mut badges = div().flex().flex_row().flex_wrap().gap_1();
        for (scope, label) in scopes {
            let active = device.scopes.iter().any(|s| s == scope);
            badges = badges.child(scope_badge(
                &id_clone, scope, label, active, !revoked, cx, p,
            ));
        }
        scope_rows = scope_rows.child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .w(px(30.))
                        .flex_none()
                        .pt(px(1.))
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child(group_name),
                )
                .child(badges),
        );
    }

    let row = card(p)
        .v_flex()
        .gap_3()
        .when(revoked, |card| card.opacity(0.82))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(avatar)
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w(px(120.))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(TEXT_TITLE))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .overflow_hidden()
                                        .child(device.name.clone()),
                                )
                                .when(controlling, |row| {
                                    row.child(pill("控制中", p.accent_soft, p.accent_text))
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .font_family(mono_font_family(cx))
                                .overflow_hidden()
                                .child(format!("ID · {short_id}")),
                        ),
                )
                .child(pill(status_text, status_bg, status_fg))
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child(format!("刚刚活跃 {}", last_seen_text(device.last_seen))),
                        )
                        .children(menu),
                ),
        )
        .child(scope_rows);
    let _ = name_clone;
    row
}

/// One grouped scope toggle badge: filled accent tint + check when on, outline
/// grey + dash when off. Disabled once the device is revoked.
fn scope_badge(
    device_id: &str,
    scope: &'static str,
    label: &'static str,
    active: bool,
    enabled: bool,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let id = device_id.to_owned();
    let base = div()
        .id(gpui::ElementId::Name(
            format!("scope-{device_id}-{scope}").into(),
        ))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .px(px(9.))
        .py(px(4.))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(if active { p.accent } else { p.line })
        .text_size(px(TEXT_BADGE));
    let base = if active {
        base.bg(p.accent_soft).text_color(p.accent_text)
    } else {
        base.bg(p.surface).text_color(p.muted)
    };
    let base = base
        .child(
            div().flex().items_center().justify_center().child(
                gpui_kit::component::Icon::new(if active {
                    gpui_kit::assets::IconName::Check
                } else {
                    gpui_kit::assets::IconName::Minus
                })
                .size(px(10.))
                .text_color(if active { p.accent_text } else { p.muted }),
            ),
        )
        .child(label);
    if !enabled {
        return base.opacity(0.55).into_any_element();
    }
    base.cursor_pointer()
        .hover(|s| s.bg(if active { p.accent_soft } else { p.fill }))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |shell, _, _, cx| toggle_scope(shell, &id, scope, cx)),
        )
        .into_any_element()
}

/// The card overflow menu: presets, copy full ID and the (now safely buried)
/// revoke action.
fn device_menu(
    cx: &mut gpui::Context<gpui_kit::component::popover::PopoverState>,
    id: &str,
    name: &str,
) -> gpui::Div {
    let p = Palette::current(cx);
    let view = cx
        .try_global::<crate::app::DesktopApp>()
        .and_then(|d| d.shell_view.clone());
    let id_owned = id.to_owned();
    let name_owned = name.to_owned();
    let mut menu = div().v_flex().gap(px(2.)).p(px(6.)).w(px(200.));
    for (key, label) in [("input", "仅允许输入"), ("all", "开放全部权限")] {
        menu = menu.child(
            Button::new(gpui::ElementId::Name(format!("preset-{key}").into()))
                .label(label)
                .ghost()
                .on_click({
                    let view = view.clone();
                    let id = id_owned.clone();
                    move |_, _, cx| {
                        if let Some(view) = &view {
                            view.update(cx, |shell, cx| apply_scope_preset(shell, &id, key, cx));
                        }
                    }
                }),
        );
    }
    menu = menu.child(
        Button::new("copy-device-id")
            .label("复制设备 ID")
            .icon(gpui_kit::assets::IconName::Copy)
            .ghost()
            .on_click({
                let id = id_owned.clone();
                move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(id.clone()));
                }
            }),
    );
    menu = menu.child(div().h(px(1.)).w_full().bg(p.line));
    let revoke_view = view.clone();
    let revoke_id = id_owned.clone();
    menu = menu.child(
        Button::new("menu-revoke-device")
            .label("撤销此设备…")
            .ghost()
            .on_click(move |_, _, cx| {
                if let Some(view) = &revoke_view {
                    let id = revoke_id.clone();
                    let name = name_owned.clone();
                    view.update(cx, |shell, cx| {
                        shell.pending_revoke = Some((id, name));
                        cx.notify();
                    });
                }
            }),
    );
    menu
}

fn apply_scope_preset(shell: &mut ShellView, id: &str, preset: &str, cx: &mut Context<ShellView>) {
    let scopes: Vec<String> = if preset == "input" {
        ["text", "pointer", "commands"]
            .iter()
            .map(|scope| (*scope).to_string())
            .collect()
    } else {
        SCOPES.iter().map(|scope| (*scope).to_string()).collect()
    };
    let result = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.app_state.set_scopes(id, &scopes)
    };
    if result.is_none() {
        shell.error = Some("设备不存在或权限不合法".to_string());
    } else {
        shell.error = None;
        shell.saved_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
    }
    cx.notify();
}

/// Toggle one scope and save immediately (no reconnect needed on the phone).
fn toggle_scope(shell: &mut ShellView, id: &str, scope: &str, cx: &mut Context<ShellView>) {
    let result = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let Some(device) = state.devices.find_by_id(id) else {
            return;
        };
        let mut scopes = device.scopes.clone();
        if let Some(position) = scopes.iter().position(|s| s == scope) {
            scopes.remove(position);
        } else {
            scopes.push(scope.to_string());
        }
        if scopes.iter().any(|s| !SCOPES.contains(&s.as_str())) {
            return;
        }
        state.set_scopes(id, &scopes)
    };
    if result.is_none() {
        shell.error = Some("设备不存在或权限不合法".to_string());
    } else {
        shell.error = None;
    }
    cx.notify();
}

fn last_seen_text(last_seen: u64) -> String {
    let now = unix_now();
    let delta = now.saturating_sub(last_seen);
    match delta {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", delta / 60),
        3600..=86399 => format!("{} 小时前", delta / 3600),
        _ => format!("{} 天前", delta / 86400),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "已撤销 · N 天后移除" for a revoked card. The timestamp is the moment the
/// phone's record will be purged; a legacy row without `revoked_at` falls back
/// to its last-seen time (the store backfills it on the next start anyway).
fn revoked_status_at(device: &palmpad_server::Device, retention_days: u64, now: u64) -> String {
    if retention_days == 0 {
        return "已撤销 · 永久保留".to_string();
    }
    let revoked_at = device.revoked_at.unwrap_or(device.last_seen);
    let expires_at = revoked_at.saturating_add(retention_days.saturating_mul(86_400));
    let remaining = expires_at.saturating_sub(now);
    if remaining == 0 {
        return "已撤销 · 即将移除".to_string();
    }
    let days_left = remaining.div_ceil(86_400);
    format!("已撤销 · {days_left} 天后移除")
}

/// Persist the retention choice and sweep immediately so the list reflects it
/// without waiting for the next restart or six-hour tick.
fn set_revoked_retention(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let days = match key {
        "3" => 3,
        "0" => 0,
        _ => 7,
    };
    let result = {
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        let mut settings = desktop.shell.settings();
        settings.devices.revoked_retention_days = days;
        match desktop.shell.store_settings(settings) {
            Ok(_) => {
                let removed =
                    palmpad_server::purge_revoked(desktop.shell.app_state.devices.as_ref(), days);
                Ok(removed)
            }
            Err(error) => Err(error),
        }
    };
    match result {
        Ok(removed) => {
            shell.error = None;
            if removed > 0 {
                tracing::info!(
                    removed,
                    days,
                    "purged revoked devices after retention change"
                );
            }
            shell.saved_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
        }
        Err(error) => shell.error = Some(error),
    }
    cx.notify();
}

/// Full-window revoke confirmation overlay.
pub fn revoke_overlay(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> Option<gpui::AnyElement> {
    let (id, name) = shell.pending_revoke.clone()?;
    let online = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.app_state.is_online(&id)
    };
    let body = if online {
        format!("「{name}」当前在线，撤销后将立刻断开连接并删除配对，该手机需要重新扫码才能连接。")
    } else {
        format!("撤销「{name}」后，它需要重新扫码配对才能连接。此操作不可撤销。")
    };

    let dismiss = cx.listener(|shell, _, _, cx| {
        shell.pending_revoke = None;
        cx.notify();
    });
    Some(modal_overlay_dismiss(
        "revoke",
        p,
        div()
            .v_flex()
            .gap_3()
            .child(modal_title("撤销设备"))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(pill(
                        if online { "在线" } else { "离线" },
                        if online { p.ok_soft } else { p.fill },
                        if online { p.ok } else { p.muted },
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .text_color(p.ink_2)
                            .child(body),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-revoke")
                            .label("取消")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.pending_revoke = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-revoke")
                            .danger()
                            .label("撤销设备")
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                let desktop = cx.global::<crate::app::DesktopApp>();
                                desktop.shell.app_state.revoke_device(&id);
                                shell.pending_revoke = None;
                                shell.saved_until = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(1800),
                                );
                                cx.notify();
                            })),
                    ),
            ),
        dismiss,
    ))
}

#[cfg(test)]
mod tests {
    use super::{revoked_status_at, sort_devices_for_ui, summary_online, SCOPES, SCOPE_LABELS};
    use serde_json::json;

    #[test]
    fn scope_pills_cover_the_server_contract_including_mic() {
        assert_eq!(SCOPES.len(), 9);
        assert_eq!(SCOPE_LABELS.len(), 9);
        assert!(SCOPES.contains(&"mic"));
        assert!(SCOPE_LABELS.contains(&("mic", "麦克风")));
        for (scope, _) in SCOPE_LABELS {
            assert!(SCOPES.contains(&scope), "label without scope: {scope}");
        }
    }

    #[test]
    fn revoked_cards_show_the_remaining_days() {
        let mut device = palmpad_server::Device::new("Phone", vec![1u8; 32]);
        device.revoked = true;
        device.revoked_at = Some(1_000_000);
        let now = 1_000_000 + 2 * 86_400;
        assert_eq!(revoked_status_at(&device, 7, now), "已撤销 · 5 天后移除");
        assert_eq!(revoked_status_at(&device, 0, now), "已撤销 · 永久保留");
        assert_eq!(
            revoked_status_at(&device, 7, 1_000_000 + 7 * 86_400),
            "已撤销 · 即将移除"
        );
        assert_eq!(
            revoked_status_at(&device, 7, 1_000_000 + 7 * 86_400 - 1),
            "已撤销 · 1 天后移除"
        );
    }

    fn device(id: &str, online: bool, last_seen: u64) -> serde_json::Value {
        json!({
            "id": id,
            "name": id,
            "scopes": ["text"],
            "revoked": false,
            "created_at": 1,
            "last_seen": last_seen,
            "online": online,
            "controlling": false,
        })
    }

    #[test]
    fn online_devices_are_listed_before_offline_ones() {
        let mut devices = [
            device("offline-newest", false, 900),
            device("online-oldest", true, 10),
            device("offline-oldest", false, 5),
            device("online-newest", true, 500),
        ];
        devices.sort_by(sort_devices_for_ui);
        let ids: Vec<&str> = devices.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            vec![
                "online-newest",
                "online-oldest",
                "offline-newest",
                "offline-oldest"
            ],
            "online first, each group newest first"
        );
    }

    #[test]
    fn offline_devices_are_ordered_by_last_seen() {
        let mut devices = [
            device("a", false, 100),
            device("b", false, 300),
            device("c", false, 200),
        ];
        devices.sort_by(sort_devices_for_ui);
        let ids: Vec<&str> = devices.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["b", "c", "a"]);
    }

    #[test]
    fn sorting_is_stable_for_the_same_timestamp() {
        let mut devices = [
            device("first", false, 42),
            device("second", false, 42),
            device("third", false, 42),
        ];
        devices.sort_by(sort_devices_for_ui);
        let ids: Vec<&str> = devices.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["first", "second", "third"]);
    }

    #[test]
    fn summary_reads_the_online_flag() {
        assert!(summary_online(&device("a", true, 1)));
        assert!(!summary_online(&device("a", false, 1)));
    }
}
