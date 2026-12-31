//! Application state on the GPUI main thread: owns the running server, the
//! HUD window, the tray commands and the console window handle, and pumps
//! the bridge's event channel into the UI.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::Result;
use gpui::{prelude::*, App, Application, Entity, Global, WindowBounds, WindowKind, WindowOptions};
use gpui_kit::component::theme::ThemeMode;

use crate::bridge::{PairingBridge, ShellFocus, UiEvent};
#[cfg(target_os = "linux")]
use crate::platform::Backend;
use crate::platform::{hud_window::HudWindow, window_ctl};
use crate::runtime::{self, Shell};
use crate::ui::theme::{apply_theme, AccentTheme};
use crate::ui::views::shell::{ShellView, Tab, ThemePref};

// Console page shortcuts. Both modifiers are bound so the same keystroke
// works on macOS (⌘) and Linux/Windows (Ctrl).
gpui::actions!(
    palmpad,
    [
        OpenTabOverview,
        OpenTabDevices,
        OpenTabAudio,
        OpenTabSettings,
        OpenTabApps,
        OpenTabShortcuts,
        OpenTabAudit,
    ]
);

fn switch_tab(cx: &mut App, tab: Tab) {
    let handle = cx.active_window().or_else(|| {
        cx.try_global::<DesktopApp>()
            .and_then(|desktop| desktop.main_window)
    });
    let Some(handle) = handle else {
        return;
    };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, _window, cx| {
            let Some(view) = cx
                .try_global::<DesktopApp>()
                .and_then(|desktop| desktop.shell_view.clone())
            else {
                return;
            };
            view.update(cx, |shell, cx| shell.set_tab(tab, cx));
        });
    });
}

/// Bind Ctrl/⌘ + 1..7 to the seven console pages.
fn bind_tab_shortcuts(cx: &mut App) {
    macro_rules! bind_tab {
        ($ctrl:literal, $cmd:literal, $action:ident, $tab:expr) => {{
            cx.bind_keys([
                gpui::KeyBinding::new($ctrl, $action, None),
                gpui::KeyBinding::new($cmd, $action, None),
            ]);
            cx.on_action(|_: &$action, cx| switch_tab(cx, $tab));
        }};
    }
    bind_tab!("ctrl-1", "cmd-1", OpenTabOverview, Tab::Overview);
    bind_tab!("ctrl-2", "cmd-2", OpenTabDevices, Tab::Devices);
    bind_tab!("ctrl-3", "cmd-3", OpenTabAudio, Tab::Audio);
    bind_tab!("ctrl-4", "cmd-4", OpenTabSettings, Tab::Settings);
    bind_tab!("ctrl-5", "cmd-5", OpenTabApps, Tab::Apps);
    bind_tab!("ctrl-6", "cmd-6", OpenTabShortcuts, Tab::Shortcuts);
    bind_tab!("ctrl-7", "cmd-7", OpenTabAudit, Tab::Audit);
}

/// Everything the UI needs, registered as a GPUI global.
pub struct DesktopApp {
    pub shell: Shell,
    pub bridge: Arc<PairingBridge>,
    pub focus: ShellFocus,
    pub hud: Option<HudWindow>,
    pub hud_enabled: Arc<AtomicBool>,
    /// Last preview mirrored by the phone; replayed when a destroyed HUD
    /// window is recreated.
    pub hud_preview: String,
    /// Guard so only one async HUD recreation is in flight at a time.
    pub hud_reopening: bool,
    /// Backoff after a failed HUD open before retrying the health loop.
    pub hud_retry_after: Option<std::time::Instant>,
    /// The tray exists and close means hide (the old shell's contract).
    pub tray_ready: Arc<AtomicBool>,
    pub main_window: Option<gpui::AnyWindowHandle>,
    pub main_window_visible: bool,
    pub shell_view: Option<Entity<ShellView>>,
    pub theme_pref: ThemePref,
    pub accent_theme: AccentTheme,
    pub sync_accent: bool,
    /// Mirrors pushed to the tray menu on every refresh tick.
    pub tray_online: Arc<AtomicUsize>,
    pub tray_controlling: Arc<AtomicBool>,
    pub tray_video_enabled: Arc<AtomicBool>,
    /// Last console geometry observed by the 1.5 s sampler; a change is only
    /// persisted once a second identical sample arrives (i.e. the user has
    /// stopped dragging for one interval).
    pub console_observed: Option<palmpad_server::WindowRect>,
    /// Console geometry already written to settings.json.
    pub console_persisted: palmpad_server::ConsoleWindowSettings,
    /// Last time the console swept expired revoked devices.
    pub last_device_purge: std::time::Instant,
    /// On-demand DeepFilterNet3 model downloader (no network until user clicks).
    #[cfg(feature = "dfn")]
    pub dfn_downloader: palmpad_server::dfn_model::DfnModelDownloader,
}

impl Global for DesktopApp {}

fn shell_view(cx: &App) -> Option<Entity<ShellView>> {
    cx.try_global::<DesktopApp>()?.shell_view.clone()
}

/// Small helpers the shell view calls from render/handlers.
pub fn selected_apps(cx: &App) -> Vec<String> {
    cx.try_global::<DesktopApp>()
        .map(|desktop| desktop.shell.app_state.settings().apps)
        .unwrap_or_default()
}

/// Number of PC-owned shortcut mappings shared with connected phones.
pub fn shortcut_count(cx: &App) -> usize {
    cx.try_global::<DesktopApp>()
        .map(|desktop| desktop.shell.app_state.settings().shortcuts.len())
        .unwrap_or(0)
}

pub fn control_owner_label(cx: &App) -> Option<String> {
    let desktop = cx.try_global::<DesktopApp>()?;
    let owner = desktop.shell.app_state.control_owner()?;
    Some(format!("控制中：{owner}"))
}

/// Open a local file or folder in the system file manager (used by the audit
/// log's "打开所在目录" action). Only existing paths are launched.
pub fn open_local_path(path: &std::path::Path) {
    if !path.exists() {
        tracing::warn!(path = %path.display(), "refusing to open a missing path");
        return;
    }
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(path);
        command
    };
    if let Err(error) = command.spawn() {
        tracing::warn!(%error, "cannot open local path");
    }
}

pub fn open_browser(url: &str) {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        tracing::warn!(%url, "refusing to open a non-http URL");
        return;
    }
    #[cfg(target_os = "linux")]
    let command = ("xdg-open", vec![url.to_owned()]);
    #[cfg(target_os = "macos")]
    let command = ("open", vec![url.to_owned()]);
    #[cfg(target_os = "windows")]
    let command = (
        "cmd",
        vec!["/C".to_owned(), "start".to_owned(), url.to_owned()],
    );
    if let Err(error) = std::process::Command::new(command.0)
        .args(command.1)
        .spawn()
    {
        tracing::warn!(%error, "cannot open the browser");
    }
}

impl DesktopApp {
    /// Theme preference persisted in settings.json's `extra` map (the old
    /// shell kept it in webview localStorage; settings.json survives and
    /// stays phone-agnostic).
    pub fn load_theme_pref(settings: &palmpad_server::Settings) -> ThemePref {
        settings
            .extra
            .get("desktop_theme")
            .and_then(|value| value.as_str())
            .and_then(ThemePref::parse)
            .unwrap_or(ThemePref::Auto)
    }

