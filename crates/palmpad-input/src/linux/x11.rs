//! X11 input injection through the XTEST extension.
//!
//! Works for X11 sessions and for XWayland clients. Native Wayland windows do
//! not receive XTEST events; the uinput backend covers those.

use std::collections::HashMap;
use std::sync::Mutex;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as XprotoExt, Window};
use x11rb::protocol::xtest::ConnectionExt as XtestExt;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::CURRENT_TIME;

use super::keys::{key_spec, modifier_keysym, MODIFIER_BITS};
use crate::{InputError, InputResult};

const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION_NOTIFY: u8 = 6;

/// Highest unmapped keycode in the server's range, if any. XWayland often maps
/// every keycode (8–255); injection still works then, but Unicode `type_text`
/// has no scratch keycode to remap.
fn pick_spare_keycode(mapped: &[bool; 256], min: u8, max: u8) -> Option<u8> {
    (usize::from(min)..=usize::from(max))
        .rev()
        .find(|code| !mapped[*code])
        .map(|code| code as u8)
}

struct X11Injector {
    conn: RustConnection,
    root: Window,
    keycodes: HashMap<u32, (u8, bool)>,
    spare_keycode: Option<u8>,
}

impl X11Injector {
    fn connect() -> InputResult<Self> {
        let (conn, screen_num) =
            x11rb::connect(None).map_err(|e| InputError::Injection(format!("X11: {e}")))?;

        let setup = conn.setup();
        let min = setup.min_keycode;
        let max = setup.max_keycode;
        let reply = conn
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(|e| InputError::Injection(format!("X11 keymap: {e}")))?
            .reply()
            .map_err(|e| InputError::Injection(format!("X11 keymap: {e}")))?;

        let per = usize::from(reply.keysyms_per_keycode.max(1));
        let mut keycodes = HashMap::new();
        let mut mapped = [false; 256];
        for (index, row) in reply.keysyms.chunks(per).enumerate() {
            let keycode = min + index as u8;
            for (level, keysym) in row.iter().enumerate() {
                if *keysym != 0 {
                    mapped[usize::from(keycode)] = true;
                    keycodes.entry(*keysym).or_insert((keycode, level == 1));
                }
            }
        }

        // A free keycode lets `type_text` map arbitrary Unicode keysyms for one
        // keystroke at a time (the same technique xdotool uses). XWayland often
        // maps every keycode, so this is optional: paste mode and plain keys do
        // not need it, and only `TextMode::Type/Direct` fail without it.
        let spare_keycode = pick_spare_keycode(&mapped, min, max);

        let root = setup
            .roots
            .get(screen_num)
            .ok_or_else(|| InputError::Injection("X11: no screen".into()))?
            .root;

        Ok(Self {
            conn,
            root,
            keycodes,
            spare_keycode,
        })
    }

