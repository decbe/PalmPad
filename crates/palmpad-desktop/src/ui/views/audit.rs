//! Diagnostics & audit: runtime environment, send history with retention
//! control, and the audit log summary with export / rotate.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::WindowExt as _;

use crate::ui::components::{
    card, card_hint, card_title, help_disclosure_custom, modal_overlay, modal_title,
};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::Palette;

const HISTORY_LIMITS: [i64; 7] = [0, 20, 50, 100, 200, 500, 1000];

pub fn render(
    shell: &mut ShellView,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    div()
        .v_flex()
        .gap(px(18.))
        .child(diag_card(shell, cx, p))
        .child(history_card(cx, p))
        .child(audit_card(cx, p))
        .when(shell.history_clear_pending, |page| {
            page.child(clear_history_modal(cx, p))
        })
        .into_any_element()
}

fn diag_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let desktop = cx.global::<crate::app::DesktopApp>();
    let state = &desktop.shell.app_state;
    let mono = mono_font_family(cx);
    let input_name = state.input_name().to_string();
    let input_detail = state.input_detail().unwrap_or_else(|| "—".to_string());
    let paths = format!(
        "下载 {}\n共享 {}\n审计 {}",
        desktop.shell.downloads.display(),
        desktop.shell.downloads.join("share").display(),
        desktop.shell.audit.display(),
    );
    let paths_open = shell.help_is_open("diag-paths");

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("系统运行环境", p))
        .child(row("注入引擎", &input_name, p, &mono))
        .child(row("引擎详情", &input_detail, p, &mono))
        .child(row(
            "指针统计",
            &format!(
                "{} 帧 · {} 错误",
                shell.pointer_frames, shell.pointer_errors
            ),
            p,
            &mono,
        ))
        .child(help_disclosure_custom(
            "diag-paths",
            "下载、共享与审计文件保存在本机用户目录",
            paths_open,
            p,
            cx,
            ShellView::toggle_help,
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(p.ink_2)
                .font_family(mono_font_family(cx))
                .child(paths)
                .into_any_element(),
        ))
        .into_any_element()
}

fn history_card(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let (limit, entries, enabled) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let settings = desktop.shell.app_state.settings();
        let limit = settings.history_limit;
        let entries = desktop
            .shell
            .app_state
            .history()
            .map(|store| store.list(limit.clamp(1, 200).max(1) as usize))
            .unwrap_or_default();
        (limit, entries, limit > 0)
    };

    let mut limit_row = div().flex().flex_row().gap_1().flex_wrap();
    for option in HISTORY_LIMITS {
        let active = option == limit;
        limit_row = limit_row.child(
            div()
                .id(gpui::ElementId::Name(format!("limit-{option}").into()))
                .cursor_pointer()
                .px(px(12.))
                .py(px(6.))
                .rounded(px(crate::ui::theme::RADIUS_MD))
                .text_size(px(12.))
                .when(active, |tab| tab.bg(p.accent_soft).text_color(p.accent))
                .when(!active, |tab| {
                    tab.bg(p.fill)
                        .text_color(p.ink_2)
                        .hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| {
                        shell.set_history_limit(option, cx);
                    }),
                )
                .child(if option == 0 {
                    "关闭".to_string()
                } else {
                    format!("{option} 条")
                }),
        );
    }

    let mut list = div().v_flex().gap(px(8.)).min_w_0();
    for entry in entries.iter().take(20) {
        list = list.child(
            div()
                .v_flex()
                .gap(px(2.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(crate::ui::theme::RADIUS_MD))
                .bg(p.fill)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_2()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(entry.app.clone())
                        .when(entry.status == palmpad_core::TextStatus::Failed, |row| {
                            row.child(div().text_color(p.danger).child("失败"))
                        })
                        .when_some(entry.device.clone(), |row, device| {
                            row.child(div().child(device))
                        })
                        .child(
                            div()
                                .ml_auto()
                                .font_family(mono_font_family(cx))
                                .child(history_time(entry.at)),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.ink)
                        .max_h(px(40.))
                        .overflow_hidden()
                        .child(entry.text.clone()),
                ),
        );
    }
    if entries.is_empty() {
        list = list.child(
            div()
                .text_size(px(12.))
                .text_color(p.muted)
                .child(if enabled {
                    "还没有发送记录".to_string()
                } else {
                    "历史记录已关闭".to_string()
                }),
        );
    }

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("发送历史", p))
        .child(card_hint("选择保留条数，「关闭」会清空已有记录", p))
        .child(limit_row)
        .child(
            div().flex().flex_row().gap_2().flex_wrap().child(
                Button::new("clear-history")
                    .label("清空全部…")
                    .disabled(!enabled)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.history_clear_pending = true;
                        cx.notify();
                    })),
            ),
        )
        .child(list)
        .into_any_element()
}

