//! Touch & display settings: text insertion mode, touchpad feel (presets +
//! live sliders), the desktop HUD controls and the phone HUD studio with a
//! native mini-phone preview.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::base::slider::SliderState;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::store_magnifier_size;
use super::shell::store_pointer;
use super::shell::ShellView;
use crate::ui::components::{card, card_hint, card_title};
use crate::ui::theme::Palette;

const PRECISION: (f32, f32, f32) = (1.15, 0.15, 0.);
const BALANCED: (f32, f32, f32) = (1.6, 0.35, 0.);
const FAST: (f32, f32, f32) = (2.35, 0.75, 0.25);

pub fn render(
    shell: &mut ShellView,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    div()
        .v_flex()
        .gap(px(18.))
        .child(text_card(shell, cx, p))
        .child(touchpad_card(shell, cx, p))
        .child(magnifier_card(shell, cx, p))
        .child(input_hud_card(shell, cx, p))
        .child(phone_hud_card(shell, cx, p))
        .into_any_element()
}

fn text_card(shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
    let (insert_mode, send_mode) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let settings = desktop.shell.app_state.settings();
        (settings.insert_mode, settings.send_mode)
    };
    let insert_control = segmented(
        "insert-mode",
        &[
            (
                "paste",
                "粘贴",
                insert_mode == palmpad_server::InsertMode::Paste,
            ),
            (
                "type",
                "逐键输入",
                insert_mode == palmpad_server::InsertMode::Type,
            ),
            (
                "direct",
                "直接注入",
                insert_mode == palmpad_server::InsertMode::Direct,
            ),
        ],
        p,
        cx,
        set_insert_mode,
    );
    let send_control = segmented(
        "send-mode",
        &[
            (
                "auto",
                "自动发送",
                send_mode == palmpad_server::SendMode::Auto,
            ),
            (
                "manual",
                "手动确认",
                send_mode == palmpad_server::SendMode::Manual,
            ),
        ],
        p,
        cx,
        set_send_mode,
    );

    let mut header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(card_title("文本上屏与发送", p));
    if shell.saved_recently() {
        header = header.child(
            div()
                .px(px(10.))
                .py(px(4.))
                .rounded_full()
                .bg(p.accent_soft)
                .text_color(p.accent)
                .text_size(px(11.))
                .child("✓ 已同步至在线设备"),
        );
    }

    card(p)
        .v_flex()
        .gap(px(12.))
        .child(header)
        .child(card_hint(
            "上屏方式即时切换；发送模式会推送到所有在线手机",
            p,
        ))
        .child(
            div()
                .v_flex()
                .gap(px(12.))
                .child(setting_row(
                    "上屏方式",
                    "文字写入电脑当前焦点窗口的方式，切换后立即生效",
                    insert_control,
                    p,
                ))
                .child(div().h(px(1.)).w_full().bg(p.line))
                .child(setting_row(
                    "手机默认发送",
                    "决定手机发送文字时立即上屏，还是留在输入框等待确认",
                    send_control,
                    p,
                )),
        )
        .into_any_element()
}

/// A full-width settings row: label + explanation on the left, control on the
/// right. Wraps the control onto its own line on narrow windows.
fn setting_row(
    title: &'static str,
    hint: &'static str,
    control: gpui::AnyElement,
    p: &Palette,
) -> gpui::AnyElement {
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
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(p.ink)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(16.))
                        .text_color(p.muted)
                        .child(hint),
                ),
        )
        .child(control)
        .into_any_element()
}

