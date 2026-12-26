//! Diagnostics & audit: runtime environment, send history with search and
//! retention control, and the audit log preview with export / rotate.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::WindowExt as _;

use super::shell::ShellView;
use crate::ui::components::{
    card, card_hint, card_title, help_disclosure_custom, modal_overlay, modal_title, segmented,
};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::{Palette, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY, TEXT_HINT};

const HISTORY_LIMITS: [i64; 7] = [0, 20, 50, 100, 200, 500, 1000];
const HISTORY_PAGE: usize = 20;
const AUDIT_PREVIEW_LINES: usize = 50;

/// Filter tabs for the audit log preview.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AuditFilter {
    #[default]
    All,
    Pairing,
    Permission,
    Media,
    Error,
}

impl AuditFilter {
    fn parse(key: &str) -> Self {
        match key {
            "pairing" => AuditFilter::Pairing,
            "permission" => AuditFilter::Permission,
            "media" => AuditFilter::Media,
            "error" => AuditFilter::Error,
            _ => AuditFilter::All,
        }
    }
}

#[derive(Clone)]
struct AuditLine {
    ts: u64,
    event: String,
    device: Option<String>,
    detail: serde_json::Value,
    raw: String,
}

impl AuditLine {
    fn category(&self) -> AuditFilter {
        let event = self.event.as_str();
        if event.contains("denied")
            || event.contains("fail")
            || event.contains("error")
            || self
                .detail
                .get("reason")
                .and_then(|value| value.as_str())
                .is_some_and(|reason| reason.contains("error") || reason.contains("fail"))
        {
            return AuditFilter::Error;
        }
        if event.starts_with("pair") || event == "device_paired" {
            return AuditFilter::Pairing;
        }
        if event.contains("scope")
            || event.contains("revok")
            || event.contains("control")
            || event.contains("lease")
            || event.contains("permission")
        {
            return AuditFilter::Permission;
        }
        if event.contains("audio")
            || event.contains("video")
            || event.contains("mic")
            || event.contains("asr")
            || event.contains("rtc")
            || event.contains("media")
            || event.contains("file")
        {
            return AuditFilter::Media;
        }
        AuditFilter::All
    }

    fn summary(&self) -> String {
        let base = match self.event.as_str() {
            "pair" => "新手机配对完成".to_string(),
            "text_commit" => {
                let chars = self
                    .detail
                    .get("chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                if chars > 0 {
                    format!("文字已上屏 · {chars} 字")
                } else {
                    "文字已上屏".to_string()
                }
            }
            "device_scopes" => {
                let scopes = self
                    .detail
                    .get("scopes")
                    .and_then(|v| v.as_array())
                    .map(|list| {
                        list.iter()
                            .filter_map(|v| v.as_str())
                            .map(scope_label)
                            .collect::<Vec<_>>()
                            .join("、")
                    })
                    .unwrap_or_default();
                if scopes.is_empty() {
                    "设备权限已更新".to_string()
                } else {
                    format!("设备权限已更新 · {scopes}")
                }
            }
            "device_revoked" => "设备已撤销".to_string(),
            "control_desktop" => "控制权已收回桌面".to_string(),
            "ws_mic_start" => "手机麦克风已开启".to_string(),
            "asr_start" => "语音识别已开始".to_string(),
            "asr_cancel" => "语音识别已取消".to_string(),
            "media_denied" | "audio_denied" => "媒体请求被拒绝".to_string(),
            "rtc_share_requested" => "手机请求共享屏幕".to_string(),
            "video_idle_stop" => "空闲自动停止屏幕共享".to_string(),
            other if other.starts_with("pair") => "配对流程事件".to_string(),
            _ => "系统事件".to_string(),
        };
        match self.device.as_deref() {
            Some(device) if !device.is_empty() => format!("{base} · {device}"),
            _ => base,
        }
    }
}

fn scope_label(scope: &str) -> &'static str {
    match scope {
        "text" => "文本",
        "pointer" => "指针键盘",
        "commands" => "命令",
        "audio" => "音频",
        "mic" => "麦克风",
        "asr" => "语音识别",
        "video" => "屏幕视频",
        "files" => "文件",
        "apps" => "应用",
        _ => "其他",
    }
}

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    if shell.history_search.is_none() {
        shell.history_search =
            Some(cx.new(|cx| InputState::new(window, cx).placeholder("搜索发送内容、应用或设备…")));
    }
    div()
        .v_flex()
        .gap(px(16.))
        .child(diag_card(shell, cx, p))
        .child(history_card(shell, cx, p))
        .child(audit_card(shell, cx, p))
        .into_any_element()
}

