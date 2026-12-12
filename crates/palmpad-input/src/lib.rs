//! Platform input backend abstraction.
//!
//! The server talks to this trait, never to `SendInput`/`CGEvent`/`uinput`
//! directly. Platform implementations live behind `cfg` modules in later
//! milestones; this crate keeps the contract testable with a mock.

use std::sync::Arc;

use thiserror::Error;

pub mod apps;
pub mod field;

pub use apps::{platform_app_control, AppControl, AppEntry, AppError};
pub use field::{FieldAccess, FieldInfo, FieldList, FieldSnapshot, MAX_FIELD_TEXT};

pub type InputResult<T> = std::result::Result<T, InputError>;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "linux")]
pub use linux::{platform_backend, uinput_writable, LinuxBackend};

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "windows")]
pub use windows::WindowsBackend;

#[cfg(target_os = "windows")]
pub fn platform_backend() -> std::sync::Arc<dyn InputBackend> {
    std::sync::Arc::new(WindowsBackend::new())
}

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "macos")]
pub use macos::MacosBackend;

#[cfg(target_os = "macos")]
pub fn platform_backend() -> std::sync::Arc<dyn InputBackend> {
    std::sync::Arc::new(MacosBackend::new())
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub fn platform_backend() -> std::sync::Arc<dyn InputBackend> {
    std::sync::Arc::new(UnsupportedBackend)
}

#[derive(Debug, Error)]
pub enum InputError {
    #[error("input is not supported on this platform")]
    Unsupported,

    #[error("injection failed: {0}")]
    Injection(String),

    #[error("clipboard failed: {0}")]
    Clipboard(String),

    #[error("focus probe failed: {0}")]
    Focus(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextMode {
    /// Clipboard + paste, then restore the previous clipboard.
    Paste,
    /// Unicode keystroke injection.
    Type,
    /// Incremental preview typing (diff + backspace).
    Direct,
}

/// Identifies the window/control that had focus when a direct-input session
/// started. If it changes, the session must be abandoned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FocusFingerprint {
    pub window: u64,
    pub element: u64,
}

/// Best-effort name of the app that owns keyboard focus right now.
///
/// This never routes input: text is always injected into whatever the OS has
/// focused. It only labels the host-side send history, so a missing answer must
/// stay "unknown" rather than guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundApp {
    /// Executable stem, X11 `WM_CLASS` instance or macOS owner name.
    pub app: String,
    /// Focused window title, when the platform exposes it.
    pub title: Option<String>,
}

pub trait InputBackend: Send + Sync {
    /// Short name of the active injection path, for logs and diagnostics.
    fn name(&self) -> &'static str {
        "unsupported"
    }
    /// Why a preferred path was not available, when the backend fell back.
    fn detail(&self) -> Option<String> {
        None
    }
    fn inject_text(&self, text: &str, mode: TextMode) -> Result<(), InputError>;
    fn inject_key(&self, key: &str, modifiers: u8) -> Result<(), InputError>;
    fn mouse_move(&self, dx: i16, dy: i16) -> Result<(), InputError>;
    fn mouse_button(&self, button: u8, down: bool) -> Result<(), InputError>;
    fn scroll(&self, delta: i16) -> Result<(), InputError>;
    /// Horizontal wheel steps. Positive means "scroll right". Backends that
    /// have no horizontal wheel keep the default and reject the event.
    fn scroll_horizontal(&self, _delta: i16) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn clipboard_get_text(&self) -> Result<String, InputError>;
    fn clipboard_set_text(&self, text: &str) -> Result<(), InputError>;
    fn focus(&self) -> Result<FocusFingerprint, InputError>;

    /// Platform accessibility access for a specific text field. `None` means
    /// the platform cannot identify or read fields; live mirroring is then
    /// unavailable and text is only inserted on commit.
    fn field_access(&self) -> Option<&dyn FieldAccess> {
        None
    }

    /// Whether [`TextMode::Type`] can inject this text on this backend.
    /// Callers use it to choose paste before sending any backspaces.
    fn can_type(&self, _text: &str) -> bool {
        true
    }

    /// Name of the app holding keyboard focus. `None` on headless hosts, on
    /// Wayland sessions without XWayland and wherever the platform refuses to
    /// answer; callers record "unknown" and move on.
    fn foreground(&self) -> Option<ForegroundApp> {
        None
    }

    /// Release keys and buttons that may still be held down. A phone session
    /// can end between a key-down and its key-up; the seat's modifier state is
    /// global, so a stuck Shift/Ctrl would also break the PC's own input
    /// method. The default is a no-op for backends that inject atomically.
    fn release_all(&self) {}

    /// Called with every value this backend writes to the clipboard, including
    /// the temporary value of a paste and the previous value it restores. The
    /// clipboard watcher uses this to recognise its own writes instead of
    /// pushing them back to the phone, which would overwrite whatever the user
    /// is typing there. The default is a no-op for backends that never touch
    /// the clipboard.
    fn on_clipboard_write(&self, _sink: Arc<dyn Fn(String) + Send + Sync>) {}
}

/// Backend used on platforms/nodes where input injection is unavailable
/// (e.g. a headless NAS). Every operation fails explicitly.
pub struct UnsupportedBackend;

impl InputBackend for UnsupportedBackend {
    fn inject_text(&self, _: &str, _: TextMode) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn inject_key(&self, _: &str, _: u8) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn mouse_move(&self, _: i16, _: i16) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn mouse_button(&self, _: u8, _: bool) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn scroll(&self, _: i16) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn clipboard_get_text(&self) -> Result<String, InputError> {
        Err(InputError::Unsupported)
    }
    fn clipboard_set_text(&self, _: &str) -> Result<(), InputError> {
        Err(InputError::Unsupported)
    }
    fn focus(&self) -> Result<FocusFingerprint, InputError> {
        Err(InputError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_backend_fails_explicitly() {
        let backend = UnsupportedBackend;
        assert!(matches!(
            backend.inject_text("hi", TextMode::Paste),
            Err(InputError::Unsupported)
        ));
        assert!(matches!(backend.focus(), Err(InputError::Unsupported)));
    }
}
