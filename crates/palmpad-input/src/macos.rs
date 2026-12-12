//! macOS input backend: Quartz `CGEvent` for keys/pointer and `arboard` for
//! the pasteboard.
//!
//! Text insertion uses `Paste` (clipboard + Cmd+V) or `Type`/`Direct`
//! (`CGEventKeyboardSetUnicodeString`, chunked into short events). Posting
//! events requires the Accessibility permission; the OS prompts on first use.
//!
//! This module is type-checked with a `aarch64-apple-darwin` target from any
//! host, but runtime verification needs macOS.

use std::thread::sleep;
use std::time::Duration;

use arboard::Clipboard;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;

use crate::{FocusFingerprint, ForegroundApp, InputBackend, InputError, TextMode};

const MOD_CTRL: u8 = 1;
const MOD_ALT: u8 = 2;
const MOD_SHIFT: u8 = 4;
const MOD_META: u8 = 8;

/// `CGEventKeyboardSetUnicodeString` is unreliable for long strings, so text
/// is split into small events.
const UNICODE_CHUNK_CHARS: usize = 16;

pub struct MacosBackend;

impl Default for MacosBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MacosBackend {
    pub fn new() -> Self {
        Self
    }

    fn source() -> Result<CGEventSource, InputError> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .or_else(|_| CGEventSource::new(CGEventSourceStateID::CombinedSessionState))
            .map_err(|_| InputError::Injection("cannot create a CGEventSource".into()))
    }

    fn paste(&self, text: &str) -> Result<(), InputError> {
        let previous = self.clipboard_get_text().unwrap_or_default();
        self.clipboard_set_text(text)?;
        sleep(Duration::from_millis(40));
        self.press("v", MOD_META)?;
        sleep(Duration::from_millis(120));
        let _ = self.clipboard_set_text(&previous);
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), InputError> {
        let source = Self::source()?;
        let mut chunk = String::new();
        let flush = |chunk: &mut String| -> Result<(), InputError> {
            if chunk.is_empty() {
                return Ok(());
            }
            let event = CGEvent::new_keyboard_event(source.clone(), 0, true)
                .map_err(|_| InputError::Injection("cannot create a keyboard event".into()))?;
            event.set_string(chunk);
            event.post(CGEventTapLocation::HID);
            chunk.clear();
            Ok(())
        };
        for ch in text.chars() {
            if ch == '\n' || ch == '\r' {
                flush(&mut chunk)?;
                self.press("return", 0)?;
            } else if ch == '\t' {
                flush(&mut chunk)?;
                self.press("tab", 0)?;
            } else {
                chunk.push(ch);
                if chunk.chars().count() >= UNICODE_CHUNK_CHARS {
                    flush(&mut chunk)?;
                }
            }
        }
        flush(&mut chunk)
    }

    fn press(&self, name: &str, modifiers: u8) -> Result<(), InputError> {
        let keycode = keycode_for_name(name)
            .ok_or_else(|| InputError::Injection(format!("unknown key: {name}")))?;
        let mut flags = CGEventFlags::CGEventFlagNull;
        if modifiers & MOD_CTRL != 0 {
            flags |= CGEventFlags::CGEventFlagControl;
        }
        if modifiers & MOD_ALT != 0 {
            flags |= CGEventFlags::CGEventFlagAlternate;
        }
        if modifiers & MOD_SHIFT != 0 {
            flags |= CGEventFlags::CGEventFlagShift;
        }
        if modifiers & MOD_META != 0 {
            flags |= CGEventFlags::CGEventFlagCommand;
        }
        let source = Self::source()?;
        let down = CGEvent::new_keyboard_event(source.clone(), keycode, true)
            .map_err(|_| InputError::Injection("cannot create a key-down event".into()))?;
        down.set_flags(flags);
        down.post(CGEventTapLocation::HID);
        let up = CGEvent::new_keyboard_event(source, keycode, false)
            .map_err(|_| InputError::Injection("cannot create a key-up event".into()))?;
        up.set_flags(flags);
        up.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn position(source: &CGEventSource) -> Result<CGPoint, InputError> {
        let event = CGEvent::new(source.clone())
            .map_err(|_| InputError::Injection("cannot read the pointer location".into()))?;
        Ok(event.location())
    }
}