fn touchpad_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let presets = [
        ("precision", "精准办公", PRECISION),
        ("balanced", "均衡默认", BALANCED),
        ("fast", "大屏极速", FAST),
    ];
    let near = |a: f32, b: f32| (a - b).abs() < 0.03;
    let mut preset_row = div().flex().flex_row().gap_2();
    for (key, label, values) in presets {
        let active = near(shell.pointer_sensitivity, values.0)
            && near(shell.pointer_acceleration, values.1)
            && near(shell.pointer_inertia, values.2);
        preset_row = preset_row.child(
            Button::new(gpui::ElementId::Name(format!("preset-{key}").into()))
                .label(label)
                .when(active, |btn| btn.primary())
                .on_click(cx.listener(move |shell, _, window, cx| {
                    apply_preset(shell, values, window, cx);
                })),
        );
    }

    let slider_row = |id: &'static str,
                      label: &'static str,
                      value: f32,
                      state: &gpui::Entity<SliderState>,
                      min: f32,
                      max: f32,
                      p: &Palette| {
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_3()
            .child(div().w(px(88.)).text_size(px(13.)).child(label))
            .child(Slider::new(state).w(px(240.)))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(p.muted)
                    .w(px(64.))
                    .child(format!("{value:.2} / {max:.2} min {min:.2}")),
            )
            .when(id.is_empty(), |row| row.child(""))
    };

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("触控板手感", p))
        .child(card_hint("拖动实时生效，松手保存并同步到在线手机", p))
        .child(preset_row)
        .child(slider_row(
            "sensitivity",
            "灵敏度",
            shell.pointer_sensitivity,
            &shell.sensitivity.clone(),
            0.5,
            3.0,
            p,
        ))
        .child(slider_row(
            "acceleration",
            "加速度",
            shell.pointer_acceleration,
            &shell.acceleration.clone(),
            0.,
            2.0,
            p,
        ))
        .child(slider_row(
            "inertia",
            "惯性",
            shell.pointer_inertia,
            &shell.inertia.clone(),
            0.,
            1.5,
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(div().w(px(88.)).text_size(px(13.)).child("边缘手势"))
                .child(
                    Switch::new("pointer-gestures")
                        .checked(shell.pointer_gestures)
                        .on_click(cx.listener(|shell, _, _, cx| {
                            shell.pointer_gestures = !shell.pointer_gestures;
                            let (sensitivity, acceleration, inertia, gestures) = (
                                shell.pointer_sensitivity,
                                shell.pointer_acceleration,
                                shell.pointer_inertia,
                                shell.pointer_gestures,
                            );
                            let desktop = cx.global_mut::<crate::app::DesktopApp>();
                            if let Err(error) = store_pointer(
                                &desktop.shell,
                                sensitivity,
                                acceleration,
                                inertia,
                                gestures,
                            ) {
                                shell.error = Some(error);
                            } else {
                                shell.saved_until = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(1800),
                                );
                            }
                            cx.notify();
                        })),
                )
                .when(shell.saved_recently(), |row| {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.accent)
                            .child("✓ 已同步至在线设备"),
                    )
                }),
        )
        .into_any_element()
}

fn magnifier_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let size = shell.magnifier_size;
    let control = segmented(
        "magnifier-size",
        &[
            ("small", "小", size == palmpad_server::MagnifierSize::Small),
            (
                "medium",
                "中",
                size == palmpad_server::MagnifierSize::Medium,
            ),
            ("large", "大", size == palmpad_server::MagnifierSize::Large),
        ],
        p,
        cx,
        set_magnifier_size,
    );
    card(p)
        .v_flex()
        .gap(px(12.))
        .child(card_title("屏幕放大镜", p))
        .child(card_hint(
            "手机查看电脑屏幕时的放大镜尺寸，默认“中”；改动即时同步到在线设备",
            p,
        ))
        .child(setting_row(
            "放大镜尺寸",
            "同时影响手指放大镜与跟随电脑鼠标指针的放大镜",
            control,
            p,
        ))
        .into_any_element()
}

