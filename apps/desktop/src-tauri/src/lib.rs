//! PalmPad desktop shell.
//!
//! The shell owns the Rust server in-process: it serves the PWA for phones,
//! shows the pairing QR, asks the local user to approve new devices, and edits
//! device scopes. A system-tray icon keeps the server resident while the
//! window is hidden; see [`tray`].

mod tray;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use palmpad_input::{InputBackend, TextMode};
use palmpad_server::pairing::PairingApprover;
use palmpad_server::{
    app_with_assets, AppState, BackendTextSink, Device, DeviceStore, HudMode, HudPosition,
    InsertMode, MemoryDeviceStore, SendMode, Settings, SqliteDeviceStore, TextOutcome, TextSink,
    ALLOWED_SCOPES,
};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, PhysicalPosition, State, WebviewUrl,
    WebviewWindowBuilder,
};

struct Pending {
    sas: String,
    name: String,
    reply: std::sync::mpsc::Sender<bool>,
}

struct DesktopApprover {
    handle: AppHandle,
    pending: Mutex<Option<Pending>>,
}

#[derive(Clone, Serialize)]
struct PairingRequest {
    sas: String,
    name: String,
}

impl DesktopApprover {
    fn new(handle: AppHandle) -> Self {
        Self {
            handle,
            pending: Mutex::new(None),
        }
    }

    fn current(&self) -> Option<PairingRequest> {
        self.pending
            .lock()
            .unwrap()
            .as_ref()
            .map(|pending| PairingRequest {
                sas: pending.sas.clone(),
                name: pending.name.clone(),
            })
    }

    fn decide(&self, approved: bool) -> bool {
        match self.pending.lock().unwrap().take() {
            Some(pending) => pending.reply.send(approved).is_ok(),
            None => false,
        }
    }
}

impl PairingApprover for DesktopApprover {
    fn approve(&self, sas: &str, device_name: &str) -> bool {
        let (sender, receiver) = std::sync::mpsc::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if let Some(previous) = pending.take() {
                let _ = previous.reply.send(false);
            }
            *pending = Some(Pending {
                sas: sas.to_owned(),
                name: device_name.to_owned(),
                reply: sender,
            });
        }
        let _ = self.handle.emit(
            "pairing-request",
            PairingRequest {
                sas: sas.to_owned(),
                name: device_name.to_owned(),
            },
        );
        // The window may be hidden in the tray; the SAS prompt lives in the
        // shell UI, so surface it instead of timing the pairing out unseen.
        show_main_window(&self.handle);
        match receiver.recv_timeout(Duration::from_secs(120)) {
            Ok(approved) => approved,
            Err(RecvTimeoutError::Timeout) => {
                let _ = self.pending.lock().unwrap().take();
                false
            }
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }
}

struct DesktopState {
    app_state: Arc<AppState>,
    approver: Arc<DesktopApprover>,
    bind: String,
    downloads: PathBuf,
    audit: PathBuf,
    settings_path: PathBuf,
    /// The input HUD window, so the settings card can hide it or put it into
    /// the drag-to-position mode without recreating the window.
    input_hud: InputHud,
    /// The text sink, so the settings page can switch insertion mode
    /// without restarting the shell.
    text_sink: Arc<BackendTextSink>,
}

impl DesktopState {
    fn settings(&self) -> Settings {
        Settings::load(&self.settings_path)
    }

    /// Sanitize, persist, and push the new settings into the running server.
    fn store_settings(&self, mut settings: Settings) -> Result<Settings, String> {
        settings = settings.sanitized();
        settings
            .save(&self.settings_path)
            .map_err(|error| error.to_string())?;
        self.app_state.configure_settings(settings.clone());
        Ok(settings)
    }
}

#[tauri::command]
fn pairing_info(state: State<'_, DesktopState>) -> Value {
    let share = state
        .app_state
        .share()
        .map(|share| share.root().display().to_string())
        .unwrap_or_default();
    let info = state.app_state.rotate_pairing_token();
    // Build every URL from the current interfaces rather than the host cached
    // at startup, which goes stale when the default route changes (Wi-Fi to
    // wired, VPN toggled). Each address gets its own QR for the same one-time
    // token, so switching addresses does not burn the token.
    let port = state.bind.rsplit(':').next().unwrap_or("12000").to_owned();
    let token = info.token.clone();
    let addresses = pairing_addresses(&advertised_hosts(), &port, &token);
    let (url, qr_svg) = addresses
        .first()
        .map(|address| (address.url.clone(), address.qr_svg.clone()))
        .unwrap_or_else(|| {
            let url = info.web_url.clone();
            let qr_svg = render_pairing_qr(&url);
            (url, qr_svg)
        });
    json!({
        "uri": info.uri,
        "url": url,
        "addresses": addresses,
        "token": info.token,
        "fingerprint": info.fingerprint,
        "qr_svg": qr_svg,
        "bind": state.bind.clone(),
        "downloads": state.downloads.display().to_string(),
        "share": share,
        "audit": state.audit.display().to_string(),
        "input": state.app_state.input_name(),
        "input_detail": state.app_state.input_detail(),
        "input_warning": state.app_state.input_warning(),
    })
}

/// What the phone can find on the LAN right now. Shown in the pairing card so
/// a user whose phone cannot discover the PC knows which transport failed.
#[tauri::command]
fn discovery_info(
    state: State<'_, DesktopState>,
    presence: State<'_, palmpad_discovery::Presence>,
) -> Value {
    let info = presence.info();
    json!({
        "port": state.app_state.port,
        "name": state.app_state.server_name(),
        "fingerprint": state.app_state.identity.short_fingerprint(),
        "mdns": info.mdns,
        "beacon": info.beacon,
        "instance": info.instance,
        "beacon_port": info.beacon_port,
        "errors": info.errors,
    })
}

/// Live pointer/keyboard counters for the pairing card: a flat frame count
/// means the phone's touchpad events never arrive, a rising error count means
/// they arrive but `SendInput` refuses them.
#[tauri::command]
fn input_stats(state: State<'_, DesktopState>) -> Value {
    json!({
        "input": state.app_state.input_name(),
        "pointer_frames": state.app_state.pointer_frames(),
        "pointer_errors": state.app_state.pointer_errors(),
    })
}

#[tauri::command]
fn pending_pairing(state: State<'_, DesktopState>) -> Option<PairingRequest> {
    state.approver.current()
}

#[tauri::command]
fn pairing_decision(state: State<'_, DesktopState>, approved: bool) -> bool {
    state.approver.decide(approved)
}

/// Render one device for the management page. Delegates to the server helper so
/// the window and the loopback HTTP API show the same fields, including the live
/// `online` flag and who holds the control lease.
fn device_json(state: &DesktopState, device: &palmpad_server::Device) -> Value {
    palmpad_server::device_summary(&state.app_state, device)
}

/// Order devices for the management page: online first, then most recently
/// seen. Extracted so the ordering can be tested without a running window.
fn sort_devices_for_ui(devices: &mut [Value]) {
    devices.sort_by(|left, right| {
        let left_online = left["online"].as_bool().unwrap_or(false) as u8;
        let right_online = right["online"].as_bool().unwrap_or(false) as u8;
        right_online.cmp(&left_online).then_with(|| {
            let left_seen = left["last_seen"].as_u64().unwrap_or(0);
            let right_seen = right["last_seen"].as_u64().unwrap_or(0);
            right_seen.cmp(&left_seen)
        })
    });
}

