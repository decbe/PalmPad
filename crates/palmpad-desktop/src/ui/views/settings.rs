//! Touch & display settings: appearance & accent palette, text insertion
//! mode, touchpad feel (presets + live sliders), the desktop HUD controls and
//! the phone HUD / magnifier studio with a native mini-phone preview.

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::base::slider::SliderState;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::store_magnifier_size;
use super::shell::store_pointer;
use super::shell::ShellView;
use super::shell::ThemePref;
use crate::ui::components::{card, card_hint, card_title, pill, segmented, setting_row};
use crate::ui::theme::{
    mono_font_family, AccentTheme, Palette, RADIUS_MD, RADIUS_SM, TEXT_BADGE, TEXT_BODY, TEXT_HINT,
};

const PRECISION: (f32, f32, f32) = (1.15, 0.15, 0.);
const BALANCED: (f32, f32, f32) = (1.6, 0.35, 0.);
const FAST: (f32, f32, f32) = (2.35, 0.75, 0.25);
type PointerPreset = (f32, f32, f32);
type PresetEntry = (&'static str, &'static str, Option<PointerPreset>, bool);

pub fn render(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    let mut root = div().v_flex().gap(px(16.));
    if shell.saved_recently() {
        root = root.child(
            div().flex().flex_row().justify_end().child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(p.ok_soft)
                    .text_color(p.ok)
                    .text_size(px(TEXT_BADGE))
                    .child("设置已保存 · 已同步至在线设备"),
            ),
        );
    }
    root.child(appearance_card(shell, cx, p))
        .child(text_card(shell, cx, p))
        .child(asr_api_card(shell, window, cx, p, layout))
        .child(touchpad_card(shell, cx, p))
        .child(input_hud_card(shell, cx, p))
        .child(phone_hud_card(shell, cx, p))
        .into_any_element()
}

// ---- appearance ----------------------------------------------------------

fn appearance_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let dark = Theme::global(cx).mode == ThemeMode::Dark;
    let pref = shell.theme_pref;
    let appearance = segmented(
        "desktop-theme",
        &[
            ("auto", "跟随系统", pref == ThemePref::Auto),
            ("light", "浅色", pref == ThemePref::Light),
            ("dark", "深色", pref == ThemePref::Dark),
        ],
        p,
        cx,
        set_theme_pref,
    );

    let mut swatches = div().flex().flex_row().flex_wrap().gap_2();
    for accent in AccentTheme::ALL {
        let active = shell.accent_theme == accent;
        let id = format!("settings-accent-{}", accent.as_str());
        swatches = swatches.child(
            div()
                .id(id)
                .cursor_pointer()
                .flex_1()
                .min_w(px(136.))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(RADIUS_MD))
                .border_1()
                .border_color(if active { p.accent } else { p.line })
                .when(active, |card| card.bg(p.accent_soft))
                .when(!active, |card| card.bg(p.surface).hover(|s| s.bg(p.fill)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| shell.set_accent_theme(accent, cx)),
                )
                .child(
                    div()
                        .size(px(18.))
                        .rounded_full()
                        .bg(gpui::rgb(accent.swatch(dark)))
                        .border_1()
                        .border_color(gpui::white().opacity(0.35)),
                )
                .child(
                    div()
                        .v_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(TEXT_BODY))
                                .text_color(if active { p.accent_text } else { p.ink })
                                .child(accent.label()),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_BADGE))
                                .text_color(p.muted)
                                .child(accent.hint()),
                        ),
                )
                .when(active, |card| {
                    card.child(
                        gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Check)
                            .size(px(14.))
                            .text_color(p.accent_text),
                    )
                }),
        );
    }

    let sync = Switch::new("sync-accent")
        .checked(shell.sync_accent)
        .on_click(cx.listener(|shell, _, _, cx| {
            shell.set_sync_accent(!shell.sync_accent, cx);
        }));

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("外观与配色", p))
        .child(card_hint(
            "配色全部通过 WCAG AA 对比度校验，改动立即应用并记住",
            p,
        ))
        .child(setting_row(
            "界面外观",
            "深浅模式可跟随系统自动切换",
            appearance,
            p,
        ))
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(
            div()
                .v_flex()
                .gap_2()
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child("强调色"),
                )
                .child(swatches),
        )
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(setting_row(
            "同步配色到手机",
            if shell.sync_accent {
                "手机端会跟随桌面配色；关闭后手机独立设置"
            } else {
                "已关闭，手机保留自己的配色"
            },
            sync.into_any_element(),
            p,
        ))
        .into_any_element()
}

