//! Overview & pairing: the QR card with a one-time token countdown, the
//! multi-NIC address switcher, and the 2×2 status grid.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::Button;
use gpui_kit::component::Disableable;
use gpui_kit::component::StyledExt as _;

use super::shell::ShellView;
use crate::ui::assets::qr_canvas;
use crate::ui::components::{
    card, card_title, help_disclosure, icon_text, pill, segmented, stat_tile,
};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::{
    Palette, RADIUS_LG, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_HINT, TEXT_TITLE,
};

pub fn render(
    shell: &mut ShellView,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    // First visit rotates the token (the old UI did this on page load).
    if shell.pairing.is_none() {
        shell.rotate_pairing(cx);
    }

    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            div()
                .flex()
                .flex_row()
                .gap(px(18.))
                .items_start()
                .flex_wrap()
                .child(pairing_card(shell, cx, p))
                .child(overview_side(shell, cx, p)),
        )
        .into_any_element()
}

fn pairing_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::Div {
    // The QR always tracks the selected network, so picking another address
    // immediately produces a new code.
    let selected_url = shell
        .pairing_selected_url()
        .map(str::to_owned)
        .or_else(|| shell.pairing.as_ref().map(|info| info.web_url.clone()));
    let qr_child: gpui::AnyElement = match selected_url {
        Some(url) if !url.is_empty() => qr_canvas(url.into(), 208., 14.).into_any_element(),
        _ => div()
            .size(px(208.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.muted)
            .child("暂无可用地址")
            .into_any_element(),
    };

    let (ttl_ratio, ttl_text, expired) = match shell.ttl {
        0 => (0., "已过期，请刷新二维码".to_string(), true),
        seconds => (f64::from(seconds) / 120., format!("{seconds}s"), false),
    };

    let refresh = Button::new("refresh-pairing")
        .label("刷新二维码")
        .on_click(cx.listener(|shell, _, _, cx| shell.rotate_pairing(cx)));

    let copied = shell.copied();
    let tls_available = shell.pairing_tls;
    let tls_selected = shell.pairing_selected_tls();
    let ca_url = shell.pairing_ca_url().map(str::to_owned);
    let ca_copied = shell.ca_copied();
    let hint = if tls_selected {
        "扫码打开控制页，语音输入推荐 HTTPS"
    } else {
        "手机浏览器扫码打开，2 分钟内有效"
    };
    let address_count = shell.pairing_addresses.len();
    let selected = shell.pairing_selected;
    let mut picker = div().v_flex().gap_1().w_full();
    for index in 0..address_count {
        let host = shell
            .pairing_endpoints
            .get(index)
            .map(|endpoint| endpoint.host.clone())
            .or_else(|| {
                shell.pairing_addresses[index]
                    .strip_prefix("http://")
                    .and_then(|rest| rest.split(&['/', ':'][..]).next())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("地址 {}", index + 1));
        let interface = shell
            .pairing_endpoints
            .get(index)
            .map(|endpoint| endpoint.interface.clone())
            .unwrap_or_default();
        let is_selected = index == selected;
        picker = picker.child(
            div()
                .id(gpui::ElementId::Name(format!("addr-{index}").into()))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w_full()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(if is_selected {
                    p.accent.opacity(0.35)
                } else {
                    p.line
                })
                .text_size(px(12.))
                .when(is_selected, |row| {
                    row.bg(p.accent_soft).text_color(p.accent)
                })
                .when(!is_selected, |row| {
                    row.hover(|s| s.bg(p.fill)).text_color(p.ink_2)
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| shell.switch_pairing_address(index, cx)),
                )
                .child(
                    div()
                        .size(px(14.))
                        .flex_none()
                        .rounded_full()
                        .border_1()
                        .border_color(if is_selected { p.accent } else { p.line_2 })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(is_selected, |dot| {
                            dot.child(div().size(px(6.)).rounded_full().bg(p.accent))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono_font_family(cx))
                        .overflow_hidden()
                        .child(host),
                )
                .when(!interface.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(TEXT_BADGE))
                            .text_color(if is_selected { p.accent } else { p.muted })
                            .child(interface),
                    )
                }),
        );
    }

    card(p)
        .w_full()
        .max_w(px(380.))
        .min_w(px(300.))
        .flex_1()
        .v_flex()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(card_title("扫码配对", p))
                .when(tls_available, |row| {
                    row.child(pill("HTTPS 已启用", p.accent_soft, p.accent))
                }),
        )
        .child(help_disclosure(
            "pair-hint",
            hint,
            if tls_available {
                &[
                    "首次使用 HTTPS 语音输入，需在手机安装并信任 PalmPad 证书（见下方引导）",
                    "HTTP 仅用于兼容旧系统或排查连接问题",
                ]
            } else {
                &["令牌 2 分钟有效，过期后点「刷新二维码」更换"]
            },
            shell.help_is_open("pair-hint"),
            p,
            cx,
            ShellView::toggle_help,
        ))
        .when(tls_available, |card| {
            card.child(segmented(
                "pair-scheme",
                &[
                    ("https", "HTTPS · 语音推荐", tls_selected),
                    ("http", "HTTP · 兼容", !tls_selected),
                ],
                p,
                cx,
                |shell, key, cx| shell.set_pairing_scheme(key == "https", cx),
            ))
        })
        .child(
            div()
                .flex()
                .justify_center()
                .p(px(10.))
                .rounded(px(RADIUS_LG))
                .bg(gpui::white())
                .child(qr_child),
        )
        .child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(if expired { p.danger } else { p.ink_2 })
                                        .child(ttl_text),
                                )
                        )
                        .child(refresh),
                )
                .child(
                    div().h(px(4.)).w_full().rounded_full().bg(p.fill).child(
                        div()
                            .h_full()
                            .w(gpui::relative(ttl_ratio as f32))
                            .rounded_full()
                            .bg(if expired { p.danger } else { p.accent }),
                    ),
                ),
        )
        .when(address_count > 0, |card| {
            card.child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TEXT_HINT))
                                    .text_color(p.muted)
                                    .child("配对地址"),
                            )
                            .when(address_count > 1, |row| {
                                row.child(
                                    div()
                                        .text_size(px(TEXT_BADGE))
                                        .text_color(p.muted)
                                        .child(format!("{address_count} 个可选 · 点击切换")),
                                )
                            }),
                    )
                    .child(picker),
            )
        })
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(RADIUS_MD))
                .bg(p.fill)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(TEXT_HINT))
                        .text_color(p.muted)
                        .child(if copied {
                            "链接已复制到剪贴板"
                        } else {
                            "含一次性令牌，链接已隐藏"
                        }),
                )
                .child(
                    div()
                        .id("copy-pair-url")
                        .cursor_pointer()
                        .flex_none()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(RADIUS_SM))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.line)
                        .text_size(px(TEXT_HINT))
                        .text_color(if copied { p.accent } else { p.ink_2 })
                        .hover(|s| s.bg(p.surface_3))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|shell, _, _, cx| shell.copy_pairing_url(cx)),
                        )
                        .child(if copied {
                            icon_text(
                                gpui_kit::assets::IconName::Check,
                                "已复制",
                                p.accent,
                                12.,
                            )
                        } else {
                            div().child("复制链接")
                        }),
                ),
        )
        .when_some(ca_url, |card, ca_url| {
            card.child(
                div()
                    .v_flex()
                    .gap_1()
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(RADIUS_MD))
                    .bg(p.fill)
                    .child(
                        div()
                            .text_size(px(TEXT_HINT))
                            .text_color(p.ink_2)
                            .child("iPhone 语音输入，先安装并信任证书"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono_font_family(cx))
                                    .text_size(px(TEXT_HINT))
                                    .text_color(p.muted)
                                    .overflow_hidden()
                                    .child(ca_url),
                            )
                            .child(
                                div()
                                    .id("copy-ca-url")
                                    .cursor_pointer()
                                    .flex_none()
                                    .px(px(10.))
                                    .py(px(5.))
                                    .rounded(px(RADIUS_SM))
                                    .bg(p.surface)
                                    .border_1()
                                    .border_color(p.line)
                                    .text_size(px(TEXT_HINT))
                                    .text_color(if ca_copied { p.accent } else { p.ink_2 })
                                    .hover(|s| s.bg(p.surface_3))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(|shell, _, _, cx| shell.copy_ca_url(cx)),
                                    )
                                    .child(if ca_copied {
                                        icon_text(
                                            gpui_kit::assets::IconName::Check,
                                            "已复制",
                                            p.accent,
                                            12.,
                                        )
                                    } else {
                                        div().child("复制")
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_HINT))
                            .line_height(px(17.))
                            .text_color(p.muted)
                            .child("Safari 打开后：设置 → 已下载描述文件 → 安装；再到 通用 → 关于本机 → 证书信任设置 打开完全信任"),
                    ),
            )
        })
}