#[tauri::command]
fn list_devices(state: State<'_, DesktopState>) -> Vec<Value> {
    let mut devices: Vec<Value> = state
        .app_state
        .devices
        .all()
        .iter()
        .map(|device| device_json(&state, device))
        .collect();
    sort_devices_for_ui(&mut devices);
    devices
}

#[tauri::command]
fn set_scopes(
    state: State<'_, DesktopState>,
    id: String,
    scopes: Vec<String>,
) -> Result<Value, String> {
    for scope in &scopes {
        if !ALLOWED_SCOPES.contains(&scope.as_str()) {
            return Err(format!("unknown scope: {scope}"));
        }
    }
    let device = state
        .app_state
        .set_scopes(&id, &scopes)
        .ok_or_else(|| "device not found".to_string())?;
    Ok(device_json(&state, &device))
}

#[tauri::command]
fn revoke_device(state: State<'_, DesktopState>, id: String) -> Result<(), String> {
    if state.app_state.revoke_device(&id) {
        Ok(())
    } else {
        Err("device not found".into())
    }
}

/// Where the audit log is, how big the segments are and how it rotates, for
/// the settings card.
#[tauri::command]
fn audit_state(state: State<'_, DesktopState>) -> Value {
    let policy = state.app_state.audit_policy();
    let segments: Vec<Value> = state
        .app_state
        .audit_segments()
        .iter()
        .map(|segment| {
            json!({
                "path": segment.display().to_string(),
                "bytes": std::fs::metadata(segment).map(|meta| meta.len()).unwrap_or(0),
            })
        })
        .collect();
    json!({
        "path": state.audit.display().to_string(),
        "enabled": state.app_state.audit_path().is_some(),
        "max_bytes": policy.and_then(|policy| policy.max_bytes),
        "keep": policy.map(|policy| policy.keep),
        "segments": segments,
    })
}

/// Write every segment into the data dir as `audit-export.jsonl`.
#[tauri::command]
fn export_audit(state: State<'_, DesktopState>) -> Result<Value, String> {
    let target = state.audit.with_file_name("audit-export.jsonl");
    let export = state
        .app_state
        .export_audit(&target)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "path": target.display().to_string(),
        "lines": export.lines,
        "bytes": export.bytes,
        "files": export.files,
    }))
}

/// Move the live log to `audit.1.jsonl` now.
#[tauri::command]
fn rotate_audit(state: State<'_, DesktopState>) -> Result<Value, String> {
    let rotated = state
        .app_state
        .rotate_audit()
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "rotated": rotated.map(|path| path.display().to_string()),
    }))
}

fn broadcast_config(state: &DesktopState, key: &str, value: Value) {
    state
        .app_state
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: key.to_owned(),
            value,
        }));
}

/// Everything the settings card can edit, plus the mode the text sink is in.
#[tauri::command]
fn ui_settings(state: State<'_, DesktopState>) -> Value {
    let settings = state.settings();
    json!({
        "insert_mode": settings.insert_mode.as_str(),
        "send_mode": settings.send_mode.as_str(),
        "hud": {
            "mode": settings.hud.mode,
            "opacity": settings.hud.opacity,
        },
        "input_hud": {
            "enabled": settings.input_hud.enabled,
            "position": settings.input_hud.position,
        },
        "history_limit": settings.history_limit,
        "pointer": {
            "sensitivity": settings.pointer.sensitivity,
            "acceleration": settings.pointer.acceleration,
            "inertia": settings.pointer.inertia,
            "gestures": settings.pointer.gestures,
        },
    })
}

/// Persist the insertion mode and switch the text sink immediately, so
/// the user does not have to restart the shell after changing it.
#[tauri::command]
fn set_insert_mode(state: State<'_, DesktopState>, mode: String) -> Result<Value, String> {
    let insert = match mode.as_str() {
        "paste" => InsertMode::Paste,
        "type" => InsertMode::Type,
        "direct" => InsertMode::Direct,
        other => return Err(format!("unknown insert mode: {other}")),
    };
    let mut settings = state.settings();
    settings.insert_mode = insert;
    let settings = state.store_settings(settings)?;
    state.text_sink.set_mode(match settings.insert_mode {
        InsertMode::Paste => TextMode::Paste,
        InsertMode::Type => TextMode::Type,
        InsertMode::Direct => TextMode::Direct,
    });
    Ok(json!({ "insert_mode": settings.insert_mode.as_str() }))
}

/// Change the default send mode for phones (auto-send or manual) and push it
/// to every connected phone.
#[tauri::command]
fn set_send_mode(state: State<'_, DesktopState>, mode: String) -> Result<Value, String> {
    let send = match mode.as_str() {
        "auto" => SendMode::Auto,
        "manual" => SendMode::Manual,
        other => return Err(format!("unknown send mode: {other}")),
    };
    let mut settings = state.settings();
    settings.send_mode = send;
    let settings = state.store_settings(settings)?;
    state
        .app_state
        .broadcast(palmpad_core::ControlMessage::Config(palmpad_core::Config {
            key: "auto_send".into(),
            value: json!(settings.send_mode == SendMode::Auto),
        }));
    Ok(json!({ "send_mode": settings.send_mode.as_str() }))
}

/// Persist the HUD look and push it to every live phone without a reconnect.
#[tauri::command]
fn set_hud(state: State<'_, DesktopState>, mode: String, opacity: f32) -> Result<Value, String> {
    let mut settings = state.settings();
    settings.hud.mode = match mode.as_str() {
        "off" => HudMode::Off,
        "watermark" => HudMode::Watermark,
        "strip" => HudMode::Strip,
        other => return Err(format!("unknown HUD mode: {other}")),
    };
    settings.hud.opacity = opacity;
    let settings = state.store_settings(settings)?;
    broadcast_config(
        &state,
        "hud",
        json!({
            "mode": settings.hud.mode,
            "opacity": settings.hud.opacity,
        }),
    );
    Ok(json!({
        "mode": settings.hud.mode,
        "opacity": settings.hud.opacity,
    }))
}

/// Recent sent-text history, newest first, for the desktop console.
#[tauri::command]
fn history_state(state: State<'_, DesktopState>, limit: Option<usize>) -> Value {
    let settings = state.settings();
    let store = state.app_state.history();
    let entries = store
        .as_ref()
        .map(|store| store.list(limit.unwrap_or(20).clamp(1, 200)))
        .unwrap_or_default();
    json!({
        "enabled": settings.history_limit > 0 && store.is_some(),
        "limit": settings.history_limit,
        "entries": entries,
    })
}

/// Change how many entries are kept; `0` turns history off and clears it.
#[tauri::command]
fn set_history_limit(state: State<'_, DesktopState>, limit: i64) -> Result<Value, String> {
    let mut settings = state.settings();
    settings.history_limit = limit;
    let settings = state.store_settings(settings)?;
    Ok(json!({ "limit": settings.history_limit }))
}