// ---- text ----------------------------------------------------------------

fn text_card(_shell: &mut ShellView, cx: &mut Context<ShellView>, p: &Palette) -> gpui::AnyElement {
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

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("文本上屏与发送", p))
        .child(card_hint(
            "手机发来的文字如何进入电脑，以及手机默认的发送方式",
            p,
        ))
        .child(setting_row(
            "上屏方式",
            "粘贴最快；逐键输入兼容性最好；直接注入不经剪贴板",
            insert_control,
            p,
        ))
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(setting_row(
            "手机默认发送",
            "自动发送立即上屏；手动确认先留在手机输入框",
            send_control,
            p,
        ))
        .into_any_element()
}

// ---- speech recognition API ----------------------------------------------

fn asr_api_card(
    shell: &mut ShellView,
    window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    let saved = cx.global::<crate::app::DesktopApp>().shell.asr_config();
    let status = cx
        .global::<crate::app::DesktopApp>()
        .shell
        .app_state
        .asr_status();

    if shell.asr_base_url.is_none() {
        let base_url = saved.base_url.clone();
        shell.asr_base_url = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(base_url)
        }));
        let model = saved.model.clone();
        shell.asr_model = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("whisper-1 / gpt-4o-mini-transcribe")
                .default_value(model)
        }));
        let api_key = saved.api_key.clone();
        shell.asr_api_key = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("sk-…")
                .masked(true)
                .default_value(api_key)
        }));
        let language = saved.language.clone();
        shell.asr_language = Some(cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("自动识别（可填 zh、en 等）")
                .default_value(language)
        }));
    }

    let configured = !saved.is_empty();
    let status_pill = if status.available {
        pill(format!("已就绪 · {}", saved.model), p.ok_soft, p.ok).into_any_element()
    } else if configured {
        pill("配置不完整", p.warn_soft, p.warn).into_any_element()
    } else {
        pill("未配置", p.fill, p.muted).into_any_element()
    };

    let field = |label: &'static str, input: &gpui::Entity<InputState>, masked: bool| {
        let mut control = Input::new(input).w_full();
        if masked {
            control = control.mask_toggle();
        }
        div()
            .v_flex()
            .min_w(px(0.))
            .gap(px(4.))
            .child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.muted)
                    .child(label),
            )
            .child(control)
    };

    let cols = if layout.narrow { 1 } else { 2 };
    let fields = div()
        .grid()
        .grid_cols(cols)
        .gap_3()
        .child(field(
            "接口地址",
            shell.asr_base_url.as_ref().unwrap(),
            false,
        ))
        .child(field("模型", shell.asr_model.as_ref().unwrap(), false))
        .child(field("API Key", shell.asr_api_key.as_ref().unwrap(), true))
        .child(field(
            "语言（可选）",
            shell.asr_language.as_ref().unwrap(),
            false,
        ));

    let clear = Button::new("asr-clear")
        .label("清空配置")
        .disabled(!configured)
        .on_click(cx.listener(|shell, _, window, cx| {
            clear_asr_api(shell, window, cx);
        }));
    let save = Button::new("asr-save")
        .primary()
        .label("保存并应用")
        .on_click(cx.listener(|shell, _, window, cx| {
            save_asr_api(shell, window, cx);
        }));

    let mut body = card(p)
        .v_flex()
        .gap_3()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_wrap()
                .child(card_title("语音识别 API", p))
                .child(status_pill),
        )
        .child(card_hint(
            "手机语音输入通过 OpenAI 兼容的 /audio/transcriptions 接口转写，支持任意兼容服务",
            p,
        ));

    if configured && !status.available {
        body = body.child(
            div()
                .rounded(px(RADIUS_MD))
                .bg(p.warn_soft)
                .px(px(12.))
                .py(px(8.))
                .text_size(px(TEXT_HINT))
                .text_color(p.warn)
                .child(
                    status
                        .detail
                        .clone()
                        .unwrap_or_else(|| "配置不可用，请检查后重新保存".into()),
                ),
        );
    }

    body.child(fields)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_wrap()
                .child(
                    div()
                        .text_size(px(TEXT_HINT))
                        .line_height(px(17.))
                        .text_color(p.muted)
                        .child("API Key 仅保存在本机 asr.json（仅当前用户可读），不会下发给手机，也不写入审计日志"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(clear)
                        .child(save),
                ),
        )
        .into_any_element()
}

