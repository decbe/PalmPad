//! Linux input backend.
//!
//! Two injection paths are supported:
//!
//! - **uinput**: a virtual keyboard/mouse. Reaches native Wayland clients, but
//!   requires write access to `/dev/uinput`.
//! - **X11 XTEST**: no special permissions; reaches X11 and XWayland clients
//!   only.
//!
//! Wayland sessions prefer uinput and fall back to XTEST (useful for Electron
//! apps running on XWayland); X11 sessions prefer XTEST. Text is always
//! inserted by setting the clipboard and sending Ctrl+V, so IME composition and
//! non-Latin text work without a keymap.

mod clipboard;
mod keys;
mod uinput;
mod x11;

#[cfg(feature = "a11y")]
pub mod atspi;

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use clipboard::ClipboardTool;

use crate::{FocusFingerprint, InputBackend, InputError, InputResult, TextMode};

/// How long the paste target gets to read the clipboard before we restore it.
const PASTE_SETTLE: Duration = Duration::from_millis(200);
/// `wl-copy`/`xsel` return after forking; give the new owner a moment to take
/// the selection before sending Ctrl+V, or the target may paste the old value.
const CLIPBOARD_SETTLE: Duration = Duration::from_millis(80);

enum Injector {
    X11(Box<x11::X11Backend>),
    Uinput(uinput::UinputBackend),
    None,
}

type ClipboardSink = Arc<dyn Fn(String) + Send + Sync>;

pub struct LinuxBackend {
    injector: Injector,
    clipboard: Option<ClipboardTool>,
    fallback_error: Option<String>,
    /// Notified before this process writes the clipboard (paste, phone set).
    clipboard_writes: std::sync::Mutex<Option<ClipboardSink>>,
    /// Lazily connected accessibility access. The first field operation pays
    /// for the connection; headless runs never do.
    #[cfg(feature = "a11y")]
    fields: std::sync::OnceLock<Option<atspi::AtspiAccess>>,
}

impl LinuxBackend {
    pub fn new() -> Self {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();

        let (injector, fallback_error) = if wayland {
            match uinput::UinputBackend::new() {
                Ok(backend) => (Injector::Uinput(backend), None),
                Err(uinput_error) => match x11::X11Backend::new() {
                    Ok(backend) => (
                        Injector::X11(Box::new(backend)),
                        Some(format!("uinput: {uinput_error}")),
                    ),
                    Err(x11_error) => (
                        Injector::None,
                        Some(format!("uinput: {uinput_error}; X11: {x11_error}")),
                    ),
                },
            }
        } else {
            match x11::X11Backend::new() {
                Ok(backend) => (Injector::X11(Box::new(backend)), None),
                Err(x11_error) => match uinput::UinputBackend::new() {
                    Ok(backend) => (Injector::Uinput(backend), Some(format!("X11: {x11_error}"))),
                    Err(uinput_error) => (
                        Injector::None,
                        Some(format!("X11: {x11_error}; uinput: {uinput_error}")),
                    ),
                },
            }
        };

        Self {
            injector,
            clipboard: ClipboardTool::detect(),
            fallback_error,
            clipboard_writes: std::sync::Mutex::new(None),
            #[cfg(feature = "a11y")]
            fields: std::sync::OnceLock::new(),
        }
    }

    /// Tell watchers about a value this process is about to put on the
    /// clipboard, so they can distinguish it from a real user copy.
    fn announce_clipboard_write(&self, text: &str) {
        let sink = self.clipboard_writes.lock().unwrap().clone();
        if let Some(sink) = sink {
            sink(text.to_owned());
        }
    }

    /// Human-readable name of the chosen injection path, for logs and the CLI.
    pub fn backend_name(&self) -> &'static str {
        match self.injector {
            Injector::X11(_) => "linux-x11",
            Injector::Uinput(_) => "linux-uinput",
            Injector::None => "linux-none",
        }
    }

    /// Why the preferred path was not used (uinput permission, X11 error).
    pub fn backend_error(&self) -> Option<&str> {
        self.fallback_error.as_deref()
    }
}

impl Default for LinuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether this process can open `/dev/uinput` for writing. Used by
/// diagnostics; it does not create a virtual device.
pub fn uinput_writable() -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok()
}