/// Wipe every stored entry. The phones see an empty list on their next request.
#[tauri::command]
fn clear_history(state: State<'_, DesktopState>) -> Value {
    if let Some(store) = state.app_state.history() {
        store.clear();
    }
    json!({ "cleared": true })
}

/// Show or hide the desktop input HUD. Text preview and commit keep working
/// when it is off; only the overlay disappears.
#[tauri::command]fn set_input_hud(app: AppHandle, enabled: bool) -> Result<Value, String> {
    set_input_hud_enabled(&app, enabled)
}

/// Persist and apply the desktop HUD switch. Shared by the settings page and
/// the tray menu so both controls stay in sync.
fn set_input_hud_enabled(app: &AppHandle, enabled: bool) -> Result<Value, String> {
    let state = app.state::<DesktopState>();
    let mut settings = state.settings();
    settings.input_hud.enabled = enabled;
    let settings = state.store_settings(settings)?;
    state.input_hud.set_enabled(settings.input_hud.enabled)?;
    if let Some(menu) = app.try_state::<tray::TrayMenu>() {
        let _ = menu.hud.set_checked(settings.input_hud.enabled);
    }
    let payload = input_hud_json(&settings);
    // An open settings page should reflect changes made from the tray.
    let _ = app.emit("input-hud-changed", payload.clone());
    Ok(payload)
}

/// Enter the drag-to-position mode: the HUD temporarily accepts pointer
/// events so the user can drag it, and shows a grab hint in the page.
#[tauri::command]
fn begin_input_hud_move(state: State<'_, DesktopState>) -> Result<Value, String> {
    state.input_hud.begin_move()?;
    Ok(json!({ "moving": true }))
}

/// Leave the drag mode, persist where the window ended up and restore the
/// click-through behaviour typing depends on.
#[tauri::command]
fn end_input_hud_move(state: State<'_, DesktopState>) -> Result<Value, String> {
    state.input_hud.end_move()?;
    let Some(window) = state.input_hud.window() else {
        return Err("输入 HUD 窗口不可用".into());
    };
    let mut settings = state.settings();
    let position = match window.outer_position() {
        Ok(pos) => {
            let candidate = HudPosition { x: pos.x, y: pos.y };
            // A HUD dragged off every monitor would be unreachable; fall back
            // to the default spot instead of persisting an invisible overlay.
            if hud_position_visible(&state.input_hud.app, &window, candidate) {
                Some(candidate)
            } else {
                None
            }
        }
        Err(error) => {
            tracing::warn!(%error, "cannot read input HUD position");
            settings.input_hud.position
        }
    };
    settings.input_hud.position = position;
    let settings = state.store_settings(settings)?;
    if settings.input_hud.position.is_none() {
        place_input_hud(&state.input_hud.app, &window, None);
    }
    Ok(input_hud_json(&settings))
}

/// Start the native window drag from the HUD page's `pointerdown`. App
/// commands are callable from any window, so the HUD needs no extra
/// capability entry for this.
#[tauri::command]
fn start_input_hud_drag(state: State<'_, DesktopState>) -> Result<(), String> {
    state.input_hud.start_drag()
}

/// Forget the custom position and go back to bottom-centre on the primary
/// monitor.
#[tauri::command]
fn reset_input_hud_position(state: State<'_, DesktopState>) -> Result<Value, String> {
    let mut settings = state.settings();
    settings.input_hud.position = None;
    let settings = state.store_settings(settings)?;
    if let Some(window) = state.input_hud.window() {
        place_input_hud(&state.input_hud.app, &window, None);
    }
    Ok(input_hud_json(&settings))
}

fn input_hud_json(settings: &Settings) -> Value {
    json!({
        "enabled": settings.input_hud.enabled,
        "position": settings.input_hud.position,
    })
}

/// Persist the touchpad feel and push it to every live phone.
#[tauri::command]
fn set_pointer(
    state: State<'_, DesktopState>,
    sensitivity: f32,
    acceleration: f32,
    inertia: f32,
    gestures: bool,
) -> Result<Value, String> {
    let mut settings = state.settings();
    settings.pointer.sensitivity = sensitivity;
    settings.pointer.acceleration = acceleration;
    settings.pointer.inertia = inertia;
    settings.pointer.gestures = gestures;
    let settings = state.store_settings(settings)?;
    let pointer = json!({
        "sensitivity": settings.pointer.sensitivity,
        "acceleration": settings.pointer.acceleration,
        "inertia": settings.pointer.inertia,
        "gestures": settings.pointer.gestures,
    });
    broadcast_config(&state, "pointer", pointer.clone());
    Ok(pointer)
}

/// Discovered apps plus the current selection, for the shortcut picker.
#[tauri::command]
fn list_apps(state: State<'_, DesktopState>) -> Value {
    // Rescan on every open/refresh so apps installed since startup appear
    // without restarting the shell.
    let settings = palmpad_server::Settings::load(&state.settings_path);
    let registry =
        palmpad_server::AppRegistry::new(palmpad_input::platform_app_control(), &settings.apps);
    let discovered = registry.discovered();
    let selected: Vec<String> = registry.list().into_iter().map(|app| app.id).collect();
    state.app_state.configure_apps(registry);
    json!({
        "selected": selected,
        "discovered": discovered
            .into_iter()
            .map(|app| json!({ "id": app.id, "name": app.name, "icon": app.icon }))
            .collect::<Vec<_>>(),
    })
}

/// Save the phone's app row and push the new list to live phones.
#[tauri::command]
fn set_app_shortcuts(state: State<'_, DesktopState>, ids: Vec<String>) -> Result<Value, String> {
    let mut settings = palmpad_server::Settings::load(&state.settings_path);
    settings.apps = ids;
    let settings = settings.sanitized();
    settings
        .save(&state.settings_path)
        .map_err(|error| error.to_string())?;
    state.app_state.configure_settings(settings.clone());
    let registry =
        palmpad_server::AppRegistry::new(palmpad_input::platform_app_control(), &settings.apps);
    state.app_state.configure_apps(registry);
    state
        .app_state
        .broadcast(palmpad_core::ControlMessage::AppList(
            palmpad_core::AppList {
                apps: state.app_state.app_list(),
            },
        ));
    Ok(json!({
        "selected": state.app_state.app_list().into_iter().map(|app| app.id).collect::<Vec<_>>(),
    }))
}

#[tauri::command]
fn open_browser(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("only http(s) URLs are allowed".into());
    }
    #[cfg(target_os = "linux")]
    let command = ("xdg-open", vec![url]);
    #[cfg(target_os = "macos")]
    let command = ("open", vec![url]);
    #[cfg(target_os = "windows")]
    let command = ("cmd", vec!["/C".to_string(), "start".to_string(), url]);

    std::process::Command::new(command.0)
        .args(command.1)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

const INPUT_HUD_LABEL: &str = "input-hud";
const INPUT_HUD_WIDTH: f64 = 760.0;
const INPUT_HUD_HEIGHT: f64 = 170.0;