    pub fn load_accent_theme(settings: &palmpad_server::Settings) -> AccentTheme {
        settings
            .extra
            .get("desktop_accent")
            .and_then(|value| value.as_str())
            .and_then(AccentTheme::parse)
            .unwrap_or_default()
    }

    pub fn load_sync_accent(settings: &palmpad_server::Settings) -> bool {
        settings
            .extra
            .get("sync_accent_to_phone")
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    pub fn audio_engine(&self) -> &Arc<palmpad_audio::AudioEngine> {
        self.shell.app_state.audio_engine()
    }

    fn write_theme_settings(&mut self) {
        let mut settings = self.shell.settings();
        settings.extra.insert(
            "desktop_theme".into(),
            serde_json::json!(self.theme_pref.as_str()),
        );
        settings.extra.insert(
            "desktop_accent".into(),
            serde_json::json!(self.accent_theme.as_str()),
        );
        settings.extra.insert(
            "sync_accent_to_phone".into(),
            serde_json::json!(self.sync_accent),
        );
        if let Err(error) = self.shell.store_settings(settings) {
            tracing::warn!(%error, "cannot persist the theme preference");
        }
    }

    /// Push the current accent (and appearance) to every live phone when the
    /// user enabled sync. Older phones ignore the unknown config key.
    pub fn broadcast_theme(&self) {
        if !self.sync_accent {
            return;
        }
        self.shell
            .app_state
            .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
                key: "theme".into(),
                value: serde_json::json!({
                    "accent": self.accent_theme.as_str(),
                    "mode": self.theme_pref.as_str(),
                }),
            }));
    }

    pub fn persist_theme(&mut self, pref: ThemePref) {
        self.theme_pref = pref;
        self.write_theme_settings();
        self.broadcast_theme();
    }

    pub fn persist_accent(&mut self, accent: AccentTheme) {
        self.accent_theme = accent;
        self.write_theme_settings();
        self.broadcast_theme();
    }

    pub fn persist_sync_accent(&mut self, sync: bool) {
        self.sync_accent = sync;
        self.write_theme_settings();
        self.broadcast_theme();
    }

    /// Handle one UI event on the main thread.
    pub fn handle_event(cx: &mut App, event: UiEvent) {
        match event {
            UiEvent::ShowMain => {
                let (main, bind) = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| (desktop.main_window, desktop.shell.bind.clone()))
                    .unwrap_or((None, String::new()));
                let alive = main.is_some_and(|handle| window_ctl::window_alive(handle, cx));
                if alive {
                    let handle = main.expect("checked alive");
                    // A hidden X11 window keeps the geometry it was hidden
                    // with, but a WM or display change may have moved it.
                    // Re-apply the saved rectangle before mapping it so wake-up
                    // resumes exactly where the user left the console.
                    if let Some(rect) = saved_console_rect(cx) {
                        #[cfg(target_os = "linux")]
                        window_ctl::apply_console_rect(handle, cx, rect);
                        #[cfg(not(target_os = "linux"))]
                        let _ = rect;
                    }
                    if window_ctl::show_and_focus(handle, cx) {
                        cx.global_mut::<DesktopApp>().main_window_visible = true;
                    }
                    tracing::info!("main window restored from background");
                } else if !bind.is_empty() {
                    // The window was destroyed (WM or an older build path):
                    // open a fresh console window instead of leaving a
                    // headless process that cannot be woken up.
                    tracing::info!("main window is missing; opening a new console window");
                    cx.global_mut::<DesktopApp>().main_window = None;
                    spawn_main_window(cx, bind);
                }
            }
            UiEvent::PairingRequest(request) => {
                // Surface the SAS dialog no matter where the window is.
                let main = cx.try_global::<DesktopApp>().and_then(|d| d.main_window);
                if let Some(handle) = main {
                    window_ctl::show_and_focus(handle, cx);
                }
                let view = shell_view(cx);
                if let Some(view) = view {
                    view.update(cx, |shell, cx| {
                        shell.show_pairing_request(request, cx);
                    });
                }
            }
            UiEvent::HudPreview(text) => {
                if cx.try_global::<DesktopApp>().is_some() {
                    cx.global_mut::<DesktopApp>().hud_preview = text.clone();
                }
                let hud = cx.try_global::<DesktopApp>().and_then(|d| d.hud.clone());
                if let Some(hud) = hud.filter(|hud| hud.enabled()) {
                    hud.set_text(cx, text);
                }
            }
            UiEvent::ToggleInputHudFromTray => {
                let current = cx
                    .try_global::<DesktopApp>()
                    .map(|d| d.hud_enabled.load(Ordering::SeqCst))
                    .unwrap_or(false);
                if let Err(error) = set_input_hud_enabled(cx, !current) {
                    tracing::warn!(%error, "cannot toggle the input HUD from the tray");
                }
            }
            UiEvent::RestartApp => {
                // Remember where the console is before the process exits; the
                // replacement restores it from settings.json.
                save_console_now(cx);
                // `restart` exits on success; only a failure returns and needs
                // to be surfaced in the console.
                if let Err(error) = crate::restart::restart() {
                    tracing::error!(%error, "cannot restart PalmPad");
                    let main = cx.try_global::<DesktopApp>().and_then(|d| d.main_window);
                    if let Some(main) = main {
                        window_ctl::show_and_focus(main, cx);
                    }
                    if let Some(view) = shell_view(cx) {
                        view.update(cx, |shell, cx| {
                            shell.error = Some(error);
                            cx.notify();
                        });
                    }
                }
            }
            UiEvent::QuitFromTray => {
                save_console_now(cx);
                cx.quit();
            }
            UiEvent::DevicesChanged => {
                if let Some(view) = shell_view(cx) {
                    view.update(cx, |shell, cx| shell.refresh_devices(cx));
                }
            }
            UiEvent::ControlChanged => {
                if let Some(view) = shell_view(cx) {
                    view.update(cx, |shell, cx| shell.refresh_control(cx));
                }
            }
            UiEvent::ReclaimControlFromTray => {
                if let Some(view) = shell_view(cx) {
                    view.update(cx, |shell, cx| shell.reclaim_control(cx));
                }
            }
            UiEvent::ToggleScreenShareFromTray => {
                let (state, backend) = match cx.try_global::<DesktopApp>() {
                    Some(desktop) => (
                        desktop.shell.app_state.clone(),
                        desktop.shell.app_state.video_backend(),
                    ),
                    None => return,
                };
                if let Some(backend) = backend {
                    let next = !backend.status().enabled;
                    backend.set_enabled(next);
                    palmpad_server::rtc::on_sharing_changed(&state, next);
                    if let Some(view) = shell_view(cx) {
                        view.update(cx, |shell, cx| shell.refresh_live(cx));
                    }
                }
            }
            UiEvent::RotatePairingFromTray => {
                let main = cx.try_global::<DesktopApp>().and_then(|d| d.main_window);
                if let Some(handle) = main {
                    window_ctl::show_and_focus(handle, cx);
                }
                if let Some(view) = shell_view(cx) {
                    view.update(cx, |shell, cx| shell.rotate_pairing(cx));
                }
            }
        }
    }
}

