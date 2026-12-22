//! Device management: online/offline sorted cards, search filter, the scope
//! permission pills with instant save, and the revoke confirmation modal.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::components::{card, card_hint, card_title, pill, segmented, stat_tile};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::Palette;

/// The nine scopes a phone can hold, in display order (server contract).
const SCOPES: [&str; 9] = [
    "text", "pointer", "files", "audio", "mic", "asr", "video", "apps", "commands",
];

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

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    // The search box entity is created lazily on first render (InputState
    // needs a Window; ShellView::new does not have one).
    if shell.device_search.is_none() {
        shell.device_search =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("按名称或 ID 过滤设备…")));
    }

    let devices = sorted_devices(shell, cx);
    let retention_days = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.settings().devices.revoked_retention_days
    };

    let mut list = div().v_flex().gap(px(12.));
    for (summary, device) in &devices {
        list = list.child(device_card(
            summary_online(summary),
            device,
            retention_days,
            cx,
            p,
        ));
    }
    if devices.is_empty() {
        list = list.child(
            div()
                .py(px(28.))
                .text_center()
                .text_color(p.muted)
                .text_size(px(13.))
                .child("还没有配对设备；到「概览与配对」扫码添加"),
        );
    }

    let online = devices
        .iter()
        .filter(|(summary, _)| summary_online(summary))
        .count();
    let lease = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop
            .shell
            .app_state
            .control_owner()
            .map(|id| {
                desktop
                    .shell
                    .app_state
                    .devices
                    .find_by_id(&id)
                    .map(|device| device.name)
                    .unwrap_or(id)
            })
            .unwrap_or_else(|| "空闲".to_string())
    };

    div()
        .v_flex()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(14.))
                .flex_wrap()
                .child(stat_tile(format!("{}", devices.len()), "已配对设备", p))
                .child(stat_tile(format!("{online}"), "在线设备", p))
                .child(stat_tile(lease, "控制权", p)),
        )
        .child(
            card(p)
                .v_flex()
                .gap_3()
                .child(card_title("设备列表", p))
                .child(card_hint(
                    "权限改动即时生效，无需手机重连；撤销会立刻断开会话",
                    p,
                ))
                .child(
                    Input::new(shell.device_search.as_ref().unwrap())
                        .w_full()
                        .max_w(px(320.)),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .child("已撤销记录保留"),
                        )
                        .child(segmented(
                            "revoked-retention",
                            &[
                                ("3", "3 天", retention_days == 3),
                                ("7", "7 天", retention_days == 7),
                                ("0", "永久", retention_days == 0),
                            ],
                            p,
                            cx,
                            set_revoked_retention,
                        )),
                )
                .child(list),
        )
        .into_any_element()
}

type DeviceEntry = (serde_json::Value, palmpad_server::Device);

fn summary_online(summary: &serde_json::Value) -> bool {
    summary["online"].as_bool().unwrap_or(false)
}