/// Full-window overlays for the audit page. They live at the shell root (like
/// the revoke and SAS overlays) so the absolute backdrop covers the whole
/// window instead of being clipped or pushed off-screen by the page scroll.
pub fn history_overlays(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> Vec<gpui::AnyElement> {
    let mut overlays = Vec::new();
    if shell.history_off_pending {
        overlays.push(history_off_modal(cx, p));
    }
    if shell.history_clear_pending {
        overlays.push(clear_history_modal(cx, p));
    }
    overlays
}

fn diag_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let desktop = cx.global::<crate::app::DesktopApp>();
    let state = &desktop.shell.app_state;
    let mono = mono_font_family(cx);
    let input_name = state.input_name().to_string();
    let input_detail = state.input_detail().unwrap_or_else(|| "—".to_string());
    let history_limit = state.settings().history_limit;
    let policy = state.audit_policy();
    let audit_segments = state.audit_segments().len();
    let audit_dir = state
        .audit_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| desktop.shell.audit.display().to_string());
    let paired = state.devices.all().len();
    let paths = format!(
        "下载 {}\n共享 {}\n审计 {}",
        desktop.shell.downloads.display(),
        desktop.shell.downloads.join("share").display(),
        desktop.shell.audit.display(),
    );
    let paths_open = shell.help_is_open("diag-paths");
    let running = shell.running;
    let audit_ok = policy.is_some();
    let history_ok = history_limit > 0;
    let input_ok = !input_name.is_empty() && input_name != "—";
    let summary_text = format!(
        "PalmPad 诊断摘要\n系统: {} / {}\n输入引擎: {} ({})\n指针: {} 帧 · {} 错误\n设备: {} 台已配对\n历史记录: {}\n审计日志: {} 个文件 · {}\n运行状态: {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        input_name,
        input_detail,
        shell.pointer_frames,
        shell.pointer_errors,
        paired,
        if history_limit > 0 {
            format!("保留 {history_limit} 条")
        } else {
            "已关闭".to_string()
        },
        audit_segments,
        if audit_ok { "自动轮转已开启" } else { "手动归档" },
        if running { "运行中" } else { "已停止" },
    );

    let copy_button = Button::new("copy-diagnostics")
        .label(if shell.copied() {
            "已复制"
        } else {
            "复制诊断摘要"
        })
        .icon(if shell.copied() {
            gpui_kit::assets::IconName::Check
        } else {
            gpui_kit::assets::IconName::Copy
        })
        .on_click(cx.listener(move |shell, _, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(summary_text.clone()));
            shell.copied_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1200));
            cx.notify();
        }));

    card(p)
        .v_flex()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(card_title("系统运行环境", p))
                .child(copy_button),
        )
        .child(status_row(
            "本地服务",
            if running { "运行中" } else { "已停止" },
            running,
            p,
        ))
        .child(status_row("注入引擎", &input_name, input_ok, p))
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
        .child(status_row(
            "发送历史",
            &if history_ok {
                format!("已开启 · 保留 {history_limit} 条")
            } else {
                "已关闭".to_string()
            },
            history_ok,
            p,
        ))
        .child(status_row(
            "审计日志",
            if audit_ok {
                "自动轮转已开启"
            } else {
                "手动归档"
            },
            audit_ok,
            p,
        ))
        .child(help_disclosure_custom(
            "diag-paths",
            "下载、共享与审计文件保存在本机用户目录",
            paths_open,
            p,
            cx,
            ShellView::toggle_help,
            div()
                .v_flex()
                .gap_2()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(p.ink_2)
                        .font_family(mono_font_family(cx))
                        .child(paths),
                )
                .child(
                    Button::new("open-audit-folder")
                        .label("打开所在目录")
                        .icon(gpui_kit::assets::IconName::FolderOpen)
                        .on_click(cx.listener(move |_shell, _, _, cx| {
                            let desktop = cx.global::<crate::app::DesktopApp>();
                            let path = desktop
                                .shell
                                .app_state
                                .audit_path()
                                .map(|file| {
                                    file.parent()
                                        .map(std::path::Path::to_path_buf)
                                        .unwrap_or(file)
                                })
                                .unwrap_or_else(|| desktop.shell.audit.clone());
                            crate::app::open_local_path(&path);
                        })),
                )
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child(audit_dir),
                )
                .into_any_element(),
        ))
        .into_any_element()
}

