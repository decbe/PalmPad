//! Windows input backend: `SendInput` for keys/pointer and the Win32
//! clipboard for text.
//!
//! Text insertion follows the same three modes as Linux: `Paste` stores the
//! text on the clipboard, sends Ctrl+V and restores the previous clipboard;
//! `Type`/`Direct` send `KEYEVENTF_UNICODE` keystrokes so any Unicode text
//! survives without an IME.
//!
//! This module is compiled and type-checked on any host (it is `cfg(windows)`
//! only, so a Windows target check exercises it), but runtime verification
//! needs a real Windows session.

use std::mem::{size_of, zeroed};
use std::ptr;
use std::thread::sleep;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, GlobalFree, HWND, POINT};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7,
    VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_OEM_1, VK_OEM_2,
    VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD,
    VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SNAPSHOT, VK_SPACE, VK_TAB, VK_UP,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowTextW, GetWindowThreadProcessId,
    SetCursorPos, GUITHREADINFO,
};

use crate::{FocusFingerprint, ForegroundApp, InputBackend, InputError, TextMode};

const WHEEL_DELTA: i32 = 120;
const CLIPBOARD_RETRIES: usize = 8;

pub struct WindowsBackend;

impl Default for WindowsBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsBackend {
    pub fn new() -> Self {
        Self
    }

    fn paste(&self, text: &str) -> Result<(), InputError> {
        let previous = self.clipboard_get_text().unwrap_or_default();
        self.clipboard_set_text(text)?;
        // Give the target window time to observe the new clipboard owner.
        sleep(Duration::from_millis(40));
        self.press("v", MOD_CTRL)?;
        sleep(Duration::from_millis(120));
        let _ = self.clipboard_set_text(&previous);
        Ok(())
    }

    fn type_unicode(&self, text: &str) -> Result<(), InputError> {
        let mut inputs = Vec::new();
        for ch in text.chars() {
            match ch {
                '\n' => inputs.extend([key(VK_RETURN, 0), key(VK_RETURN, KEYEVENTF_KEYUP)]),
                '\t' => inputs.extend([key(VK_TAB, 0), key(VK_TAB, KEYEVENTF_KEYUP)]),
                _ => {
                    let mut buffer = [0u16; 2];
                    for unit in ch.encode_utf16(&mut buffer) {
                        inputs.push(unicode(*unit, 0));
                        inputs.push(unicode(*unit, KEYEVENTF_KEYUP));
                    }
                }
            }
        }
        for batch in inputs.chunks(256) {
            if send(batch) == 0 {
                return Err(injection_error());
            }
        }
        Ok(())
    }

    fn press(&self, name: &str, modifiers: u8) -> Result<(), InputError> {
        let vk = vk_for_name(name)
            .ok_or_else(|| InputError::Injection(format!("unknown key: {name}")))?;
        let mut inputs = Vec::with_capacity(10);
        if modifiers & MOD_CTRL != 0 {
            inputs.push(key(VK_CONTROL, 0));
        }
        if modifiers & MOD_ALT != 0 {
            inputs.push(key(VK_MENU, 0));
        }
        if modifiers & MOD_SHIFT != 0 {
            inputs.push(key(VK_SHIFT, 0));
        }
        if modifiers & MOD_META != 0 {
            inputs.push(key(VK_LWIN, 0));
        }
        inputs.push(key(vk, 0));
        inputs.push(key(vk, KEYEVENTF_KEYUP));
        if modifiers & MOD_META != 0 {
            inputs.push(key(VK_LWIN, KEYEVENTF_KEYUP));
        }
        if modifiers & MOD_SHIFT != 0 {
            inputs.push(key(VK_SHIFT, KEYEVENTF_KEYUP));
        }
        if modifiers & MOD_ALT != 0 {
            inputs.push(key(VK_MENU, KEYEVENTF_KEYUP));
        }
        if modifiers & MOD_CTRL != 0 {
            inputs.push(key(VK_CONTROL, KEYEVENTF_KEYUP));
        }
        if send(&inputs) == 0 {
            return Err(injection_error());
        }
        Ok(())
    }
}

const MOD_CTRL: u8 = 1;
const MOD_ALT: u8 = 2;
const MOD_SHIFT: u8 = 4;
const MOD_META: u8 = 8;