impl MacosBackend {
    fn scroll_axes(&self, horizontal: i16, vertical: i16) -> Result<(), InputError> {
        if horizontal == 0 && vertical == 0 {
            return Ok(());
        }
        let source = Self::source()?;
        let event = CGEvent::new_scroll_event(
            source,
            ScrollEventUnit::LINE,
            2,
            i32::from(vertical),
            i32::from(horizontal),
            0,
        )
        .map_err(|_| InputError::Injection("cannot create a scroll event".into()))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }
}

impl InputBackend for MacosBackend {
    fn name(&self) -> &'static str {
        "macos-cgevent"
    }

    fn inject_text(&self, text: &str, mode: TextMode) -> Result<(), InputError> {
        match mode {
            TextMode::Paste => self.paste(text),
            TextMode::Type | TextMode::Direct => self.type_text(text),
        }
    }

    fn inject_key(&self, key: &str, modifiers: u8) -> Result<(), InputError> {
        self.press(key, modifiers)
    }

    fn mouse_move(&self, dx: i16, dy: i16) -> Result<(), InputError> {
        let source = Self::source()?;
        let current = Self::position(&source)?;
        let point = CGPoint::new(current.x + f64::from(dx), current.y + f64::from(dy));
        let event =
            CGEvent::new_mouse_event(source, CGEventType::MouseMoved, point, CGMouseButton::Left)
                .map_err(|_| InputError::Injection("cannot create a mouse event".into()))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn mouse_button(&self, button: u8, down: bool) -> Result<(), InputError> {
        let (event_type, mouse_button) = match (button, down) {
            (0, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left),
            (0, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left),
            (1, true) => (CGEventType::RightMouseDown, CGMouseButton::Right),
            (1, false) => (CGEventType::RightMouseUp, CGMouseButton::Right),
            (2, true) => (CGEventType::OtherMouseDown, CGMouseButton::Center),
            (2, false) => (CGEventType::OtherMouseUp, CGMouseButton::Center),
            _ => return Err(InputError::Injection(format!("unknown button: {button}"))),
        };
        let source = Self::source()?;
        let position = Self::position(&source)?;
        let event = CGEvent::new_mouse_event(source, event_type, position, mouse_button)
            .map_err(|_| InputError::Injection("cannot create a mouse event".into()))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }

    fn scroll(&self, delta: i16) -> Result<(), InputError> {
        self.scroll_axes(0, delta)
    }

    fn scroll_horizontal(&self, delta: i16) -> Result<(), InputError> {
        self.scroll_axes(delta, 0)
    }

    fn clipboard_get_text(&self) -> Result<String, InputError> {
        let mut clipboard =
            Clipboard::new().map_err(|error| InputError::Clipboard(error.to_string()))?;
        match clipboard.get_text() {
            Ok(text) => Ok(text),
            Err(arboard::Error::ContentNotAvailable) => Ok(String::new()),
            Err(error) => Err(InputError::Clipboard(error.to_string())),
        }
    }

    fn clipboard_set_text(&self, text: &str) -> Result<(), InputError> {
        let mut clipboard =
            Clipboard::new().map_err(|error| InputError::Clipboard(error.to_string()))?;
        clipboard
            .set_text(text.to_owned())
            .map_err(|error| InputError::Clipboard(error.to_string()))
    }

    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        // Focus identity needs the Accessibility API (AXUIElement); Direct
        // mode still works without it because it only diffs text and backspaces.
        Err(InputError::Focus(
            "focus fingerprint requires the Accessibility API (not wired yet)".into(),
        ))
    }

    fn foreground(&self) -> Option<ForegroundApp> {
        use core_foundation::base::{CFType, TCFType};
        use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
        use core_foundation::number::CFNumber;
        use core_foundation::string::CFString;
        use core_graphics::window::{
            copy_window_info, kCGNullWindowID, kCGWindowLayer, kCGWindowListExcludeDesktopElements,
            kCGWindowListOptionOnScreenOnly, kCGWindowName, kCGWindowOwnerName,
        };

        // On-screen only, front to back. Layer 0 is the normal app layer; the
        // menu bar, Dock and floating panels sit above it.
        let windows = copy_window_info(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID,
        )?;
        // CF dictionary keys are borrowed `extern static` strings; keep them
        // alive for the whole scan and treat them as read-only.
        let (layer_key, owner_key, name_key) = unsafe {
            (
                CFString::wrap_under_get_rule(kCGWindowLayer),
                CFString::wrap_under_get_rule(kCGWindowOwnerName),
                CFString::wrap_under_get_rule(kCGWindowName),
            )
        };
        for raw in windows.iter() {
            let dictionary = unsafe {
                CFDictionary::<CFString, CFType>::wrap_under_get_rule(*raw as CFDictionaryRef)
            };
            let layer = dictionary
                .find(&layer_key)
                .and_then(|value| value.downcast::<CFNumber>())
                .and_then(|number| number.to_i32())
                .unwrap_or(-1);
            if layer != 0 {
                continue;
            }
            let Some(owner) = dictionary
                .find(&owner_key)
                .and_then(|value| value.downcast::<CFString>())
            else {
                continue;
            };
            let app = owner.to_string();
            if app.is_empty() || app == "Window Server" || app == "Dock" {
                continue;
            }
            // The window title needs the Screen Recording permission on recent
            // macOS versions; a missing title only costs the detail line.
            let title = dictionary
                .find(&name_key)
                .and_then(|value| value.downcast::<CFString>())
                .map(|name| name.to_string())
                .filter(|name| !name.trim().is_empty());
            return Some(ForegroundApp { app, title });
        }
        None
    }
}