fn history_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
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
    let search = shell
        .history_search
        .as_ref()
        .map(|input| input.read(cx).value().to_lowercase())
        .unwrap_or_default();
    let filtered: Vec<&palmpad_core::HistoryEntry> = entries
        .iter()
        .filter(|entry| {
            search.is_empty()
                || entry.text.to_lowercase().contains(&search)
                || entry.app.to_lowercase().contains(&search)
                || entry
                    .device
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&search)
        })
        .collect();
    let visible_count = shell.history_visible.max(HISTORY_PAGE);

    let mut limit_row = div().flex().flex_row().gap_1().flex_wrap();
    for option in HISTORY_LIMITS {
        let active = option == limit;
        limit_row = limit_row.child(
            div()
                .id(gpui::ElementId::Name(format!("limit-{option}").into()))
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
                        if option == 0 && limit > 0 {
                            shell.history_off_pending = true;
                            cx.notify();
                        } else {
                            shell.set_history_limit(option, cx);
                        }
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
    for entry in filtered.iter().take(visible_count) {
        let text = entry.text.clone();
        let failed = entry.status == palmpad_core::TextStatus::Failed;
        let mut meta = div()
            .flex()
            .flex_row()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_size(px(TEXT_BADGE))
            .text_color(p.muted)
            .child(if entry.app.is_empty() {
                "未知应用".to_string()
            } else {
                entry.app.clone()
            });
        if failed {
            meta = meta.child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(p.danger_soft)
                    .text_color(p.danger)
                    .child("失败"),
            );
        }
        if let Some(device) = entry.device.clone() {
            meta = meta.child(device);
        }
        meta = meta.child(
            div()
                .ml_auto()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child(format!(
                            "{} · {}",
                            relative_time(entry.at / 1000),
                            absolute_time(entry.at / 1000)
                        )),
                )
                .child(
                    Button::new(gpui::ElementId::Name(
                        format!("copy-history-{}", entry.id).into(),
                    ))
                    .label("复制")
                    .icon(gpui_kit::assets::IconName::Copy)
                    .ghost()
                    .on_click(cx.listener(move |shell, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                        shell.copied_until = Some(
                            std::time::Instant::now() + std::time::Duration::from_millis(1200),
                        );
                        cx.notify();
                    })),
                ),
        );
        list =
            list.child(
                div()
                    .v_flex()
                    .gap_1()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(RADIUS_MD))
                    .bg(p.fill)
                    .child(meta)
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .text_color(p.ink)
                            .max_h(px(48.))
                            .overflow_hidden()
                            .child(entry.text.clone()),
                    )
                    .when(failed, |row| {
                        row.child(div().text_size(px(TEXT_BADGE)).text_color(p.danger).child(
                            "未上屏：请确认电脑焦点不在 PalmPad 上，或换用兼容性更好的上屏方式",
                        ))
                    }),
            );
    }
    if entries.is_empty() {
        list = list.child(
            div()
                .text_size(px(TEXT_BODY))
                .text_color(p.muted)
                .child(if enabled {
                    "还没有发送记录".to_string()
                } else {
                    "历史记录已关闭".to_string()
                }),
        );
    } else if filtered.is_empty() {
        list = list.child(
            div()
                .text_size(px(TEXT_BODY))
                .text_color(p.muted)
                .child("没有匹配的记录，试试换个关键词"),
        );
    } else if filtered.len() > visible_count {
        list = list.child(
            div().flex().justify_center().pt(px(2.)).child(
                Button::new("load-more-history")
                    .label(format!(
                        "加载更多（还有 {} 条）",
                        filtered.len() - visible_count
                    ))
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.history_visible = shell.history_visible.saturating_add(HISTORY_PAGE);
                        cx.notify();
                    })),
            ),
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
                .gap_2()
                .flex_wrap()
                .child(card_title("发送历史", p))
                .child(
                    Button::new("clear-history")
                        .label("清空全部…")
                        .disabled(!enabled)
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.history_clear_pending = true;
                            cx.notify();
                        })),
                ),
        )
        .child(card_hint("选择保留条数，「关闭」会先确认再清空已有记录", p))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_wrap()
                .gap_2()
                .child(
                    Input::new(shell.history_search.as_ref().unwrap())
                        .flex_1()
                        .min_w(px(180.)),
                )
                .child(limit_row),
        )
        .child(list)
        .into_any_element()
}

