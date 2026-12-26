//! Keyboard shortcut mappings: the PC-owned list of modifier+key buttons that
//! is pushed to the phone keyboard drawer over the existing `config` message.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::StyledExt as _;

use super::shell::{store_shortcuts, ShellView};
use crate::ui::components::{card, card_hint, card_title, icon_text};
use crate::ui::theme::Palette;

const SAVED_FOR: Duration = Duration::from_millis(1800);

const LETTER_KEYS: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z",
];
const LETTER_LABELS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z",
];
const DIGIT_KEYS: [&str; 10] = [
    "digit0", "digit1", "digit2", "digit3", "digit4", "digit5", "digit6", "digit7", "digit8",
    "digit9",
];
const DIGIT_LABELS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const FUNCTION_KEYS: [&str; 12] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];
const FUNCTION_LABELS: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

const NAVIGATION_KEYS: &[(&str, &str)] = &[
    ("enter", "Enter"),
    ("escape", "Esc"),
    ("tab", "Tab"),
    ("space", "空格"),
    ("backspace", "⌫"),
    ("delete", "Del"),
    ("insert", "Ins"),
    ("home", "Home"),
    ("end", "End"),
    ("page_up", "PgUp"),
    ("page_down", "PgDn"),
    ("up", "↑"),
    ("down", "↓"),
    ("left", "←"),
    ("right", "→"),
];

const MEDIA_KEYS: &[(&str, &str)] = &[
    ("volume_up", "音量+"),
    ("volume_down", "音量−"),
    ("volume_mute", "静音"),
    ("print_screen", "PrtSc"),
];

const PUNCTUATION_KEYS: &[(&str, &str)] = &[
    ("comma", ","),
    ("period", "."),
    ("slash", "/"),
    ("semicolon", ";"),
    ("quote", "'"),
    ("left_bracket", "["),
    ("right_bracket", "]"),
    ("backslash", "\\"),
    ("minus", "-"),
    ("equal", "="),
    ("backtick", "`"),
];

pub struct ShortcutKeyGroup {
    pub name: &'static str,
    pub keys: Vec<(&'static str, &'static str)>,
}

/// Target keys the picker offers, grouped for readability. Every value is a
/// `palmpad_core::Key` serde name; the unit test decodes them all.
pub fn shortcut_key_groups() -> Vec<ShortcutKeyGroup> {
    fn pairs(keys: &[&'static str], labels: &[&'static str]) -> Vec<(&'static str, &'static str)> {
        keys.iter().copied().zip(labels.iter().copied()).collect()
    }
    vec![
        ShortcutKeyGroup {
            name: "字母",
            keys: pairs(&LETTER_KEYS, &LETTER_LABELS),
        },
        ShortcutKeyGroup {
            name: "数字",
            keys: pairs(&DIGIT_KEYS, &DIGIT_LABELS),
        },
        ShortcutKeyGroup {
            name: "功能键",
            keys: pairs(&FUNCTION_KEYS, &FUNCTION_LABELS),
        },
        ShortcutKeyGroup {
            name: "编辑 / 导航",
            keys: NAVIGATION_KEYS.to_vec(),
        },
        ShortcutKeyGroup {
            name: "媒体 / 系统",
            keys: MEDIA_KEYS.to_vec(),
        },
        ShortcutKeyGroup {
            name: "标点",
            keys: PUNCTUATION_KEYS.to_vec(),
        },
    ]
}

pub fn is_shortcut_key(key: &str) -> bool {
    !key.is_empty()
        && serde_json::from_value::<palmpad_core::Key>(serde_json::Value::String(key.to_owned()))
            .is_ok()
}

