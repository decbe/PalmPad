//! Overview & pairing: a compact QR card with a thin countdown ring and
//! progressive-disclosure help, plus a quiet 2×2 status dashboard.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::{ShellView, Tab};
use crate::ui::assets::qr_canvas;
use crate::ui::components::{
    card, card_title, help_disclosure, help_disclosure_custom, icon_text, pill, segmented_fill,
};
use crate::ui::theme::mono_font_family;
use crate::ui::theme::{Palette, RADIUS_LG, RADIUS_SM, TEXT_BADGE, TEXT_HINT, TEXT_TITLE};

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
    let selected_url = shell
        .pairing_selected_url()
        .map(str::to_owned)
        .or_else(|| shell.pairing.as_ref().map(|info| info.web_url.clone()));
    let ttl = shell.ttl_deadline.map_or(0, |deadline| {
        deadline
            .saturating_duration_since(std::time::Instant::now())
            .as_secs()
            .min(120) as u32
    });
    let expired = ttl == 0;
    let ttl_ratio = (f64::from(ttl) / 120.).clamp(0., 1.) as f32;

    let qr_child: gpui::AnyElement = match selected_url {
        Some(url) if !url.is_empty() => {
            let qr = div()
                .relative()
                .size(px(220.))
                .child(qr_canvas(url.into(), 220., 10.).into_any_element());
            let qr = if expired {
                qr.child(
                    div()
                        .id("qr-expired")
                        .absolute()
                        .inset_0()
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_SM))
                        .bg(gpui::white().opacity(0.86))
                        .child(
                            div()
                                .px(px(12.))
                                .py(px(7.))
                                .rounded_full()
                                .bg(p.ink.opacity(0.86))
                                .text_size(px(TEXT_HINT))
                                .text_color(gpui::white())
                                .child("已过期 · 点击刷新"),
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|shell, _, _, cx| shell.rotate_pairing(cx)),
                        ),
                )
            } else {
                qr
            };
            qr.into_any_element()
        }
        _ => div()
            .size(px(220.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(p.muted)
            .child("暂无可用地址")
            .into_any_element(),
    };

    let tls_available = shell.pairing_tls;
    let tls_selected = shell.pairing_selected_tls();
    let copied = shell.copied();
    let ca_url = shell.pairing_ca_url().map(str::to_owned);
    let ca_copied = shell.ca_copied();
    let address_count = shell.pairing_addresses.len();
    let selected = shell.pairing_selected;

    let mut picker = div().flex().flex_row().flex_wrap().gap_1().w_full();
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
        let recommended = index == 0 && address_count > 1;
        picker = picker.child(
            div()
                .id(gpui::ElementId::Name(format!("addr-{index}").into()))
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px(px(9.))
                .py(px(5.))
                .rounded(px(RADIUS_SM))
                .border_1()
                .border_color(if is_selected { p.accent } else { p.line })
                .text_size(px(TEXT_BADGE))
                .when(is_selected, |row| {
                    row.bg(p.accent_soft).text_color(p.accent_text)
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
                        .font_family(mono_font_family(cx))
                        .overflow_hidden()
                        .child(host),
                )
                .when(!interface.is_empty(), |row| {
                    row.child(
                        div()
                            .text_color(if is_selected { p.accent_text } else { p.muted })
                            .child(interface),
                    )
                })
                .when(recommended, |row| {
                    row.child(
                        div()
                            .px(px(5.))
                            .rounded_full()
                            .bg(p.ok_soft)
                            .text_color(p.ok)
                            .child("推荐"),
                    )
                }),
        );
    }

    let tls_help_open = shell.help_is_open("pair-help");
    let ca_help_open = shell.help_is_open("pair-iphone");
    let guide_steps = [
        "手机与电脑连接同一局域网，用相机扫描上方二维码",
        "在电脑上确认 6 位配对码，通过后设备进入管理列表",
        "手机变成触控板：文本实时上屏，文件直达下载目录",
    ];
    let mut card_body = card(p)
        .w_full()
        .max_w(px(400.))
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
                .when(tls_selected, |row| {
                    row.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .text_size(px(TEXT_BADGE))
                            .text_color(p.ok)
                            .child(
                                gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Lock)
                                    .size(px(12.))
                                    .text_color(p.ok),
                            )
                            .child("安全连接"),
                    )
                }),
        )
        .child(help_disclosure(
            "pair-help",
            "手机扫码即可连接",
            &[
                "语音输入推荐 HTTPS 安全连接，首次需在手机上信任电脑证书",
                "旧手机或连接失败时，可在下方切换兼容模式",
            ],
            tls_help_open,
            p,
            cx,
            ShellView::toggle_help,
        ))
        .when(tls_available, |body| {
            body.child(segmented_fill(
                "pair-scheme",
                &[
                    ("https", "安全连接（推荐）", tls_selected),
                    ("http", "兼容模式", !tls_selected),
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
                .self_center()
                .size(px(240.))
                .p(px(10.))
                .rounded(px(RADIUS_LG))
                .bg(gpui::white())
                .border_1()
                .border_color(p.line_2)
                .child(qr_child),
        )
        .child(
            div()
                .v_flex()
                .gap(px(5.))
                .child(
                    div().h(px(3.)).w_full().rounded_full().bg(p.fill).child(
                        div()
                            .h_full()
                            .w(gpui::relative(ttl_ratio))
                            .rounded_full()
                            .bg(if expired { p.danger } else { p.accent }),
                    ),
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
                                .text_size(px(TEXT_HINT))
                                .text_color(if expired { p.danger } else { p.muted })
                                .child(if expired {
                                    "连接码已过期".to_string()
                                } else {
                                    format!("连接码剩余 {ttl}s")
                                }),
                        )
                        .child(
                            Button::new("refresh-pairing")
                                .label("刷新二维码")
                                .ghost()
                                .on_click(cx.listener(|shell, _, _, cx| shell.rotate_pairing(cx))),
                        ),
                ),
        )
        .when(address_count > 0, |body| {
            body.child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(TEXT_BADGE))
                            .text_color(p.muted)
                            .child(format!("配对地址 · {address_count} 个可选")),
                    )
                    .child(picker),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child("一次性令牌，2 分钟内有效"),
                )
                .child(
                    div()
                        .id("copy-pair-url")
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px(px(11.))
                        .py(px(6.))
                        .rounded(px(RADIUS_SM))
                        .bg(if copied { p.ok_soft } else { p.accent_soft })
                        .border_1()
                        .border_color(if copied { p.ok_line } else { p.line })
                        .text_size(px(TEXT_HINT))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(if copied { p.ok } else { p.accent_text })
                        .hover(|s| s.bg(p.surface_3))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|shell, _, _, cx| shell.copy_pairing_url(cx)),
                        )
                        .child(if copied {
                            icon_text(gpui_kit::assets::IconName::Check, "已复制", p.ok, 12.)
                                .into_any_element()
                        } else {
                            div().child("复制配对链接").into_any_element()
                        }),
                ),
        );

    if let Some(ca_url) = ca_url {
        let steps = div()
            .v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .line_height(px(19.))
                    .text_color(p.ink_2)
                    .child("1. 复制下方证书链接，用 Safari 打开并允许下载描述文件"),
            )
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .line_height(px(19.))
                    .text_color(p.ink_2)
                    .child("2. 设置 → 已下载描述文件 → 安装"),
            )
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .line_height(px(19.))
                    .text_color(p.ink_2)
                    .child("3. 通用 → 关于本机 → 证书信任设置 → 打开完全信任"),
            )
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .flex_row()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .rounded(px(RADIUS_SM))
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.line)
                            .px(px(8.))
                            .py(px(5.))
                            .font_family(mono_font_family(cx))
                            .text_size(px(TEXT_BADGE))
                            .text_color(p.muted)
                            .overflow_hidden()
                            .child(ca_url),
                    )
                    .child(
                        div()
                            .id("copy-ca-url")
                            .cursor_pointer()
                            .flex_none()
                            .px(px(9.))
                            .py(px(5.))
                            .rounded(px(RADIUS_SM))
                            .bg(if ca_copied { p.ok_soft } else { p.fill })
                            .text_size(px(TEXT_BADGE))
                            .text_color(if ca_copied { p.ok } else { p.ink_2 })
                            .hover(|s| s.bg(p.surface_3))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|shell, _, _, cx| shell.copy_ca_url(cx)),
                            )
                            .child(if ca_copied { "已复制" } else { "复制" }),
                    ),
            )
            .into_any_element();
        card_body = card_body.child(help_disclosure_custom(
            "pair-iphone",
            "首次使用 iPhone 语音？",
            ca_help_open,
            p,
            cx,
            ShellView::toggle_help,
            steps,
        ));
        let _ = guide_steps;
    }
    card_body
}