fn audit_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let (segments, total_bytes, policy, lines) = {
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
        let lines = parse_audit_lines(state.audit_text().unwrap_or_default());
        (segments.len(), total_bytes, policy, lines)
    };
    let summary = format!("{} 个日志文件 · 共 {}", segments, human_bytes(total_bytes));
    let policy_hint = match policy {
        Some(policy) => format!(
            "超过 {} 自动轮转，保留 {} 份",
            human_bytes(policy.max_bytes.unwrap_or(0)),
            policy.keep
        ),
        None => "日志仅在手动轮转时归档".to_string(),
    };

    let mut body =
        div()
            .v_flex()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(card_title("审计日志", p))
                    .child(
                        Button::new("toggle-audit-log")
                            .label(if shell.audit_log_open {
                                "收起事件"
                            } else {
                                "查看最近事件"
                            })
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.audit_log_open = !shell.audit_log_open;
                                cx.notify();
                            })),
                    ),
            )
            .child(card_hint("配对、权限改动与媒体访问都会记录在案", p))
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(p.ink_2)
                    .child(summary),
            )
            .child(card_hint(&policy_hint, p))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .flex_wrap()
                    .child(Button::new("export-audit").label("导出记录").on_click(
                        |_, window, cx| {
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
                                        Notification::success(format!(
                                            "已导出到 {}",
                                            target.display()
                                        ))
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
                        },
                    ))
                    .child(Button::new("rotate-audit").label("立即归档").on_click(
                        |_, window, cx| {
                            let desktop = cx.global::<crate::app::DesktopApp>();
                            match desktop.shell.app_state.rotate_audit() {
                                Ok(Some(path)) => window.push_notification(
                                    Notification::success(format!("已归档到 {}", path.display()))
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
                        },
                    ))
                    .child(
                        Button::new("open-audit-dir")
                            .label("打开所在目录")
                            .icon(gpui_kit::assets::IconName::FolderOpen)
                            .on_click(|_, _, cx| {
                                let desktop = cx.global::<crate::app::DesktopApp>();
                                let path = desktop
                                    .shell
                                    .app_state
                                    .audit_path()
                                    .map(|file| {
                                        file.parent()
                                            .map(std::path::Path::to_path_buf)
                                            .unwrap_or(file)
                                    })
                                    .unwrap_or_else(|| desktop.shell.audit.clone());
                                crate::app::open_local_path(&path);
                            }),
                    ),
            );

    if shell.audit_log_open {
        let filter = shell.audit_filter;
        let tabs = segmented(
            "audit-filter",
            &[
                ("all", "全部", filter == AuditFilter::All),
                ("pairing", "配对", filter == AuditFilter::Pairing),
                ("permission", "权限", filter == AuditFilter::Permission),
                ("media", "媒体", filter == AuditFilter::Media),
                ("error", "异常", filter == AuditFilter::Error),
            ],
            p,
            cx,
            set_audit_filter,
        );
        let mut preview = div()
            .id("audit-preview")
            .v_flex()
            .gap_1()
            .max_h(px(260.))
            .overflow_y_scroll();
        let mut shown = 0usize;
        for line in lines.iter().rev() {
            if line.category() != filter && filter != AuditFilter::All {
                continue;
            }
            if shown >= AUDIT_PREVIEW_LINES {
                break;
            }
            shown += 1;
            let is_error = line.category() == AuditFilter::Error;
            preview = preview.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(RADIUS_SM))
                    .bg(p.fill)
                    .child(div().size(px(6.)).rounded_full().bg(if is_error {
                        p.danger
                    } else {
                        p.ok
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(TEXT_BODY))
                            .text_color(p.ink)
                            .child(line.summary()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(TEXT_BADGE))
                            .text_color(p.muted)
                            .child(format!(
                                "{} · {}",
                                relative_time(line.ts),
                                absolute_time(line.ts)
                            )),
                    ),
            );
        }
        if shown == 0 {
            preview = preview.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(p.muted)
                    .child("暂无符合筛选的事件"),
            );
        }
        body = body
            .child(div().h(px(1.)).w_full().bg(p.line))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(tabs)
                    .child(
                        Button::new("toggle-audit-json")
                            .label(if shell.help_is_open("audit-raw") {
                                "收起原始记录"
                            } else {
                                "展开原始 JSONL"
                            })
                            .ghost()
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.toggle_help("audit-raw", cx);
                            })),
                    ),
            )
            .child(preview);
        if shell.help_is_open("audit-raw") {
            let raw = lines
                .iter()
                .rev()
                .take(AUDIT_PREVIEW_LINES)
                .map(|line| line.raw.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            body = body.child(
                div()
                    .id("audit-raw")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .p(px(10.))
                    .rounded(px(RADIUS_MD))
                    .bg(p.fill)
                    .text_size(px(TEXT_BADGE))
                    .line_height(px(17.))
                    .text_color(p.ink_2)
                    .font_family(mono_font_family(cx))
                    .child(raw),
            );
        }
    }

    card(p).v_flex().gap_3().child(body).into_any_element()
}