impl InputBackend for WindowsBackend {
    fn name(&self) -> &'static str {
        "windows-sendinput"
    }

    fn inject_text(&self, text: &str, mode: TextMode) -> Result<(), InputError> {
        match mode {
            // Clipboard access can be temporarily held by another app; if the
            // paste path fails, fall back to direct Unicode typing so voice
            // dictation still lands instead of being lost.
            TextMode::Paste => match self.paste(text) {
                Ok(()) => Ok(()),
                Err(paste_error) => self.type_unicode(text).map_err(|type_error| {
                    InputError::Injection(format!(
                        "paste failed ({paste_error}); unicode fallback failed ({type_error})"
                    ))
                }),
            },
            TextMode::Type | TextMode::Direct => self.type_unicode(text),
        }
    }

    fn inject_key(&self, key: &str, modifiers: u8) -> Result<(), InputError> {
        self.press(key, modifiers)
    }

    /// Move the cursor by `(dx, dy)` in screen coordinates. Reading and writing
    /// through the same `GetCursorPos`/`SetCursorPos` API family keeps both in
    /// one coordinate space: no DPI-awareness mismatch and no `0..65535`
    /// quantization that made small touchpad deltas oscillate by a pixel.
    /// Out-of-range coordinates are left to the system's own virtual-desktop
    /// and `ClipCursor` handling, matching the PhoneMic/pyautogui route.
    fn mouse_move(&self, dx: i16, dy: i16) -> Result<(), InputError> {
        let mut point = POINT { x: 0, y: 0 };
        unsafe {
            if GetCursorPos(&mut point) == 0 {
                return Err(InputError::Injection("GetCursorPos failed".into()));
            }
        }
        point.x += i32::from(dx);
        point.y += i32::from(dy);
        unsafe {
            if SetCursorPos(point.x, point.y) == 0 {
                let error = GetLastError();
                if error == 5 {
                    return Err(access_denied_error());
                }
                return Err(InputError::Injection(format!(
                    "SetCursorPos failed: {error}"
                )));
            }
        }
        Ok(())
    }

    fn mouse_button(&self, button: u8, down: bool) -> Result<(), InputError> {
        let flag = match (button, down) {
            (0, true) => MOUSEEVENTF_LEFTDOWN,
            (0, false) => MOUSEEVENTF_LEFTUP,
            (1, true) => MOUSEEVENTF_RIGHTDOWN,
            (1, false) => MOUSEEVENTF_RIGHTUP,
            (2, true) => MOUSEEVENTF_MIDDLEDOWN,
            (2, false) => MOUSEEVENTF_MIDDLEUP,
            _ => return Err(InputError::Injection(format!("unknown button: {button}"))),
        };
        let mut input = empty_input(INPUT_MOUSE);
        let mut mouse: MOUSEINPUT = unsafe { zeroed() };
        mouse.dwFlags = flag;
        input.Anonymous.mi = mouse;
        if send(&[input]) == 0 {
            return Err(injection_error());
        }
        Ok(())
    }

    fn scroll(&self, delta: i16) -> Result<(), InputError> {
        send_wheel(MOUSEEVENTF_WHEEL, delta)
    }

    fn scroll_horizontal(&self, delta: i16) -> Result<(), InputError> {
        send_wheel(MOUSEEVENTF_HWHEEL, delta)
    }

    fn clipboard_get_text(&self) -> Result<String, InputError> {
        for attempt in 0..CLIPBOARD_RETRIES {
            unsafe {
                if OpenClipboard(ptr::null_mut()) != 0 {
                    let handle = GetClipboardData(CF_UNICODETEXT as u32);
                    if handle.is_null() {
                        CloseClipboard();
                        return Ok(String::new());
                    }
                    let data = GlobalLock(handle) as *const u16;
                    if data.is_null() {
                        CloseClipboard();
                        return Err(InputError::Clipboard(
                            "clipboard data is not accessible".into(),
                        ));
                    }
                    let max_units = GlobalSize(handle) / 2;
                    let mut length = 0;
                    while length < max_units && *data.add(length) != 0 {
                        length += 1;
                    }
                    let text = String::from_utf16_lossy(std::slice::from_raw_parts(data, length));
                    GlobalUnlock(handle);
                    CloseClipboard();
                    return Ok(text);
                }
            }
            if attempt + 1 < CLIPBOARD_RETRIES {
                sleep(Duration::from_millis(15));
            }
        }
        Err(InputError::Clipboard("cannot open the clipboard".into()))
    }

    fn clipboard_set_text(&self, text: &str) -> Result<(), InputError> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        for attempt in 0..CLIPBOARD_RETRIES {
            unsafe {
                if OpenClipboard(ptr::null_mut()) != 0 {
                    let _ = EmptyClipboard();
                    let handle = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
                    if handle.is_null() {
                        CloseClipboard();
                        return Err(InputError::Clipboard(
                            "cannot allocate clipboard memory".into(),
                        ));
                    }
                    let destination = GlobalLock(handle) as *mut u16;
                    if destination.is_null() {
                        GlobalFree(handle);
                        CloseClipboard();
                        return Err(InputError::Clipboard("cannot lock clipboard memory".into()));
                    }
                    ptr::copy_nonoverlapping(wide.as_ptr(), destination, wide.len());
                    GlobalUnlock(handle);
                    if SetClipboardData(CF_UNICODETEXT as u32, handle).is_null() {
                        GlobalFree(handle);
                        CloseClipboard();
                        return Err(InputError::Clipboard("cannot set clipboard data".into()));
                    }
                    CloseClipboard();
                    return Ok(());
                }
            }
            if attempt + 1 < CLIPBOARD_RETRIES {
                sleep(Duration::from_millis(15));
            }
        }
        Err(InputError::Clipboard("cannot open the clipboard".into()))
    }

    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        unsafe {
            let window: HWND = GetForegroundWindow();
            if window.is_null() {
                return Err(InputError::Focus("no foreground window".into()));
            }
            let thread = GetWindowThreadProcessId(window, ptr::null_mut());
            let mut info: GUITHREADINFO = zeroed();
            info.cbSize = size_of::<GUITHREADINFO>() as u32;
            let element = if GetGUIThreadInfo(thread, &mut info) != 0 {
                info.hwndFocus
            } else {
                ptr::null_mut()
            };
            Ok(FocusFingerprint {
                window: window as usize as u64,
                element: element as usize as u64,
            })
        }
    }

    fn foreground(&self) -> Option<ForegroundApp> {
        unsafe {
            let window: HWND = GetForegroundWindow();
            if window.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, &mut pid);
            let title = window_title(window);
            let app = process_name(pid)?;
            Some(ForegroundApp { app, title })
        }
    }
}