/// A transparent, always-on-top, click-through window that mirrors the phone's
/// draft text while the user types. It is mapped once at startup and kept
/// mapped: on Wayland, mapping a window later (on the first preview) makes the
/// compositor give it keyboard focus, so the commit's Ctrl+V would paste into
/// the HUD instead of the user's text field.
///
/// Click-through is what keeps the overlay from swallowing clicks while the
/// user types elsewhere, so it cannot be dragged like a normal window. The
/// settings card instead offers an explicit move mode: the window accepts
/// pointer events until the user finishes, then click-through is restored.
#[derive(Clone)]
struct InputHud {
    app: AppHandle,
    enabled: Arc<AtomicBool>,
    moving: Arc<AtomicBool>,
}

fn map_input_hud(app: &AppHandle, window: &tauri::WebviewWindow) -> Result<(), String> {
    // Map the HUD now, while the shell still owns the focus, and never unmap it
    // again. `accept_focus(false)`/`focus_on_map(false)` are not honoured by
    // GNOME's Wayland compositor for a newly mapped toplevel.
    window
        .show()
        .map_err(|error| format!("cannot show input HUD: {error}"))?;
    // The GTK window only exists once it has been realized by `show()`, so the
    // click-through input region must be applied after that (applying it
    // earlier panics inside tao with `window().unwrap()` on None).
    window.set_ignore_cursor_events(true).map_err(|error| {
        // An invisible, click-blocking strip over the desktop is worse than
        // no HUD at all, so take it back down if click-through fails.
        let _ = window.hide();
        format!("cannot make input HUD click-through: {error}")
    })?;
    // Showing the HUD above asks for focus; hand it back to the shell window.
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.show();
        let _ = main.set_focus();
    }
    Ok(())
}

/// Bottom-centre on the primary monitor, 72 logical pixels above its bottom
/// edge — the position the HUD has always used before it became movable.
fn default_input_hud_position(app: &AppHandle) -> Option<LogicalPosition<f64>> {
    let monitor = app.primary_monitor().ok().flatten()?;
    let scale = monitor.scale_factor();
    let size = monitor.size().to_logical::<f64>(scale);
    let origin = monitor.position().to_logical::<f64>(scale);
    Some(LogicalPosition::new(
        origin.x + (size.width - INPUT_HUD_WIDTH) / 2.0,
        origin.y + size.height - INPUT_HUD_HEIGHT - 72.0,
    ))
}

/// A stored position is usable when the part of the window that actually
/// paints the card (its bottom centre) still lands on a connected monitor.
/// This catches unplugged monitors and resolution changes at startup.
fn hud_position_visible(app: &AppHandle, window: &tauri::WebviewWindow, pos: HudPosition) -> bool {
    // A window that has not been mapped yet can report a zero outer size, so
    // fall back to the configured size (physical pixels) in that case.
    let scale = window.scale_factor().unwrap_or(1.0);
    let size = window
        .outer_size()
        .ok()
        .filter(|size| size.width > 0 && size.height > 0)
        .map(|size| (size.width as i32, size.height as i32))
        .unwrap_or((
            (INPUT_HUD_WIDTH * scale) as i32,
            (INPUT_HUD_HEIGHT * scale) as i32,
        ));
    let anchor = (pos.x + size.0 / 2, pos.y + size.1 - 60);
    app.available_monitors()
        .map(|monitors| {
            monitors.iter().any(|monitor| {
                let origin = monitor.position();
                let size = monitor.size();
                anchor.0 >= origin.x
                    && anchor.0 < origin.x + size.width as i32
                    && anchor.1 >= origin.y
                    && anchor.1 < origin.y + size.height as i32
            })
        })
        .unwrap_or(false)
}

/// Apply the stored position when it is still on screen, else the default.
fn place_input_hud(app: &AppHandle, window: &tauri::WebviewWindow, stored: Option<HudPosition>) {
    if let Some(pos) = stored {
        if hud_position_visible(app, window, pos) {
            let _ = window.set_position(PhysicalPosition::new(pos.x, pos.y));
            return;
        }
        tracing::warn!(?pos, "input HUD position is off-screen; using the default");
    }
    if let Some(pos) = default_input_hud_position(app) {
        let _ = window.set_position(pos);
    }
}

fn create_input_hud(app: &AppHandle) -> Result<InputHud, String> {
    let settings = Settings::load(&data_dir().join("settings.json"));
    let stored_position = settings.input_hud.position;
    let enabled = Arc::new(AtomicBool::new(settings.input_hud.enabled));
    let moving = Arc::new(AtomicBool::new(false));
    if let Some(window) = app.get_webview_window(INPUT_HUD_LABEL) {
        place_input_hud(app, &window, stored_position);
        if enabled.load(Ordering::SeqCst) {
            map_input_hud(app, &window)?;
        }
        return Ok(InputHud {
            app: app.clone(),
            enabled,
            moving,
        });
    }
    // The HUD page may load again after a renderer crash; only the first
    // mapping is allowed to run, because mapping it later would steal focus.
    let mapped = Arc::new(AtomicBool::new(false));
    let mapped_on_load = mapped.clone();
    let enabled_on_load = enabled.clone();
    let builder =
        WebviewWindowBuilder::new(app, INPUT_HUD_LABEL, WebviewUrl::App("hud.html".into()))
            .title("PalmPad 输入 HUD")
            .inner_size(INPUT_HUD_WIDTH, INPUT_HUD_HEIGHT)
            .resizable(false)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focusable(false)
            .focused(false)
            .visible(false);
    // Under Wayland the compositor ignores the keep-above hint, so a maximized
    // shell window can cover the HUD. Attaching the HUD as a transient keeps it
    // above its parent; on X11 (the XWayland path selected in `run`) keep-above
    // is honoured as well. Windows has no `transient_for` builder method; the
    // native topmost flag set by `always_on_top` is enough there.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let builder = match app.get_webview_window("main") {
        Some(main) => builder
            .transient_for(&main)
            .map_err(|error| format!("cannot attach input HUD: {error}"))?,
        None => builder,
    };
    let window = builder
        .on_page_load(move |window, payload| {
            tracing::debug!(
                event = ?payload.event(),
                url = %payload.url(),
                "input HUD page loaded"
            );
            // Map the HUD only once the page has painted its transparent
            // background, so the first frame is never an opaque white box. Doing
            // this at page-load time (instead of on the first preview) means the
            // compositor's focus grab, if any, happens before the user targets a
            // text field, and the shell window gets the focus back immediately.
            // A HUD disabled in settings stays unmapped until it is enabled
            // again from the settings card.
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished)
                && enabled_on_load.load(Ordering::SeqCst)
                && !mapped_on_load.load(Ordering::SeqCst)
            {
                let handle = window.app_handle();
                match map_input_hud(handle, &window) {
                    Ok(()) => mapped_on_load.store(true, Ordering::SeqCst),
                    Err(error) => tracing::error!(%error, "cannot map input HUD"),
                }
            }
        })
        .build()
        .map_err(|error| format!("cannot create input HUD: {error}"))?;
    place_input_hud(app, &window, stored_position);
    Ok(InputHud {
        app: app.clone(),
        enabled,
        moving,
    })
}

impl InputHud {
    fn window(&self) -> Option<tauri::WebviewWindow> {
        self.app.get_webview_window(INPUT_HUD_LABEL)
    }

