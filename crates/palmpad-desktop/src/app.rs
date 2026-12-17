//! Application state on the GPUI main thread: owns the running server, the
//! HUD window, the tray commands and the console window handle, and pumps
//! the bridge's event channel into the UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use gpui::{prelude::*, App, Application, Entity, Global, WindowBounds, WindowKind, WindowOptions};
use gpui_kit::component::theme::ThemeMode;

use crate::bridge::{PairingBridge, ShellFocus, UiEvent};
use crate::platform::{hud_window::HudWindow, window_ctl, Backend};
use crate::runtime::{self, Shell};
use crate::ui::theme::apply_theme;
use crate::ui::views::shell::{ShellView, ThemePref};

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
    pub shell_view: Option<Entity<ShellView>>,
    pub theme_pref: ThemePref,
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

pub fn control_owner_label(cx: &App) -> Option<String> {
    let desktop = cx.try_global::<DesktopApp>()?;
    let owner = desktop.shell.app_state.control_owner()?;
    Some(format!("控制中：{owner}"))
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

    pub fn persist_theme(&mut self, pref: ThemePref) {
        self.theme_pref = pref;
        let mut settings = self.shell.settings();
        settings
            .extra
            .insert("desktop_theme".into(), serde_json::json!(pref.as_str()));
        if let Err(error) = self.shell.store_settings(settings) {
            tracing::warn!(%error, "cannot persist the theme preference");
        }
    }

    /// Handle one UI event on the main thread.
    pub fn handle_event(cx: &mut App, event: UiEvent) {
        match event {
            UiEvent::ShowMain => {
                let (main, bind) = cx
                    .try_global::<DesktopApp>()
                    .map(|desktop| (desktop.main_window, desktop.shell.bind.clone()))
                    .unwrap_or((None, String::new()));
                let shown = main.is_some_and(|handle| window_ctl::show_and_focus(handle, cx));
                if shown {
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

    if crate::tray::enabled() {
        let commands = crate::tray::TrayCommands {
            events: events_tx.clone(),
            hud_enabled: hud_enabled.clone(),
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
        gpui_kit::init(cx);
        apply_theme(
            match theme_pref {
                ThemePref::Light => ThemeMode::Light,
                ThemePref::Dark => ThemeMode::Dark,
                ThemePref::Auto => ThemeMode::Light, // refined by system sync below
            },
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
            shell_view: None,
            theme_pref,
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
                    window_ctl::hide(main_handle, cx);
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

        // Focus guard sampling: whether a PalmPad window owns the keyboard.
        // gpui exposes no activation callback on the main thread, so poll —
        // a cheap bool read at 4 Hz is negligible next to the old shell's
        // 3–4 s full-state polling.
        let focus_for_poll = focus.clone();
        cx.spawn(async move |cx| {
            let mut topmost_tick = 0u32;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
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
                let (main, hud) = cx.update(|cx| {
                    let main = main_handle
                        .map(|handle| {
                            handle
                                .update(cx, |_, window, _| window.is_window_active())
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    let hud = match hud_window {
                        Some(hud_window) => {
                            if !hud_window.is_alive(cx) {
                                hud_dead = true;
                                false
                            } else {
                                hud_window
                                    .handle()
                                    .update(cx, |_, window, _| window.is_window_active())
                                    .unwrap_or(false)
                            }
                        }
                        None => false,
                    };
                    (main, hud)
                });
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
                if topmost_tick.is_multiple_of(10) {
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
        gpui_kit::platform::linux(modes).with_assets(gpui_kit::assets::Assets)
    }
    #[cfg(not(target_os = "linux"))]
    {
        gpui_kit::application().with_assets(gpui_kit::assets::Assets)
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
            window.on_window_should_close(cx, |window, cx| {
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
    cx.global_mut::<DesktopApp>().main_window = Some(main_handle);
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
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui::Bounds {
            origin: gpui::point(gpui::px(120.), gpui::px(80.)),
            size: gpui::size(gpui::px(980.), gpui::px(700.)),
        })),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("PalmPad".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_min_size: Some(gpui::size(gpui::px(720.), gpui::px(540.))),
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