fn audit_card(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let desktop = cx.global::<crate::app::DesktopApp>();
    let state = &desktop.shell.app_state;
    let policy = state.audit_policy();
    let segments = state.audit_segments();
    let total_bytes: u64 = segments
        .iter()
        .map(|segment| {
            std::fs::metadata(segment)
                .map(|meta| meta.len())
                .unwrap_or(0)
        })
        .sum();
    let summary = format!(
        "{} 个日志文件 · 共 {}",
        segments.len(),
        human_bytes(total_bytes)
    );
    let policy_hint = match policy {
        Some(policy) => format!(
            "超过 {} 自动轮转，保留 {} 份",
            human_bytes(policy.max_bytes.unwrap_or(0)),
            policy.keep
        ),
        None => "日志仅在手动轮转时归档".to_string(),
    };

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("审计日志", p))
        .child(card_hint("配对、权限改动与文件传输都会记录在案", p))
        .child(div().text_size(px(12.)).text_color(p.ink_2).child(summary))
        .child(card_hint(&policy_hint, p))
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("export-audit")
                        .label("导出记录")
                        .on_click(|_, window, cx| {
                            let desktop = cx.global::<crate::app::DesktopApp>();
                            let target = desktop.shell.audit.with_file_name("audit-export.jsonl");
                            match desktop.shell.app_state.export_audit(&target) {
                                Ok(export) => {
                                    let detail = format!(
                                        "{} · {} 条",
                                        human_bytes(export.bytes),
                                        export.lines
                                    );
                                    window.push_notification(
                                        Notification::success(format!("已导出到 {target:?}"))
                                            .title("审计日志")
                                            .message(detail),
                                        cx,
                                    );
                                }
                                Err(error) => window.push_notification(
                                    Notification::error(error.to_string()).title("导出失败"),
                                    cx,
                                ),
                            }
                        }),
                )
                .child(
                    Button::new("rotate-audit")
                        .label("立即归档")
                        .on_click(|_, window, cx| {
                            let desktop = cx.global::<crate::app::DesktopApp>();
                            match desktop.shell.app_state.rotate_audit() {
                                Ok(Some(path)) => window.push_notification(
                                    Notification::success(format!("已归档到 {path:?}"))
                                        .title("审计日志"),
                                    cx,
                                ),
                                Ok(None) => window.push_notification(
                                    Notification::info("日志为空，没有需要归档的内容")
                                        .title("审计日志"),
                                    cx,
                                ),
                                Err(error) => window.push_notification(
                                    Notification::error(error.to_string()).title("归档失败"),
                                    cx,
                                ),
                            }
                        }),
                ),
        )
        .into_any_element()
}

fn clear_history_modal(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    modal_overlay(
        "clear-history",
        p,
        div()
            .child(modal_title("清空发送历史"))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(p.ink_2)
                    .child("将删除全部已保存的发送记录，手机端历史也会变空。此操作不可撤销。"),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-clear")
                            .label("取消")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.history_clear_pending = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-clear")
                            .danger()
                            .label("确认清空")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                let desktop = cx.global::<crate::app::DesktopApp>();
                                if let Some(store) = desktop.shell.app_state.history() {
                                    store.clear();
                                }
                                shell.history_clear_pending = false;
                                cx.notify();
                            })),
                    ),
            ),
    )
}

/// Bytes in human units (KB / MB / GB, one decimal) — the audit page never
/// shows raw byte counts.
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn row(label: &str, value: &str, p: &Palette, mono: &str) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .gap_3()
        .text_size(px(12.))
        .child(
            div()
                .flex_none()
                .text_color(p.muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(p.ink_2)
                .font_family(mono.to_string())
                .child(value.to_string()),
        )
}

fn history_time(at: u64) -> String {
    // Wall-clock formatting without pulling chrono: show minutes-ago for
    // freshness plus the raw timestamp for precision.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(at);
    let delta = now.saturating_sub(at);
    let ago = match delta {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", delta / 60),
        3600..=86399 => format!("{} 小时前", delta / 3600),
        _ => format!("{} 天前", delta / 86400),
    };
    format!("{ago} ({at})")
}