/// Persist and apply the desktop HUD switch without touching the shell view.
/// Callers inside a `ShellView` listener must use this: updating the view
/// while its own event handler is running panics (re-entrant entity update).
pub(crate) fn apply_input_hud_enabled(cx: &mut App, enabled: bool) -> Result<(), String> {
    let (settings_path, hud, hud_enabled) = {
        let desktop = cx.global_mut::<DesktopApp>();
        (
            desktop.shell.settings_path.clone(),
            desktop.hud.clone(),
            desktop.hud_enabled.clone(),
        )
    };
    let mut settings = palmpad_server::Settings::load(&settings_path);
    settings.input_hud.enabled = enabled;
    let settings = settings.sanitized();
    settings
        .save(&settings_path)
        .map_err(|error| error.to_string())?;
    cx.global_mut::<DesktopApp>()
        .shell
        .app_state
        .configure_settings(settings.clone());
    hud_enabled.store(enabled, Ordering::SeqCst);

    let alive = hud.as_ref().is_some_and(|hud| hud.is_alive(cx));
    if alive {
        let hud = hud.expect("checked alive");
        if let Err(error) = hud.set_enabled(cx, enabled) {
            tracing::warn!(%error, "cannot apply the input HUD switch; recreating the window");
            cx.global_mut::<DesktopApp>().hud = None;
            if enabled {
                spawn_hud_window(cx);
            }
            return Ok(());
        }
        hud.place(cx, settings.input_hud.position);
        if enabled {
            // Mapping the HUD gives it the keyboard focus; hand it back so
            // the phone's Ctrl+V reaches the user's text field, not the HUD.
            let main = cx
                .try_global::<DesktopApp>()
                .and_then(|desktop| desktop.main_window);
            if let Some(main) = main {
                window_ctl::show_and_focus(main, cx);
            }
        }
    } else {
        // Stale/missing handle: clear it and recreate if the HUD is wanted.
        // Never surface "window not found" to the settings page.
        {
            let desktop = cx.global_mut::<DesktopApp>();
            desktop.hud = None;
            desktop.hud_retry_after = None;
        }
        if enabled {
            spawn_hud_window(cx);
        }
    }
    Ok(())
}

/// Persist and apply the desktop HUD switch. Shared by the tray menu and the
/// settings page so both controls stay in sync; also refreshes the open
/// settings page when the change came from outside a shell event handler.
pub fn set_input_hud_enabled(cx: &mut App, enabled: bool) -> Result<(), String> {
    apply_input_hud_enabled(cx, enabled)?;
    let shell_view = cx
        .try_global::<DesktopApp>()
        .and_then(|d| d.shell_view.clone());
    if let Some(view) = shell_view {
        view.update(cx, |shell, cx| {
            shell.on_input_hud_changed(enabled, cx);
        });
    }
    Ok(())
}

