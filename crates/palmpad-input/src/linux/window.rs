//! X11 window discovery and raising for app-shortcut activation.
//!
//! `gtk-launch` starts an application but does not bring an already-running
//! instance's window to the front: GApplication raise is best effort and most
//! Electron/GTK apps ignore it. Before launching, the shortcut path asks the
//! window manager what is already on screen, matches the app's
//! `StartupWMClass`, desktop id or executable name, and activates that window.
//!
//! Only X11/XWayland windows can be enumerated this way. On a bare Wayland
//! session (`DISPLAY` unset) `available()` is false and callers keep the old
//! launch-only behaviour.

use std::time::Duration;

use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _,
    EventMask, MapState, StackMode, Window,
};

/// What one X11 toplevel advertises, in the fields activation can match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowInfo {
    /// Both WM_CLASS parts (instance and class), lower-cased on insert.
    pub classes: Vec<String>,
    /// `/proc/<pid>/comm` of `_NET_WM_PID` when readable.
    pub comm: Option<String>,
    /// Basename of `/proc/<pid>/exe` when readable.
    pub exe: Option<String>,
}

impl WindowInfo {
    fn values(&self) -> impl Iterator<Item = &str> {
        self.classes
            .iter()
            .map(String::as_str)
            .chain(self.comm.as_deref())
            .chain(self.exe.as_deref())
    }
}

/// Normalise a match key or window value: trim, drop the desktop/executable
/// suffix and compare case-insensitively (`Code` ↔ `code.desktop`).
pub fn normalize(value: &str) -> String {
    let value = value.trim();
    let value = value
        .strip_suffix(".desktop")
        .or_else(|| value.strip_suffix(".Desktop"))
        .unwrap_or(value);
    let value = value
        .strip_suffix(".exe")
        .or_else(|| value.strip_suffix(".EXE"))
        .unwrap_or(value);
    value.to_ascii_lowercase()
}

/// Whether a window's class/process identity matches any generated key.
pub fn window_matches(info: &WindowInfo, keys: &[String]) -> bool {
    let keys: Vec<String> = keys
        .iter()
        .map(|key| normalize(key))
        .filter(|key| !key.is_empty())
        .collect();
    !keys.is_empty() && info.values().any(|value| keys.contains(&normalize(value)))
}

/// `_NET_WM_STATE_HIDDEN` is how EWMH WMs mark a minimised window.
pub fn is_hidden(states: &[u32], hidden_atom: u32) -> bool {
    hidden_atom != 0 && states.contains(&hidden_atom)
}

/// Panels, trays, HUDs and other helper toplevels must never stand in for
/// the application's real window. PalmPad itself keeps a small always-on-top
/// HUD window with `SKIP_TASKBAR`; matching that instead of falling through to
/// the single-instance relaunch was what made a hidden console impossible to
/// wake.
pub fn is_auxiliary_state(states: &[u32], skip_taskbar: u32, skip_pager: u32) -> bool {
    (skip_taskbar != 0 && states.contains(&skip_taskbar))
        || (skip_pager != 0 && states.contains(&skip_pager))
}

/// Window types that describe helper surfaces rather than an app window.
pub fn is_auxiliary_type(types: &[u32], auxiliary: &[u32]) -> bool {
    types
        .iter()
        .any(|kind| *kind != 0 && auxiliary.contains(kind))
}

/// Whether an X display is available at all.
pub fn available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
}