pub fn shortcut_key_label(key: &str) -> String {
    let fixed = match key {
        "enter" => Some("Enter"),
        "escape" => Some("Esc"),
        "tab" => Some("Tab"),
        "space" => Some("空格"),
        "backspace" => Some("⌫"),
        "delete" => Some("Del"),
        "insert" => Some("Ins"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "page_up" => Some("PgUp"),
        "page_down" => Some("PgDn"),
        "up" => Some("↑"),
        "down" => Some("↓"),
        "left" => Some("←"),
        "right" => Some("→"),
        "volume_up" => Some("音量+"),
        "volume_down" => Some("音量−"),
        "volume_mute" => Some("静音"),
        "print_screen" => Some("PrtSc"),
        "comma" => Some(","),
        "period" => Some("."),
        "slash" => Some("/"),
        "semicolon" => Some(";"),
        "quote" => Some("'"),
        "left_bracket" => Some("["),
        "right_bracket" => Some("]"),
        "backslash" => Some("\\"),
        "minus" => Some("-"),
        "equal" => Some("="),
        "backtick" => Some("`"),
        _ => None,
    };
    if let Some(label) = fixed {
        return label.to_owned();
    }
    if key.len() == 1 {
        let byte = key.as_bytes()[0];
        if byte.is_ascii_lowercase() {
            return key.to_ascii_uppercase();
        }
    }
    if let Some(rest) = key.strip_prefix("digit") {
        if rest.len() == 1 && rest.as_bytes()[0].is_ascii_digit() {
            return rest.to_owned();
        }
    }
    if let Some(rest) = key.strip_prefix('f') {
        if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit()) {
            return format!("F{rest}");
        }
    }
    key.to_owned()
}

/// Lucide icon for navigation keys whose label used to be a Unicode glyph.
fn key_icon(key: &str) -> Option<gpui_kit::assets::IconName> {
    use gpui_kit::assets::IconName;
    match key {
        "backspace" => Some(IconName::Delete),
        "up" => Some(IconName::ArrowUp),
        "down" => Some(IconName::ArrowDown),
        "left" => Some(IconName::ArrowLeft),
        "right" => Some(IconName::ArrowRight),
        _ => None,
    }
}

/// Render a binding as e.g. `Ctrl + E` (Ctrl, Alt, Shift, Meta order).
pub fn format_shortcut(binding: &palmpad_server::ShortcutBinding) -> String {
    let mut parts = Vec::new();
    if binding.mods.ctrl {
        parts.push("Ctrl".to_owned());
    }
    if binding.mods.alt {
        parts.push("Alt".to_owned());
    }
    if binding.mods.shift {
        parts.push("Shift".to_owned());
    }
    if binding.mods.meta {
        parts.push("Meta".to_owned());
    }
    parts.push(shortcut_key_label(&binding.key));
    parts.join(" + ")
}

pub fn next_shortcut_id(existing: &[palmpad_server::ShortcutBinding]) -> String {
    let reserved: std::collections::HashSet<String> = existing
        .iter()
        .filter_map(|binding| {
            let id = binding.id.trim();
            (!id.is_empty()).then(|| id.to_owned())
        })
        .collect();
    let mut sequence = 1usize;
    loop {
        let candidate = format!("shortcut-{sequence}");
        if !reserved.contains(&candidate) {
            return candidate;
        }
        sequence += 1;
    }
}

/// Add a binding (or replace the one with `editing_id`), then run the server's
/// sanitizer so the persisted list always matches what the phone will receive.
pub fn upsert_shortcut(
    existing: &[palmpad_server::ShortcutBinding],
    editing_id: Option<&str>,
    label: Option<&str>,
    key: &str,
    mods: palmpad_server::ShortcutMods,
) -> Result<Vec<palmpad_server::ShortcutBinding>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("请先选择目标键。".into());
    }
    if !is_shortcut_key(key) {
        return Err("目标键无效。".into());
    }
    let label = label
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let mut next = existing.to_vec();
    if let Some(id) = editing_id {
        let Some(index) = next.iter().position(|binding| binding.id == id) else {
            return Err("找不到要编辑的快捷键。".into());
        };
        next[index] = palmpad_server::ShortcutBinding {
            id: id.to_owned(),
            label,
            key: key.to_owned(),
            mods,
        };
    } else {
        if next.len() >= palmpad_server::SHORTCUT_MAX {
            return Err("最多只能配置 12 个快捷键，请先删除一个后再添加。".into());
        }
        let id = next_shortcut_id(&next);
        next.push(palmpad_server::ShortcutBinding {
            id,
            label,
            key: key.to_owned(),
            mods,
        });
    }
    Ok(palmpad_server::settings::sanitize_shortcuts(&next))
}

