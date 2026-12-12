//! Virtual input device through `/dev/uinput`.
//!
//! This is the only path that reaches native Wayland windows. It needs write
//! access to `/dev/uinput` (typically `input` group or a udev `uaccess` rule);
//! when unavailable the backend reports the error instead of failing silently.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use evdev::uinput::VirtualDevice;
use evdev::{
    AttributeSet, BusType, InputEvent, InputId, KeyCode, KeyEvent, RelativeAxisCode,
    RelativeAxisEvent,
};

use super::keys::{key_spec, modifier_spec, MODIFIER_BITS};
use crate::{InputError, InputResult};

const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;

fn supported_keys() -> AttributeSet<KeyCode> {
    let mut keys = AttributeSet::<KeyCode>::new();

    // Digits, letters, and the named keys the protocol can send.
    for name in super::keys::KEY_NAMES {
        if let Some(spec) = key_spec(name) {
            keys.insert(KeyCode::new(spec.evdev));
        }
    }

    // Modifiers and mouse buttons.
    for code in [29, 42, 56, 125, BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
        keys.insert(KeyCode::new(code));
    }
    keys
}

/// US-layout keycode for an ASCII character. Non-ASCII needs a keymap, which
/// uinput does not provide.
fn ascii_key(ch: char) -> Option<(u16, bool)> {
    let lower = ch.to_ascii_lowercase();
    if lower.is_ascii_alphabetic() {
        let spec = key_spec(&lower.to_string())?;
        return Some((spec.evdev, ch.is_ascii_uppercase()));
    }
    let shifted = match ch {
        '1' => (2, false),
        '2' => (3, false),
        '3' => (4, false),
        '4' => (5, false),
        '5' => (6, false),
        '6' => (7, false),
        '7' => (8, false),
        '8' => (9, false),
        '9' => (10, false),
        '0' => (11, false),
        ' ' => (57, false),
        '\n' | '\r' => (28, false),
        '\t' => (15, false),
        '-' => (12, false),
        '_' => (12, true),
        '=' => (13, false),
        '+' => (13, true),
        '[' => (26, false),
        '{' => (26, true),
        ']' => (27, false),
        '}' => (27, true),
        '\\' => (43, false),
        '|' => (43, true),
        ';' => (39, false),
        ':' => (39, true),
        '\'' => (40, false),
        '"' => (40, true),
        '`' => (41, false),
        '~' => (41, true),
        ',' => (51, false),
        '<' => (51, true),
        '.' => (52, false),
        '>' => (52, true),
        '/' => (53, false),
        '?' => (53, true),
        '!' => (2, true),
        '@' => (3, true),
        '#' => (4, true),
        '$' => (5, true),
        '%' => (6, true),
        '^' => (7, true),
        '&' => (8, true),
        '*' => (9, true),
        '(' => (10, true),
        ')' => (11, true),
        _ => return None,
    };
    Some(shifted)
}

fn supported_axes() -> AttributeSet<RelativeAxisCode> {
    let mut axes = AttributeSet::<RelativeAxisCode>::new();
    for code in [
        RelativeAxisCode::REL_X,
        RelativeAxisCode::REL_Y,
        RelativeAxisCode::REL_WHEEL,
        RelativeAxisCode::REL_HWHEEL,
    ] {
        axes.insert(code);
    }
    axes
}

struct UinputInjector {
    device: VirtualDevice,
}

impl UinputInjector {
    fn open() -> std::io::Result<Self> {
        let device = VirtualDevice::builder()?
            .name("PalmPad virtual input")
            // BUS_USB (evdev's default) makes the compositor treat this like a
            // newly plugged physical keyboard, which can disturb the user's
            // layout/IME group. Mark it as virtual instead.
            .input_id(InputId::new(BusType::BUS_VIRTUAL, 0x5048, 0x4d49, 1))
            .with_keys(&supported_keys())?
            .with_relative_axes(&supported_axes())?
            .build()?;
        Ok(Self { device })
    }

    fn emit(&mut self, events: Vec<InputEvent>) -> InputResult<()> {
        if events.is_empty() {
            return Ok(());
        }
        self.device
            .emit(&events)
            .map_err(|e| InputError::Injection(format!("uinput: {e}")))
    }

    fn type_text(&mut self, text: &str) -> InputResult<()> {
        for ch in text.chars() {
            let (code, shift) = ascii_key(ch).ok_or_else(|| {
                InputError::Injection(format!(
                    "uinput cannot type non-ASCII character {ch:?} without a keymap"
                ))
            })?;
            self.press_code(code, shift)?;
        }
        Ok(())
    }