/// Find the first usable toplevel window matching `keys`, if any.
///
/// Only managed windows that are currently viewable or minimised belong to a
/// real app window. A window hidden by the app itself (for example PalmPad's
/// console after close-to-background) is no longer in `_NET_CLIENT_LIST`, and
/// its still-viewable HUD sibling is skipped as auxiliary: the caller then
/// falls through to the desktop launcher instead of trying to activate a
/// helper surface.
pub fn find_window(keys: &[String]) -> Option<Window> {
    if !available() || keys.is_empty() {
        return None;
    }
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let atoms = Atoms::new(&conn);
    let mut minimized = None;
    // Client lists are oldest-to-newest / bottom-to-top; prefer the topmost
    // matching window when an app has more than one.
    for window in toplevels(&conn, root).into_iter().rev() {
        let info = window_info(&conn, window);
        if !window_matches(&info, keys) {
            continue;
        }
        let Some(candidate) = window_candidate(&conn, window, &atoms) else {
            continue;
        };
        match candidate {
            Candidate::Viewable => return Some(window),
            Candidate::Minimized => {
                if minimized.is_none() {
                    minimized = Some(window);
                }
            }
        }
    }
    minimized
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Candidate {
    Viewable,
    Minimized,
}

/// Eligibility does not depend on Focus/MapState details beyond: skip helper
/// windows, accept visible windows, and accept minimised windows that a
/// `_NET_ACTIVE_WINDOW` request can un-minimise.
fn candidate_for(viewable: bool, hidden: bool, auxiliary: bool) -> Option<Candidate> {
    if auxiliary {
        return None;
    }
    if viewable {
        Some(Candidate::Viewable)
    } else if hidden {
        Some(Candidate::Minimized)
    } else {
        None
    }
}

struct Atoms {
    net_wm_state: Option<u32>,
    hidden: u32,
    skip_taskbar: u32,
    skip_pager: u32,
    net_wm_window_type: Option<u32>,
    auxiliary_types: Vec<u32>,
    active: u32,
}

impl Atoms {
    fn new(conn: &x11rb::rust_connection::RustConnection) -> Self {
        let auxiliary_types = [
            &b"_NET_WM_WINDOW_TYPE_DOCK"[..],
            &b"_NET_WM_WINDOW_TYPE_DESKTOP"[..],
            &b"_NET_WM_WINDOW_TYPE_TOOLBAR"[..],
            &b"_NET_WM_WINDOW_TYPE_MENU"[..],
            &b"_NET_WM_WINDOW_TYPE_UTILITY"[..],
            &b"_NET_WM_WINDOW_TYPE_SPLASH"[..],
            &b"_NET_WM_WINDOW_TYPE_DROPDOWN_MENU"[..],
            &b"_NET_WM_WINDOW_TYPE_POPUP_MENU"[..],
            &b"_NET_WM_WINDOW_TYPE_TOOLTIP"[..],
            &b"_NET_WM_WINDOW_TYPE_NOTIFICATION"[..],
            &b"_NET_WM_WINDOW_TYPE_DND"[..],
            &b"_NET_WM_WINDOW_TYPE_COMBO"[..],
        ]
        .into_iter()
        .filter_map(|name| atom(conn, name))
        .collect();
        Self {
            net_wm_state: atom(conn, b"_NET_WM_STATE"),
            hidden: atom(conn, b"_NET_WM_STATE_HIDDEN").unwrap_or(0),
            skip_taskbar: atom(conn, b"_NET_WM_STATE_SKIP_TASKBAR").unwrap_or(0),
            skip_pager: atom(conn, b"_NET_WM_STATE_SKIP_PAGER").unwrap_or(0),
            net_wm_window_type: atom(conn, b"_NET_WM_WINDOW_TYPE"),
            auxiliary_types,
            active: atom(conn, b"_NET_ACTIVE_WINDOW").unwrap_or(0),
        }
    }
}

fn property_atoms(
    conn: &x11rb::rust_connection::RustConnection,
    window: Window,
    property: Option<u32>,
) -> Vec<u32> {
    let Some(property) = property else {
        return Vec::new();
    };
    let Ok(reply) = conn.get_property(false, window, property, AtomEnum::ATOM, 0, 64) else {
        return Vec::new();
    };
    let Ok(reply) = reply.reply() else {
        return Vec::new();
    };
    reply
        .value32()
        .map(|values| values.collect())
        .unwrap_or_default()
}

fn window_candidate(
    conn: &x11rb::rust_connection::RustConnection,
    window: Window,
    atoms: &Atoms,
) -> Option<Candidate> {
    let attributes = conn.get_window_attributes(window).ok()?.reply().ok()?;
    let states = property_atoms(conn, window, atoms.net_wm_state);
    let types = property_atoms(conn, window, atoms.net_wm_window_type);
    let auxiliary = is_auxiliary_state(&states, atoms.skip_taskbar, atoms.skip_pager)
        || is_auxiliary_type(&types, &atoms.auxiliary_types);
    candidate_for(
        attributes.map_state == MapState::VIEWABLE,
        is_hidden(&states, atoms.hidden),
        auxiliary,
    )
}

fn atom(conn: &x11rb::rust_connection::RustConnection, name: &[u8]) -> Option<u32> {
    Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

/// EWMH client list, with the stacking list as fallback and the raw root
/// children as a last resort (some minimal WMs publish neither property).
///
/// An existing-but-empty client list is authoritative: falling through to the
/// raw window tree there would expose withdrawn windows the window manager no
/// longer manages (including hidden helper windows).
fn toplevels(conn: &x11rb::rust_connection::RustConnection, root: Window) -> Vec<Window> {
    for name in [&b"_NET_CLIENT_LIST"[..], &b"_NET_CLIENT_LIST_STACKING"[..]] {
        let Some(atom) = atom(conn, name) else {
            continue;
        };
        let Ok(reply) = conn.get_property(false, root, atom, AtomEnum::WINDOW, 0, 4096) else {
            continue;
        };
        let Ok(reply) = reply.reply() else {
            continue;
        };
        let Some(windows) = reply.value32() else {
            continue;
        };
        return windows.filter(|id| *id != 0).collect();
    }
    let Ok(reply) = conn.query_tree(root) else {
        return Vec::new();
    };
    let Ok(reply) = reply.reply() else {
        return Vec::new();
    };
    reply.children
}

fn window_info(conn: &x11rb::rust_connection::RustConnection, window: Window) -> WindowInfo {
    let classes = window_classes(conn, window);
    let (comm, exe) = window_pid(conn, window)
        .map(process_names)
        .unwrap_or_default();
    WindowInfo { classes, comm, exe }
}

fn window_classes(conn: &x11rb::rust_connection::RustConnection, window: Window) -> Vec<String> {
    let Some(atom) = atom(conn, b"WM_CLASS") else {
        return Vec::new();
    };
    let Ok(reply) = conn.get_property(false, window, atom, AtomEnum::STRING, 0, 128) else {
        return Vec::new();
    };
    let Ok(reply) = reply.reply() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&reply.value)
        .split('\0')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

fn window_pid(conn: &x11rb::rust_connection::RustConnection, window: Window) -> Option<u32> {
    let atom = atom(conn, b"_NET_WM_PID")?;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let pid = reply.value32()?.next().filter(|pid| *pid != 0);
    pid
}

fn process_names(pid: u32) -> (Option<String>, Option<String>) {
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
        })
        .filter(|name| !name.is_empty());
    (comm, exe)
}