    fn set(&self, text: &str) {
        if !self.enabled.load(Ordering::SeqCst) {
            return;
        }
        let Some(window) = self.window() else {
            return;
        };
        // Only update the already-mapped webview. Calling `show()` here would
        // re-map the toplevel and hand it keyboard focus on Wayland; an empty
        // string is rendered as the transparent state by `__setHudText`.
        if let Ok(json) = serde_json::to_string(text) {
            let _ = window.eval(format!(
                "window.__setHudText && window.__setHudText({json});"
            ));
        }
    }

    /// Show or hide the overlay. Enabling maps the window the same way startup
    /// does, so the compositor's focus grab happens while the shell owns the
    /// focus and is handed straight back.
    fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        self.enabled.store(enabled, Ordering::SeqCst);
        self.moving.store(false, Ordering::SeqCst);
        let Some(window) = self.window() else {
            return Ok(());
        };
        let _ = window.eval("window.__setHudMoving && window.__setHudMoving(false);");
        if enabled {
            map_input_hud(&self.app, &window)?;
            // A draft from before the HUD was hidden should not reappear.
            let _ = window.eval("window.__setHudText && window.__setHudText('');");
            Ok(())
        } else {
            window
                .hide()
                .map_err(|error| format!("cannot hide input HUD: {error}"))
        }
    }

    /// Enter the drag-to-position mode. The window accepts pointer events (the
    /// page then starts a native drag on pointerdown) and shows a grab hint.
    fn begin_move(&self) -> Result<(), String> {
        if !self.enabled.load(Ordering::SeqCst) {
            return Err("输入 HUD 已关闭，请先开启".into());
        }
        let Some(window) = self.window() else {
            return Err("输入 HUD 窗口不可用".into());
        };
        if self.moving.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let _ = window.eval("window.__setHudMoving && window.__setHudMoving(true);");
        if let Err(error) = window.set_ignore_cursor_events(false) {
            // The page must not stay in its grab-hint state, or the card would
            // remain visible without being draggable.
            self.moving.store(false, Ordering::SeqCst);
            let _ = window.eval("window.__setHudMoving && window.__setHudMoving(false);");
            return Err(format!(
                "cannot accept pointer events for the input HUD: {error}"
            ));
        }
        Ok(())
    }

    /// Leave the drag mode and restore click-through. If that fails the HUD is
    /// hidden: an invisible strip that blocks desktop clicks is unacceptable.
    fn end_move(&self) -> Result<(), String> {
        if !self.moving.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let Some(window) = self.window() else {
            return Ok(());
        };
        let _ = window.eval("window.__setHudMoving && window.__setHudMoving(false);");
        if let Err(error) = window.set_ignore_cursor_events(true) {
            let _ = window.hide();
            return Err(format!(
                "cannot restore click-through for the input HUD: {error}"
            ));
        }
        Ok(())
    }

    fn start_drag(&self) -> Result<(), String> {
        let Some(window) = self.window() else {
            return Err("输入 HUD 窗口不可用".into());
        };
        window
            .start_dragging()
            .map_err(|error| format!("cannot drag input HUD: {error}"))
    }
}

struct HudTextSink {
    inner: Arc<dyn TextSink>,
    hud: InputHud,
    focus: ShellFocus,
}

/// Tracks whether one of the shell's own windows currently owns the keyboard
/// focus. Text is pasted into the focused window, so committing while the
/// PalmPad window (or its input HUD) is focused silently loses the text.
#[derive(Clone)]
struct ShellFocus {
    main: Arc<AtomicBool>,
    hud: Arc<AtomicBool>,
}

impl ShellFocus {
    fn new() -> Self {
        Self {
            main: Arc::new(AtomicBool::new(false)),
            hud: Arc::new(AtomicBool::new(false)),
        }
    }

    fn observe(&self, label: &str, focused: bool) {
        match label {
            "main" => self.main.store(focused, Ordering::SeqCst),
            INPUT_HUD_LABEL => self.hud.store(focused, Ordering::SeqCst),
            _ => {}
        }
    }

    fn blocked(&self) -> bool {
        self.main.load(Ordering::SeqCst) || self.hud.load(Ordering::SeqCst)
    }
}

impl TextSink for HudTextSink {
    fn preview(&self, device: &Device, id: &str, text: &str) {
        self.hud.set(text);
        self.inner.preview(device, id, text);
    }

    fn commit(&self, device: &Device, text: &str) -> TextOutcome {
        if self.focus.blocked() {
            // The phone keeps the draft on a failed result, so the user can
            // click the target field and send again.
            return TextOutcome::Failed(
                "电脑焦点在 PalmPad 窗口上，请先在电脑上点一下要输入的位置".into(),
            );
        }
        let outcome = self.inner.commit(device, text);
        if !matches!(outcome, TextOutcome::Failed(_)) {
            self.hud.set("");
        }
        outcome
    }

    fn insert_mode(&self) -> Option<TextMode> {
        self.inner.insert_mode()
    }
}

fn build_state(
    approver: Arc<dyn PairingApprover>,
    hud: InputHud,
    focus: ShellFocus,
    port: u16,
) -> Result<(Arc<AppState>, Arc<BackendTextSink>), String> {
    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir).map_err(|error| error.to_string())?;
    let devices: Arc<dyn DeviceStore> = match SqliteDeviceStore::open(data_dir.join("devices.db")) {
        Ok(store) => Arc::new(store),
        Err(error) => {
            tracing::warn!(%error, "device store unavailable; pairings will not persist");
            Arc::new(MemoryDeviceStore::new())
        }
    };
    let input: Arc<dyn InputBackend> = palmpad_input::platform_backend();
    tracing::info!(
        backend = input.name(),
        detail = ?input.detail(),
        "input backend"
    );
    let settings = palmpad_server::Settings::load_or_create(&data_dir.join("settings.json"));
    let backend_text = Arc::new(BackendTextSink::with_mode(
        input.clone(),
        match settings.insert_mode {
            palmpad_server::InsertMode::Paste => palmpad_input::TextMode::Paste,
            palmpad_server::InsertMode::Type => palmpad_input::TextMode::Type,
            palmpad_server::InsertMode::Direct => palmpad_input::TextMode::Direct,
        },
    ));
    let pipeline = palmpad_server::commands::load_from_dir(&data_dir);
    let runner = palmpad_server::CommandRunner::new(input.clone());
    let command_text: Arc<dyn TextSink> = Arc::new(palmpad_server::CommandTextSink::new(
        Arc::new(std::sync::Mutex::new(pipeline)),
        Arc::new(runner),
        backend_text.clone(),
    ));
    let text: Arc<dyn TextSink> = Arc::new(HudTextSink {
        inner: command_text,
        hud,
        focus,
    });
    let host = advertised_host();
    tracing::info!(%host, port, "advertised address");
    // The QR carries the PC public key and every paired phone stores it, so the
    // identity has to survive a restart. A missing file is the first run; a
    // malformed one is surfaced instead of silently re-keying every device.
    let identity_path = data_dir.join("identity.key");
    let identity = palmpad_server::Identity::load_or_create(&identity_path)
        .map_err(|error| format!("cannot use {}: {error}", identity_path.display()))?;
    let state = AppState::with_identity(host, port, identity, devices, input, text, approver);
    state.configure_settings(settings.clone());
    // Sent-text history. A failure to open the file turns the feature off
    // instead of blocking the server: text must still reach the PC.
    match palmpad_server::SqliteHistoryStore::open(
        data_dir.join("history.db"),
        settings.history_limit,
    ) {
        Ok(store) => state.configure_history(Arc::new(store)),
        Err(error) => tracing::warn!(%error, "history store unavailable; send history is off"),
    }
    state.configure_apps(palmpad_server::AppRegistry::new(
        palmpad_input::platform_app_control(),
        &settings.apps,
    ));
    let downloads = downloads_dir();
    state
        .configure_downloads(&downloads)
        .map_err(|error| error.to_string())?;
    state
        .configure_share(downloads.join("share"))
        .map_err(|error| error.to_string())?;
    let audit = data_dir.join("audit.jsonl");
    state
        .configure_audit(&audit)
        .map_err(|error| error.to_string())?;
    configure_audio(&state);
    Ok((state, backend_text))
}

