//! Linux system tray via `ksni` (pure D-Bus StatusNotifierItem) — no GTK.
//! Windows/macOS use `tray-icon`/`muda`; those builds are source-compatible
//! stubs for now and become real in a later milestone.
//!
//! Menu events arrive on ksni's own thread and are forwarded into the UI via
//! the shared event channel. The menu is rebuilt on every open, so labels and
//! enabled states always reflect the current session state.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::bridge::UiEvent;

#[derive(Clone)]
pub struct TrayCommands {
    pub events: async_channel::Sender<UiEvent>,
    /// Shared with the app so menu labels can reflect current state and the
    /// settings page can toggle the HUD in sync with this menu.
    pub hud_enabled: Arc<AtomicBool>,
    pub online: Arc<AtomicUsize>,
    pub controlling: Arc<AtomicBool>,
    pub video_enabled: Arc<AtomicBool>,
}

struct PalmpadTray {
    commands: TrayCommands,
}

impl ksni::Tray for PalmpadTray {
    fn id(&self) -> String {
        "palmpad-tray".into()
    }

    fn title(&self) -> String {
        "PalmPad".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        crate::platform::tray_icon_rgba()
            .map(|icon| vec![icon])
            .unwrap_or_else(|| {
                // Neutral brand mark fallback (SNI pixmaps are ARGB32 words):
                // dark slate tile with the cyan-blue PalmPad screen + bars.
                let (w, h) = (32usize, 32usize);
                let mut data = vec![0u8; w * h * 4];
                let set = |data: &mut Vec<u8>, x: usize, y: usize, rgba: [u8; 4]| {
                    if x < w && y < h {
                        let index = (y * w + x) * 4;
                        data[index] = rgba[3];
                        data[index + 1] = rgba[0];
                        data[index + 2] = rgba[1];
                        data[index + 3] = rgba[2];
                    }
                };
                // Rounded dark tile.
                for y in 0..h {
                    for x in 0..w {
                        let dx = if x < 4 {
                            4 - x as i32
                        } else if x > 27 {
                            x as i32 - 27
                        } else {
                            0
                        };
                        let dy = if y < 4 {
                            4 - y as i32
                        } else if y > 27 {
                            y as i32 - 27
                        } else {
                            0
                        };
                        if dx * dx + dy * dy <= 16 {
                            set(&mut data, x, y, [0x1C, 0x1F, 0x2B, 0xFF]);
                        }
                    }
                }
                // Screen outline.
                for x in 6..26 {
                    for y in [7usize, 18usize] {
                        set(&mut data, x, y, [0x5B, 0x9C, 0xFF, 0xFF]);
                    }
                }
                for y in 7..19 {
                    for x in [6usize, 25usize] {
                        set(&mut data, x, y, [0x5B, 0x9C, 0xFF, 0xFF]);
                    }
                }
                // Eye dot.
                for y in 11..15 {
                    for x in 14..18 {
                        set(&mut data, x, y, [0xE6, 0xFF, 0xFA, 0xFF]);
                    }
                }
                // Three bars.
                for x in 10..12 {
                    for y in 23..26 {
                        set(&mut data, x, y, [0x22, 0xD3, 0xEE, 0xFF]);
                    }
                }
                for x in 15..17 {
                    for y in 21..27 {
                        set(&mut data, x, y, [0x4C, 0xC9, 0xE0, 0xFF]);
                    }
                }
                for x in 20..22 {
                    for y in 23..26 {
                        set(&mut data, x, y, [0x5B, 0x6C, 0xFF, 0xFF]);
                    }
                }
                vec![ksni::Icon {
                    width: w as i32,
                    height: h as i32,
                    data,
                }]
            })
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let online = self.commands.online.load(Ordering::Relaxed);
        let controlling = self.commands.controlling.load(Ordering::Relaxed);
        let video_enabled = self.commands.video_enabled.load(Ordering::Relaxed);
        let show_commands = self.commands.clone();
        let reclaim_commands = self.commands.clone();
        let video_commands = self.commands.clone();
        let hud_commands = self.commands.clone();
        let rotate_commands = self.commands.clone();
        let restart_commands = self.commands.clone();
        let hud_enabled = self.commands.hud_enabled.load(Ordering::SeqCst);
        vec![
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: if online > 0 {
                    format!("状态摘要 · 已连接 {online} 台")
                } else {
                    "状态摘要 · 当前空闲".into()
                },
                enabled: false,
                ..Default::default()
            }),
            ksni::MenuItem::Separator,
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "显示主窗口".into(),
                activate: Box::new(move |_| {
                    let _ = show_commands.events.try_send(UiEvent::ShowMain);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "收回控制权".into(),
                enabled: controlling,
                activate: Box::new(move |_| {
                    let _ = reclaim_commands
                        .events
                        .try_send(UiEvent::ReclaimControlFromTray);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: if video_enabled {
                    "停止屏幕共享".into()
                } else {
                    "开启屏幕共享".into()
                },
                activate: Box::new(move |_| {
                    let _ = video_commands
                        .events
                        .try_send(UiEvent::ToggleScreenShareFromTray);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Checkmark(ksni::menu::CheckmarkItem {
                label: "桌面输入 HUD".into(),
                checked: hud_enabled,
                activate: Box::new(move |_| {
                    let _ = hud_commands
                        .events
                        .try_send(UiEvent::ToggleInputHudFromTray);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "刷新配对码".into(),
                activate: Box::new(move |_| {
                    let _ = rotate_commands
                        .events
                        .try_send(UiEvent::RotatePairingFromTray);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Separator,
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "重启应用".into(),
                activate: Box::new(move |_| {
                    let _ = restart_commands.events.try_send(UiEvent::RestartApp);
                }),
                ..Default::default()
            }),
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "退出 PalmPad".into(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }),
        ]
    }
}

/// Spawn the tray on ksni's own thread. `PALMPAD_TRAY=off|0|false` keeps the
/// old close-to-exit behaviour for headless debugging and desktops without a
/// tray host.
pub fn setup(commands: TrayCommands) -> Result<(), String> {
    use ksni::blocking::TrayMethods;
    PalmpadTray { commands }
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub fn enabled() -> bool {
    !matches!(
        std::env::var("PALMPAD_TRAY").as_deref(),
        Ok("off") | Ok("0") | Ok("false")
    )
}