fn overview_side(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let (input_name, input_detail, _control_owner, has_phone_control, control_text) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let state = &desktop.shell.app_state;
        let owner = state.control_state();
        (
            state.input_name().to_string(),
            state.input_detail(),
            owner.clone(),
            matches!(owner, palmpad_server::state::ControlOwner::Device(_)),
            state.control_owner_display(),
        )
    };
    let _ = input_detail;
    let (mdns, beacon) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let info = desktop.shell.presence.info();
        (info.mdns, info.beacon)
    };
    let discovery_ready = mdns || beacon;
    let discovery_value = if discovery_ready {
        "已开启"
    } else {
        "已关闭"
    };
    let discovery_protocol = match (mdns, beacon) {
        (true, true) => "mDNS + Beacon",
        (true, false) => "mDNS",
        (false, true) => "Beacon",
        (false, false) => "已关闭",
    };

    let input_open = shell.help_is_open("overview-input");
    let discovery_open = shell.help_is_open("overview-discovery");
    let quick_open = shell.help_is_open("overview-quick");

    let mut body = div()
        .flex_1()
        .min_w(px(280.))
        .v_flex()
        .gap(px(18.))
        .child(
            div()
                .grid()
                .grid_cols(2)
                .gap(px(14.))
                .child(
                    card(p)
                        .v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(22.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(format!("{}", shell.online_count)),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child(format!("在线设备 · 共 {} 台已配对", shell.paired_count)),
                        ),
                )
                .child(
                    card(p)
                        .v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(if control_text.chars().count() > 8 {
                                    crate::ui::theme::TEXT_HEADLINE
                                } else {
                                    22.
                                }))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(control_text),
                        )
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
                                        .child("当前控制"),
                                )
                                .when(has_phone_control, |row| {
                                    row.child(
                                        div()
                                            .id("overview-reclaim")
                                            .cursor_pointer()
                                            .px(px(8.))
                                            .py(px(2.))
                                            .rounded_full()
                                            .bg(p.danger_soft)
                                            .text_size(px(TEXT_BADGE))
                                            .text_color(p.danger)
                                            .hover(|s| s.bg(p.surface_3))
                                            .on_mouse_down(
                                                gpui::MouseButton::Left,
                                                cx.listener(|shell, _, _, cx| {
                                                    shell.reclaim_control(cx)
                                                }),
                                            )
                                            .child("收回"),
                                    )
                                }),
                        ),
                )
                .child(
                    card(p)
                        .v_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(8.)).rounded_full().bg(p.ok))
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child("已就绪"),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child("输入通道正常"),
                        )
                        .child(help_disclosure_custom(
                            "overview-input",
                            "",
                            input_open,
                            p,
                            cx,
                            ShellView::toggle_help,
                            div()
                                .text_size(px(TEXT_HINT))
                                .line_height(px(18.))
                                .text_color(p.ink_2)
                                .font_family(mono_font_family(cx))
                                .child(format!(
                                    "{input_name} · 注入 {} 帧 · 错误 {}",
                                    shell.pointer_frames, shell.pointer_errors
                                ))
                                .into_any_element(),
                        )),
                )
                .child(
                    card(p)
                        .v_flex()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(8.)).rounded_full().bg(if discovery_ready {
                                    p.ok
                                } else {
                                    p.muted
                                }))
                                .child(
                                    div()
                                        .text_size(px(20.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(p.ink)
                                        .child(discovery_value),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child("局域网自动发现"),
                        )
                        .child(help_disclosure_custom(
                            "overview-discovery",
                            "",
                            discovery_open,
                            p,
                            cx,
                            ShellView::toggle_help,
                            div()
                                .text_size(px(TEXT_HINT))
                                .line_height(px(18.))
                                .text_color(p.ink_2)
                                .font_family(mono_font_family(cx))
                                .child(format!("发现协议：{discovery_protocol}"))
                                .into_any_element(),
                        )),
                ),
        )
        .child(screen_share_card(p, cx))
        .child(audio_card(shell, cx, p));

    if shell.paired_count == 0 {
        body = body.child(
            card(p)
                .v_flex()
                .gap_2()
                .child(card_title("快速上手", p))
                .child(step(
                    "1",
                    "手机与电脑连接同一局域网，扫描上方二维码打开控制页",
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
        );
    } else {
        body = body.child(card(p).child(help_disclosure(
            "overview-quick",
            "查看连接指引",
            &[
                "手机与电脑连接同一局域网，扫描二维码打开控制页",
                "在电脑上确认 6 位配对码，通过后设备进入管理列表",
                "手机变成触控板：文本实时上屏，文件直达下载目录",
            ],
            quick_open,
            p,
            cx,
            ShellView::toggle_help,
        )));
    }

    body.into_any_element()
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

    let (headline, pill_text, pill_bg, pill_fg) = if !available {
        ("本机不可用".to_string(), "不可用", p.fill, p.muted)
    } else if !enabled {
        (
            match detail.as_deref() {
                Some(detail) => format!("已关闭 · {detail}"),
                None => "已关闭".to_string(),
            },
            "关闭",
            p.fill,
            p.muted,
        )
    } else if !capturing {
        (
            detail
                .clone()
                .unwrap_or_else(|| "正在启动屏幕采集…".to_string()),
            "准备中",
            p.warn_soft,
            p.warn,
        )
    } else if active {
        (
            format!(
                "{}×{} · {} fps · {:.1} Mbps",
                status.width,
                status.height,
                status.fps,
                status.bitrate_kbps as f32 / 1000.
            ),
            "观看中",
            p.accent_soft,
            p.accent_text,
        )
    } else {
        (
            format!(
                "{}×{} · {} fps · {:.1} Mbps",
                status.width,
                status.height,
                status.fps,
                status.bitrate_kbps as f32 / 1000.
            ),
            "共享中",
            p.ok_soft,
            p.ok,
        )
    };
    let unavailable_hint = {
        #[cfg(target_os = "linux")]
        {
            "需要 Linux 图形会话（X11 直接采集，或 Wayland 的 xdg-desktop-portal ScreenCast + PipeWire）"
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
    let idle_hint = "手机点「查看屏幕」会自动开始屏幕共享；也可在此手动开启";
    let subline = if !available {
        "当前环境无法采集屏幕".to_string()
    } else if active {
        match viewer {
            Some(name) => format!("有设备正在观看：{name}"),
            None => "有设备正在观看".to_string(),
        }
    } else if enabled && capturing {
        "等待手机连接，约 10 秒无观看将自动停止".to_string()
    } else if enabled {
        detail.unwrap_or_else(|| "等待系统授权或开始采集屏幕…".to_string())
    } else {
        "手机点「查看屏幕」或在此手动开启".to_string()
    };

    let button = if available {
        Button::new("toggle-screen-share")
            .label(if enabled {
                "停止屏幕共享"
            } else {
                "开启屏幕共享"
            })
            .when(enabled, |btn| btn.secondary())
            .when(!enabled, |btn| btn.primary())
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

    let help_open = false;
    let _ = help_open;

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
                .child(pill(pill_text, pill_bg, pill_fg)),
        )
        .child(
            div()
                .text_size(px(TEXT_TITLE))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .font_family(mono_font_family(cx))
                .text_color(p.ink)
                .child(headline),
        )
        .child(div().text_size(px(12.)).text_color(p.muted).child(subline))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BADGE))
                        .text_color(p.muted)
                        .child(if available {
                            idle_hint
                        } else {
                            unavailable_hint
                        }),
                )
                .child(button),
        )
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
                .text_color(p.accent_text)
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