/// Build the platform-selected GPUI application and run the main loop.
pub fn run() -> anyhow::Result<()> {
    runtime::init_logging();
    // A replacement spawned by "重启应用" must acknowledge startup before the
    // old process exits, then wait for the old process to release the
    // listening port and the single-instance socket.
    let replacement = crate::restart::is_replacement();
    crate::restart::mark_replacement_ready();
    let predecessor_gone = crate::restart::wait_for_predecessor();

    let events = async_channel::unbounded::<UiEvent>();
    let events_tx = events.0.clone();
    let focus = ShellFocus::new();

    // Single instance first: a second launch must exit before any server,
    // HUD window or tray is created. A replacement must not treat a briefly
    // lingering old listener as a live app; wait for its abstract socket to
    // disappear instead of sending it a `show` request and exiting.
    let redirect = if replacement && predecessor_gone {
        if crate::single_instance::wait_for_release(std::time::Duration::from_secs(2)) {
            false
        } else {
            crate::single_instance::wake_existing()
        }
    } else {
        crate::single_instance::wake_existing()
    };
    if redirect {
        tracing::info!("another launch was redirected to the running instance");
        return Ok(());
    }

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data = %runtime::data_dir().display(),
        backend = ?crate::platform::selected_backend(),
        "palmpad desktop starting"
    );

    // Assemble the headless side before any window exists, exactly like the
    // old shell's setup(): failures here abort startup with a clear message.
    let bridge = PairingBridge::new(events_tx.clone());
    let shell = match runtime::start_server(bridge.clone(), events_tx.clone(), focus.clone()) {
        Ok(shell) => shell,
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
    };

    let hud_enabled = Arc::new(AtomicBool::new(shell.settings().input_hud.enabled));
    let tray_ready = Arc::new(AtomicBool::new(false));
    let tray_online = Arc::new(AtomicUsize::new(0));
    let tray_controlling = Arc::new(AtomicBool::new(false));
    let tray_video_enabled = Arc::new(AtomicBool::new(false));

    if crate::tray::enabled() {
        let commands = crate::tray::TrayCommands {
            events: events_tx.clone(),
            hud_enabled: hud_enabled.clone(),
            online: tray_online.clone(),
            controlling: tray_controlling.clone(),
            video_enabled: tray_video_enabled.clone(),
        };
        if let Err(error) = crate::tray::setup(commands) {
            tracing::warn!(
                %error,
                "system tray unavailable; closing the window keeps PalmPad in background"
            );
        } else {
            tray_ready.store(true, Ordering::SeqCst);
        }
    }

    let bind = shell.bind.clone();
    let theme_pref = DesktopApp::load_theme_pref(&shell.settings());
    let accent_theme = DesktopApp::load_accent_theme(&shell.settings());
    let sync_accent = DesktopApp::load_sync_accent(&shell.settings());
    let initial_console = shell.settings().console_window;

    crate::single_instance::bind({
        let events = events_tx.clone();
        move || {
            let _ = events.try_send(UiEvent::ShowMain);
        }
    });

    // The HUD needs X11 features (keep-above honoured, XShape click-through),
    // so prefer XWayland when a DISPLAY exists. A pure-Wayland session still
    // works with degraded HUD placement.
    let app = build_application();

    app.run(move |cx| {
        register_bundled_fonts(cx);
        gpui_kit::init(cx);
        bind_tab_shortcuts(cx);
        apply_theme(
            match theme_pref {
                ThemePref::Light => ThemeMode::Light,
                ThemePref::Dark => ThemeMode::Dark,
                ThemePref::Auto => ThemeMode::Light, // refined by system sync below
            },
            accent_theme,
            cx,
        );

        cx.set_global(DesktopApp {
            shell,
            bridge,
            focus: focus.clone(),
            hud: None,
            hud_enabled: hud_enabled.clone(),
            hud_preview: String::new(),
            // Held until the initial async HUD open completes so the health
            // poll does not race it and open a duplicate window.
            hud_reopening: true,
            hud_retry_after: None,
            tray_ready: tray_ready.clone(),
            main_window: None,
            main_window_visible: false,
            shell_view: None,
            theme_pref,
            accent_theme,
            sync_accent,
            tray_online: tray_online.clone(),
            tray_controlling: tray_controlling.clone(),
            tray_video_enabled: tray_video_enabled.clone(),
            console_observed: initial_console.bounds,
            console_persisted: initial_console,
            last_device_purge: std::time::Instant::now(),
            #[cfg(feature = "dfn")]
            dfn_downloader: palmpad_server::dfn_model::DfnModelDownloader::default(),
        });

        // Windows open asynchronously in gpui 0.3; the wiring below runs once
        // each window actually exists.
        cx.spawn(async move |cx| {
            let start_minimized =
                std::env::args().any(|arg| arg == "--minimized" || arg == "--background");
            let main_task = cx.update(|cx| open_main_window(cx, bind));
            let main_handle: gpui::AnyWindowHandle = main_task
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?
                .into();
            cx.update(|cx| {
                install_main_window(main_handle, cx);
                // Reserved for autostart: --minimized hides the console when
                // the tray can bring it back; without a tray stay visible.
                let tray_ready = cx
                    .try_global::<DesktopApp>()
                    .map(|d| d.tray_ready.load(Ordering::SeqCst))
                    .unwrap_or(false);
                if start_minimized && tray_ready {
                    if window_ctl::hide(main_handle, cx) {
                        cx.global_mut::<DesktopApp>().main_window_visible = false;
                    }
                } else {
                    window_ctl::show_and_focus(main_handle, cx);
                }
            });

            // HUD window (the text sink keeps working without it).
            let (hud_enabled, stored, locked, initial_text) = cx.update(|cx| {
                let desktop = cx.global_mut::<DesktopApp>();
                let settings = desktop.shell.settings();
                (
                    desktop.hud_enabled.clone(),
                    settings.input_hud.position,
                    settings.input_hud.locked,
                    desktop.hud_preview.clone(),
                )
            });
            match HudWindow::open(cx, stored, locked, initial_text).await {
                Ok(hud) => {
                    let enabled = hud_enabled.load(Ordering::SeqCst);
                    cx.update(|cx| install_hud_window(cx, hud, stored, enabled));
                    // Mapping the HUD can steal focus; hand it straight back
                    // to the console window.
                    let main =
                        cx.update(|cx| cx.try_global::<DesktopApp>().and_then(|d| d.main_window));
                    if let Some(main) = main {
                        cx.update(|cx| window_ctl::show_and_focus(main, cx));
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "input HUD unavailable");
                    cx.update(|cx| {
                        let desktop = cx.global_mut::<DesktopApp>();
                        desktop.hud = None;
                        desktop.hud_reopening = false;
                        desktop.hud_retry_after =
                            Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
                    });
                }
            }
            anyhow::Ok(())
        })
        .detach();

        // Event pump: the single async bridge between server threads and UI.
        let events_rx = events.1.clone();
        cx.spawn(async move |cx| {
            while let Ok(event) = events_rx.recv().await {
                cx.update(|cx| DesktopApp::handle_event(cx, event));
            }
        })
        .detach();

        // GPUI's cached `active` flag misses FocusOut when a window is
        // unmapped or the WM hands focus away during a re-map, and a stale
        // `true` here blocks every commit with "焦点在 PalmPad 窗口上". On X11
        // ask the server which window actually owns the keyboard; the cached
        // flag stays the Wayland fallback and a failed query keeps the cached
        // answer so a transient X error does not flip the guard.
        #[cfg(target_os = "linux")]
        fn apply_x11_focus(main: bool, hud: bool, ids: &[u32]) -> (bool, bool) {
            if window_ctl::current_backend() != Backend::Wayland && !ids.is_empty() {
                if let Some(x11_main) = window_ctl::x11_active_is_one_of(ids) {
                    return (x11_main, false);
                }
            }
            (main, hud)
        }

        #[cfg(not(target_os = "linux"))]
        fn apply_x11_focus(main: bool, hud: bool, _ids: &[u32]) -> (bool, bool) {
            (main, hud)
        }

        // Focus guard sampling: whether a PalmPad window owns the keyboard.
        // gpui exposes no activation callback on the main thread, so poll —
        // 500 ms is enough for the focus guard (it protects commits from
        // going to the wrong window) and cuts the X11 round trips by 3.3x.
        let focus_for_poll = focus.clone();
        cx.spawn(async move |cx| {
            let mut topmost_tick = 0u32;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let (main_handle, hud_window, spawn_due) = cx.update(|cx| {
                    let desktop = cx.global_mut::<DesktopApp>();
                    let main_handle = desktop.main_window;
                    let hud_window = desktop.hud.clone();
                    let now = std::time::Instant::now();
                    let due = desktop.hud_retry_after.is_none_or(|at| now >= at);
                    let enabled = desktop.hud_enabled.load(Ordering::SeqCst);
                    let spawn_due =
                        hud_window.is_none() && enabled && due && !desktop.hud_reopening;
                    (main_handle, hud_window, spawn_due)
                });
                let mut hud_dead = false;
                let (main, hud, main_raw, hud_raw) = cx.update(|cx| {
                    let main = main_handle
                        .map(|handle| {
                            let mut raw = None;
                            let active = handle
                                .update(cx, |_, window, _| {
                                    raw = window_ctl::raw_window_id(window);
                                    window.is_window_active()
                                })
                                .unwrap_or(false);
                            (active, raw)
                        })
                        .unwrap_or((false, None));
                    let hud = match hud_window {
                        Some(hud_window) => {
                            if !hud_window.is_alive(cx) {
                                hud_dead = true;
                                (false, None)
                            } else {
                                let mut raw = None;
                                let active = hud_window
                                    .handle()
                                    .update(cx, |_, window, _| {
                                        raw = window_ctl::raw_window_id(window);
                                        window.is_window_active()
                                    })
                                    .unwrap_or(false);
                                (active, raw)
                            }
                        }
                        None => (false, None),
                    };
                    (main.0, hud.0, main.1, hud.1)
                });
                let ids: Vec<u32> = [main_raw, hud_raw].into_iter().flatten().collect();
                let (main, hud) = apply_x11_focus(main, hud, &ids);
                focus_for_poll.observe_main(main);
                focus_for_poll.observe_hud(hud);
                if hud_dead {
                    let need_spawn = cx.update(|cx| {
                        let desktop = cx.global_mut::<DesktopApp>();
                        if desktop.hud.take().is_some() {
                            tracing::warn!("input HUD window disappeared; recreating it");
                        }
                        let now = std::time::Instant::now();
                        let due = desktop.hud_retry_after.is_none_or(|at| now >= at);
                        let enabled = desktop.hud_enabled.load(Ordering::SeqCst);
                        enabled && due && !desktop.hud_reopening
                    });
                    if need_spawn {
                        cx.update(spawn_hud_window);
                    }
                } else if spawn_due {
                    cx.update(spawn_hud_window);
                }
                topmost_tick = topmost_tick.wrapping_add(1);
                // Every 3 ticks of the 500 ms loop ≈ 1.5 s, as before.
                if topmost_tick.is_multiple_of(3) {
                    let hud =
                        cx.update(|cx| cx.try_global::<DesktopApp>().and_then(|d| d.hud.clone()));
                    if let Some(hud) = hud {
                        cx.update(|cx| hud.assert_topmost(cx));
                    }
                }
            }
        })
        .detach();

        // Periodic UI refresh for counters that have no event hook (pointer
        // frames, lease, device presence). Keeps numbers lively without the
        // old shell's 3–4 s full JSON polling cost.
        cx.spawn(async move |cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            cx.update(|cx| {
                if let Some(view) = shell_view(cx) {
                    view.update(cx, |shell, cx| shell.refresh_live(cx));
                }
                sample_console_geometry(cx);
                purge_revoked_if_due(cx);
            });
        })
        .detach();

        // Independent lightweight 30 fps meter refresh: captures pre/post only
        // on Overview, full per-stage spectra only while the Audio spectrum card
        // is enabled and expanded, and drops Audio tab idle refresh to 1 Hz when
        // the spectrum card is off or collapsed.
        let audio_shell_view = shell_view;
        let mut last_debug = std::time::Instant::now();
        cx.spawn(async move |cx| loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(33))
                .await;
            cx.update(|cx| {
                let (dfn_installed, dfn_loading) = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| {
                        let installed = desktop.audio_engine().poll_dfn_loader();
                        if installed {
                            desktop.shell.app_state.broadcast_audio_fx_config();
                        }
                        (installed, desktop.audio_engine().is_dfn_loading())
                    })
                    .unwrap_or((false, false));
                #[cfg(feature = "dfn")]
                let (dl_completed, dl_ui_state, dl_active) = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| {
                        let completed = desktop.dfn_downloader.take_completed();
                        let ui = match desktop.dfn_downloader.snapshot() {
                            palmpad_server::dfn_model::DfnDownloadPhase::Idle
                            | palmpad_server::dfn_model::DfnDownloadPhase::Completed => {
                                crate::ui::views::shell::DfnDownloadUiState::Idle
                            }
                            palmpad_server::dfn_model::DfnDownloadPhase::Downloading {
                                downloaded,
                                total,
                            } => crate::ui::views::shell::DfnDownloadUiState::Downloading {
                                downloaded,
                                total,
                            },
                            palmpad_server::dfn_model::DfnDownloadPhase::Extracting => {
                                crate::ui::views::shell::DfnDownloadUiState::Extracting
                            }
                            palmpad_server::dfn_model::DfnDownloadPhase::Failed(err) => {
                                crate::ui::views::shell::DfnDownloadUiState::Failed(err)
                            }
                        };
                        let active = matches!(
                            ui,
                            crate::ui::views::shell::DfnDownloadUiState::Downloading { .. }
                                | crate::ui::views::shell::DfnDownloadUiState::Extracting
                        );
                        (completed, ui, active)
                    })
                    .unwrap_or((
                        false,
                        crate::ui::views::shell::DfnDownloadUiState::Idle,
                        false,
                    ));
                #[cfg(not(feature = "dfn"))]
                let (dl_completed, dl_ui_state, dl_active) = (
                    false,
                    crate::ui::views::shell::DfnDownloadUiState::Idle,
                    false,
                );
                if dl_completed && cx.try_global::<DesktopApp>().is_some() {
                    let desktop = cx.global_mut::<DesktopApp>();
                    let mut audio = desktop.shell.settings().audio.sanitized();
                    audio.denoise.high_quality = true;
                    let _ = crate::ui::views::shell::store_audio_settings(&desktop.shell, audio);
                    desktop.audio_engine().refresh_dfn_model_status();
                    desktop.shell.app_state.broadcast_audio_fx_config();
                }
                let (engine_ready, handle) = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| {
                        (
                            desktop.main_window_visible
                                && (desktop.audio_engine().is_enabled()
                                    || dfn_installed
                                    || dfn_loading
                                    || dl_active
                                    || dl_completed),
                            desktop.main_window,
                        )
                    })
                    .unwrap_or((false, None));
                let visible = engine_ready
                    && handle.is_some_and(|handle| {
                        handle
                            .update(cx, |_, window, _| window.is_visible())
                            .unwrap_or(false)
                    });
                if !visible {
                    if let Some(desktop) = cx.try_global::<DesktopApp>() {
                        desktop
                            .audio_engine()
                            .set_spectrum_capture(palmpad_audio::SpectrumCapture::Off);
                    }
                    if dl_completed
                        || matches!(
                            dl_ui_state,
                            crate::ui::views::shell::DfnDownloadUiState::Failed(_)
                        )
                    {
                        if let Some(view) = audio_shell_view(cx) {
                            let (ready, settings, debug, meter) = cx
                                .try_global::<DesktopApp>()
                                .map(|desktop| {
                                    (
                                        desktop.audio_engine().has_dfn_model(),
                                        desktop.shell.settings().audio.sanitized(),
                                        desktop.audio_engine().debug_snapshot(),
                                        desktop.audio_engine().meter_snapshot(),
                                    )
                                })
                                .unwrap();
                            view.update(cx, |shell, cx| {
                                shell.audio_dfn_model_ready = ready;
                                shell.audio_dfn_download = dl_ui_state;
                                if dl_completed {
                                    shell.audio_settings = settings;
                                }
                                shell.audio_debug = debug;
                                shell.update_audio_meter(meter);
                                cx.notify();
                            });
                        }
                    }
                    return;
                }
                let Some(view) = audio_shell_view(cx) else {
                    return;
                };
                let (tab, spec_enabled, spec_open, prev_dl_ui) = {
                    let shell = view.read(cx);
                    (
                        shell.tab,
                        shell.audio_spectrum_enabled,
                        shell.audio_spectrum_open,
                        shell.audio_dfn_download.clone(),
                    )
                };
                let dl_changed = dl_completed || prev_dl_ui != dl_ui_state;
                let engine_enabled = cx
                    .try_global::<DesktopApp>()
                    .is_some_and(|desktop| desktop.audio_engine().is_enabled());
                let desired = crate::ui::views::shell::desired_audio_spectrum_capture(
                    true,
                    engine_enabled,
                    tab,
                    spec_enabled,
                    spec_open,
                );
                if let Some(desktop) = cx.try_global::<DesktopApp>() {
                    desktop.audio_engine().set_spectrum_capture(desired);
                }
                if !matches!(tab, Tab::Overview | Tab::Audio) {
                    if dl_changed {
                        view.update(cx, |shell, cx| {
                            shell.audio_dfn_download = dl_ui_state;
                            if dl_completed {
                                if let Some(desktop) = cx.try_global::<DesktopApp>() {
                                    shell.audio_dfn_model_ready =
                                        desktop.audio_engine().has_dfn_model();
                                    shell.audio_settings =
                                        desktop.shell.settings().audio.sanitized();
                                    shell.audio_debug = desktop.audio_engine().debug_snapshot();
                                }
                            }
                            cx.notify();
                        });
                    }
                    return;
                }
                let fast_refresh = desired != palmpad_audio::SpectrumCapture::Off
                    || (tab == Tab::Audio
                        && (dfn_loading || dfn_installed || dl_active || dl_changed));
                let debug_due = dfn_installed
                    || dl_completed
                    || last_debug.elapsed() >= std::time::Duration::from_secs(1);
                if !fast_refresh && !debug_due {
                    return;
                }
                let meter = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| desktop.audio_engine().meter_snapshot());
                let Some(meter) = meter else {
                    return;
                };
                let recording = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| desktop.audio_engine().recording_status())
                    .unwrap_or_default();
                let (debug, model_ready, refreshed_settings) = if tab == Tab::Audio && debug_due {
                    last_debug = std::time::Instant::now();
                    cx.try_global::<DesktopApp>()
                        .map(|desktop| {
                            (
                                Some(desktop.audio_engine().debug_snapshot()),
                                Some(desktop.audio_engine().has_dfn_model()),
                                dl_completed.then(|| desktop.shell.settings().audio.sanitized()),
                            )
                        })
                        .unwrap_or((None, None, None))
                } else {
                    (None, None, None)
                };
                view.update(cx, |shell, cx| {
                    shell.update_audio_meter(meter);
                    shell.audio_recording = recording;
                    shell.audio_dfn_download = dl_ui_state;
                    if let Some(ready) = model_ready {
                        shell.audio_dfn_model_ready = ready;
                    }
                    if let Some(settings) = refreshed_settings {
                        shell.audio_settings = settings;
                    }
                    if let Some(debug) = debug {
                        shell.audio_debug = debug;
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    });
    Ok(())
}