fn overview_side(
    _shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let (input_name, control) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let control = state.control_owner_display();
        (state.input_name().to_string(), control)
    };

    let discovery = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let info = desktop.shell.presence.info();
        match (info.mdns, info.beacon) {
            (true, true) => "mDNS+Beacon",
            (true, false) => "仅 mDNS",
            (false, true) => "仅 Beacon",
            (false, false) => "已关闭",
        }
        .to_string()
    };

    div()
        .flex_1()
        .min_w(px(280.))
        .v_flex()
        .gap(px(18.))
        .child(
            div()
                .grid()
                .grid_cols(2)
                .gap(px(14.))
                .child(stat_tile(
                    format!("{} / {}", _shell.online_count, _shell.paired_count),
                    "在线 / 已配对设备",
                    p,
                ))
                .child(stat_tile(control, "控制权归属", p))
                .child(stat_tile(
                    format!("{}", _shell.pointer_frames),
                    format!("注入帧 · {input_name} · 错误 {}", _shell.pointer_errors),
                    p,
                ))
                .child(stat_tile(discovery, "局域网发现", p)),
        )
        .child(screen_share_card(p, cx))
        .child(
            card(p)
                .v_flex()
                .gap_2()
                .child(card_title("快速上手", p))
                .child(step(
                    "1",
                    "手机与电脑连接同一局域网，扫描左侧二维码打开控制页",
                    p,
                ))
                .child(step(
                    "2",
                    "在电脑上确认 6 位配对码，通过后设备进入管理列表",
                    p,
                ))
                .child(step(
                    "3",
                    "手机变成触控板：文本实时上屏，文件直达下载目录",
                    p,
                )),
        )
        .into_any_element()
}

