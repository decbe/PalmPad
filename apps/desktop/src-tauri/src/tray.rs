//! The system-tray icon that keeps PalmPad reachable while its window is
//! hidden. Closing or minimising the shell hides the window but leaves the
//! server, input injection and the phone PWA running; the tray menu (or a
//! left click on Windows/macOS) brings the window back and offers the only
//! explicit "quit" path.
//!
//! Linux draws the icon through the AppIndicator protocol: the desktop needs a
//! StatusNotifierWatcher, which on GNOME means the appindicator shell
//! extension. Windows uses the notification area and macOS the menu bar; the
//! same Tauri API covers all three.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::{set_input_hud_enabled, show_main_window, DesktopState};

pub(crate) const TRAY_ID: &str = "palmpad-tray";

/// Kept in managed state: a `TrayIcon` removes the icon when its last instance
/// is dropped, and the settings card needs the check item to stay in sync.
pub(crate) struct TrayMenu {
    _icon: TrayIcon<tauri::Wry>,
    pub(crate) hud: CheckMenuItem<tauri::Wry>,
}

pub(crate) fn setup(app: &AppHandle, ready: Arc<AtomicBool>) -> Result<(), String> {
    let hud_enabled = app.state::<DesktopState>().settings().input_hud.enabled;
    let show = MenuItem::with_id(app, "show-main", "显示主窗口", true, None::<&str>)
        .map_err(|error| format!("cannot create tray menu: {error}"))?;
    let hud = CheckMenuItem::with_id(
        app,
        "toggle-hud",
        "桌面输入 HUD",
        true,
        hud_enabled,
        None::<&str>,
    )
    .map_err(|error| format!("cannot create tray menu: {error}"))?;
    let separator = PredefinedMenuItem::separator(app)
        .map_err(|error| format!("cannot create tray menu: {error}"))?;
    let quit = MenuItem::with_id(app, "quit", "退出 PalmPad", true, None::<&str>)
        .map_err(|error| format!("cannot create tray menu: {error}"))?;
    let menu = Menu::with_items(app, &[&show, &hud, &separator, &quit])
        .map_err(|error| format!("cannot create tray menu: {error}"))?;

    let hud_for_menu = hud.clone();
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("PalmPad")
        .menu(&menu)
        // Left click toggles the window on Windows/macOS; the menu opens on
        // right click. Linux AppIndicator only supports a menu, so any click
        // opens it there.
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show-main" => show_main_window(app),
            "toggle-hud" => {
                let enabled = !hud_for_menu.is_checked().unwrap_or(false);
                if let Err(error) = set_input_hud_enabled(app, enabled) {
                    tracing::error!(%error, "cannot toggle the input HUD from the tray");
                }
            }
            "quit" => {
                tracing::info!("quit requested from the tray");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let icon = builder
        .build(app)
        .map_err(|error| format!("cannot create tray icon: {error}"))?;

    app.manage(TrayMenu { _icon: icon, hud });
    ready.store(true, Ordering::SeqCst);
    tracing::info!("system tray icon ready");
    Ok(())
}

/// Show the shell if it is hidden or minimised, hide it otherwise. Used by the
/// tray click handler on platforms that deliver left clicks.
fn toggle_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let visible = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if visible {
        let _ = window.hide();
    } else {
        show_main_window(app);
    }
}