fn read_asr_input(input: &Option<gpui::Entity<InputState>>, cx: &Context<ShellView>) -> String {
    input
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default()
}

fn write_asr_input(
    input: &Option<gpui::Entity<InputState>>,
    value: String,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) {
    if let Some(input) = input {
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

fn save_asr_api(shell: &mut ShellView, window: &mut Window, cx: &mut Context<ShellView>) {
    let config = palmpad_server::AsrApiConfig {
        base_url: read_asr_input(&shell.asr_base_url, cx),
        api_key: read_asr_input(&shell.asr_api_key, cx),
        model: read_asr_input(&shell.asr_model, cx),
        language: read_asr_input(&shell.asr_language, cx),
    };
    let result = cx
        .global_mut::<crate::app::DesktopApp>()
        .shell
        .store_asr_config(config);
    match result {
        Ok(saved) => {
            shell.error = None;
            write_asr_input(&shell.asr_base_url, saved.base_url, window, cx);
            write_asr_input(&shell.asr_model, saved.model, window, cx);
            write_asr_input(&shell.asr_api_key, saved.api_key, window, cx);
            write_asr_input(&shell.asr_language, saved.language, window, cx);
            shell.saved_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
        }
        Err(error) => shell.error = Some(format!("语音识别 API 保存失败：{error}")),
    }
    cx.notify();
}

fn clear_asr_api(shell: &mut ShellView, window: &mut Window, cx: &mut Context<ShellView>) {
    let result = cx
        .global_mut::<crate::app::DesktopApp>()
        .shell
        .store_asr_config(palmpad_server::AsrApiConfig::default());
    match result {
        Ok(_) => {
            shell.error = None;
            write_asr_input(&shell.asr_base_url, String::new(), window, cx);
            write_asr_input(&shell.asr_model, String::new(), window, cx);
            write_asr_input(&shell.asr_api_key, String::new(), window, cx);
            write_asr_input(&shell.asr_language, String::new(), window, cx);
            shell.saved_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
        }
        Err(error) => shell.error = Some(format!("语音识别 API 清除失败：{error}")),
    }
    cx.notify();
}

// ---- touchpad ------------------------------------------------------------

fn touchpad_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let near = |a: f32, b: f32| (a - b).abs() < 0.03;
    let precision = near(shell.pointer_sensitivity, PRECISION.0)
        && near(shell.pointer_acceleration, PRECISION.1)
        && near(shell.pointer_inertia, PRECISION.2);
    let balanced = near(shell.pointer_sensitivity, BALANCED.0)
        && near(shell.pointer_acceleration, BALANCED.1)
        && near(shell.pointer_inertia, BALANCED.2);
    let fast = near(shell.pointer_sensitivity, FAST.0)
        && near(shell.pointer_acceleration, FAST.1)
        && near(shell.pointer_inertia, FAST.2);
    let custom = !precision && !balanced && !fast;

    let mut preset_track = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(RADIUS_MD))
        .bg(p.fill)
        .border_1()
        .border_color(p.line);
    let preset_items: [PresetEntry; 4] = [
        ("precision", "精准办公", Some(PRECISION), precision),
        ("balanced", "均衡默认", Some(BALANCED), balanced),
        ("fast", "大屏极速", Some(FAST), fast),
        ("custom", "自定义", None, custom),
    ];
    for (key, label, values, active) in preset_items {
        let chip = div()
            .id(gpui::ElementId::Name(format!("touch-preset-{key}").into()))
            .px(px(14.))
            .py(px(6.))
            .rounded(px(RADIUS_SM))
            .text_size(px(TEXT_BODY))
            .when(active, |chip| {
                chip.bg(p.surface)
                    .border_1()
                    .border_color(p.line)
                    .text_color(p.accent_text)
                    .font_weight(gpui::FontWeight::MEDIUM)
            })
            .when(!active, |chip| {
                chip.text_color(p.ink_2).hover(|s| s.bg(p.surface_3))
            })
            .child(label.to_string());
        preset_track = preset_track.child(match values {
            Some(values) => chip.cursor_pointer().on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |shell, _, window, cx| {
                    apply_preset(shell, values, window, cx);
                }),
            ),
            None => chip,
        });
    }

    let slider_row = |label: &'static str,
                      value: f32,
                      min_label: &'static str,
                      max_label: &'static str,
                      state: &gpui::Entity<SliderState>,
                      p: &Palette| {
        div()
            .v_flex()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .text_color(p.ink)
                            .child(label),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(mono_font_family(cx))
                            .text_size(px(TEXT_HINT))
                            .text_color(p.muted)
                            .child(format!("{value:.2}")),
                    ),
            )
            .child(Slider::new(state).w_full())
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .text_size(px(TEXT_BADGE))
                    .text_color(p.muted)
                    .child(min_label)
                    .child(max_label),
            )
    };

    let gestures = Switch::new("pointer-gestures")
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
            if let Err(error) =
                store_pointer(&desktop.shell, sensitivity, acceleration, inertia, gestures)
            {
                shell.error = Some(error);
            } else {
                shell.saved_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(1800));
            }
            cx.notify();
        }));

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("触控板手感", p))
        .child(card_hint("拖动即时生效，松手保存并同步到在线手机", p))
        .child(preset_track)
        .child(slider_row(
            "灵敏度",
            shell.pointer_sensitivity,
            "稳",
            "快",
            &shell.sensitivity.clone(),
            p,
        ))
        .child(slider_row(
            "加速度",
            shell.pointer_acceleration,
            "线性",
            "加速",
            &shell.acceleration.clone(),
            p,
        ))
        .child(slider_row(
            "惯性",
            shell.pointer_inertia,
            "即停",
            "滑行",
            &shell.inertia.clone(),
            p,
        ))
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(setting_row(
            "边缘手势",
            "从手机屏幕边缘滑动，触发电脑上的返回、主页等手势",
            gestures.into_any_element(),
            p,
        ))
        .into_any_element()
}