pub fn delete_shortcut(
    existing: &[palmpad_server::ShortcutBinding],
    id: &str,
) -> Vec<palmpad_server::ShortcutBinding> {
    existing
        .iter()
        .filter(|binding| binding.id != id)
        .cloned()
        .collect()
}

pub struct ShortcutEditorState {
    /// Id of the binding being edited; `None` while adding a new one.
    pub editing_id: Option<String>,
    pub key: Option<String>,
    pub mods: palmpad_server::ShortcutMods,
    pub label_input: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    pub error: Option<String>,
    /// Key-picker category tab currently visible (0..groups.len()).
    pub active_group: usize,
}

pub fn render(
    shell: &mut ShellView,
    _window: &mut Window,
    cx: &mut Context<ShellView>,
    p: &Palette,
    _layout: &crate::ui::layout::Layout,
) -> gpui::AnyElement {
    let shortcuts = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.settings().shortcuts
    };
    let count = shortcuts.len();
    let quota = palmpad_server::SHORTCUT_MAX;

    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap_2()
        .child(card_title("快捷键映射", p))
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
                        .child(format!("{count} / {quota} 条")),
                )
                .child(
                    div().w(px(96.)).h(px(4.)).rounded_full().bg(p.fill).child(
                        div()
                            .h_full()
                            .w(gpui::relative((count as f32 / quota as f32).min(1.)))
                            .rounded_full()
                            .bg(if count >= quota { p.danger } else { p.accent }),
                    ),
                )
                .when(shell.saved_recently(), |row| {
                    row.child(
                        div()
                            .px(px(10.))
                            .py(px(4.))
                            .rounded_full()
                            .bg(p.accent_soft)
                            .text_color(p.accent)
                            .text_size(px(11.))
                            .child(icon_text(
                                gpui_kit::assets::IconName::Check,
                                "已同步至在线设备",
                                p.accent,
                                12.,
                            )),
                    )
                }),
        );

    let mut body = card(p).v_flex().gap_3().child(header).child(card_hint(
        "这里的按钮会出现在手机键盘抽屉；手机也能自建本机快捷键",
        p,
    ));

    if let Some(editor) = shell.shortcut_editor.as_ref() {
        body = body.child(editor_form(
            editor,
            count >= quota && editor.editing_id.is_none(),
            p,
            cx,
        ));
    } else {
        let mut list = div().v_flex().gap_2();
        if shortcuts.is_empty() {
            list = list.child(
                div()
                    .v_flex()
                    .gap_1()
                    .rounded(px(crate::ui::theme::RADIUS_LG))
                    .bg(p.fill)
                    .p(px(16.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(p.ink)
                            .child("还没有快捷键"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child("点「＋ 添加」配置一个组合键，例如 Orca 语音 / Ctrl + E"),
                    ),
            );
        } else {
            for binding in &shortcuts {
                list = list.child(shortcut_row(binding, cx, p));
            }
        }
        body = body.child(list).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    Button::new("shortcut-add")
                        .primary()
                        .icon(gpui_kit::assets::IconName::Plus)
                        .label(if count >= quota {
                            "已达上限"
                        } else {
                            "添加快捷键"
                        })
                        .disabled(count >= quota)
                        .on_click(cx.listener(|shell, _, window, cx| {
                            open_editor(shell, None, window, cx);
                        })),
                )
                .when(count >= quota, |row| {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child("已达 12 条上限，请先删除一条后再添加"),
                    )
                }),
        );
    }

    if let Some((previous, at)) = shell.shortcut_undo.as_ref() {
        if at.elapsed() < Duration::from_secs(4) {
            let previous = previous.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(crate::ui::theme::RADIUS_MD))
                    .bg(p.ink)
                    .text_color(p.surface)
                    .child(
                        div()
                            .text_size(px(crate::ui::theme::TEXT_HINT))
                            .child("已删除快捷键"),
                    )
                    .child(
                        Button::new("shortcut-undo")
                            .label("撤销")
                            .on_click(cx.listener(move |shell, _, _, cx| {
                                let result = {
                                    let desktop = cx.global_mut::<crate::app::DesktopApp>();
                                    store_shortcuts(&desktop.shell, previous.clone())
                                };
                                match result {
                                    Ok(_) => {
                                        shell.shortcut_undo = None;
                                        shell.saved_until = Some(Instant::now() + SAVED_FOR);
                                    }
                                    Err(error) => shell.error = Some(error),
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
    }

    body.into_any_element()
}

fn keycap(text: &str, active: bool, p: &Palette, size: f32) -> gpui::Div {
    div()
        .px(px(size * 0.55))
        .py(px(size * 0.22))
        .rounded(px(crate::ui::theme::RADIUS_SM))
        .border_1()
        .border_color(if active { p.accent } else { p.line_2 })
        .when(active, |cap| {
            cap.bg(p.accent_soft).text_color(p.accent_text)
        })
        .when(!active, |cap| cap.bg(p.surface).text_color(p.ink))
        .text_size(px(size))
        .font_weight(gpui::FontWeight::MEDIUM)
        .child(text.to_string())
}

fn combo_keycaps(combo: &str, p: &Palette, size: f32) -> gpui::Div {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.));
    for (index, part) in combo.split(" + ").enumerate() {
        if index > 0 {
            row = row.child(div().text_size(px(size)).text_color(p.muted).child("+"));
        }
        row = row.child(keycap(part.trim(), false, p, size));
    }
    row
}

fn shortcut_row(
    binding: &palmpad_server::ShortcutBinding,
    cx: &mut Context<ShellView>,
    p: &Palette,
) -> gpui::AnyElement {
    let combo = format_shortcut(binding);
    let edit_binding = binding.clone();
    let delete_id = binding.id.clone();

    div()
        .id(gpui::ElementId::Name(
            format!("shortcut-row-{}", binding.id).into(),
        ))
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .p(px(12.))
        .rounded(px(crate::ui::theme::RADIUS_MD))
        .bg(p.fill)
        .child(
            div()
                .v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap_1()
                .when_some(binding.label.clone(), |col, label| {
                    col.child(
                        div()
                            .text_size(px(crate::ui::theme::TEXT_BODY))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .overflow_hidden()
                            .child(label),
                    )
                })
                .child(combo_keycaps(&combo, p, 12.)),
        )
        .child(
            Button::new(gpui::ElementId::Name(
                format!("shortcut-edit-{}", binding.id).into(),
            ))
            .icon(gpui_kit::assets::IconName::Pencil)
            .ghost()
            .on_click(cx.listener(move |shell, _, window, cx| {
                open_editor(shell, Some(edit_binding.clone()), window, cx);
            })),
        )
        .child(
            Button::new(gpui::ElementId::Name(
                format!("shortcut-delete-{}", binding.id).into(),
            ))
            .icon(gpui_kit::assets::IconName::Trash)
            .ghost()
            .on_click(cx.listener(move |shell, _, _, cx| {
                delete_binding(shell, &delete_id, cx);
            })),
        )
        .into_any_element()
}

fn editor_form(
    editor: &ShortcutEditorState,
    at_capacity: bool,
    p: &Palette,
    cx: &mut Context<ShellView>,
) -> gpui::AnyElement {
    let title = if editor.editing_id.is_some() {
        "编辑快捷键"
    } else {
        "添加快捷键"
    };
    let preview = match editor.key.as_deref() {
        Some(key) if is_shortcut_key(key) => format_shortcut(&palmpad_server::ShortcutBinding {
            id: String::new(),
            label: None,
            key: key.to_owned(),
            mods: editor.mods,
        }),
        _ => "选择目标键后预览组合键".to_owned(),
    };
    let preview_empty = editor
        .key
        .as_deref()
        .is_none_or(|key| !is_shortcut_key(key));
    let can_save = !preview_empty;
    let preview_body = if preview_empty {
        div().child(preview)
    } else {
        combo_keycaps(&preview, p, 15.)
    };

    let mut form = div()
        .v_flex()
        .gap_3()
        .p(px(16.))
        .rounded(px(crate::ui::theme::RADIUS_LG))
        .bg(p.fill)
        .child(
            div()
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(title),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .rounded(px(crate::ui::theme::RADIUS_MD))
                .bg(p.surface)
                .border_1()
                .border_color(p.line)
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(if preview_empty { p.muted } else { p.ink })
                        .child(preview_body),
                ),
        );

    // One-click templates for the most common desktop shortcuts.
    let templates: [(&str, &str, palmpad_server::ShortcutMods); 5] = [
        (
            "终端新标签",
            "t",
            palmpad_server::ShortcutMods {
                ctrl: true,
                alt: false,
                shift: true,
                meta: false,
            },
        ),
        (
            "关闭窗口",
            "f4",
            palmpad_server::ShortcutMods {
                ctrl: false,
                alt: true,
                shift: false,
                meta: false,
            },
        ),
        (
            "关闭标签",
            "w",
            palmpad_server::ShortcutMods {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
            },
        ),
        (
            "显示桌面",
            "d",
            palmpad_server::ShortcutMods {
                ctrl: false,
                alt: false,
                shift: false,
                meta: true,
            },
        ),
        (
            "页内查找",
            "f",
            palmpad_server::ShortcutMods {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
            },
        ),
    ];
    let mut template_row = div().flex().flex_row().flex_wrap().gap_1();
    for (label, key, mods) in templates {
        template_row = template_row.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("shortcut-tpl-{key}-{label}").into(),
                ))
                .cursor_pointer()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(crate::ui::theme::RADIUS_SM))
                .border_1()
                .border_color(p.line)
                .bg(p.surface)
                .text_size(px(crate::ui::theme::TEXT_HINT))
                .text_color(p.ink_2)
                .hover(|s| s.bg(p.surface_3))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| {
                        if let Some(editor) = shell.shortcut_editor.as_mut() {
                            editor.key = Some(key.to_owned());
                            editor.mods = mods;
                            editor.error = None;
                        }
                        cx.notify();
                    }),
                )
                .child(label),
        );
    }
    form = form.child(
        div()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child("常用模板"),
            )
            .child(template_row),
    );

    if let Some(input) = editor.label_input.as_ref() {
        form = form.child(
            div()
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child("标签（可选，最多 12 字）"),
                )
                .child(Input::new(input).w_full().max_w(px(360.))),
        );
    }

    let mut mods_row = div().flex().flex_row().flex_wrap().gap_2();
    for (field, label) in [
        ("ctrl", "Ctrl"),
        ("alt", "Alt"),
        ("shift", "Shift"),
        ("meta", "Meta"),
    ] {
        let active = match field {
            "ctrl" => editor.mods.ctrl,
            "alt" => editor.mods.alt,
            "shift" => editor.mods.shift,
            _ => editor.mods.meta,
        };
        mods_row = mods_row.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("shortcut-mod-{field}").into(),
                ))
                .cursor_pointer()
                .px(px(14.))
                .py(px(7.))
                .rounded(px(crate::ui::theme::RADIUS_SM))
                .border_1()
                .border_color(if active { p.accent } else { p.line_2 })
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .when(active, |pill| pill.bg(p.accent).text_color(p.accent_ink))
                .when(!active, |pill| {
                    pill.bg(p.surface)
                        .text_color(p.ink_2)
                        .hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| {
                        if let Some(editor) = shell.shortcut_editor.as_mut() {
                            match field {
                                "ctrl" => editor.mods.ctrl = !editor.mods.ctrl,
                                "alt" => editor.mods.alt = !editor.mods.alt,
                                "shift" => editor.mods.shift = !editor.mods.shift,
                                _ => editor.mods.meta = !editor.mods.meta,
                            }
                            editor.error = None;
                        }
                        cx.notify();
                    }),
                )
                .child(label),
        );
    }
    form = form.child(
        div()
            .v_flex()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child("修饰键（可以都不选，发送单个按键）"),
            )
            .child(mods_row),
    );

    let selected_key = editor.key.clone();
    let groups = shortcut_key_groups();
    let active_group = editor.active_group.min(groups.len().saturating_sub(1));
    let mut tabs = div().flex().flex_row().flex_wrap().gap_1();
    for (index, group) in groups.iter().enumerate() {
        let active = index == active_group;
        tabs = tabs.child(
            div()
                .id(gpui::ElementId::Name(
                    format!("shortcut-group-{index}").into(),
                ))
                .cursor_pointer()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(crate::ui::theme::RADIUS_SM))
                .text_size(px(crate::ui::theme::TEXT_HINT))
                .when(active, |tab| {
                    tab.bg(p.accent_soft)
                        .text_color(p.accent_text)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .when(!active, |tab| {
                    tab.bg(p.surface)
                        .text_color(p.ink_2)
                        .hover(|s| s.bg(p.surface_3))
                })
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |shell, _, _, cx| {
                        if let Some(editor) = shell.shortcut_editor.as_mut() {
                            editor.active_group = index;
                        }
                        cx.notify();
                    }),
                )
                .child(group.name),
        );
    }
    let mut key_grid = div().flex().flex_row().flex_wrap().gap_1();
    if let Some(group) = groups.get(active_group) {
        for (key, label) in &group.keys {
            let key: &'static str = key;
            let label: &'static str = label;
            let selected = selected_key.as_deref() == Some(key);
            let icon = key_icon(key);
            let color = if selected { p.accent_ink } else { p.ink_2 };
            key_grid = key_grid.child(
                div()
                    .id(gpui::ElementId::Name(format!("shortcut-key-{key}").into()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .min_w(px(34.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(crate::ui::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if selected { p.accent } else { p.line })
                    .text_size(px(12.))
                    .when(selected, |pill| pill.bg(p.accent).text_color(p.accent_ink))
                    .when(!selected, |pill| {
                        pill.bg(p.surface)
                            .text_color(p.ink_2)
                            .hover(|s| s.bg(p.surface_3))
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |shell, _, _, cx| {
                            if let Some(editor) = shell.shortcut_editor.as_mut() {
                                editor.key = Some(key.to_owned());
                                editor.error = None;
                            }
                            cx.notify();
                        }),
                    )
                    .child(match icon {
                        Some(icon) => gpui_kit::component::Icon::new(icon)
                            .size(px(14.))
                            .text_color(color)
                            .into_any_element(),
                        None => div().child(label).into_any_element(),
                    }),
            );
        }
    }
    form = form.child(
        div()
            .v_flex()
            .gap_2()
            .child(div().text_size(px(11.)).text_color(p.muted).child("目标键"))
            .child(tabs)
            .child(key_grid),
    );

    if let Some(error) = editor.error.as_ref() {
        form = form.child(
            div()
                .text_size(px(12.))
                .text_color(p.danger)
                .child(error.clone()),
        );
    } else if at_capacity {
        form = form.child(
            div()
                .text_size(px(12.))
                .text_color(p.danger)
                .child("最多只能配置 12 个快捷键，请先删除一个后再添加。"),
        );
    }

    form.child(
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap_2()
            .child(
                Button::new("shortcut-cancel")
                    .label("取消")
                    .on_click(cx.listener(|shell, _, _, cx| {
                        shell.shortcut_editor = None;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("shortcut-save")
                    .primary()
                    .label("保存")
                    .disabled(!can_save)
                    .on_click(cx.listener(|shell, _, _, cx| {
                        save_editor(shell, cx);
                    })),
            ),
    )
    .into_any_element()
}

fn open_editor(
    shell: &mut ShellView,
    existing: Option<palmpad_server::ShortcutBinding>,
    window: &mut Window,
    cx: &mut Context<ShellView>,
) {
    if existing.is_none() {
        let count = cx
            .global::<crate::app::DesktopApp>()
            .shell
            .settings()
            .shortcuts
            .len();
        if count >= palmpad_server::SHORTCUT_MAX {
            shell.error = Some("最多只能配置 12 个快捷键，请先删除一个后再添加。".into());
            cx.notify();
            return;
        }
    }
    let editing_id = existing.as_ref().map(|binding| binding.id.clone());
    let key = existing.as_ref().map(|binding| binding.key.clone());
    let mods =
        existing
            .as_ref()
            .map(|binding| binding.mods)
            .unwrap_or(palmpad_server::ShortcutMods {
                ctrl: true,
                alt: false,
                shift: false,
                meta: false,
            });
    let label = existing
        .as_ref()
        .and_then(|binding| binding.label.clone())
        .unwrap_or_default();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("标签（可选，最多 12 字）")
            .default_value(label)
    });
    shell.shortcut_editor = Some(ShortcutEditorState {
        editing_id,
        key,
        mods,
        label_input: Some(input),
        error: None,
        active_group: 0,
    });
    cx.notify();
}

fn save_editor(shell: &mut ShellView, cx: &mut Context<ShellView>) {
    let Some(editor) = shell.shortcut_editor.as_ref() else {
        return;
    };
    let key = editor.key.clone();
    let editing_id = editor.editing_id.clone();
    let mods = editor.mods;
    let label = editor
        .label_input
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default();
    let Some(key) = key else {
        if let Some(editor) = shell.shortcut_editor.as_mut() {
            editor.error = Some("请先选择目标键。".into());
        }
        cx.notify();
        return;
    };
    let existing = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.settings().shortcuts
    };
    let next = match upsert_shortcut(&existing, editing_id.as_deref(), Some(&label), &key, mods) {
        Ok(next) => next,
        Err(error) => {
            if let Some(editor) = shell.shortcut_editor.as_mut() {
                editor.error = Some(error);
            }
            cx.notify();
            return;
        }
    };
    let result = {
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        store_shortcuts(&desktop.shell, next)
    };
    match result {
        Ok(_) => {
            shell.shortcut_editor = None;
            shell.saved_until = Some(Instant::now() + SAVED_FOR);
        }
        Err(error) => {
            shell.error = Some(error);
        }
    }
    cx.notify();
}

fn delete_binding(shell: &mut ShellView, id: &str, cx: &mut Context<ShellView>) {
    let existing = {
        let desktop = cx.global::<crate::app::DesktopApp>();
        desktop.shell.settings().shortcuts
    };
    let next = delete_shortcut(&existing, id);
    let result = {
        let desktop = cx.global_mut::<crate::app::DesktopApp>();
        store_shortcuts(&desktop.shell, next)
    };
    match result {
        Ok(_) => {
            shell.shortcut_undo = Some((existing, Instant::now()));
            shell.saved_until = Some(Instant::now() + SAVED_FOR);
            cx.spawn(async move |shell, cx| {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let _ = shell.update(cx, |shell, cx| {
                    if shell
                        .shortcut_undo
                        .as_ref()
                        .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(4))
                    {
                        shell.shortcut_undo = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        Err(error) => {
            shell.error = Some(error);
        }
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(id: &str, key: &str, label: Option<&str>) -> palmpad_server::ShortcutBinding {
        palmpad_server::ShortcutBinding {
            id: id.into(),
            label: label.map(str::to_owned),
            key: key.into(),
            mods: palmpad_server::ShortcutMods::default(),
        }
    }

    #[test]
    fn every_picker_key_decodes_as_a_core_key() {
        let all: Vec<&str> = shortcut_key_groups()
            .iter()
            .flat_map(|group| group.keys.iter().map(|(key, _)| *key))
            .collect();
        assert_eq!(all.len(), 78);
        for key in &all {
            assert!(
                serde_json::from_value::<palmpad_core::Key>(serde_json::Value::String(
                    (*key).to_owned()
                ))
                .is_ok(),
                "{key} should decode as palmpad_core::Key"
            );
        }
        for expected in [
            "escape",
            "digit0",
            "page_up",
            "volume_up",
            "print_screen",
            "backtick",
        ] {
            assert!(all.contains(&expected), "{expected} should be offered");
        }
        for rejected in ["esc", "0", "pageup", "pagedown"] {
            assert!(!all.contains(&rejected), "{rejected} must not be offered");
        }
    }

    #[test]
    fn format_shortcut_uses_modifier_order_and_readable_keys() {
        let mut item = binding("a", "e", None);
        item.mods.ctrl = true;
        assert_eq!(format_shortcut(&item), "Ctrl + E");
        item.mods.alt = true;
        item.mods.shift = true;
        item.mods.meta = true;
        item.key = "page_down".into();
        assert_eq!(format_shortcut(&item), "Ctrl + Alt + Shift + Meta + PgDn");
        assert_eq!(format_shortcut(&binding("b", "volume_up", None)), "音量+");
    }

    #[test]
    fn upsert_adds_edits_and_deletes_persisted_bindings() {
        let mods = palmpad_server::ShortcutMods {
            ctrl: true,
            ..Default::default()
        };
        let next = upsert_shortcut(&[], None, Some("  Orca 语音  "), "e", mods).unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].id, "shortcut-1");
        assert_eq!(next[0].label.as_deref(), Some("Orca 语音"));

        let mods_alt = palmpad_server::ShortcutMods {
            alt: true,
            ..Default::default()
        };
        let edited = upsert_shortcut(&next, Some("shortcut-1"), None, "f4", mods_alt).unwrap();
        assert_eq!(edited.len(), 1);
        assert_eq!(edited[0].id, "shortcut-1");
        assert_eq!(edited[0].key, "f4");
        assert_eq!(edited[0].label, None);
        assert!(edited[0].mods.alt);

        assert!(upsert_shortcut(&next, None, None, "esc", mods).is_err());
        assert!(upsert_shortcut(&next, Some("missing"), None, "e", mods).is_err());

        let deleted = delete_shortcut(&next, "shortcut-1");
        assert!(deleted.is_empty());
    }

    #[test]
    fn upsert_enforces_the_quota_and_generates_unique_ids() {
        let mut list = Vec::new();
        for index in 0..palmpad_server::SHORTCUT_MAX {
            list = upsert_shortcut(
                &list,
                None,
                Some(&format!("s{index}")),
                "e",
                palmpad_server::ShortcutMods::default(),
            )
            .unwrap();
        }
        assert_eq!(list.len(), palmpad_server::SHORTCUT_MAX);
        assert!(upsert_shortcut(
            &list,
            None,
            None,
            "e",
            palmpad_server::ShortcutMods::default()
        )
        .is_err());
        let ids: std::collections::HashSet<&str> =
            list.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids.len(), list.len());
        assert_eq!(
            next_shortcut_id(&[binding("shortcut-1", "e", None)]),
            "shortcut-2"
        );
    }

    #[test]
    fn shortcuts_json_matches_the_shared_config_shape() {
        let mut item = binding("orca", "e", Some("Orca 语音"));
        item.mods.ctrl = true;
        let value = palmpad_server::settings::shortcuts_json(&[item]);
        assert_eq!(value["shortcuts"][0]["id"], "orca");
        assert_eq!(value["shortcuts"][0]["label"], "Orca 语音");
        assert_eq!(value["shortcuts"][0]["key"], "e");
        assert_eq!(value["shortcuts"][0]["mods"]["ctrl"], true);
        assert_eq!(value["shortcuts"][0]["mods"]["alt"], false);
    }
}