fn build_application() -> Application {
    #[cfg(target_os = "linux")]
    {
        let modes = match crate::platform::selected_backend() {
            Backend::X11 => gpui::WindowingModes::X11,
            Backend::Wayland => gpui::WindowingModes::WAYLAND,
        };
        gpui_kit::platform::linux(modes).with_assets(crate::ui::assets::AppAssets)
    }
    #[cfg(not(target_os = "linux"))]
    {
        gpui_kit::application().with_assets(crate::ui::assets::AppAssets)
    }
}

/// Load the bundled Inter weights (SIL OFL 1.1, see assets/fonts) so Latin
/// text and digits render identically on every OS; CJK keeps falling through
/// to the platform's system fonts. Must run before `apply_theme` so the
/// family is resolvable when the theme names it.
fn register_bundled_fonts(cx: &mut App) {
    let fonts = vec![
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf").as_slice()),
        Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf").as_slice()),
    ];
    if let Err(err) = cx.text_system().add_fonts(fonts) {
        tracing::warn!("bundled fonts failed to load, falling back to system fonts: {err}");
    }
}

/// Store a freshly opened HUD window, apply its saved position and enabled
/// state, and clear any retry/backoff bookkeeping.
fn install_hud_window(
    cx: &mut App,
    hud: HudWindow,
    stored: Option<palmpad_server::HudPosition>,
    enabled: bool,
) {
    {
        let desktop = cx.global_mut::<DesktopApp>();
        desktop.hud = Some(hud.clone());
        desktop.hud_reopening = false;
        desktop.hud_retry_after = None;
    }
    hud.place(cx, stored);
    if !enabled {
        if let Err(error) = hud.set_enabled(cx, false) {
            tracing::warn!(%error, "cannot hide the recreated input HUD");
        }
    }
}