// ---- desktop input HUD ---------------------------------------------------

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

    let enable_switch = Switch::new("input-hud-enabled")
        .checked(hud_enabled)
        .on_click(cx.listener(|shell, _, _, cx| {
            let current = cx
                .global::<crate::app::DesktopApp>()
                .hud_enabled
                .load(std::sync::atomic::Ordering::SeqCst);
            if let Err(error) = crate::app::apply_input_hud_enabled(cx, !current) {
                shell.error = Some(error);
            }
            cx.notify();
        }));

    let controls = div()
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            Button::new("hud-demo")
                .label("预览效果")
                .disabled(!hud_enabled)
                .on_click(cx.listener(|shell, _, _, cx| {
                    let text = "PalmPad 桌面输入预览 · 手机输入会显示在这里";
                    let hud = {
                        let desktop = cx.global_mut::<crate::app::DesktopApp>();
                        desktop.hud_preview = text.to_string();
                        desktop.hud.clone()
                    };
                    if let Some(hud) = hud.filter(|hud| hud.enabled()) {
                        hud.set_text(cx, text.to_string());
                    }
                    let _ = shell;
                })),
        )
        .child(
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
        );

    card(p)
        .v_flex()
        .gap_3()
        .child(card_title("桌面输入浮窗", p))
        .child(card_hint(
            "在电脑桌面上显示手机正在输入的文字，拖动可移动位置",
            p,
        ))
        .when(!capabilities.keep_above, |card| {
            card.child(
                div()
                    .text_size(px(TEXT_HINT))
                    .text_color(p.warn)
                    .child("当前为纯 Wayland 会话：无法强制置顶与自定义位置，预览仍可用"),
            )
        })
        .child(setting_row(
            "启用桌面预览浮层",
            position_text,
            enable_switch.into_any_element(),
            p,
        ))
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(setting_row(
            "位置与预览",
            "鼠标移入浮层即可拖动，点「锁定」固定位置",
            controls.into_any_element(),
            p,
        ))
        .into_any_element()
}

// ---- phone HUD + magnifier ----------------------------------------------

fn phone_hud_card(
    shell: &mut ShellView,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let mode = shell.hud_mode;
    let opacity = shell.hud_opacity_value;
    let size = shell.magnifier_size;
    let magnifier = segmented(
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
        .gap_3()
        .child(card_title("手机端显示", p))
        .child(card_hint(
            "手机屏幕上的鼠标位置提示与放大镜，改动即刻生效",
            p,
        ))
        .child(setting_row(
            "遥测形态",
            "在手机画面上叠加鼠标位置提示",
            segmented(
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
            ),
            p,
        ))
        .child(div().h(px(1.)).w_full().bg(p.line))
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
                                .text_size(px(TEXT_BODY))
                                .text_color(p.ink)
                                .child("不透明度"),
                        )
                        .child(
                            div()
                                .font_family(mono_font_family(cx))
                                .text_size(px(TEXT_HINT))
                                .text_color(p.muted)
                                .child(format!("{:.0}%", opacity * 100.)),
                        ),
                )
                .child(Slider::new(&shell.hud_opacity.clone()).w_full()),
        )
        .child(div().h(px(1.)).w_full().bg(p.line))
        .child(setting_row(
            "放大镜尺寸",
            "手指放大镜与鼠标跟随放大镜共用此尺寸",
            magnifier,
            p,
        ))
        .child(mini_phone(mode, opacity, p))
        .into_any_element()
}