    fn press_code(&mut self, code: u16, shift: bool) -> InputResult<()> {
        let mut events = Vec::with_capacity(4);
        if shift {
            events.push(KeyEvent::new(KeyCode::new(42), 1).into());
        }
        events.push(KeyEvent::new(KeyCode::new(code), 1).into());
        events.push(KeyEvent::new(KeyCode::new(code), 0).into());
        if shift {
            events.push(KeyEvent::new(KeyCode::new(42), 0).into());
        }
        self.emit(events)
    }

    fn key(&mut self, name: &str, mods: u8) -> InputResult<()> {
        let spec = key_spec(name)
            .ok_or_else(|| InputError::Injection(format!("unsupported key: {name}")))?;
        let keycode = KeyCode::new(spec.evdev);

        let mut modifiers = Vec::new();
        for bit in MODIFIER_BITS {
            if mods & bit == 0 {
                continue;
            }
            if let Some((_, code)) = modifier_spec(bit) {
                modifiers.push(KeyCode::new(code));
            }
        }

        // One SYN_REPORT for the whole chord: a disconnect between two emits
        // must not leave Ctrl/Alt/Shift held on the shared seat, which would
        // break the PC's own IME until the modifier is released by hand.
        let mut events = Vec::with_capacity(modifiers.len() * 2 + 2);
        events.extend(
            modifiers
                .iter()
                .map(|code| InputEvent::from(KeyEvent::new(*code, 1))),
        );
        events.push(KeyEvent::new(keycode, 1).into());
        events.push(KeyEvent::new(keycode, 0).into());
        events.extend(
            modifiers
                .iter()
                .rev()
                .map(|code| InputEvent::from(KeyEvent::new(*code, 0))),
        );
        self.emit(events)
    }

    /// Release every key and button this device knows about. Called when a
    /// phone disconnects so a lost key-up cannot stick a modifier.
    fn release_all(&mut self) -> InputResult<()> {
        let keys = supported_keys();
        let events: Vec<InputEvent> = keys
            .iter()
            .map(|code| InputEvent::from(KeyEvent::new(code, 0)))
            .collect();
        self.emit(events)
    }

    fn button(&mut self, button: u8, down: bool) -> InputResult<()> {
        let code = match button {
            0 => BTN_LEFT,
            1 => BTN_RIGHT,
            2 => BTN_MIDDLE,
            other => BTN_LEFT + u16::from(other),
        };
        let value = i32::from(down);
        self.emit(vec![KeyEvent::new(KeyCode::new(code), value).into()])
    }

    fn move_relative(&mut self, dx: i16, dy: i16) -> InputResult<()> {
        let mut events = Vec::with_capacity(2);
        if dx != 0 {
            events.push(InputEvent::from(RelativeAxisEvent::new(
                RelativeAxisCode::REL_X,
                i32::from(dx),
            )));
        }
        if dy != 0 {
            events.push(InputEvent::from(RelativeAxisEvent::new(
                RelativeAxisCode::REL_Y,
                i32::from(dy),
            )));
        }
        self.emit(events)
    }

    fn scroll(&mut self, delta: i16) -> InputResult<()> {
        self.wheel(RelativeAxisCode::REL_WHEEL, delta)
    }

    fn scroll_horizontal(&mut self, delta: i16) -> InputResult<()> {
        self.wheel(RelativeAxisCode::REL_HWHEEL, delta)
    }
}

impl UinputInjector {
    fn wheel(&mut self, axis: RelativeAxisCode, delta: i16) -> InputResult<()> {
        if delta == 0 {
            return Ok(());
        }
        let steps = i32::from(delta.signum()) * i32::from(delta.unsigned_abs().min(10));
        self.emit(vec![RelativeAxisEvent::new(axis, steps).into()])
    }
}

impl Drop for UinputInjector {
    fn drop(&mut self) {
        // Best effort: the compositor must not inherit a modifier held down by
        // a process that is exiting.
        let _ = self.release_all();
    }
}

/// Close the virtual device after this long without input. Keeping a virtual
/// keyboard registered makes the compositor treat it as a hot-plugged
/// keyboard, which can disturb the user's layout/IME group; the phone is idle
/// most of the time, so the device should not linger.
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// The compositor enumerates a freshly created virtual keyboard asynchronously;
/// events emitted in the same instant are dropped (the first tap/keystroke
/// after startup or after the idle timeout would otherwise disappear).
const REGISTER_SETTLE: Duration = Duration::from_millis(250);

struct InjectorState {
    device: Option<UinputInjector>,
    last_used: Instant,
}

pub struct UinputBackend {
    /// Created on the first real input (not at app startup).
    state: Arc<Mutex<InjectorState>>,
}

