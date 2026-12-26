//! System tray. Linux uses `ksni` (pure D-Bus StatusNotifierItem, no GTK);
//! Windows uses `tray-icon`/`muda`. Both forward menu events into the shared UI
//! event channel, and rebuild or update menu labels from the shared state.
//!
//! Menu events arrive on the tray's own thread (ksni) or a dedicated pump
//! thread (Windows), so the menu items are updated from the refresh tick via
//! the shared atomics.

#[cfg(target_os = "linux")]
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicBool, AtomicUsize};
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

#[cfg(target_os = "linux")]
struct PalmpadTray {
    commands: TrayCommands,
}

#[cfg(target_os = "linux")]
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
#[cfg(target_os = "linux")]
pub fn setup(commands: TrayCommands) -> Result<(), String> {
    use ksni::blocking::TrayMethods;
    PalmpadTray { commands }
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(target_os = "windows")]
mod windows_tray {
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;

    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    use super::TrayCommands;
    use crate::bridge::UiEvent;

    struct Items {
        status: MenuItem,
        reclaim: MenuItem,
        screen_share: MenuItem,
        hud: CheckMenuItem,
        // Held to keep the notification icon alive (tray-icon unregisters on drop).
        _tray: TrayIcon,
    }

    // `tray-icon`/`muda` are !Send on Windows; keep the icon and menu handles
    // on the main GUI thread (the only thread that calls refresh()).
    thread_local! {
        static ITEMS: RefCell<Option<Items>> = const { RefCell::new(None) };
    }

    /// Keep the native notification icon alive and refresh menu labels from
    /// the shared state atomics (called on the UI refresh tick).
    pub fn refresh(online: usize, controlling: bool, video_enabled: bool, hud_enabled: bool) {
        ITEMS.with(|slot| {
            let slot = slot.borrow();
            let Some(items) = slot.as_ref() else {
                return;
            };
            let status = if online > 0 {
                format!("状态摘要 · 已连接 {online} 台")
            } else {
                "状态摘要 · 当前空闲".into()
            };
            items.status.set_text(status);
            items.reclaim.set_enabled(controlling);
            items.screen_share.set_text(if video_enabled {
                "停止屏幕共享"
            } else {
                "开启屏幕共享"
            });
            items.hud.set_checked(hud_enabled);
        });
    }

    pub fn setup(commands: TrayCommands) -> Result<(), String> {
        let bytes = include_bytes!("../assets/icons/32x32.png");
        let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .map_err(|e| format!("decode tray icon: {e}"))?
            .to_rgba8();
        let (width, height) = image.dimensions();
        let icon = Icon::from_rgba(image.into_raw(), width, height)
            .map_err(|e| format!("create tray icon: {e}"))?;

        let status = MenuItem::with_id("status", "状态摘要 · 当前空闲", false, None);
        let show_main = MenuItem::with_id("show-main", "显示主窗口", true, None);
        let reclaim = MenuItem::with_id("reclaim", "收回控制权", false, None);
        let screen_share = MenuItem::with_id("screen-share", "开启屏幕共享", true, None);
        let hud = CheckMenuItem::with_id(
            "input-hud",
            "桌面输入 HUD",
            true,
            commands.hud_enabled.load(Ordering::SeqCst),
            None,
        );
        let rotate_pairing = MenuItem::with_id("rotate-pairing", "刷新配对码", true, None);
        let restart = MenuItem::with_id("restart", "重启应用", true, None);
        let quit = MenuItem::with_id("quit", "退出 PalmPad", true, None);

        let menu = Menu::new();
        menu.append_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &show_main,
            &reclaim,
            &screen_share,
            &hud,
            &rotate_pairing,
            &PredefinedMenuItem::separator(),
            &restart,
            &quit,
        ])
        .map_err(|e| format!("build tray menu: {e}"))?;

        let tray = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("PalmPad")
            .with_menu(Box::new(menu))
            .build()
            .map_err(|e| format!("create tray icon: {e}"))?;

        let events = commands.events.clone();
        std::thread::Builder::new()
            .name("palmpad-tray-menu".into())
            .spawn(move || {
                while let Ok(event) = MenuEvent::receiver().recv() {
                    let id = event.id;
                    let ui_event = match id.as_ref() {
                        "show-main" => Some(UiEvent::ShowMain),
                        "reclaim" => Some(UiEvent::ReclaimControlFromTray),
                        "screen-share" => Some(UiEvent::ToggleScreenShareFromTray),
                        "input-hud" => Some(UiEvent::ToggleInputHudFromTray),
                        "rotate-pairing" => Some(UiEvent::RotatePairingFromTray),
                        "restart" => Some(UiEvent::RestartApp),
                        "quit" => {
                            let _ = events.try_send(UiEvent::QuitFromTray);
                            None
                        }
                        _ => None,
                    };
                    if let Some(ui_event) = ui_event {
                        if events.try_send(ui_event).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn tray menu pump: {e}"))?;

        ITEMS.with(|slot| {
            *slot.borrow_mut() = Some(Items {
                status,
                reclaim,
                screen_share,
                hud,
                _tray: tray,
            });
        });
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub use windows_tray::{refresh, setup};

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn setup(_commands: TrayCommands) -> Result<(), String> {
    Err("system tray is unsupported on this platform".into())
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn refresh(_online: usize, _controlling: bool, _video_enabled: bool, _hud_enabled: bool) {}

pub fn enabled() -> bool {
    !matches!(
        std::env::var("PALMPAD_TRAY").as_deref(),
        Ok("off") | Ok("0") | Ok("false")
    )
}