/// Native mini-phone preview: a fixed dark simulated screen so the HUD is
/// legible in both app themes, rendering the top strip / watermark live.
fn mini_phone(mode: palmpad_server::HudMode, opacity: f32, _p: &Palette) -> gpui::AnyElement {
    let strip_opacity = (opacity + 0.55).clamp(0.25, 1.);
    let screen_bg = gpui::rgb(0x121418);
    let mock_card = gpui::rgb(0x1B2029);
    let mock_card_2 = gpui::rgb(0x232935);
    let mut screen = div()
        .relative()
        .w(px(238.))
        .h(px(196.))
        .rounded(px(22.))
        .bg(screen_bg)
        .border_1()
        .border_color(gpui::rgb(0x2E3440))
        .overflow_hidden();
    // Mock phone content so the preview reads as a real phone screen.
    screen = screen
        .child(
            div()
                .absolute()
                .top(px(10.))
                .left(px(14.))
                .right(px(14.))
                .flex()
                .flex_row()
                .justify_between()
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(gpui::white().opacity(0.55))
                        .child("9:41"),
                )
                .child(
                    div()
                        .text_size(px(9.))
                        .text_color(gpui::white().opacity(0.4))
                        .child("手机画面预览"),
                ),
        )
        .child(
            div()
                .absolute()
                .top(px(30.))
                .left(px(14.))
                .right(px(14.))
                .h(px(36.))
                .rounded(px(8.))
                .bg(mock_card),
        )
        .child(
            div()
                .absolute()
                .top(px(76.))
                .left(px(14.))
                .w(px(120.))
                .h(px(10.))
                .rounded(px(4.))
                .bg(mock_card),
        )
        .child(
            div()
                .absolute()
                .top(px(94.))
                .left(px(14.))
                .w(px(170.))
                .h(px(10.))
                .rounded(px(4.))
                .bg(mock_card_2),
        )
        .child(
            div()
                .absolute()
                .top(px(112.))
                .left(px(14.))
                .w(px(140.))
                .h(px(10.))
                .rounded(px(4.))
                .bg(mock_card),
        )
        .child(
            div()
                .absolute()
                .bottom(px(8.))
                .left(px(0.))
                .right(px(0.))
                .flex()
                .justify_center()
                .child(
                    div()
                        .w(px(64.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(gpui::white().opacity(0.35)),
                ),
        );

    match mode {
        palmpad_server::HudMode::Off => {}
        palmpad_server::HudMode::Strip => {
            screen = screen.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(20.))
                    .bg(gpui::black().opacity(strip_opacity))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .px(px(8.))
                    .child(div().size(px(5.)).rounded_full().bg(gpui::rgb(0x34C759)))
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(gpui::white().opacity(0.88))
                            .child("已连接 · 手机控制中"),
                    ),
            );
        }
        palmpad_server::HudMode::Watermark => {
            screen = screen.child(
                div()
                    .absolute()
                    .bottom(px(18.))
                    .right(px(12.))
                    .text_size(px(10.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(gpui::white().opacity(opacity.max(0.2)))
                    .child("PalmPad"),
            );
        }
    }
    screen.into_any_element()
}

// ---- actions -------------------------------------------------------------

fn set_theme_pref(shell: &mut ShellView, key: &'static str, cx: &mut Context<ShellView>) {
    let pref = match key {
        "light" => ThemePref::Light,
        "dark" => ThemePref::Dark,
        _ => ThemePref::Auto,
    };
    shell.set_theme_pref(pref, cx);
}

fn apply_preset(
    shell: &mut ShellView,
    values: (f32, f32, f32),
    window: &mut Window,
    cx: &mut Context<ShellView>,
) {
    let set = |slider: &gpui::Entity<SliderState>,
               value: f32,
               window: &mut Window,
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
    let desktop = cx.global_mut::<crate::app::DesktopApp>();
    if let Err(error) = store_pointer(
        &desktop.shell,
        values.0,
        values.1,
        values.2,
        shell.pointer_gestures,
    ) {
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