fn map_state(conn: &x11rb::rust_connection::RustConnection, window: Window) -> Option<MapState> {
    conn.get_window_attributes(window)
        .ok()?
        .reply()
        .ok()
        .map(|reply| reply.map_state)
}

/// Un-minimise (when needed), activate and raise an existing window.
///
/// Returns an error when the window cannot actually be brought back on
/// screen, so the caller can fall back to launching the desktop entry (which
/// lets a single-instance app restore a window it hid itself).
pub fn raise_window(window: Window) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|error| format!("X11: {error}"))?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|screen| screen.root)
        .ok_or_else(|| "X11: no screen".to_string())?;
    let atoms = Atoms::new(&conn);
    let Some(state) = map_state(&conn, window) else {
        return Err("X11: window no longer exists".to_string());
    };
    let hidden_state = property_atoms(&conn, window, atoms.net_wm_state);
    let minimized = is_hidden(&hidden_state, atoms.hidden);

    if state != MapState::VIEWABLE && !minimized {
        return Err("X11: window is not mapped".to_string());
    }

    if minimized {
        if let Some(net_wm_state) = atoms.net_wm_state {
            // _NET_WM_STATE client message: action 0 = remove, source 2 = pager
            // (pagers are allowed to change state without focus-stealing
            // prevention kicking in).
            let data = ClientMessageData::from([0u32, atoms.hidden, 0, 2, 0]);
            send_client_message(&conn, root, window, net_wm_state, data)?;
        }
    }

    // _NET_ACTIVE_WINDOW: source indication 2 (pager), timestamp 0, no
    // requestor window. A pager source bypasses strict focus-stealing checks
    // in GNOME/KDE, which is what an explicit user tap on the phone is.
    let data = ClientMessageData::from([2u32, 0, 0, 0, 0]);
    send_client_message(&conn, root, window, atoms.active, data)?;

    if state == MapState::VIEWABLE {
        // Raise after activating: some WMs activate without restacking.
        conn.configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )
        .map_err(|error| format!("X11 stack: {error}"))?
        .check()
        .map_err(|error| format!("X11 stack: {error}"))?;
        conn.flush()
            .map_err(|error| format!("X11 flush: {error}"))?;
        return Ok(());
    }

    // A minimised window is mapped asynchronously by the WM; only report
    // success once it is actually back on screen. Activate again after it
    // maps because some WMs drop an activation request that raced the
    // un-minimise.
    for _ in 0..6 {
        std::thread::sleep(Duration::from_millis(50));
        if map_state(&conn, window) == Some(MapState::VIEWABLE) {
            send_client_message(&conn, root, window, atoms.active, data)?;
            conn.configure_window(
                window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            )
            .map_err(|error| format!("X11 stack: {error}"))?
            .check()
            .map_err(|error| format!("X11 stack: {error}"))?;
            conn.flush()
                .map_err(|error| format!("X11 flush: {error}"))?;
            return Ok(());
        }
    }
    Err("X11: window did not become viewable".to_string())
}