/// Writes tracing events into one append-only log file. The lock is held only
/// for the duration of a single write, so the server threads do not serialize
/// on logging.
#[derive(Clone)]
struct SharedLog(Arc<Mutex<std::fs::File>>);

impl std::io::Write for SharedLog {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").write(buffer)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().expect("log lock").flush()
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SharedLog {
    type Writer = SharedLog;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// `%LOCALAPPDATA%\PalmPad\logs\palmpad.log` on Windows, or
/// `~/.local/share/palmpad/logs/palmpad.log` on Linux. The previous file is
/// moved aside once it passes 4 MiB so a long-running shell cannot fill the
/// disk.
fn open_log_file() -> Option<std::fs::File> {
    let directory = data_dir().join("logs");
    std::fs::create_dir_all(&directory).ok()?;
    let path = directory.join("palmpad.log");
    if let Ok(metadata) = std::fs::metadata(&path) {
        if metadata.len() > 4 * 1024 * 1024 {
            let rotated = directory.join("palmpad.log.1");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&path, &rotated);
        }
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// Keep the console output for a terminal launch, and mirror it to a file.
/// The release Windows build is a GUI subsystem executable, so the file is
/// the only place a user can see bind errors, HTTP requests and pairing
/// decisions.
fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "palmpad_server=info,palmpad_desktop_lib=info".into())
    };
    let stderr = tracing_subscriber::fmt::layer().with_writer(std::io::stderr);
    match open_log_file() {
        Some(file) => {
            let file_layer = tracing_subscriber::fmt::layer()
                .with_writer(SharedLog(Arc::new(Mutex::new(file))))
                .with_ansi(false);
            tracing_subscriber::registry()
                .with(filter())
                .with(stderr)
                .with(file_layer)
                .init();
        }
        None => {
            tracing_subscriber::registry()
                .with(filter())
                .with(stderr)
                .init();
        }
    }
}

/// Bring the shell window back from the tray (or from a minimised state).
fn show_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    // Show before unminimising: a window hidden while iconic may still be
    // iconic when mapped again, and focus has to come last.
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// `PALMPAD_TRAY=off` disables the tray and keeps the old close-to-exit
/// behaviour, for headless debugging and desktops without a tray.
fn tray_enabled() -> bool {
    !matches!(
        std::env::var("PALMPAD_TRAY").as_deref(),
        Ok("off") | Ok("0") | Ok("false")
    )
}

pub fn run() {
    if let Some(dir) = dump_assets_target() {
        dump_assets(&dir);
    }

    // GNOME/Wayland ignores `keep-above` for ordinary toplevels, so a maximized
    // shell window hides the input HUD. The shell itself does not need native
    // Wayland: text/pointer injection goes through uinput / XTEST, not through
    // its own window. Prefer XWayland when both backends exist so the HUD's
    // always-on-top hint is honoured; an explicit GDK_BACKEND wins.
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("DISPLAY").is_some()
        && std::env::var_os("GDK_BACKEND").is_none()
    {
        std::env::set_var("GDK_BACKEND", "x11");
    }

    init_logging();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data = %data_dir().display(),
        "palmpad desktop starting"
    );

    let focus = ShellFocus::new();
    let focus_for_setup = focus.clone();
    // Shared with the window-event handler: until the tray icon exists,
    // closing the window must keep exiting the process (otherwise a failed
    // tray would leave PalmPad running with no way back).
    let tray_ready = Arc::new(AtomicBool::new(false));
    let tray_ready_setup = tray_ready.clone();
    let tray_ready_events = tray_ready.clone();

    tauri::Builder::default()
        // Must be the first plugin: a second launch has to exit before any
        // server, HUD window or tray is created. The running instance gets the
        // callback and brings its window back, which is how the tray-hidden app
        // is reopened.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tracing::info!("another launch was redirected to the running instance");
            show_main_window(app);
        }))
        .setup(move |app| {
            let approver = Arc::new(DesktopApprover::new(app.handle().clone()));
            let hud = create_input_hud(app.handle())?;
            // Bind first: the pairing URI, the mDNS SRV record and the beacon
            // reply must all carry the port the OS actually gave us.
            // PALMPAD_PORT is strict; without it 12000–12099 fall forward.
            let requested = std::env::var("PALMPAD_PORT")
                .ok()
                .and_then(|value| value.parse().ok());
            let (listener, port) = tauri::async_runtime::block_on(async {
                palmpad_server::net::bind_with_fallback(
                    std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                    requested,
                )
                .await
            })
            .map_err(|error| format!("cannot bind a listening port: {error}"))?;
            let address = format!("0.0.0.0:{port}");
            // The HUD handle is shared: the text sink and the settings commands
            // must control the same window.
            let hud_for_state = hud.clone();
            let (state, text_sink) =
                build_state(approver.clone(), hud, focus_for_setup.clone(), port)?;

            let server_name = std::env::var("PALMPAD_NAME")
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(palmpad_discovery::txt::default_name);
            state.set_server_name(server_name.clone());
            let advert = palmpad_discovery::Advert::from_key(
                server_name,
                state.identity.short_fingerprint(),
                state.identity.public_key(),
                port,
                palmpad_core::PROTOCOL_VERSION,
            );
            let presence =
                palmpad_discovery::start(&advert, &palmpad_discovery::PresenceOptions::from_env());
            {
                let info = presence.info();
                tracing::info!(?info, "discovery");
            }
            app.manage(presence);

            let web_dir = web_dir(Some(app.handle()));
            tracing::info!(%address, web = ?web_dir, "http server listening");
            if web_dir.is_none() {
                tracing::warn!("no web assets found; the phone page will be unavailable");
            }
            let server_state = state.clone();
            tauri::async_runtime::spawn(async move {
                let app = app_with_assets(server_state, web_dir)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>();
                let listener = axum::serve::ListenerExt::tap_io(listener, |stream| {
                    if let Err(error) = stream.set_nodelay(true) {
                        tracing::warn!(%error, "cannot set TCP_NODELAY");
                    }
                });
                if let Err(error) = axum::serve(listener, app).await {
                    tracing::error!(%error, "server stopped");
                }
            });

            app.manage(DesktopState {
                app_state: state,
                approver,
                bind: address,
                downloads: downloads_dir(),
                audit: data_dir().join("audit.jsonl"),
                settings_path: data_dir().join("settings.json"),
                input_hud: hud_for_state,
                text_sink,
            });
            // The tray reads the persisted HUD switch, so it is created after
            // DesktopState is managed. A missing AppIndicator runtime only
            // disables the tray; startup continues and close keeps exiting.
            if tray_enabled() {
                if let Err(error) = tray::setup(app.handle(), tray_ready_setup.clone()) {
                    tracing::warn!(
                        %error,
                        "system tray unavailable; closing the window will exit"
                    );
                }
            }
            Ok(())
        })
        .on_window_event(move |window, event| {
            if let tauri::WindowEvent::Focused(focused) = event {
                focus.observe(window.label(), *focused);
            }
            if window.label() != "main" {
                return;
            }
            match event {
                // Hide to the tray instead of ending the process that keeps
                // the phone connected. Without a tray icon there would be no
                // way back, so fall back to the previous exit behaviour.
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    if tray_ready_events.load(Ordering::SeqCst) {
                        api.prevent_close();
                        let _ = window.hide();
                    } else {
                        window.app_handle().exit(0);
                    }
                }
                // Tauri has no minimised event; hide the window when the
                // compositor reports the minimised state after a resize.
                tauri::WindowEvent::Resized(_)
                    if tray_ready_events.load(Ordering::SeqCst)
                        && window.is_minimized().unwrap_or(false) =>
                {
                    let _ = window.hide();
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            pairing_info,
            discovery_info,
            input_stats,
            pending_pairing,
            pairing_decision,
            list_devices,
            set_scopes,
            revoke_device,
            audit_state,
            export_audit,
            rotate_audit,
            ui_settings,
            set_insert_mode,
            set_send_mode,
            set_hud,
            set_input_hud,
            history_state,
            set_history_limit,
            clear_history,
            begin_input_hud_move,
            end_input_hud_move,
            start_input_hud_drag,
            reset_input_hud_position,
            set_pointer,
            list_apps,
            set_app_shortcuts,
            open_browser
        ])
        .run(tauri::generate_context!())
        .expect("error while running PalmPad");
}