/// Online first, then most recently seen — the exact order the old shell
/// shipped (see `sort_devices_for_ui` in the Tauri app).
fn sorted_devices(shell: &mut ShellView, cx: &mut Context<ShellView>) -> Vec<DeviceEntry> {
    let filter = shell
        .device_search
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default();
    let filter = filter.to_lowercase();

    let desktop = cx.global::<crate::app::DesktopApp>();
    let state = &desktop.shell.app_state;
    let mut devices: Vec<DeviceEntry> = state
        .devices
        .all()
        .into_iter()
        .map(|device| (palmpad_server::device_summary(state, &device), device))
        .filter(|(_, device)| {
            filter.is_empty()
                || device.name.to_lowercase().contains(&filter)
                || device.id.to_lowercase().contains(&filter)
        })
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

fn device_card(
    online: bool,
    device: &palmpad_server::Device,
    retention_days: u64,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::Div {
    let status = if device.revoked {
        (
            revoked_status(device, retention_days),
            p.danger_soft,
            p.danger,
        )
    } else if online {
        ("在线".to_string(), p.accent_soft, p.accent)
    } else {
        ("离线".to_string(), p.fill, p.muted)
    };
    let controlling = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.app_state.control_owner().as_deref() == Some(device.id.as_str())
    };

    let mut pills = div().flex().flex_row().flex_wrap().gap_2();
    for (scope, label) in SCOPE_LABELS {
        let enabled = !device.revoked;
        let active = device.scopes.iter().any(|s| s == scope);
        pills = pills.child(scope_pill(device, scope, label, active, enabled, cx, p));
    }

    card(p)
        .v_flex()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(
                    // Avatar: first letter, orange for online.
                    div()
                        .size(px(38.))
                        .rounded(px(11.))
                        .bg(if online { p.accent_soft } else { p.fill })
                        .text_color(if online { p.accent } else { p.muted })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(device.name.chars().next().unwrap_or('?').to_string()),
                )
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w(px(140.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .overflow_hidden()
                                .child(device.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(p.muted)
                                .font_family(mono_font_family(cx))
                                .overflow_hidden()
                                .child(device.id.clone()),
                        ),
                )
                .child(pill(status.0, status.1, status.2))
                .when(controlling, |row| {
                    row.child(pill("控制中", p.accent_soft, p.accent))
                })
                .child(
                    div()
                        .ml_auto()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(format!("最近活跃 {}", last_seen_text(device.last_seen))),
                ),
        )
        .child(pills)
        .when(!device.revoked, |card| {
            card.child(
                div().child(
                    Button::new(gpui::ElementId::Name(
                        format!("revoke-{}", device.id).into(),
                    ))
                    .danger()
                    .label("撤销此设备")
                    .on_click(cx.listener({
                        let id = device.id.clone();
                        let name = device.name.clone();
                        move |shell, _, _, cx| {
                            shell.pending_revoke = Some((id.clone(), name.clone()));
                            cx.notify();
                        }
                    })),
                ),
            )
        })
}

fn scope_pill(
    device: &palmpad_server::Device,
    scope: &'static str,
    label: &'static str,
    active: bool,
    enabled: bool,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let id = device.id.clone();
    let base = div()
        .id(gpui::ElementId::Name(
            format!("scope-{}-{scope}", id).into(),
        ))
        .px(px(12.))
        .py(px(5.))
        .rounded_full()
        .text_size(px(12.))
        .child(label);
    if !enabled {
        return base.bg(p.fill).text_color(p.muted).into_any_element();
    }
    base.cursor_pointer()
        .when(active, |pill_el| {
            pill_el.bg(p.accent_soft).text_color(p.accent)
        })
        .when(!active, |pill_el| {
            pill_el
                .bg(p.fill)
                .text_color(p.ink_2)
                .hover(|s| s.bg(p.surface_3))
        })
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |shell, _, _, cx| {
                toggle_scope(shell, &id, scope, cx);
            }),
        )
        .into_any_element()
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

fn revoked_status(device: &palmpad_server::Device, retention_days: u64) -> String {
    revoked_status_at(device, retention_days, unix_now())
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
    // Round up so the last partial day still reads as "1 天后移除".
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
///
/// Must be rendered at the shell root (not inside the scrolling page): the
/// page can be several screens tall, so an overlay anchored to its content
/// would center the modal card off-screen and leave only the dim backdrop in
/// the viewport with every click swallowed.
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
        format!("「{name}」当前在线，撤销后将立刻断开它的连接并删除配对。")
    } else {
        format!("撤销「{name}」后，它需要重新扫码配对才能连接。")
    };

    Some(
        div()
            .absolute()
            .inset_0()
            .bg(gpui::black().opacity(0.35))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {
                // Swallow clicks so the page behind is not hit.
            })
            .child(
                div()
                    .w_full()
                    .max_w(px(440.))
                    .mx(px(24.))
                    .v_flex()
                    .gap_3()
                    .rounded(px(22.))
                    .bg(p.surface)
                    .p(px(24.))
                    .shadow(vec![gpui::BoxShadow {
                        color: gpui::black().opacity(0.18),
                        offset: gpui::point(gpui::px(0.), gpui::px(12.)),
                        blur_radius: gpui::px(32.),
                        spread_radius: gpui::px(0.),
                        inset: false,
                    }])
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("撤销设备"),
                    )
                    .child(div().text_size(px(13.)).text_color(p.ink_2).child(body))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(Button::new("cancel-revoke").label("取消").on_click(
                                cx.listener(|shell, _, _, cx| {
                                    shell.pending_revoke = None;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("confirm-revoke")
                                    .danger()
                                    .label("确认撤销")
                                    .on_click(cx.listener(move |shell, _, _, cx| {
                                        let desktop = cx.global::<crate::app::DesktopApp>();
                                        desktop.shell.app_state.revoke_device(&id);
                                        shell.pending_revoke = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

#[allow(unused)]
fn _label_check() {
    let _ = Label::new("");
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
        // A partial final day still reads as one day.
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