/// Title of a window, up to 512 UTF-16 units. Empty titles are dropped.
fn window_title(window: HWND) -> Option<String> {
    let mut buffer = [0u16; 512];
    let length = unsafe { GetWindowTextW(window, buffer.as_mut_ptr(), buffer.len() as i32) };
    if length <= 0 {
        return None;
    }
    let title = String::from_utf16_lossy(&buffer[..length as usize]);
    (!title.trim().is_empty()).then_some(title)
}

/// Executable stem of a process (`Code`, `chrome`, …). Falls back through
/// `/proc`-style guessing is not available on Windows, so an inaccessible
/// process simply stays unknown.
fn process_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &mut length,
        );
        CloseHandle(handle);
        if ok == 0 || length == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        std::path::Path::new(&path)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| !stem.is_empty())
            .map(str::to_owned)
    }
}

fn empty_input(kind: u32) -> INPUT {
    let mut input: INPUT = unsafe { zeroed() };
    input.r#type = kind;
    input
}

fn key(vk: u16, flags: u32) -> INPUT {
    let mut input = empty_input(INPUT_KEYBOARD);
    let mut keyboard: KEYBDINPUT = unsafe { zeroed() };
    keyboard.wVk = vk;
    // Navigation keys share VK codes with the numpad. Without the extended
    // flag `SendInput` delivers the numpad variant, so PgUp types "9",
    // arrows type 2/4/6/8 and Home/End/Insert/Delete misbehave the same way.
    keyboard.dwFlags = flags
        | if is_extended(vk) {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
    input.Anonymous.ki = keyboard;
    input
}

/// Virtual keys that only exist as extended (non-numpad) keys.
fn is_extended(vk: u16) -> bool {
    matches!(
        vk,
        VK_UP
            | VK_DOWN
            | VK_LEFT
            | VK_RIGHT
            | VK_HOME
            | VK_END
            | VK_PRIOR
            | VK_NEXT
            | VK_INSERT
            | VK_DELETE
            | VK_SNAPSHOT
    )
}

fn unicode(unit: u16, flags: u32) -> INPUT {
    let mut input = empty_input(INPUT_KEYBOARD);
    let mut keyboard: KEYBDINPUT = unsafe { zeroed() };
    keyboard.wScan = unit;
    keyboard.dwFlags = KEYEVENTF_UNICODE | flags;
    input.Anonymous.ki = keyboard;
    input
}

fn send_wheel(flag: u32, delta: i16) -> Result<(), InputError> {
    if delta == 0 {
        return Ok(());
    }
    let mut input = empty_input(INPUT_MOUSE);
    let mut mouse: MOUSEINPUT = unsafe { zeroed() };
    mouse.mouseData = (i32::from(delta) * WHEEL_DELTA) as u32;
    mouse.dwFlags = flag;
    input.Anonymous.mi = mouse;
    if send(&[input]) == 0 {
        return Err(injection_error());
    }
    Ok(())
}

/// Number of events the system accepted; `0` means the whole batch was
/// rejected (a blocked desktop, a UIPI boundary, ...).
fn send(inputs: &[INPUT]) -> u32 {
    if inputs.is_empty() {
        return 0;
    }
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    }
}