fn screen_share_card(p: &Palette, cx: &mut Context<ShellView>) -> gpui::AnyElement {
    let (status, rtc) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        (state.video_status(), state.rtc_config_json())
    };
    let available = status.available;
    let enabled = status.enabled;
    let capturing = status.capturing;
    let active = rtc["video_active"]
        .as_bool()
        .unwrap_or_else(|| rtc["active"].as_bool().unwrap_or(false));
    let viewer = rtc["viewer"].as_str().map(str::to_owned);
    let detail = status.detail.clone();

    let headline = if !available {
        "本机不可用".to_string()
    } else if !enabled {
        "已关闭".to_string()
    } else if !capturing {
        detail
            .clone()
            .unwrap_or_else(|| "正在启动屏幕采集…".to_string())
    } else {
        format!(
            "共享中 · {}×{} @ {}fps · {} kbps",
            status.width, status.height, status.fps, status.bitrate_kbps
        )
    };
    let unavailable_hint = {
        #[cfg(target_os = "linux")]
        {
            "需要 Linux xdg-desktop-portal ScreenCast + PipeWire，且以 video 特性构建"
        }
        #[cfg(target_os = "macos")]
        {
            "需要 macOS 12.3 或更高版本并授予屏幕录制权限"
        }
        #[cfg(target_os = "windows")]
        {
            "需要交互式 Windows 桌面会话（服务会话无法采集屏幕）"
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            "当前平台不支持屏幕共享"
        }
    };
    let idle_hint = {
        #[cfg(target_os = "linux")]
        {
            "手机点「查看屏幕」会弹出系统共享授权；也可在此手动开启"
        }
        #[cfg(not(target_os = "linux"))]
        {
            "手机点「查看屏幕」会自动开始屏幕共享；也可在此手动开启"
        }
    };
    let subline = if !available {
        unavailable_hint.to_string()
    } else if active {
        match viewer {
            Some(name) => format!("有设备正在观看：{name}"),
            None => "有设备正在观看".to_string(),
        }
    } else if enabled && capturing {
        "等待手机端「查看屏幕」连接".to_string()
    } else if enabled {
        detail.unwrap_or_else(|| "等待系统授权或开始采集屏幕…".to_string())
    } else {
        idle_hint.to_string()
    };

    let button = if available {
        Button::new("toggle-screen-share")
            .label(if enabled {
                "停止屏幕共享"
            } else {
                "开启屏幕共享"
            })
            .on_click(cx.listener(|_shell, _, _, cx| {
                let (state, backend) = {
                    let desktop = cx.global::<crate::app::DesktopApp>();
                    let state = desktop.shell.app_state.clone();
                    let backend = state.video_backend();
                    (state, backend)
                };
                if let Some(backend) = backend {
                    let next = !backend.status().enabled;
                    backend.set_enabled(next);
                    palmpad_server::rtc::on_sharing_changed(&state, next);
                    cx.notify();
                }
            }))
    } else {
        Button::new("toggle-screen-share")
            .label("不可用")
            .disabled(true)
    };

    card(p)
        .v_flex()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(card_title("屏幕共享", p))
                .child(pill(
                    if active {
                        "观看中"
                    } else if capturing {
                        "共享中"
                    } else if enabled {
                        "准备中"
                    } else {
                        "关闭"
                    },
                    if active || capturing {
                        p.accent_soft
                    } else {
                        p.fill
                    },
                    if active || capturing {
                        p.accent
                    } else {
                        p.muted
                    },
                )),
        )
        .child(
            div()
                .text_size(px(TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(headline),
        )
        .child(div().text_size(px(12.)).text_color(p.muted).child(subline))
        .child(div().flex().flex_row().justify_end().child(button))
        .into_any_element()
}

fn step(no: &'static str, text: &'static str, p: &Palette) -> gpui::Div {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap_2()
        .text_size(px(13.))
        .child(
            div()
                .size(px(22.))
                .flex_none()
                .rounded_full()
                .bg(p.accent_soft)
                .text_color(p.accent)
                .text_size(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .child(no),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .line_height(px(20.))
                .text_color(p.ink_2)
                .child(text.to_string()),
        )
}