/// Configure the PC → phone audio lane. Audio is a normal part of the PWA, so
/// the shell configures the backend unconditionally; it only opens a device
/// when a paired phone asks. `PALMPAD_AUDIO=off` disables the lane.
fn configure_audio(state: &Arc<AppState>) {
    match std::env::var("PALMPAD_AUDIO").as_deref() {
        Ok("off") | Ok("0") => tracing::info!("audio lane disabled (PALMPAD_AUDIO=off)"),
        Ok("synthetic") => {
            tracing::info!("audio backend synthetic tone");
            state.configure_audio(std::sync::Arc::new(palmpad_media::SyntheticAudioFactory));
        }
        _ => {
            let factory = palmpad_media::platform_audio();
            tracing::info!(backend = factory.name(), "audio backend");
            state.configure_audio(factory);
        }
    }
}

/// `--dump-assets <dir>` is honoured before the window opens: it is only used
/// by the packaging checks (`scripts/verify-bundle.sh`), which need to prove
/// that an installer's binary really carries the device management page. The
/// assets are brotli-compressed inside the binary, so searching it for text
/// finds nothing even when the UI is there.
fn dump_assets_target() -> Option<PathBuf> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--dump-assets" {
            return args.next().map(PathBuf::from);
        }
        if let Some(value) = arg.strip_prefix("--dump-assets=") {
            return Some(PathBuf::from(value));
        }
    }
    None
}

/// Write every embedded window asset to `dir`, then exit. Kept out of `run()`'s
/// normal path so the checks cannot start a window by accident.
fn dump_assets(dir: &Path) -> ! {
    let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
    let assets = context.assets();
    let keys: Vec<String> = assets.iter().map(|(key, _)| key.into_owned()).collect();
    for key in &keys {
        let asset_key = tauri::utils::assets::AssetKey::from(key.as_str());
        let Some(bytes) = assets.get(&asset_key) else {
            eprintln!("cannot read embedded asset {key}");
            std::process::exit(1);
        };
        let path = dir.join(key.trim_start_matches('/'));
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                eprintln!("cannot create {}: {error}", parent.display());
                std::process::exit(1);
            }
        }
        if let Err(error) = std::fs::write(&path, &bytes) {
            eprintln!("cannot write {}: {error}", path.display());
            std::process::exit(1);
        }
        println!("{}", path.display());
    }
    std::process::exit(0);
}

fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DATA_DIR") {
        return dir.into();
    }
    // Windows has no XDG layout; keep settings and the device database under
    // the per-user local app data directory instead of next to the executable.
    #[cfg(target_os = "windows")]
    if let Some(dir) = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA")) {
        return PathBuf::from(dir).join("PalmPad");
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("palmpad");
    }
    let home = std::env::var_os("HOME").unwrap_or_else(|| ".".into());
    PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("palmpad")
}

fn downloads_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PALMPAD_DOWNLOAD_DIR") {
        return dir.into();
    }
    #[cfg(target_os = "windows")]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return PathBuf::from(profile).join("Downloads").join("PalmPad");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join("Downloads").join("PalmPad");
    }
    data_dir().join("incoming")
}

/// Find the built PWA.
///
/// Order: an explicit `PALMPAD_WEB_DIR`, the copy an installer unpacked into
/// the app's resource dir (`resources/web`, see `bundle.resources`), then a
/// dev checkout's `web/dist`. Without the resource lookup a packaged app would
/// start the server but serve no page to the phone.
fn web_dir(app: Option<&AppHandle>) -> Option<PathBuf> {
    let explicit = std::env::var_os("PALMPAD_WEB_DIR").map(PathBuf::from);
    let resources = app.and_then(|handle| handle.path().resource_dir().ok());
    resolve_web_dir(explicit, resources)
}

/// The lookup itself, split out so it can be tested without a Tauri app.
///
/// Tauri installs `bundle.resources` under `/usr/lib/<product>` on Linux
/// (`$APPDIR/usr/lib/<product>` for an AppImage), which is what
/// `resource_dir()` returns; the PWA lands in `<resource dir>/web`.
fn resolve_web_dir(explicit: Option<PathBuf>, resource_dir: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        if has_index(&dir) {
            return Some(dir);
        }
    }
    if let Some(dir) = resource_dir.map(|dir| dir.join("web")) {
        if has_index(&dir) {
            return Some(dir);
        }
    }
    for candidate in ["web/dist", "../../web/dist", "../../../web/dist"] {
        let dir = Path::new(candidate);
        if has_index(dir) {
            return Some(dir.to_path_buf());
        }
    }
    None
}

fn has_index(dir: &Path) -> bool {
    dir.join("index.html").is_file()
}

#[derive(Clone, Serialize)]
struct PairingAddress {
    host: String,
    port: String,
    url: String,
    qr_svg: String,
}

fn pairing_url(host: &str, port: &str, token: &str) -> String {
    format!("http://{host}:{port}/#token={token}")
}

fn render_pairing_qr(url: &str) -> String {
    qrcode::QrCode::new(url.as_bytes())
        .ok()
        .map(|code| {
            code.render::<qrcode::render::svg::Color>()
                .min_dimensions(220, 220)
                .quiet_zone(true)
                .build()
        })
        .unwrap_or_default()
}