fn injection_error() -> InputError {
    let error = unsafe { GetLastError() };
    if error == 5 {
        return access_denied_error();
    }
    InputError::Injection(format!("SendInput failed (GetLastError {error})"))
}

/// ERROR_ACCESS_DENIED from `SendInput`/`SetCursorPos` means the foreground
/// window runs at a higher integrity level (UIPI). Give the phone a message it
/// can act on instead of a bare Win32 error code.
fn access_denied_error() -> InputError {
    InputError::Injection(
        "目标窗口以管理员身份运行，Windows 阻止了普通权限的输入；请以管理员身份运行 PalmPad 后重试"
            .into(),
    )
}

/// Map the protocol's canonical key names to virtual-key codes.
fn vk_for_name(name: &str) -> Option<u16> {
    let vk = match name {
        "enter" => VK_RETURN,
        "esc" => VK_ESCAPE,
        "tab" => VK_TAB,
        "space" => VK_SPACE,
        "backspace" => VK_BACK,
        "delete" => VK_DELETE,
        "up" => VK_UP,
        "down" => VK_DOWN,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "insert" => VK_INSERT,
        "f1" => VK_F1,
        "f2" => VK_F2,
        "f3" => VK_F3,
        "f4" => VK_F4,
        "f5" => VK_F5,
        "f6" => VK_F6,
        "f7" => VK_F7,
        "f8" => VK_F8,
        "f9" => VK_F9,
        "f10" => VK_F10,
        "f11" => VK_F11,
        "f12" => VK_F12,
        "volumeup" => VK_VOLUME_UP,
        "volumedown" => VK_VOLUME_DOWN,
        "volumemute" => VK_VOLUME_MUTE,
        "printscreen" => VK_SNAPSHOT,
        "," => VK_OEM_COMMA,
        "." => VK_OEM_PERIOD,
        "/" => VK_OEM_2,
        ";" => VK_OEM_1,
        "'" => VK_OEM_7,
        "[" => VK_OEM_4,
        "]" => VK_OEM_6,
        "\\" => VK_OEM_5,
        "-" => VK_OEM_MINUS,
        "=" => VK_OEM_PLUS,
        "`" => VK_OEM_3,
        _ => {
            let mut chars = name.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if ch.is_ascii_lowercase() {
                return Some(u16::from(ch.to_ascii_uppercase() as u8));
            }
            if ch.is_ascii_digit() {
                return Some(u16::from(ch as u8));
            }
            return None;
        }
    };
    Some(vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_keys_carry_the_extended_flag() {
        assert!(is_extended(VK_PRIOR));
        assert!(is_extended(VK_NEXT));
        assert!(is_extended(VK_UP));
        assert!(is_extended(VK_LEFT));
        assert!(is_extended(VK_HOME));
        assert!(is_extended(VK_END));
        assert!(is_extended(VK_INSERT));
        assert!(is_extended(VK_DELETE));
        assert!(!is_extended(VK_RETURN));
        assert!(!is_extended(VK_SPACE));
        assert!(!is_extended(VK_TAB));
        assert!(!is_extended(u16::from(b'A')));
    }

    #[test]
    fn maps_letters_digits_and_named_keys() {
        assert_eq!(vk_for_name("a"), Some(u16::from(b'A')));
        assert_eq!(vk_for_name("z"), Some(u16::from(b'Z')));
        assert_eq!(vk_for_name("0"), Some(u16::from(b'0')));
        assert_eq!(vk_for_name("enter"), Some(VK_RETURN));
        assert_eq!(vk_for_name("pageup"), Some(VK_PRIOR));
        assert_eq!(vk_for_name(";"), Some(VK_OEM_1));
        assert_eq!(vk_for_name("nope"), None);
        assert_eq!(vk_for_name("ab"), None);
    }

    #[test]
    fn unicode_inputs_carry_the_code_unit() {
        let input = unicode(0x4F60, 0);
        let keyboard = unsafe { input.Anonymous.ki };
        assert_eq!(keyboard.wScan, 0x4F60);
        assert_eq!(keyboard.dwFlags, KEYEVENTF_UNICODE);
    }
}