impl UinputBackend {
    pub fn new() -> Result<Self, String> {
        if !uinput_available() {
            return Err("/dev/uinput is not writable (see docs/linux-input.md)".into());
        }
        let state = Arc::new(Mutex::new(InjectorState {
            device: None,
            last_used: Instant::now(),
        }));
        let weak: Weak<Mutex<InjectorState>> = Arc::downgrade(&state);
        std::thread::Builder::new()
            .name("palmpad-uinput-idle".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(IDLE_CHECK);
                    let Some(state) = weak.upgrade() else { break };
                    let Ok(mut guard) = state.lock() else { break };
                    if guard.device.is_some() && guard.last_used.elapsed() >= IDLE_TIMEOUT {
                        // Dropping the injector emits key-ups and closes the
                        // uinput node.
                        guard.device.take();
                    }
                }
            })
            .ok();
        Ok(Self { state })
    }

    fn with<T>(&self, f: impl FnOnce(&mut UinputInjector) -> InputResult<T>) -> InputResult<T> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| InputError::Injection("uinput backend poisoned".into()))?;
        if guard.device.is_none() {
            guard.device = Some(UinputInjector::open().map_err(|error| {
                InputError::Injection(format!("cannot create virtual device: {error}"))
            })?);
            // Keep the lock while waiting so no other input races ahead of the
            // registration and gets dropped too.
            std::thread::sleep(REGISTER_SETTLE);
        }
        guard.last_used = Instant::now();
        f(guard.device.as_mut().expect("injector was just created"))
    }

    pub fn key(&self, name: &str, mods: u8) -> InputResult<()> {
        self.with(|injector| injector.key(name, mods))
    }

    pub fn release_all(&self) -> InputResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| InputError::Injection("uinput backend poisoned".into()))?;
        guard.last_used = Instant::now();
        match guard.device.as_mut() {
            Some(injector) => injector.release_all(),
            None => Ok(()),
        }
    }

    pub fn type_text(&self, text: &str) -> InputResult<()> {
        self.with(|injector| injector.type_text(text))
    }

    /// uinput can only emit characters present in its fixed ASCII keymap.
    pub fn can_type(&self, text: &str) -> bool {
        text.chars().all(|ch| ascii_key(ch).is_some())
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
}

fn uinput_available() -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok()
}

#[cfg(test)]
pub(crate) static UINPUT_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_key_set_covers_protocol_names() {
        let keys = supported_keys();
        for name in [
            "a",
            "z",
            "0",
            "9",
            "enter",
            "esc",
            "tab",
            "space",
            "backspace",
            "delete",
            "up",
            "down",
            "left",
            "right",
            "home",
            "end",
            "pageup",
            "pagedown",
            "insert",
            "f1",
            "f12",
        ] {
            let code = key_spec(name).unwrap().evdev;
            assert!(
                keys.contains(KeyCode::new(code)),
                "{name} ({code}) missing from the virtual device"
            );
        }
        assert!(keys.contains(KeyCode::new(BTN_LEFT)));
    }

    fn palmpad_devices() -> usize {
        std::fs::read_to_string("/proc/bus/input/devices")
            .map(|text| {
                text.lines()
                    .filter(|line| line.contains("Name=\"PalmPad virtual input\""))
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn the_virtual_device_is_lazy_and_closed_on_drop() {
        if !uinput_available() {
            return;
        }
        let _serial = UINPUT_TEST_LOCK.lock().unwrap();
        let before = palmpad_devices();
        let backend = UinputBackend::new().unwrap();
        assert_eq!(
            palmpad_devices(),
            before,
            "constructing the backend must not register a keyboard"
        );
        backend.with(|_| Ok(())).unwrap();
        assert_eq!(
            palmpad_devices(),
            before + 1,
            "first input should create the virtual device"
        );
        drop(backend);
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(palmpad_devices(), before, "drop must close the device");
    }

    #[test]
    #[ignore = "waits for the real 20 s idle timeout"]
    fn an_idle_virtual_device_is_closed() {
        if !uinput_available() {
            return;
        }
        let _serial = UINPUT_TEST_LOCK.lock().unwrap();
        let before = palmpad_devices();
        let backend = UinputBackend::new().unwrap();
        backend.with(|_| Ok(())).unwrap();
        assert_eq!(palmpad_devices(), before + 1);
        for _ in 0..14 {
            std::thread::sleep(std::time::Duration::from_secs(2));
            if palmpad_devices() == before {
                break;
            }
        }
        assert_eq!(
            palmpad_devices(),
            before,
            "the idle watchdog must close the virtual keyboard"
        );
        drop(backend);
    }
}