fn input_hud_card(
    _shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let (hud_enabled, hud_position, hud_locked, capabilities) = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        let settings = desktop.shell.settings();
        (
            desktop
                .hud_enabled
                .load(std::sync::atomic::Ordering::SeqCst),
            settings.input_hud.position,
            settings.input_hud.locked,
            crate::platform::hud_window::HudCapabilities::detect(),
        )
    };
    let mut position_text = match hud_position {
        Some(pos) => format!("自定义位置 · {}, {}", pos.x, pos.y),
        None => "默认位置 · 主屏底部居中".to_string(),
    };
    if hud_locked {
        position_text.push_str(" · 已锁定");
    }

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("桌面输入 HUD", p))
        .child(card_hint(
            "始终半透明悬浮；鼠标移入浮层即可拖动位置，并点击“锁定/解锁”固定或释放位置",
            p,
        ))
        .when(!capabilities.keep_above, |card| {
            card.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.warn)
                    .child("当前为纯 Wayland 会话：无法强制置顶与自定义位置，预览仍可用"),
            )
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(div().text_size(px(13.)).child("启用桌面预览浮层"))
                .child(
                    Switch::new("input-hud-enabled")
                        .checked(hud_enabled)
                        .on_click(cx.listener(|shell, _, _, cx| {
                            let current = cx
                                .global::<crate::app::DesktopApp>()
                                .hud_enabled
                                .load(std::sync::atomic::Ordering::SeqCst);
                            // Called from this view's listener: use the
                            // non-reentrant variant and notify ourselves.
                            if let Err(error) = crate::app::apply_input_hud_enabled(cx, !current) {
                                shell.error = Some(error);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(position_text),
                ),
        )
        .child(
            div().flex().flex_row().gap_2().child(
                Button::new("hud-reset")
                    .label("恢复默认位置")
                    .disabled(!hud_enabled)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        let hud = cx.global::<crate::app::DesktopApp>().hud.clone();
                        let mut settings = {
                            let desktop = cx.global::<crate::app::DesktopApp>();
                            desktop.shell.settings()
                        };
                        settings.input_hud.position = None;
                        let store = {
                            let desktop = cx.global_mut::<crate::app::DesktopApp>();
                            desktop.shell.store_settings(settings)
                        };
                        if let Err(error) = store {
                            shell.error = Some(error);
                            return;
                        }
                        if let Some(hud) = hud {
                            hud.place(cx, None);
                        }
                        cx.notify();
                    })),
            ),
        )
        .into_any_element()
}

fn phone_hud_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let mode = shell.hud_mode;
    let opacity = shell.hud_opacity_value;
    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("手机端遥测 HUD", p))
        .child(card_hint(
            "手机屏幕上的鼠标位置提示；改动无需重连即刻生效",
            p,
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(24.))
                .flex_wrap()
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(div().text_size(px(12.)).text_color(p.muted).child("形态"))
                        .child(segmented(
                            "hud-mode",
                            &[
                                ("off", "关闭", mode == palmpad_server::HudMode::Off),
                                (
                                    "watermark",
                                    "水印",
                                    mode == palmpad_server::HudMode::Watermark,
                                ),
                                ("strip", "顶部细条", mode == palmpad_server::HudMode::Strip),
                            ],
                            p,
                            cx,
                            set_hud_mode,
                        )),
                )
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child("不透明度"),
                        )
                        .child(Slider::new(&shell.hud_opacity.clone()).w(px(240.)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.muted)
                                .child(format!("{:.0}%", opacity * 100.)),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(24.))
                .child(mini_phone(mode, opacity, p)),
        )
        .into_any_element()
}

/// Native mini-phone preview: top strip / watermark rendered live.
fn mini_phone(mode: palmpad_server::HudMode, opacity: f32, p: &Palette) -> gpui::AnyElement {
    let strip_opacity = (opacity + 0.55).clamp(0.2, 1.);
    let inner = match mode {
        palmpad_server::HudMode::Off => None,
        palmpad_server::HudMode::Strip => Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(14.))
                .bg(gpui::black().opacity(strip_opacity)),
        ),
        palmpad_server::HudMode::Watermark => Some(
            div()
                .absolute()
                .bottom(px(8.))
                .right(px(10.))
                .text_size(px(10.))
                .text_color(gpui::white().opacity(opacity.max(0.15)))
                .child("PalmPad"),
        ),
    };
    div()
        .relative()
        .w(px(220.))
        .h(px(176.))
        .rounded(px(20.))
        .bg(p.ink)
        .border_1()
        .border_color(p.line_2)
        .overflow_hidden()
        .children(inner)
        .child(
            div()
                .absolute()
                .top(px(8.))
                .left(px(10.))
                .text_size(px(10.))
                .text_color(gpui::white().opacity(0.5))
                .child("预览"),
        )
        .into_any_element()
}