/// ANSI virtual keycodes.
fn keycode_for_name(name: &str) -> Option<u16> {
    let code = match name {
        "a" => 0,
        "s" => 1,
        "d" => 2,
        "f" => 3,
        "h" => 4,
        "g" => 5,
        "z" => 6,
        "x" => 7,
        "c" => 8,
        "v" => 9,
        "b" => 11,
        "q" => 12,
        "w" => 13,
        "e" => 14,
        "r" => 15,
        "y" => 16,
        "t" => 17,
        "1" => 18,
        "2" => 19,
        "3" => 20,
        "4" => 21,
        "6" => 22,
        "5" => 23,
        "=" => 24,
        "9" => 25,
        "7" => 26,
        "-" => 27,
        "8" => 28,
        "0" => 29,
        "]" => 30,
        "o" => 31,
        "u" => 32,
        "[" => 33,
        "i" => 34,
        "p" => 35,
        "l" => 37,
        "j" => 38,
        "'" => 39,
        "k" => 40,
        ";" => 41,
        "\\" => 42,
        "," => 43,
        "/" => 44,
        "n" => 45,
        "m" => 46,
        "." => 47,
        "`" => 50,
        "return" | "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "backspace" => 51,
        "delete" => 117,
        "esc" => 53,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "volumeup" => 72,
        "volumedown" => 73,
        "volumemute" => 74,
        "printscreen" => 105,
        _ => return None,
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_ansi_keycodes() {
        assert_eq!(keycode_for_name("a"), Some(0));
        assert_eq!(keycode_for_name("v"), Some(9));
        assert_eq!(keycode_for_name("enter"), Some(36));
        assert_eq!(keycode_for_name("up"), Some(126));
        assert_eq!(keycode_for_name("f12"), Some(111));
        assert_eq!(keycode_for_name("nope"), None);
    }
}
