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
    EventMask, StackMode, Window,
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

/// Whether an X display is available at all.
pub fn available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
}

/// Find the first toplevel window matching `keys`, if any.
pub fn find_window(keys: &[String]) -> Option<Window> {
    if !available() || keys.is_empty() {
        return None;
    }
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    for window in toplevels(&conn, root) {
        let info = window_info(&conn, window);
        if window_matches(&info, keys) {
            return Some(window);
        }
    }
    None
}

fn atom(conn: &x11rb::rust_connection::RustConnection, name: &[u8]) -> Option<u32> {
    Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

/// EWMH client list, with the stacking list as fallback and the raw root
/// children as a last resort (some minimal WMs publish neither property).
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
        let windows: Vec<Window> = reply
            .value32()
            .map(|values| values.filter(|id| *id != 0).collect())
            .unwrap_or_default();
        if !windows.is_empty() {
            return windows;
        }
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

/// Un-minimise (when needed), activate and raise an existing window.
pub fn raise_window(window: Window) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|error| format!("X11: {error}"))?;
    let root = conn
        .setup()
        .roots
        .get(screen)
        .map(|screen| screen.root)
        .ok_or_else(|| "X11: no screen".to_string())?;
    let net_wm_state = atom(&conn, b"_NET_WM_STATE");
    let hidden = atom(&conn, b"_NET_WM_STATE_HIDDEN").unwrap_or(0);
    let active = atom(&conn, b"_NET_ACTIVE_WINDOW").unwrap_or(0);

    if let Some(net_wm_state) = net_wm_state {
        if hidden != 0 && window_is_hidden(&conn, window, net_wm_state, hidden) {
            // _NET_WM_STATE client message: action 0 = remove, source 2 = pager
            // (pagers are allowed to change state without focus-stealing
            // prevention kicking in).
            let data = ClientMessageData::from([0u32, hidden, 0, 2, 0]);
            send_client_message(&conn, root, window, net_wm_state, data)?;
        }
    }

    // _NET_ACTIVE_WINDOW: source indication 2 (pager), timestamp 0, no
    // requestor window. A pager source bypasses strict focus-stealing checks
    // in GNOME/KDE, which is what an explicit user tap on the phone is.
    let data = ClientMessageData::from([2u32, 0, 0, 0, 0]);
    send_client_message(&conn, root, window, active, data)?;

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
    Ok(())
}

fn window_is_hidden(
    conn: &x11rb::rust_connection::RustConnection,
    window: Window,
    state_atom: u32,
    hidden_atom: u32,
) -> bool {
    let Ok(reply) = conn.get_property(false, window, state_atom, AtomEnum::ATOM, 0, 32) else {
        return false;
    };
    let Ok(reply) = reply.reply() else {
        return false;
    };
    let states: Vec<u32> = reply
        .value32()
        .map(|values| values.collect())
        .unwrap_or_default();
    is_hidden(&states, hidden_atom)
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
            for attempt in 0..30u32 {
                std::thread::sleep(Duration::from_millis(100));
                if let Some(window) = find_window(&keys) {
                    if let Err(error) = raise_window(window) {
                        tracing::debug!(%error, "cannot raise the launched app window");
                    }
                    return;
                }
                // Give up sooner when the process never created an X11 window
                // (native Wayland or a launcher that only focuses itself).
                if attempt == 29 {
                    tracing::debug!("no X11 window appeared for the launched app");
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
}
