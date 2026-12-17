//! Linux system tray via `ksni` (pure D-Bus StatusNotifierItem) — no GTK.
//! Windows/macOS use `tray-icon`/`muda`; those builds are source-compatible
//! stubs for now and become real in a later milestone.
//!
//! Menu events arrive on ksni's own thread and are forwarded into the UI via
//! the shared event channel. The HUD check item is rebuilt on every menu
//! open, so the tray always reflects the current switch state.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::bridge::UiEvent;

#[derive(Clone)]
pub struct TrayCommands {
    pub events: async_channel::Sender<UiEvent>,
    /// Shared with the app so menu labels can reflect current state and the
    /// settings page can toggle the HUD in sync with this menu.
    pub hud_enabled: Arc<std::sync::atomic::AtomicBool>,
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
                // Orange square fallback so a missing asset never blanks the
                // tray.
                let mut data = Vec::with_capacity(32 * 32 * 4);
                for _ in 0..32 * 32 {
                    data.extend_from_slice(&[0xff, 0xea, 0x58, 0x0c]);
                }
                vec![ksni::Icon {
                    width: 32,
                    height: 32,
                    data,
                }]
            })
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let show_commands = self.commands.clone();
        let hud_commands = self.commands.clone();
        let restart_commands = self.commands.clone();
        let hud_enabled = self.commands.hud_enabled.load(Ordering::SeqCst);
        vec![
            ksni::MenuItem::Standard(ksni::menu::StandardItem {
                label: "显示主窗口".into(),
                activate: Box::new(move |_| {
                    let _ = show_commands.events.try_send(UiEvent::ShowMain);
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
