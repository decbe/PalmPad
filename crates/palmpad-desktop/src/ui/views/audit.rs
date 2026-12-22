//! Diagnostics & audit: runtime environment, send history with retention
//! control, and the audit log summary with export / rotate.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::components::{card, card_hint, card_title};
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
        .child(audit_card(shell, cx, p))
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
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child("存储路径"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.ink_2)
                        .font_family(mono_font_family(cx))
                        .child(paths),
                ),
        )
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
                .rounded(px(10.))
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
                .rounded(px(10.))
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
        .child(card_hint("0 关闭并清空历史；最多保留 1000 条", p))
        .child(limit_row)
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("clear-history")
                        .label("清空全部…")
                        .disabled(!enabled)
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.history_clear_pending = true;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("refresh-history")
                        .label("刷新")
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.notify();
                        })),
                ),
        )
        .child(list)
        .into_any_element()
}

fn audit_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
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
        "{} 个文件 · 共 {} 字节\n轮转策略：{}",
        segments.len(),
        total_bytes,
        match policy {
            Some(policy) => format!(
                "单文件 {} MiB，保留 {} 份",
                policy.max_bytes.unwrap_or(0) / 1024 / 1024,
                policy.keep
            ),
            None => "仅手动轮转".to_string(),
        }
    );
    let audit_note = shell.audit_note.clone();

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("审计日志", p))
        .child(card_hint("配对、权限改动与文件传输都会记录在案", p))
        .child(
            div()
                .text_size(px(12.))
                .text_color(p.ink_2)
                .font_family(mono_font_family(cx))
                .child(summary),
        )
        .when(audit_note.is_some(), |card| {
            card.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.accent)
                    .child(audit_note.unwrap_or_default()),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("export-audit")
                        .label("导出 JSONL")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            let result = {
                                let desktop = cx.global::<crate::app::DesktopApp>();
                                let target =
                                    desktop.shell.audit.with_file_name("audit-export.jsonl");
                                desktop.shell.app_state.export_audit(&target)
                            };
                            match result {
                                Ok(export) => {
                                    shell.audit_note = Some(format!(
                                        "已导出 {} 行 / {} 字节 / {} 个文件 → {}",
                                        export.lines,
                                        export.bytes,
                                        export.files,
                                        {
                                            let desktop = cx.global::<crate::app::DesktopApp>();
                                            desktop
                                                .shell
                                                .audit
                                                .with_file_name("audit-export.jsonl")
                                                .display()
                                                .to_string()
                                        }
                                    ));
                                }
                                Err(error) => shell.error = Some(error.to_string()),
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("rotate-audit")
                        .label("立即轮转")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            let result = {
                                let desktop = cx.global::<crate::app::DesktopApp>();
                                desktop.shell.app_state.rotate_audit()
                            };
                            match result {
                                Ok(rotated) => {
                                    shell.audit_note = Some(match rotated {
                                        Some(path) => {
                                            format!("已轮转 → {}", path.display())
                                        }
                                        None => "当前日志为空，未轮转".to_string(),
                                    });
                                }
                                Err(error) => shell.error = Some(error.to_string()),
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("refresh-audit")
                        .label("刷新")
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.audit_note = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

fn clear_history_modal(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    div()
        .absolute()
        .inset_0()
        .bg(gpui::black().opacity(0.35))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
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
                    offset: gpui::point(px(0.), px(12.)),
                    blur_radius: px(32.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child("清空发送历史"),
                )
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
        .into_any_element()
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