/// Compact audio visualization card on the Overview page.
/// Off: one quiet row with an "开启" button. On: quick pills, VU meters and
/// 64-band pre/post spectrum bars (computed off the audio hot path).
fn audio_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let enabled = shell.audio_settings.enabled;
    if !enabled {
        let enable = Button::new("overview-audio-enable")
            .label("开启")
            .on_click(cx.listener(|shell, _, _, cx| {
                let mut audio = shell.audio_settings.clone();
                audio.enabled = true;
                shell.commit_audio_settings(audio, cx);
            }));
        return card(p)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .child("音频处理未开启"),
            )
            .child(enable)
            .into_any_element();
    }

    let meter = shell.audio_meter.clone();
    let denoise = shell.audio_settings.denoise.enabled;
    let toggle_denoise = Button::new("overview-audio-denoise")
        .label(if denoise {
            "降噪 · 开"
        } else {
            "降噪 · 关"
        })
        .on_click(cx.listener(|shell, _, _, cx| {
            let mut audio = shell.audio_settings.clone();
            let next = !shell.audio_settings.denoise.enabled;
            audio.denoise.enabled = next;
            audio.preset = palmpad_audio::AudioPreset::Custom;
            shell.commit_audio_settings(audio, cx);
        }));
    let details = Button::new("overview-audio-details")
        .label("详细设置 →")
        .on_click(cx.listener(|shell, _, _, cx| shell.set_tab(Tab::Audio, cx)));

    let vu = |label: &'static str, value: f32, p: &Palette| {
        div()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_size(px(TEXT_BADGE))
                    .text_color(p.muted)
                    .child(label)
                    .child(format!("{:.0}%", (value * 100.0).clamp(0.0, 100.0))),
            )
            .child(
                div().h(px(6.)).w(px(140.)).rounded_full().bg(p.fill).child(
                    div()
                        .h_full()
                        .w(px((value * 140.0).clamp(0.0, 140.0)))
                        .rounded_full()
                        .bg(p.accent),
                ),
            )
    };

    let bars = div()
        .flex()
        .flex_row()
        .items_end()
        .gap_px()
        .h(px(54.))
        .flex_1()
        .min_w(px(160.))
        .children(
            meter
                .spectrum_pre
                .iter()
                .zip(meter.spectrum_post.iter())
                .map(|(&pre, &post)| {
                    let pre_h = (pre * 52.0).round() as u32;
                    let post_h = (post * 52.0).round() as u32;
                    div()
                        .relative()
                        .flex_1()
                        .h(px(54.))
                        .min_w_0()
                        .child(
                            div()
                                .w_full()
                                .h(px(pre_h.max(1) as f32))
                                .mt(px((54 - pre_h.max(1)) as f32))
                                .bg(p.muted.opacity(0.35)),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .w_full()
                                .h(px(post_h.max(1) as f32))
                                .bg(p.accent),
                        )
                }),
        );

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
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(toggle_denoise)
                        .child(pill(
                            format!("延迟 {:.1} ms", meter.latency_ms),
                            p.fill,
                            p.ink_2,
                        )),
                )
                .child(details),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .gap_4()
                .items_end()
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(vu("输入", meter.input_rms, p))
                        .child(vu("输出", meter.output_rms, p)),
                )
                .child(bars),
        )
        .child(
            div()
                .text_size(px(TEXT_BADGE))
                .text_color(p.muted)
                .child("浅色 = 处理前 · 强调色 = 处理后"),
        )
        .into_any_element()
}