/// Open a replacement HUD window asynchronously after the previous one was
/// destroyed (force-killed X11 window, WM destruction, failed startup open).
/// Preserves enabled state, position, lock state and the last preview text.
fn spawn_hud_window(cx: &mut App) {
    let (enabled, stored, locked, initial_text) = {
        let desktop = cx.global_mut::<DesktopApp>();
        if desktop.hud_reopening {
            return;
        }
        desktop.hud_reopening = true;
        let settings = desktop.shell.settings();
        (
            desktop.hud_enabled.load(Ordering::SeqCst),
            settings.input_hud.position,
            settings.input_hud.locked,
            desktop.hud_preview.clone(),
        )
    };
    cx.spawn(async move |cx| {
        let opened = HudWindow::open(cx, stored, locked, initial_text).await;
        cx.update(|cx| match opened {
            Ok(hud) => {
                install_hud_window(cx, hud, stored, enabled);
                tracing::info!(enabled, "input HUD window recreated");
            }
            Err(error) => {
                let desktop = cx.global_mut::<DesktopApp>();
                desktop.hud = None;
                desktop.hud_reopening = false;
                desktop.hud_retry_after =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
                tracing::warn!(%error, "cannot recreate the input HUD window");
            }
        });
    })
    .detach();
}

/// Register the main window's close behaviour and remember its handle.
///
/// Close hides the window to the background (the server and HUD keep running)
/// whenever the backend can hide a toplevel — even when no tray host is
/// present, because relaunching the app wakes the hidden window via the
/// single-instance socket. Only `PALMPAD_TRAY=off` or a backend without hide
/// support exits, keeping the process from becoming an unreachable zombie.
fn install_main_window(main_handle: gpui::AnyWindowHandle, cx: &mut App) {
    main_handle
        .update(cx, |_, window, cx| {
            // GPUI's X11 backend writes `window_min_size` as physical pixels;
            // re-apply the logical minimum once the scale factor is known.
            #[cfg(target_os = "linux")]
            window_ctl::apply_min_size(window, CONSOLE_MIN_WIDTH, CONSOLE_MIN_HEIGHT);
            // The custom title bar extends the client area over the window, so
            // add resize hit-testing along the other three edges ourselves.
            #[cfg(target_os = "windows")]
            window_ctl::install_resize_borders(window);
            window.on_window_should_close(cx, |window, cx| {
                save_console_from_window(window, cx);
                let tray_ready = cx
                    .try_global::<DesktopApp>()
                    .map(|d| d.tray_ready.load(Ordering::SeqCst))
                    .unwrap_or(false);
                if !crate::tray::enabled() {
                    tracing::info!("PALMPAD_TRAY is off; closing the console window exits");
                    cx.quit();
                    return true;
                }
                if window_ctl::hide_current(window) {
                    let desktop = cx.global_mut::<DesktopApp>();
                    desktop.main_window_visible = false;
                    desktop
                        .audio_engine()
                        .set_spectrum_capture(palmpad_audio::SpectrumCapture::Off);
                    tracing::info!(
                        tray = tray_ready,
                        "console window hidden to background; relaunch PalmPad to restore it"
                    );
                    false
                } else {
                    tracing::info!("window backend cannot hide; closing the console window exits");
                    cx.quit();
                    true
                }
            });
        })
        .ok();
    let desktop = cx.global_mut::<DesktopApp>();
    desktop.main_window = Some(main_handle);
    desktop.main_window_visible = true;
    reapply_console_geometry(main_handle, cx);
}

/// Re-apply the saved rectangle once the window exists. GPUI passes the
/// rectangle to the platform as an initial placement, but a window manager
/// may ignore an un-hinted position (Mutter does on X11/XWayland), so the
/// console moves itself like the HUD does: immediately and once more after
/// the compositor has finished framing the new toplevel.
fn reapply_console_geometry(handle: gpui::AnyWindowHandle, cx: &mut App) {
    if !window_ctl::can_place_windows() {
        return;
    }
    let Some(rect) = saved_console_rect(cx) else {
        return;
    };
    #[cfg(target_os = "linux")]
    window_ctl::apply_console_rect(handle, cx, rect);
    #[cfg(not(target_os = "linux"))]
    let _ = (handle, rect);
    cx.spawn(async move |cx| {
        for delay in [160u64, 700] {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay))
                .await;
            cx.update(|cx| {
                // A display change in between re-clamps the rectangle.
                if let Some(rect) = saved_console_rect(cx) {
                    #[cfg(target_os = "linux")]
                    window_ctl::apply_console_rect(handle, cx, rect);
                    #[cfg(not(target_os = "linux"))]
                    let _ = (handle, rect);
                }
            });
        }
    })
    .detach();
}

