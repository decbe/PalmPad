//! Accessible text-field discovery.
//!
//! Live text mirroring writes into whichever field the user explicitly binds,
//! but only after the platform can identify the field and read its value. This
//! module keeps that contract testable and independent from the injection
//! backends.

use crate::{ForegroundApp, InputResult};

/// Largest field value PalmPad mirrors live. Longer values fall back to a
/// single insertion at commit time.
pub const MAX_FIELD_TEXT: usize = 8192;

/// One text field exposed by the platform accessibility tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldInfo {
    /// Opaque, platform-defined handle. Callers must never interpret it.
    pub id: String,
    /// Role name as reported by the platform (`entry`, `text`, ...).
    pub role: String,
    /// Accessible label, placeholder or description, when available.
    pub label: Option<String>,
    /// Current value, when the platform exposes it. Password fields omit it.
    pub value: Option<String>,
    /// Password or otherwise sensitive field. Never read or mirrored live.
    pub secure: bool,
    /// Whether the platform reports the field as editable.
    pub editable: bool,
    /// Whether this field currently has keyboard focus.
    pub focused: bool,
}

impl FieldInfo {
    pub fn value_chars(&self) -> usize {
        self.value
            .as_deref()
            .map(|value| value.chars().count())
            .unwrap_or(0)
    }
}

/// A snapshot of the focused field, including everything needed to decide
/// whether live mirroring is safe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldSnapshot {
    pub info: FieldInfo,
    pub app: ForegroundApp,
    /// The platform can read the field's current value.
    pub readable: bool,
    /// Caret offset in characters, when the platform exposes it.
    pub caret: Option<u32>,
    /// `(start, end)` of the primary selection in characters, when exposed.
    pub selection: Option<(u32, u32)>,
}

impl FieldSnapshot {
    pub fn has_selection(&self) -> bool {
        self.selection
            .map(|(start, end)| start != end)
            .unwrap_or(false)
    }

    /// Live mirroring rewrites from the end, so the caret must be after the
    /// current value and no text may be selected.
    pub fn caret_at_end(&self) -> bool {
        match (self.caret, self.info.value.as_deref()) {
            (Some(caret), Some(value)) => usize::try_from(caret)
                .map(|caret| caret >= value.chars().count())
                .unwrap_or(false),
            _ => false,
        }
    }

    /// True only when a live session can safely read, diff and rewrite the
    /// field. Everything else is monitor/commit-only.
    pub fn live_capable(&self) -> bool {
        !self.info.secure
            && self.readable
            && self.info.value_chars() <= MAX_FIELD_TEXT
            && !self.has_selection()
            && self.caret_at_end()
    }
}

/// Text fields in one window, plus the app/window they belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldList {
    pub app: ForegroundApp,
    pub fields: Vec<FieldInfo>,
}

/// Platform accessibility access. Implementations must be safe to call from
/// the server's live worker thread; blocking is expected and the server keeps
/// these calls off the control lane.
pub trait FieldAccess: Send + Sync {
    /// The currently focused accessible node, if it is a text field.
    fn focused(&self) -> InputResult<FieldSnapshot>;

    /// Text fields in the focused window, for the phone's field picker.
    fn list(&self) -> InputResult<FieldList>;

    /// Focus a field previously returned by [`FieldAccess::list`] and return
    /// its fresh snapshot.
    fn focus(&self, id: &str) -> InputResult<FieldSnapshot>;

    /// Read a field's current value. `Ok(None)` means the field exists but the
    /// platform will not expose its text (password fields, custom widgets).
    fn read(&self, id: &str) -> InputResult<Option<String>>;

    /// Re-read a field's identity, value, caret and selection.
    fn snapshot(&self, id: &str) -> InputResult<FieldSnapshot>;
}