fn send_client_message(
    conn: &x11rb::rust_connection::RustConnection,
    root: Window,
    window: Window,
    message_type: u32,
    data: ClientMessageData,
) -> Result<(), String> {
    if message_type == 0 {
        return Ok(());
    }
    let event = ClientMessageEvent::new(32, window, message_type, data);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
        event,
    )
    .map_err(|error| format!("X11 event: {error}"))?
    .check()
    .map_err(|error| format!("X11 event: {error}"))?;
    conn.flush()
        .map_err(|error| format!("X11 flush: {error}"))?;
    Ok(())
}

/// Poll briefly for a newly launched window and raise it. Applications like
/// WeChat map their window a second or two after `gtk-launch` returns.
pub fn raise_after_launch(keys: Vec<String>) {
    if !available() || keys.is_empty() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("palmpad-app-raise".into())
        .spawn(move || {
            let mut last_error = None;
            for attempt in 0..30u32 {
                std::thread::sleep(Duration::from_millis(100));
                if let Some(window) = find_window(&keys) {
                    match raise_window(window) {
                        Ok(()) => return,
                        Err(error) => last_error = Some(error),
                    }
                }
                // Give up sooner when the process never created an X11 window
                // (native Wayland or a launcher that only focuses itself).
                if attempt == 29 {
                    if let Some(ref error) = last_error {
                        tracing::debug!(%error, "cannot raise the launched app window");
                    } else {
                        tracing::debug!("no X11 window appeared for the launched app");
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(classes: &[&str], comm: Option<&str>, exe: Option<&str>) -> WindowInfo {
        WindowInfo {
            classes: classes.iter().map(|class| class.to_string()).collect(),
            comm: comm.map(str::to_owned),
            exe: exe.map(str::to_owned),
        }
    }

    #[test]
    fn matching_ignores_case_and_launcher_suffixes() {
        let window = info(&["code", "Code"], Some("code"), Some("code"));
        assert!(window_matches(
            &window,
            &["Code.desktop".to_string(), "code".to_string()]
        ));
        assert!(window_matches(&window, &["CODE".to_string()]));
        assert!(!window_matches(&window, &["wechat".to_string()]));
        assert!(!window_matches(&window, &[]));
    }

    #[test]
    fn startup_wm_class_matches_the_window_class() {
        let window = info(&["org.gnome.Nautilus", "org.gnome.Nautilus"], None, None);
        assert!(window_matches(&window, &["org.gnome.Nautilus".to_string()]));
    }

    #[test]
    fn the_process_image_matches_when_wm_class_is_missing() {
        let window = info(&[], Some("wechat"), Some("wechat"));
        assert!(window_matches(&window, &["wechat".to_string()]));
        let window = info(&[], None, Some("zcode"));
        assert!(window_matches(&window, &["ZCode".to_string()]));
    }

    #[test]
    fn hidden_state_detection_requires_the_atom() {
        assert!(is_hidden(&[7, 42], 42));
        assert!(!is_hidden(&[7], 42));
        assert!(!is_hidden(&[42], 0), "unresolved atom must not match");
    }

    #[test]
    fn normalisation_strips_desktop_and_exe_suffixes() {
        assert_eq!(normalize(" Code.desktop "), "code");
        assert_eq!(normalize("WeChat.EXE"), "wechat");
        assert_eq!(normalize("org.gnome.Nautilus"), "org.gnome.nautilus");
    }

    #[test]
    fn skip_taskbar_and_skip_pager_windows_are_auxiliary() {
        assert!(is_auxiliary_state(&[7, 42], 42, 43));
        assert!(is_auxiliary_state(&[7, 43], 42, 43));
        assert!(!is_auxiliary_state(&[7], 42, 43));
        // Missing atoms never match.
        assert!(!is_auxiliary_state(&[7], 0, 0));
        assert!(is_auxiliary_type(&[9, 17], &[17, 18]));
        assert!(!is_auxiliary_type(&[9], &[17, 18]));
        assert!(!is_auxiliary_type(&[0], &[0]));
    }

    #[test]
    fn helper_windows_are_never_activation_candidates() {
        // A viewable helper (PalmPad's HUD/tray) must be ignored even though it
        // matches the app's WM_CLASS.
        assert_eq!(candidate_for(true, false, true), None);
        // A hidden/withdrawn window is not a candidate; fall through to the
        // launcher so single-instance apps can restore their real window.
        assert_eq!(candidate_for(false, false, false), None);
        assert_eq!(candidate_for(true, false, false), Some(Candidate::Viewable));
        assert_eq!(
            candidate_for(false, true, false),
            Some(Candidate::Minimized)
        );
        assert_eq!(candidate_for(true, true, false), Some(Candidate::Viewable));
    }
}