/// Open and wire a fresh console window when a wake-up request arrives but
/// the old window is gone.
fn spawn_main_window(cx: &mut App, bind: String) {
    cx.spawn(async move |cx| {
        let main_task = cx.update(|cx| open_main_window(cx, bind));
        match main_task.await {
            Ok(window) => {
                let handle: gpui::AnyWindowHandle = window.into();
                cx.update(|cx| {
                    install_main_window(handle, cx);
                    window_ctl::show_and_focus(handle, cx);
                });
            }
            Err(error) => {
                tracing::warn!(%error, "cannot open a new console window");
            }
        }
    })
    .detach();
}

fn open_main_window(
    cx: &mut App,
    bind: String,
) -> gpui::Task<gpui::Result<gpui::WindowHandle<gpui_kit::component::Root>>> {
    let (window_bounds, display_id) = console_window_bounds(cx);
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        // Windows picks the monitor (and its DPI) for the initial placement
        // from this; GPUI otherwise falls back to the primary monitor and
        // drops a saved rectangle from a secondary one.
        display_id,
        // On Windows the main window draws its own title bar: a
        // DirectComposition window has no redirection surface, so Windows 10
        // never hit-tests the native non-client frame and the caption cannot
        // be moved, resized, or clicked. With a transparent native title bar
        // the whole window is client area, so GPUI's own drag/controls work.
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("PalmPad".into()),
            appears_transparent: cfg!(target_os = "windows"),
            traffic_light_position: None,
        }),
        app_owns_titlebar_drag: cfg!(target_os = "windows"),
        window_min_size: Some(gpui::size(
            gpui::px(CONSOLE_MIN_WIDTH),
            gpui::px(CONSOLE_MIN_HEIGHT),
        )),
        kind: WindowKind::Normal,
        show: true,
        app_id: Some("PalmPad".into()),
        ..WindowOptions::default()
    };
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| ShellView::new(bind, cx));
        cx.global_mut::<DesktopApp>().shell_view = Some(view.clone());
        cx.new(|cx| gpui_kit::component::Root::new(view, window, cx))
    })
}

/// Smallest console the five pages render without clipping.
const CONSOLE_MIN_WIDTH: f32 = 560.;
const CONSOLE_MIN_HEIGHT: f32 = 480.;
/// First-run geometry, centered-ish on the primary display.
const CONSOLE_DEFAULT: palmpad_server::WindowRect = palmpad_server::WindowRect {
    x: 120.,
    y: 80.,
    width: 980.,
    height: 700.,
};

fn rect_from_bounds(bounds: gpui::Bounds<gpui::Pixels>) -> palmpad_server::WindowRect {
    palmpad_server::WindowRect {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
    }
}

fn display_rect(display: &dyn gpui::PlatformDisplay) -> (f32, f32, f32, f32) {
    let bounds = display.visible_bounds();
    (
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    )
}

/// The saved console rectangle clamped to the display it will appear on. A
/// rectangle from an unplugged monitor or a changed resolution cannot land
/// completely off-screen.
fn saved_console_rect(cx: &App) -> Option<palmpad_server::WindowRect> {
    let settings = cx
        .try_global::<DesktopApp>()
        .map(|desktop| desktop.console_persisted.clone())
        .unwrap_or_default();
    if settings.maximized {
        // A maximized window is restored as maximized; a windowed rectangle
        // would only fight the WM.
        return None;
    }
    settings
        .bounds
        .map(|wanted| clamp_to_current_display(cx, wanted).0)
}

/// Whether a rectangle's centre falls inside a display `(x, y, width,
/// height)` in logical pixels. The centre is what decides which monitor a
/// saved window belongs to: a window straddling two monitors still belongs to
/// the one it is mostly on.
fn rect_centre_in_display(rect: palmpad_server::WindowRect, display: (f32, f32, f32, f32)) -> bool {
    let (x, y, width, height) = display;
    let centre_x = rect.x + rect.width / 2.;
    let centre_y = rect.y + rect.height / 2.;
    centre_x >= x && centre_x < x + width && centre_y >= y && centre_y < y + height
}

/// The display a saved rectangle belongs to: the one whose visible area
/// contains its centre, else the primary display. GPUI reports one display
/// per X screen on Linux (the whole virtual desktop, so this is a no-op
/// there) and one per monitor on Windows, where a rectangle saved on a
/// secondary monitor must not be clamped to the primary one.
fn display_for_rect(
    cx: &App,
    wanted: palmpad_server::WindowRect,
) -> Option<std::rc::Rc<dyn gpui::PlatformDisplay>> {
    let displays = cx.displays();
    displays
        .iter()
        .find(|display| rect_centre_in_display(wanted, display_rect(display.as_ref())))
        .cloned()
        .or_else(|| cx.primary_display())
        .or_else(|| displays.first().cloned())
}

fn clamp_to_current_display(
    cx: &App,
    wanted: palmpad_server::WindowRect,
) -> (palmpad_server::WindowRect, Option<gpui::DisplayId>) {
    match display_for_rect(cx, wanted) {
        Some(display) => (
            window_ctl::clamp_console_rect(
                wanted,
                display_rect(display.as_ref()),
                (CONSOLE_MIN_WIDTH, CONSOLE_MIN_HEIGHT),
            ),
            Some(display.id()),
        ),
        None => (wanted, None),
    }
}

fn console_window_bounds(cx: &App) -> (WindowBounds, Option<gpui::DisplayId>) {
    let settings = cx
        .try_global::<DesktopApp>()
        .map(|desktop| desktop.console_persisted.clone())
        .unwrap_or_default();
    // For a maximized window `bounds` is the restore size; clamp it too so a
    // rectangle from an unplugged monitor still restores sensibly.
    let (rect, display_id) =
        clamp_to_current_display(cx, settings.bounds.unwrap_or(CONSOLE_DEFAULT));
    let bounds = gpui::Bounds {
        origin: gpui::point(gpui::px(rect.x), gpui::px(rect.y)),
        size: gpui::size(gpui::px(rect.width), gpui::px(rect.height)),
    };
    let bounds = if settings.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (bounds, display_id)
}

/// What may be written to settings from a live sample. Bare Wayland does not
/// let the application position its window, so the origin GPUI reports there
/// is a cached request, not where the compositor put the window; persisting it
/// would overwrite a good X11 position. Size still round-trips, so only the
/// origin is kept from the stored rectangle.
fn persistable_rect(
    sampled: palmpad_server::WindowRect,
    persisted: &palmpad_server::ConsoleWindowSettings,
) -> palmpad_server::WindowRect {
    persistable_rect_for(sampled, persisted, window_ctl::can_place_windows())
}