fn parse_audit_lines(text: String) -> Vec<AuditLine> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).ok()?;
            let ts = value.get("ts").and_then(|v| v.as_u64()).unwrap_or(0);
            let event = value
                .get("event")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let device = value
                .get("device_name")
                .and_then(|v| v.as_str())
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            let detail = value
                .get("detail")
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            Some(AuditLine {
                ts,
                event,
                device,
                detail,
                raw: line.to_string(),
            })
        })
        .collect()
}

fn set_audit_filter(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    shell.audit_filter = AuditFilter::parse(key);
    cx.notify();
}

fn history_off_modal(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    modal_overlay(
        "history-off",
        p,
        div()
            .v_flex()
            .gap_3()
            .child(modal_title("关闭发送历史"))
            .child(div().text_size(px(TEXT_BODY)).text_color(p.ink_2).child(
                "关闭历史记录会同时清空全部已保存的发送内容，手机端历史也会变空。此操作不可撤销。",
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-history-off")
                            .label("取消")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.history_off_pending = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-history-off")
                            .danger()
                            .label("关闭并清空")
                            .on_click(cx.listener(|shell, _, _, cx| {
                                shell.history_off_pending = false;
                                shell.set_history_limit(0, cx);
                            })),
                    ),
            ),
    )
}

fn clear_history_modal(cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    modal_overlay(
        "clear-history",
        p,
        div()
            .v_flex()
            .gap_3()
            .child(modal_title("清空发送历史"))
            .child(
                div()
                    .text_size(px(TEXT_BODY))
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

fn status_row(label: &str, value: &str, ok: bool, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .text_size(px(TEXT_HINT))
        .child(
            div()
                .flex_none()
                .w(px(84.))
                .text_color(p.muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .size(px(7.))
                .rounded_full()
                .bg(if ok { p.ok } else { p.warn }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(p.ink_2)
                .child(value.to_string()),
        )
}

fn row(label: &str, value: &str, p: &Palette, mono: &str) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .gap_3()
        .text_size(px(TEXT_HINT))
        .child(
            div()
                .flex_none()
                .w(px(84.))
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

fn relative_time(at_secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(at_secs);
    let delta = now.saturating_sub(at_secs);
    match delta {
        0..=59 => "刚刚".to_string(),
        60..=3599 => format!("{} 分钟前", delta / 60),
        3600..=86399 => format!("{} 小时前", delta / 3600),
        _ => format!("{} 天前", delta / 86400),
    }
}

fn absolute_time(at_secs: u64) -> String {
    let Ok(utc) = time::OffsetDateTime::from_unix_timestamp(at_secs as i64) else {
        return "未知时间".to_string();
    };
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let local = utc.to_offset(offset);
    format!(
        "{:02}-{:02} {:02}:{:02}",
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute()
    )
}

#[cfg(test)]
mod tests {
    use super::{parse_audit_lines, AuditFilter};

    #[test]
    fn audit_lines_are_categorised_and_summarised() {
        let raw = r#"{"ts":1700000000,"event":"pair","device_id":"a","device_name":"小米","detail":{}}
{"ts":1700000001,"event":"device_scopes","device_id":"a","device_name":"小米","detail":{"scopes":["text","mic"]}}
{"ts":1700000002,"event":"audio_denied","device_id":"a","device_name":"小米","detail":{}}
{"ts":1700000003,"event":"text_commit","device_id":"a","device_name":"小米","detail":{"chars":12}}"#;
        let lines = parse_audit_lines(raw.to_string());
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].category(), AuditFilter::Pairing);
        assert_eq!(lines[1].category(), AuditFilter::Permission);
        assert!(lines[1].summary().contains("麦克风"));
        assert_eq!(lines[2].category(), AuditFilter::Error);
        assert_eq!(lines[3].category(), AuditFilter::All);
        assert!(lines[3].summary().contains("12 字"));
    }
}