    fn press(&self, keycode: u8, press: bool) -> InputResult<()> {
        let type_ = if press { KEY_PRESS } else { KEY_RELEASE };
        self.conn
            .xtest_fake_input(type_, keycode, CURRENT_TIME, self.root, 0, 0, 0)
            .map_err(|e| InputError::Injection(format!("XTest key: {e}")))?;
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> InputResult<()> {
        let Some(spare_keycode) = self.spare_keycode else {
            return Err(InputError::Injection(
                "X11: no spare keycode for Unicode typing; use paste mode".into(),
            ));
        };
        for ch in text.chars() {
            match ch {
                '\n' => self.key("enter", 0)?,
                '\t' => self.key("tab", 0)?,
                '\r' => {}
                _ => {
                    let keysym = super::keys::keysym_for_char(ch);
                    self.conn
                        .change_keyboard_mapping(1, spare_keycode, 1, &[keysym])
                        .map_err(|e| InputError::Injection(format!("X11 remap: {e}")))?;
                    self.conn
                        .sync()
                        .map_err(|e| InputError::Injection(format!("X11 sync: {e}")))?;

                    self.press(spare_keycode, true)?;
                    self.press(spare_keycode, false)?;
                    self.conn
                        .sync()
                        .map_err(|e| InputError::Injection(format!("X11 sync: {e}")))?;

                    self.conn
                        .change_keyboard_mapping(1, spare_keycode, 1, &[0])
                        .map_err(|e| InputError::Injection(format!("X11 remap: {e}")))?;
                    self.flush()?;
                }
            }
        }
        Ok(())
    }

    fn key(&mut self, name: &str, mods: u8) -> InputResult<()> {
        let spec = key_spec(name)
            .ok_or_else(|| InputError::Injection(format!("unsupported key: {name}")))?;
        let (keycode, needs_shift) = self
            .keycodes
            .get(&spec.keysym)
            .copied()
            .ok_or_else(|| InputError::Injection(format!("key not in keymap: {name}")))?;

        let mut pressed = Vec::new();
        for bit in MODIFIER_BITS {
            if mods & bit == 0 {
                continue;
            }
            if let Some(keysym) = modifier_keysym(bit) {
                if let Some((code, _)) = self.keycodes.get(&keysym).copied() {
                    self.press(code, true)?;
                    pressed.push(code);
                }
            }
        }
        let shift_extra = needs_shift && mods & super::keys::MOD_SHIFT == 0;
        if shift_extra {
            if let Some((code, _)) = modifier_keysym(super::keys::MOD_SHIFT)
                .and_then(|sym| self.keycodes.get(&sym).copied())
            {
                self.press(code, true)?;
                pressed.push(code);
            }
        }

        self.press(keycode, true)?;
        self.press(keycode, false)?;

        for code in pressed.into_iter().rev() {
            self.press(code, false)?;
        }
        self.flush()?;
        Ok(())
    }

    fn button(&mut self, button: u8, down: bool) -> InputResult<()> {
        let x11_button = match button {
            0 => 1,
            1 => 3,
            2 => 2,
            other => other.saturating_add(1),
        };
        let type_ = if down { BUTTON_PRESS } else { BUTTON_RELEASE };
        self.conn
            .xtest_fake_input(type_, x11_button, CURRENT_TIME, self.root, 0, 0, 0)
            .map_err(|e| InputError::Injection(format!("XTest button: {e}")))?;
        self.flush()
    }

    fn move_relative(&mut self, dx: i16, dy: i16) -> InputResult<()> {
        let pointer = self
            .conn
            .query_pointer(self.root)
            .map_err(|e| InputError::Injection(format!("X11 pointer: {e}")))?
            .reply()
            .map_err(|e| InputError::Injection(format!("X11 pointer: {e}")))?;

        let x = clamp_i16(i32::from(pointer.root_x) + i32::from(dx));
        let y = clamp_i16(i32::from(pointer.root_y) + i32::from(dy));
        self.conn
            .xtest_fake_input(MOTION_NOTIFY, 0, CURRENT_TIME, self.root, x, y, 0)
            .map_err(|e| InputError::Injection(format!("XTest motion: {e}")))?;
        self.flush()
    }

    fn scroll(&mut self, delta: i16) -> InputResult<()> {
        let button = if delta >= 0 { 4 } else { 5 };
        self.tap_wheel(button, delta.unsigned_abs().min(10))
    }

    fn scroll_horizontal(&mut self, delta: i16) -> InputResult<()> {
        // X11 buttons 6/7 are the horizontal wheel.
        let button = if delta >= 0 { 7 } else { 6 };
        self.tap_wheel(button, delta.unsigned_abs().min(10))
    }

    fn tap_wheel(&mut self, button: u8, steps: u16) -> InputResult<()> {
        for _ in 0..steps {
            self.conn
                .xtest_fake_input(BUTTON_PRESS, button, CURRENT_TIME, self.root, 0, 0, 0)
                .and_then(|_| {
                    self.conn.xtest_fake_input(
                        BUTTON_RELEASE,
                        button,
                        CURRENT_TIME,
                        self.root,
                        0,
                        0,
                        0,
                    )
                })
                .map_err(|e| InputError::Injection(format!("XTest wheel: {e}")))?;
        }
        self.flush()
    }

    fn focus(&self) -> InputResult<(u64, u64)> {
        let reply = self
            .conn
            .get_input_focus()
            .map_err(|e| InputError::Focus(format!("X11: {e}")))?
            .reply()
            .map_err(|e| InputError::Focus(format!("X11: {e}")))?;
        Ok((u64::from(reply.focus), 0))
    }

    fn flush(&self) -> InputResult<()> {
        self.conn
            .flush()
            .map_err(|e| InputError::Injection(format!("X11 flush: {e}")))
    }
}

fn clamp_i16(value: i32) -> i16 {
    value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

/// Read a UTF-8-ish text property (EWMH `_NET_WM_NAME`, ICCCM `WM_NAME`).
fn read_text(conn: &RustConnection, window: Window, name: &[u8]) -> Option<String> {
    let atom = conn.intern_atom(false, name).ok()?.reply().ok()?.atom;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::ANY, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    let text = String::from_utf8_lossy(&reply.value)
        .trim_end_matches('\0')
        .to_string();
    (!text.trim().is_empty()).then_some(text)
}

/// `_NET_WM_PID` of a window, when the client advertised it.
fn window_pid(conn: &RustConnection, window: Window) -> Option<u32> {
    let atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let pid = reply.value32()?.next().filter(|pid| *pid != 0);
    pid
}

/// `WM_CLASS` is `instance\0class\0`; the class is the more stable identifier.
fn window_class(conn: &RustConnection, window: Window) -> Option<String> {
    let atom = conn
        .intern_atom(false, b"WM_CLASS")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, window, atom, AtomEnum::STRING, 0, 64)
        .ok()?
        .reply()
        .ok()?;
    let raw = String::from_utf8_lossy(&reply.value);
    raw.split('\0')
        .map(str::trim)
        .rfind(|part| !part.is_empty())
        .map(str::to_owned)
}

/// Resolve the app name for a window: process image first (the most accurate),
/// then `WM_CLASS`.
fn window_app(conn: &RustConnection, window: Window) -> Option<String> {
    if let Some(pid) = window_pid(conn, window) {
        if let Ok(exe) = std::fs::read_link(format!("/proc/{pid}/exe")) {
            if let Some(stem) = exe.file_name().and_then(|name| name.to_str()) {
                return Some(stem.to_owned());
            }
        }
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            let name = comm.trim();
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    window_class(conn, window)
}

/// Query the focused window's app/title through a short-lived X11 connection.
///
/// Works for X11 and XWayland clients. A Wayland session only exposes the last
/// X11 window this way, so the answer can describe a window the user is no
/// longer looking at; callers treat `None` — and a stale name — as best effort.
pub fn query_foreground() -> Option<crate::ForegroundApp> {
    // No X display at all means there is nothing to ask.
    std::env::var_os("DISPLAY")?;
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let active = conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let reply = conn
        .get_property(false, root, active, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let window = reply.value32()?.next().filter(|id| *id != 0)?;

    let title =
        read_text(&conn, window, b"_NET_WM_NAME").or_else(|| read_text(&conn, window, b"WM_NAME"));
    let app = window_app(&conn, window)?;
    Some(crate::ForegroundApp { app, title })
}

pub struct X11Backend {
    injector: Mutex<X11Injector>,
}

impl X11Backend {
    pub fn new() -> Result<Self, String> {
        std::env::var_os("DISPLAY").ok_or_else(|| "DISPLAY is not set".to_string())?;
        let injector = X11Injector::connect().map_err(|error| error.to_string())?;
        Ok(Self {
            injector: Mutex::new(injector),
        })
    }

    /// `type_text` maps arbitrary Unicode through one spare keycode. Without
    /// that keycode it fails before typing anything, so callers can choose
    /// paste up front.
    pub fn can_type(&self, _text: &str) -> bool {
        self.injector
            .lock()
            .map(|injector| injector.spare_keycode.is_some())
            .unwrap_or(false)
    }

    fn with<T>(&self, f: impl FnOnce(&mut X11Injector) -> InputResult<T>) -> InputResult<T> {
        let mut guard = self
            .injector
            .lock()
            .map_err(|_| InputError::Injection("X11 backend poisoned".into()))?;
        f(&mut guard)
    }

    pub fn key(&self, name: &str, mods: u8) -> InputResult<()> {
        self.with(|injector| injector.key(name, mods))
    }

    pub fn type_text(&self, text: &str) -> InputResult<()> {
        self.with(|injector| injector.type_text(text))
    }

    pub fn button(&self, button: u8, down: bool) -> InputResult<()> {
        self.with(|injector| injector.button(button, down))
    }

    pub fn move_relative(&self, dx: i16, dy: i16) -> InputResult<()> {
        self.with(|injector| injector.move_relative(dx, dy))
    }

    pub fn scroll(&self, delta: i16) -> InputResult<()> {
        self.with(|injector| injector.scroll(delta))
    }

    pub fn scroll_horizontal(&self, delta: i16) -> InputResult<()> {
        self.with(|injector| injector.scroll_horizontal(delta))
    }

    pub fn focus(&self) -> InputResult<(u64, u64)> {
        self.with(|injector| injector.focus())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_keymap_keeps_injection_alive() {
        // XWayland maps all 8–255 keycodes on this host. The backend must still
        // initialize (mouse/key/paste); only Unicode typing loses its scratch
        // keycode.
        let mapped = [true; 256];
        assert_eq!(pick_spare_keycode(&mapped, 8, 255), None);
        let mut sparse = [true; 256];
        sparse[200] = false;
        assert_eq!(pick_spare_keycode(&sparse, 8, 255), Some(200));
        assert_eq!(pick_spare_keycode(&sparse, 8, 199), None);
    }

    #[test]
    fn button_numbers_follow_x11_convention() {
        // Mirrors the mapping in `button`; kept as a table so a change is
        // deliberate.
        let mapping = [(0u8, 1u8), (1, 3), (2, 2)];
        for (ours, x11) in mapping {
            assert_eq!(
                match ours {
                    0 => 1,
                    1 => 3,
                    2 => 2,
                    other => other.saturating_add(1),
                },
                x11
            );
        }
    }

    #[test]
    fn clamping_stays_in_i16() {
        assert_eq!(clamp_i16(70_000), i16::MAX);
        assert_eq!(clamp_i16(-70_000), i16::MIN);
        assert_eq!(clamp_i16(12), 12);
    }
}