impl InputBackend for LinuxBackend {
    fn name(&self) -> &'static str {
        self.backend_name()
    }

    fn detail(&self) -> Option<String> {
        self.fallback_error.clone()
    }

    fn inject_text(&self, text: &str, mode: TextMode) -> InputResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        if mode != TextMode::Paste {
            return match &self.injector {
                Injector::X11(backend) => backend.type_text(text),
                Injector::Uinput(backend) => backend.type_text(text),
                Injector::None => Err(InputError::Unsupported),
            };
        }

        let tool = self
            .clipboard
            .ok_or_else(|| InputError::Clipboard("no clipboard tool found".into()))?;

        let previous: Option<String> = tool.get().ok();
        self.announce_clipboard_write(text);
        tool.set(text)?;
        thread::sleep(CLIPBOARD_SETTLE);
        self.inject_key("v", keys::MOD_CTRL)?;

        if let Some(previous) = previous {
            thread::sleep(PASTE_SETTLE);
            self.announce_clipboard_write(&previous);
            let _ = tool.set(&previous);
        }
        Ok(())
    }

    fn inject_key(&self, key: &str, modifiers: u8) -> InputResult<()> {
        match &self.injector {
            Injector::X11(backend) => backend.key(key, modifiers),
            Injector::Uinput(backend) => backend.key(key, modifiers),
            Injector::None => Err(InputError::Unsupported),
        }
    }

    fn release_all(&self) {
        if let Injector::Uinput(backend) = &self.injector {
            let _ = backend.release_all();
        }
    }

    fn on_clipboard_write(&self, sink: Arc<dyn Fn(String) + Send + Sync>) {
        *self.clipboard_writes.lock().unwrap() = Some(sink);
    }

    fn mouse_move(&self, dx: i16, dy: i16) -> InputResult<()> {
        match &self.injector {
            Injector::X11(backend) => backend.move_relative(dx, dy),
            Injector::Uinput(backend) => backend.move_relative(dx, dy),
            Injector::None => Err(InputError::Unsupported),
        }
    }

    fn mouse_button(&self, button: u8, down: bool) -> InputResult<()> {
        match &self.injector {
            Injector::X11(backend) => backend.button(button, down),
            Injector::Uinput(backend) => backend.button(button, down),
            Injector::None => Err(InputError::Unsupported),
        }
    }

    fn scroll(&self, delta: i16) -> InputResult<()> {
        match &self.injector {
            Injector::X11(backend) => backend.scroll(delta),
            Injector::Uinput(backend) => backend.scroll(delta),
            Injector::None => Err(InputError::Unsupported),
        }
    }

    fn scroll_horizontal(&self, delta: i16) -> InputResult<()> {
        match &self.injector {
            Injector::X11(backend) => backend.scroll_horizontal(delta),
            Injector::Uinput(backend) => backend.scroll_horizontal(delta),
            Injector::None => Err(InputError::Unsupported),
        }
    }

    fn clipboard_get_text(&self) -> InputResult<String> {
        self.clipboard
            .ok_or_else(|| InputError::Clipboard("no clipboard tool found".into()))?
            .get()
    }

    fn clipboard_set_text(&self, text: &str) -> InputResult<()> {
        let tool = self
            .clipboard
            .ok_or_else(|| InputError::Clipboard("no clipboard tool found".into()))?;
        self.announce_clipboard_write(text);
        tool.set(text)
    }

    fn focus(&self) -> InputResult<FocusFingerprint> {
        match &self.injector {
            Injector::X11(backend) => {
                let (window, element) = backend.focus()?;
                Ok(FocusFingerprint { window, element })
            }
            _ => Err(InputError::Focus("requires an X11 connection".into())),
        }
    }

    fn field_access(&self) -> Option<&dyn crate::FieldAccess> {
        #[cfg(feature = "a11y")]
        {
            self.fields
                .get_or_init(atspi::AtspiAccess::new)
                .as_ref()
                .map(|access| access as &dyn crate::FieldAccess)
        }
        #[cfg(not(feature = "a11y"))]
        {
            None
        }
    }

    fn can_type(&self, text: &str) -> bool {
        match &self.injector {
            Injector::X11(backend) => backend.can_type(text),
            Injector::Uinput(backend) => backend.can_type(text),
            Injector::None => false,
        }
    }

    fn foreground(&self) -> Option<crate::ForegroundApp> {
        // Independent of the injection path: uinput sessions still read the
        // active window through XWayland when one is running.
        x11::query_foreground()
    }
}

/// The backend a normal desktop session should use.
pub fn platform_backend() -> Arc<dyn InputBackend> {
    Arc::new(LinuxBackend::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backend_reports_its_path() {
        let backend = LinuxBackend::new();
        assert!(matches!(
            backend.backend_name(),
            "linux-x11" | "linux-uinput" | "linux-none"
        ));
    }

    #[test]
    fn clipboard_writes_are_announced() {
        let backend = LinuxBackend::new();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = {
            let seen = seen.clone();
            Arc::new(move |text: String| seen.lock().unwrap().push(text))
        };
        backend.on_clipboard_write(sink);
        backend.announce_clipboard_write("a");
        backend.announce_clipboard_write("b");
        assert_eq!(&*seen.lock().unwrap(), &["a", "b"]);
    }

    #[test]
    fn type_mode_uses_a_keyboard_path() {
        // No display/device in some CI jobs: the call must fail explicitly
        // rather than fall through to the paste path.
        let _serial = super::uinput::UINPUT_TEST_LOCK.lock().unwrap();
        let backend = LinuxBackend::new();
        match backend.inject_text("hi", TextMode::Type) {
            Ok(()) => {}
            Err(InputError::Unsupported) => {}
            // XWayland maps every keycode, so Unicode typing has no scratch
            // keycode; the backend must say so instead of silently pasting.
            Err(InputError::Injection(message)) if message.contains("spare keycode") => {}
            Err(other) => panic!("unexpected error: {other}"),
        }
    }
}