fn pairing_addresses(hosts: &[String], port: &str, token: &str) -> Vec<PairingAddress> {
    hosts
        .iter()
        .map(|host| {
            let url = pairing_url(host, port, token);
            PairingAddress {
                host: host.clone(),
                port: port.to_owned(),
                qr_svg: render_pairing_qr(&url),
                url,
            }
        })
        .collect()
}

fn advertised_host() -> String {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0");
    if let Ok(socket) = socket {
        if socket.connect("192.168.255.255:9").is_ok() {
            if let Ok(address) = socket.local_addr() {
                if let std::net::IpAddr::V4(ip) = address.ip() {
                    return ip.to_string();
                }
            }
        }
    }
    "127.0.0.1".into()
}

/// Every non-loopback IPv4 address of this machine, with the address the OS
/// would route through first. `advertised_host` alone is wrong on a
/// multi-homed machine: a VM's NAT address or an unplugged adapter's APIPA
/// address hides the one the phone can actually reach.
fn advertised_hosts() -> Vec<String> {
    let primary = advertised_host();
    let mut others: Vec<String> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_loopback() => Some(ip.to_string()),
            _ => None,
        })
        .collect();
    others.sort();
    others.dedup();
    others.retain(|host| *host != primary);
    let mut hosts = vec![primary];
    hosts.extend(others);
    hosts
}

#[cfg(test)]
mod tests {
    use super::{pairing_addresses, resolve_web_dir, sort_devices_for_ui};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "palmpad-desktop-webdir-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn with_index(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("index.html"), b"<html></html>").unwrap();
    }

    #[test]
    fn an_explicit_web_dir_wins() {
        let root = temp_dir("explicit");
        let explicit = root.join("explicit");
        let resources = root.join("resources");
        with_index(&explicit);
        with_index(&resources.join("web"));
        assert_eq!(
            resolve_web_dir(Some(explicit.clone()), Some(resources)),
            Some(explicit)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_installed_resource_dir_is_found() {
        // An installed deb keeps `bundle.resources` under
        // /usr/lib/PalmPad, which is what resource_dir() returns.
        let root = temp_dir("installed");
        let resources = root.join("resources");
        with_index(&resources.join("web"));
        assert_eq!(
            resolve_web_dir(None, Some(resources.clone())),
            Some(resources.join("web"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_resource_dir_is_not_served() {
        // No index.html means the resource dir must not be returned; the dev
        // checkout fallback (or nothing) is used instead.
        let root = temp_dir("empty");
        let resources = root.join("resources");
        std::fs::create_dir_all(resources.join("web")).unwrap();
        assert_ne!(
            resolve_web_dir(None, Some(resources.clone())),
            Some(resources.join("web"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn device(id: &str, online: bool, last_seen: u64) -> serde_json::Value {
        json!({
            "id": id,
            "name": id,
            "scopes": ["text"],
            "revoked": false,
            "created_at": 1,
            "last_seen": last_seen,
            "online": online,
            "controlling": false,
        })
    }

    fn ids(devices: &[serde_json::Value]) -> Vec<&str> {
        devices.iter().map(|d| d["id"].as_str().unwrap()).collect()
    }

    #[test]
    fn online_devices_are_listed_before_offline_ones() {
        let mut devices = vec![
            device("offline-newest", false, 900),
            device("online-oldest", true, 10),
            device("offline-oldest", false, 5),
            device("online-newest", true, 500),
        ];
        sort_devices_for_ui(&mut devices);
        assert_eq!(
            ids(&devices),
            vec![
                "online-newest",
                "online-oldest",
                "offline-newest",
                "offline-oldest"
            ],
            "online first, each group newest first"
        );
    }

    #[test]
    fn offline_devices_are_ordered_by_last_seen() {
        let mut devices = vec![
            device("a", false, 100),
            device("b", false, 300),
            device("c", false, 200),
        ];
        sort_devices_for_ui(&mut devices);
        assert_eq!(ids(&devices), vec!["b", "c", "a"]);
    }

    #[test]
    fn sorting_is_stable_for_devices_with_the_same_timestamp() {
        let mut devices = vec![
            device("first", false, 42),
            device("second", false, 42),
            device("third", false, 42),
        ];
        sort_devices_for_ui(&mut devices);
        assert_eq!(ids(&devices), vec!["first", "second", "third"]);
    }

    #[test]
    fn sorting_does_not_alter_the_device_records() {
        let mut devices = vec![device("a", true, 1), device("b", false, 2)];
        let before = devices.clone();
        sort_devices_for_ui(&mut devices);
        assert_eq!(devices.len(), before.len());
        for record in &devices {
            assert_eq!(
                record["scopes"],
                json!(["text"]),
                "the sort must not rewrite fields"
            );
            assert!(record["id"].is_string());
        }
    }

    #[test]
    fn pairing_addresses_share_token_and_change_qr_per_host() {
        let hosts = vec!["192.168.1.10".to_owned(), "10.0.0.5".to_owned()];
        let addresses = pairing_addresses(&hosts, "12000", "one-time-token");
        assert_eq!(addresses.len(), 2);
        assert_eq!(addresses[0].host, "192.168.1.10");
        assert_eq!(addresses[0].port, "12000");
        assert_eq!(
            addresses[0].url,
            "http://192.168.1.10:12000/#token=one-time-token"
        );
        assert_eq!(
            addresses[1].url,
            "http://10.0.0.5:12000/#token=one-time-token"
        );
        assert!(
            addresses
                .iter()
                .all(|address| address.qr_svg.contains("<svg "))
        );
        assert_ne!(addresses[0].qr_svg, addresses[1].qr_svg);
    }

    /// The shell window UI is a set of static files compiled into the binary by
    /// `tauri::generate_context!`. They are brotli-compressed, so `grep` on the
    /// binary finds nothing even when they are there; this reads them through
    /// the same `Assets` API the webview uses and asserts the device management
    /// page and the audit controls are what got compiled in.
    #[test]
    fn the_embedded_shell_ui_is_the_device_management_page() {
        let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
        let assets = context.assets();
        let checks: [(&str, &[&str]); 3] = [
            (
                "/index.html",
                &[
                    "device-filter",
                    "confirm-yes",
                    "设备管理",
                    "export-audit",
                    "pair-address",
                ],
            ),
            (
                "/main.js",
                &[
                    "list_devices",
                    "set_scopes",
                    "revoke_device",
                    "export_audit",
                    "rotate_audit",
                    "renderPairingAddresses",
                ],
            ),
            (
                "/style.css",
                &["devices-card", "chip-online", ".modal[hidden]"],
            ),
        ];
        for (path, markers) in checks {
            let key = tauri::utils::assets::AssetKey::from(path);
            let bytes = assets
                .get(&key)
                .unwrap_or_else(|| panic!("{path} is not embedded in the shell"));
            let text = String::from_utf8_lossy(&bytes);
            for marker in markers {
                assert!(
                    text.contains(marker),
                    "{path} is embedded but does not contain {marker}"
                );
            }
        }
        let key = tauri::utils::assets::AssetKey::from("/index.html");
        let bytes = assets
            .get(&key)
            .expect("index.html is embedded in the shell");
        let index = String::from_utf8_lossy(&bytes);
        assert!(!index.contains("pair-urls"));
        assert!(!index.contains("copy-main-url"));
    }
}