/// A compact segmented control: choices sit inside one rounded track, with
/// the active option highlighted in the accent soft tint.
fn segmented(
    id: &'static str,
    options: &[(&'static str, &'static str, bool)],
    p: &Palette,
    cx: &mut Context<ShellView>,
    on_pick: fn(&mut ShellView, &'static str, &mut Context<ShellView>),
) -> gpui::AnyElement {
    let mut group = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(11.))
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
                .rounded(px(8.))
                .text_size(px(13.))
                .when(*active, |option| {
                    option
                        .bg(p.accent_soft)
                        .text_color(p.accent)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!*active, |option| {
                    option.text_color(p.ink_2).hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener({
                        let key = *key;
                        move |shell, _, _, cx| on_pick(shell, key, cx)
                    }),
                )
                .child(text.to_string()),
        );
    }
    group.into_any_element()
}

// ---- actions -------------------------------------------------------------

fn apply_preset(
    shell: &mut ShellView,
    values: (f32, f32, f32),
    window: &mut gpui::Window,
    cx: &mut Context<ShellView>,
) {
    let set = |slider: &gpui::Entity<SliderState>,
               value: f32,
               window: &mut gpui::Window,
               cx: &mut Context<ShellView>| {
        slider.update(cx, |slider, cx| {
            slider.set_value(
                gpui_kit::base::slider::SliderValue::Single(value),
                window,
                cx,
            );
            cx.notify();
        });
    };
    set(&shell.sensitivity.clone(), values.0, window, cx);
    set(&shell.acceleration.clone(), values.1, window, cx);
    set(&shell.inertia.clone(), values.2, window, cx);
    shell.pointer_sensitivity = values.0;
    shell.pointer_acceleration = values.1;
    shell.pointer_inertia = values.2;
    let gestures = shell.pointer_gestures;
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    if let Err(error) = store_pointer(&desktop.shell, values.0, values.1, values.2, gestures) {
        shell.error = Some(error);
    } else {
        shell.saved_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
    }
    cx.notify();
}

fn set_insert_mode(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let mode = match key {
        "paste" => palmpad_server::InsertMode::Paste,
        "type" => palmpad_server::InsertMode::Type,
        _ => palmpad_server::InsertMode::Direct,
    };
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    let mut settings = desktop.shell.settings();
    settings.insert_mode = mode;
    let settings = match desktop.shell.store_settings(settings) {
        Ok(settings) => settings,
        Err(error) => {
            shell.error = Some(error);
            return;
        }
    };
    desktop
        .shell
        .text_sink
        .set_mode(match settings.insert_mode {
            palmpad_server::InsertMode::Paste => palmpad_input::TextMode::Paste,
            palmpad_server::InsertMode::Type => palmpad_input::TextMode::Type,
            palmpad_server::InsertMode::Direct => palmpad_input::TextMode::Direct,
        });
    shell.saved_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
    cx.notify();
}

fn set_send_mode(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let send = match key {
        "auto" => palmpad_server::SendMode::Auto,
        _ => palmpad_server::SendMode::Manual,
    };
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    let mut settings = desktop.shell.settings();
    settings.send_mode = send;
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
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "auto_send".into(),
            value: serde_json::json!(settings.send_mode == palmpad_server::SendMode::Auto),
        }));
    shell.saved_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
    cx.notify();
}

fn set_magnifier_size(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let size = match key {
        "small" => palmpad_server::MagnifierSize::Small,
        "large" => palmpad_server::MagnifierSize::Large,
        _ => palmpad_server::MagnifierSize::Medium,
    };
    shell.magnifier_size = size;
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    if let Err(error) = store_magnifier_size(&desktop.shell, size) {
        shell.error = Some(error);
    } else {
        shell.saved_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
    }
    cx.notify();
}

fn set_hud_mode(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let mode = match key {
        "off" => palmpad_server::HudMode::Off,
        "strip" => palmpad_server::HudMode::Strip,
        _ => palmpad_server::HudMode::Watermark,
    };
    shell.hud_mode = mode;
    let opacity = shell.hud_opacity_value;
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    let mut settings = desktop.shell.settings();
    settings.hud.mode = mode;
    settings.hud.opacity = opacity;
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
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "hud".into(),
            value: serde_json::json!({
                "mode": settings.hud.mode,
                "opacity": settings.hud.opacity,
            }),
        }));
    cx.notify();
}