/// Pure form of [`persistable_rect`], parameterised on whether the platform
/// lets the application place toplevels.
fn persistable_rect_for(
    sampled: palmpad_server::WindowRect,
    persisted: &palmpad_server::ConsoleWindowSettings,
    can_place: bool,
) -> palmpad_server::WindowRect {
    if can_place {
        return sampled;
    }
    match persisted.bounds {
        Some(stored) => palmpad_server::WindowRect {
            x: stored.x,
            y: stored.y,
            ..sampled
        },
        None => sampled,
    }
}

/// Persist a geometry snapshot. Unless `force` is set, a windowed rectangle is
/// only written after two consecutive identical samples, so dragging the
/// window does not touch the disk on every tick.
fn record_console_bounds(cx: &mut App, bounds: WindowBounds, force: bool) {
    let (rect, maximized) = match bounds {
        WindowBounds::Windowed(bounds) => (rect_from_bounds(bounds), false),
        WindowBounds::Maximized(bounds) => (rect_from_bounds(bounds), true),
        WindowBounds::Fullscreen(bounds) => (rect_from_bounds(bounds), true),
    };
    let (observed, persisted) = {
        let desktop = cx.global_mut::<DesktopApp>();
        (desktop.console_observed, desktop.console_persisted.clone())
    };
    let rect = persistable_rect(rect, &persisted);
    if maximized {
        // Store the last windowed size as the restore size; the maximized
        // bounds may be the full screen.
        let mut next = persisted.clone();
        next.maximized = true;
        if next.bounds.is_none() {
            next.bounds = Some(rect);
        }
        if next != persisted {
            store_console_settings(cx, next, None);
        }
        return;
    }
    if !force && observed != Some(rect) {
        cx.global_mut::<DesktopApp>().console_observed = Some(rect);
        return;
    }
    let next = palmpad_server::ConsoleWindowSettings {
        bounds: Some(rect),
        maximized: false,
    };
    if next != persisted {
        store_console_settings(cx, next, Some(rect));
    } else {
        cx.global_mut::<DesktopApp>().console_observed = Some(rect);
    }
}

fn store_console_settings(
    cx: &mut App,
    next: palmpad_server::ConsoleWindowSettings,
    observed: Option<palmpad_server::WindowRect>,
) {
    let mut settings = {
        let desktop = cx.global_mut::<DesktopApp>();
        desktop.shell.settings()
    };
    settings.console_window = next.clone();
    let result = {
        let desktop = cx.global_mut::<DesktopApp>();
        desktop.shell.store_settings(settings)
    };
    match result {
        Ok(_) => {
            let desktop = cx.global_mut::<DesktopApp>();
            desktop.console_persisted = next;
            if let Some(rect) = observed {
                desktop.console_observed = Some(rect);
            }
        }
        Err(error) => tracing::warn!(%error, "cannot persist the console window geometry"),
    }
}

/// One tick of the refresh loop: debounce and save the live console geometry.
fn sample_console_geometry(cx: &mut App) {
    let handle = cx
        .try_global::<DesktopApp>()
        .and_then(|desktop| desktop.main_window);
    let Some(handle) = handle else {
        return;
    };
    let Ok(bounds) = handle.update(cx, |_, window, _| window.window_bounds()) else {
        return;
    };
    record_console_bounds(cx, bounds, false);
}

/// Save immediately (close-to-background, restart, tray quit).
fn save_console_from_window(window: &gpui::Window, cx: &mut App) {
    record_console_bounds(cx, window.window_bounds(), true);
}

pub(crate) fn save_console_now(cx: &mut App) {
    let handle = cx
        .try_global::<DesktopApp>()
        .and_then(|desktop| desktop.main_window);
    let Some(handle) = handle else {
        return;
    };
    if let Ok(bounds) = handle.update(cx, |_, window, _| window.window_bounds()) {
        record_console_bounds(cx, bounds, true);
    }
}

/// How often the console itself re-checks the revoked-device retention window
/// while it stays open. Startup already sweeps once.
const DEVICE_PURGE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

fn purge_revoked_if_due(cx: &mut App) {
    let due = {
        let desktop = cx.global_mut::<DesktopApp>();
        if desktop.last_device_purge.elapsed() < DEVICE_PURGE_INTERVAL {
            false
        } else {
            desktop.last_device_purge = std::time::Instant::now();
            true
        }
    };
    if !due {
        return;
    }
    let (days, devices) = {
        let desktop = cx.global_mut::<DesktopApp>();
        (
            desktop.shell.settings().devices.revoked_retention_days,
            desktop.shell.app_state.devices.clone(),
        )
    };
    let removed = palmpad_server::purge_revoked(devices.as_ref(), days);
    if removed > 0 {
        if let Some(view) = shell_view(cx) {
            view.update(cx, |shell, cx| shell.refresh_devices(cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{persistable_rect_for, rect_centre_in_display};
    use palmpad_server::{ConsoleWindowSettings, WindowRect};

    fn rect(x: f32, y: f32, width: f32, height: f32) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_centre_on_a_left_monitor_matches_that_monitor() {
        // Second monitor to the left (negative origin) holds the window.
        let display = (-1920., 0., 1920., 1080.);
        assert!(rect_centre_in_display(
            rect(-1800., 100., 900., 700.),
            display
        ));
    }

    #[test]
    fn a_centre_on_a_right_monitor_matches_that_monitor() {
        let left = (0., 0., 1920., 1080.);
        let right = (1920., 0., 1920., 1080.);
        assert!(rect_centre_in_display(rect(2100., 100., 900., 700.), right));
        assert!(!rect_centre_in_display(rect(2100., 100., 900., 700.), left));
    }

    #[test]
    fn a_centre_outside_every_display_falls_through() {
        // A window whose centre no connected display holds (an unplugged
        // monitor) matches neither; the caller then falls back to the
        // primary one.
        let primary = (0., 0., 1920., 1080.);
        assert!(!rect_centre_in_display(
            rect(2100., 400., 900., 700.),
            primary
        ));
    }

    #[test]
    fn a_rectangle_spanning_only_the_primary_still_matches() {
        let primary = (0., 0., 1920., 1080.);
        assert!(rect_centre_in_display(rect(120., 80., 980., 700.), primary));
    }

    #[test]
    fn a_sampled_origin_is_kept_only_when_the_platform_can_place_windows() {
        let stored = WindowRect {
            x: 622.,
            y: 260.,
            width: 980.,
            height: 700.,
        };
        let persisted = ConsoleWindowSettings {
            bounds: Some(stored),
            maximized: false,
        };
        let sampled = WindowRect {
            x: 0.,
            y: 0.,
            width: 900.,
            height: 600.,
        };

        let placeable = persistable_rect_for(sampled, &persisted, true);
        assert_eq!(placeable, sampled);

        let unplaceable = persistable_rect_for(sampled, &persisted, false);
        assert_eq!((unplaceable.x, unplaceable.y), (stored.x, stored.y));
        assert_eq!((unplaceable.width, unplaceable.height), (900., 600.));
    }

    #[test]
    fn an_unplaceable_platform_without_a_saved_rectangle_keeps_the_sample() {
        let persisted = ConsoleWindowSettings::default();
        let sampled = rect(0., 0., 980., 700.);
        assert_eq!(persistable_rect_for(sampled, &persisted, false), sampled);
    }
}
