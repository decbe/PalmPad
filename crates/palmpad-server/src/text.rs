use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use palmpad_input::{InputBackend, TextMode};

use crate::devices::Device;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextOutcome {
    Inserted,
    Command,
    Failed(String),
}

/// Where committed text goes. The server never inserts text itself; this seam
/// lets M1 run with a recording sink and M1b swap in the platform backend.
pub trait TextSink: Send + Sync {
    fn preview(&self, device: &Device, id: &str, text: &str);
    fn commit(&self, device: &Device, text: &str) -> TextOutcome;

    /// Commit typed text plus the absolute paths of files the phone uploaded.
    ///
    /// The default stays on the text primitive: the paths are appended with
    /// [`crate::attachments::compose`] and inserted as ordinary text, so a
    /// backend that only knows how to type text needs no new capability. The
    /// command layer overrides this so commands never swallow the media and the
    /// dictionary only rewrites the typed text.
    fn commit_with_attachments(
        &self,
        device: &Device,
        text: &str,
        attachments: &[String],
    ) -> TextOutcome {
        if attachments.is_empty() {
            return self.commit(device, text);
        }
        self.commit(device, &crate::attachments::compose(text, attachments))
    }

    /// Configured insertion primitive. `None` keeps commit on clipboard paste,
    /// which works for every script.
    fn insert_mode(&self) -> Option<TextMode> {
        None
    }
}

pub struct BackendTextSink {
    backend: Arc<dyn InputBackend>,
    /// Runtime-switchable insertion mode: the desktop settings page can change
    /// it without restarting the server.
    mode: AtomicU8,
    /// What this sink last inserted per device. `Direct` replaces the previous
    /// text with backspaces plus a typed suffix instead of pasting again.
    last: Mutex<HashMap<String, String>>,
}

fn mode_code(mode: TextMode) -> u8 {
    match mode {
        TextMode::Paste => 0,
        TextMode::Type => 1,
        TextMode::Direct => 2,
    }
}

fn mode_from_code(code: u8) -> TextMode {
    match code {
        1 => TextMode::Type,
        2 => TextMode::Direct,
        _ => TextMode::Paste,
    }
}

impl BackendTextSink {
    pub fn new(backend: Arc<dyn InputBackend>) -> Self {
        Self::with_mode(backend, TextMode::Paste)
    }

    pub fn with_mode(backend: Arc<dyn InputBackend>, mode: TextMode) -> Self {
        Self {
            backend,
            mode: AtomicU8::new(mode_code(mode)),
            last: Mutex::new(HashMap::new()),
        }
    }

    pub fn mode(&self) -> TextMode {
        mode_from_code(self.mode.load(Ordering::Relaxed))
    }

    /// Switch insertion mode live. The direct-diff memory is dropped: it only
    /// describes text this sink typed, and after a mode change the next commit
    /// must not backspace over whatever happened in between.
    pub fn set_mode(&self, mode: TextMode) {
        let next = mode_code(mode);
        if self.mode.swap(next, Ordering::Relaxed) != next {
            if let Ok(mut last) = self.last.lock() {
                last.clear();
            }
        }
    }

    fn direct(&self, device: &Device, text: &str) -> Result<(), String> {
        let previous = self
            .last
            .lock()
            .map_err(|_| "text state poisoned".to_string())?
            .get(&device.id)
            .cloned()
            .unwrap_or_default();

        let (backspaces, suffix) = direct_plan(&previous, text);
        // Decide before sending backspaces: a backend that cannot type the
        // suffix (uinput has no keymap for non-ASCII) must paste it instead.
        let suffix_mode = if suffix.is_empty() || self.backend.can_type(&suffix) {
            TextMode::Type
        } else {
            TextMode::Paste
        };
        for _ in 0..backspaces {
            self.backend
                .inject_key("backspace", 0)
                .map_err(|e| e.to_string())?;
        }
        if !suffix.is_empty() {
            self.backend
                .inject_text(&suffix, suffix_mode)
                .map_err(|e| e.to_string())?;
        }
        self.last
            .lock()
            .map_err(|_| "text state poisoned".to_string())?
            .insert(device.id.clone(), text.to_owned());
        Ok(())
    }
}

impl TextSink for BackendTextSink {
    fn preview(&self, device: &Device, id: &str, text: &str) {
        tracing::debug!(device = %device.id, id, chars = text.chars().count(), "text preview");
    }

    fn commit(&self, device: &Device, text: &str) -> TextOutcome {
        tracing::info!(device = %device.id, chars = text.chars().count(), "text commit");
        let mode = self.mode();
        let result = if mode == TextMode::Direct {
            self.direct(device, text)
        } else {
            let effective = if mode == TextMode::Type && !self.backend.can_type(text) {
                TextMode::Paste
            } else {
                mode
            };
            self.backend
                .inject_text(text, effective)
                .map_err(|e| e.to_string())
        };
        match result {
            Ok(()) => TextOutcome::Inserted,
            Err(e) => {
                tracing::warn!(device = %device.id, error = %e, "text insertion failed");
                TextOutcome::Failed(e)
            }
        }
    }

    fn insert_mode(&self) -> Option<TextMode> {
        Some(self.mode())
    }
}

/// Number of backspaces and the suffix to type to turn `previous` into `next`.
pub fn direct_plan(previous: &str, next: &str) -> (usize, String) {
    let prefix = previous
        .chars()
        .zip(next.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let backspaces = previous.chars().count().saturating_sub(prefix);
    let suffix: String = next.chars().skip(prefix).collect();
    (backspaces, suffix)
}

/// Prints committed text to stdout. Used by the M1 dev server before the real
/// platform input backend lands.
pub struct LoggingTextSink;

impl TextSink for LoggingTextSink {
    fn preview(&self, device: &Device, id: &str, text: &str) {
        println!("[preview] {} {} {text}", device.name, id);
    }

    fn commit(&self, device: &Device, text: &str) -> TextOutcome {
        println!("[commit] {} {text}", device.name);
        TextOutcome::Inserted
    }
}

/// Test sink that records previews and commits.
#[derive(Default)]
pub struct RecordingTextSink {
    previews: Mutex<Vec<(String, String)>>,
    commits: Mutex<Vec<String>>,
}

impl RecordingTextSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn previews(&self) -> Vec<(String, String)> {
        self.previews.lock().unwrap().clone()
    }

    pub fn commits(&self) -> Vec<String> {
        self.commits.lock().unwrap().clone()
    }
}

impl TextSink for RecordingTextSink {
    fn preview(&self, _device: &Device, id: &str, text: &str) {
        self.previews
            .lock()
            .unwrap()
            .push((id.to_owned(), text.to_owned()));
    }

    fn commit(&self, _device: &Device, text: &str) -> TextOutcome {
        self.commits.lock().unwrap().push(text.to_owned());
        TextOutcome::Inserted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_sink_records_preview_and_commit() {
        let sink = RecordingTextSink::new();
        let device = Device::new("phone", vec![1u8; 32]);
        sink.preview(&device, "id-1", "你");
        sink.preview(&device, "id-1", "你好");
        assert_eq!(
            sink.previews(),
            vec![("id-1".into(), "你".into()), ("id-1".into(), "你好".into())]
        );
        assert_eq!(sink.commit(&device, "你好"), TextOutcome::Inserted);
        assert_eq!(sink.commits(), vec!["你好"]);
    }

    #[test]
    fn default_commit_appends_attachment_paths_as_text() {
        let sink = RecordingTextSink::new();
        let device = Device::new("phone", vec![6u8; 32]);
        let paths = vec![
            "/home/me/Downloads/PalmPad/a.png".to_owned(),
            "/home/me/Downloads/PalmPad/b.pdf".to_owned(),
        ];

        assert_eq!(
            sink.commit_with_attachments(&device, "看看这两个", &paths),
            TextOutcome::Inserted
        );
        assert_eq!(
            sink.commits(),
            vec!["看看这两个\n/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"]
        );

        // Only paths is a valid commit: the composer allows media without text.
        let sink = RecordingTextSink::new();
        sink.commit_with_attachments(&device, "", &paths);
        assert_eq!(
            sink.commits(),
            vec!["/home/me/Downloads/PalmPad/a.png\n/home/me/Downloads/PalmPad/b.pdf"]
        );

        // No attachments keeps the old path byte for byte.
        let sink = RecordingTextSink::new();
        sink.commit_with_attachments(&device, "hello\n", &[]);
        assert_eq!(sink.commits(), vec!["hello\n"]);
    }
}

#[cfg(test)]
mod direct_tests {
    use super::*;
    use palmpad_input::{FocusFingerprint, InputError};
    use std::sync::atomic::AtomicBool;

    #[test]
    fn direct_plan_keeps_the_common_prefix() {
        assert_eq!(direct_plan("", "你好"), (0, "你好".into()));
        assert_eq!(direct_plan("你好", "你好吗"), (0, "吗".into()));
        assert_eq!(direct_plan("你好吗", "你好"), (1, "".into()));
        assert_eq!(direct_plan("abc", "abd"), (1, "d".into()));
        assert_eq!(direct_plan("abc", "abc"), (0, "".into()));
    }

    #[derive(Default)]
    struct RecordingBackend {
        calls: Mutex<Vec<String>>,
        /// When set, mirrors a uinput backend without a Unicode keymap.
        ascii_only: AtomicBool,
    }

    impl InputBackend for RecordingBackend {
        fn can_type(&self, text: &str) -> bool {
            !self.ascii_only.load(Ordering::Relaxed) || text.is_ascii()
        }
        fn inject_text(&self, text: &str, mode: TextMode) -> std::result::Result<(), InputError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("text:{mode:?}:{text}"));
            Ok(())
        }
        fn inject_key(&self, key: &str, modifiers: u8) -> std::result::Result<(), InputError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("key:{key}:{modifiers}"));
            Ok(())
        }
        fn mouse_move(&self, _: i16, _: i16) -> std::result::Result<(), InputError> {
            Ok(())
        }
        fn mouse_button(&self, _: u8, _: bool) -> std::result::Result<(), InputError> {
            Ok(())
        }
        fn scroll(&self, _: i16) -> std::result::Result<(), InputError> {
            Ok(())
        }
        fn clipboard_get_text(&self) -> std::result::Result<String, InputError> {
            Err(InputError::Unsupported)
        }
        fn clipboard_set_text(&self, _: &str) -> std::result::Result<(), InputError> {
            Ok(())
        }
        fn focus(&self) -> std::result::Result<FocusFingerprint, InputError> {
            Err(InputError::Unsupported)
        }
    }

    #[test]
    fn direct_mode_replaces_with_backspaces() {
        let backend = Arc::new(RecordingBackend::default());
        let sink = BackendTextSink::with_mode(backend.clone(), TextMode::Direct);
        let device = Device::new("phone", vec![1u8; 32]);

        assert_eq!(sink.commit(&device, "你好"), TextOutcome::Inserted);
        assert_eq!(sink.commit(&device, "你好吗"), TextOutcome::Inserted);
        assert_eq!(sink.commit(&device, "你好"), TextOutcome::Inserted);

        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec![
                "text:Type:你好".to_string(),
                "text:Type:吗".to_string(),
                "key:backspace:0".to_string(),
            ]
        );
    }

    #[test]
    fn paste_mode_pastes_the_whole_text() {
        let backend = Arc::new(RecordingBackend::default());
        let sink = BackendTextSink::new(backend.clone());
        let device = Device::new("phone", vec![2u8; 32]);
        sink.commit(&device, "hello");
        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec!["text:Paste:hello".to_string()]
        );
    }

    #[test]
    fn type_mode_falls_back_to_paste_for_text_the_backend_cannot_type() {
        let backend = Arc::new(RecordingBackend::default());
        backend.ascii_only.store(true, Ordering::Relaxed);
        let sink = BackendTextSink::with_mode(backend.clone(), TextMode::Type);
        let device = Device::new("phone", vec![4u8; 32]);

        assert_eq!(sink.commit(&device, "前端 UI"), TextOutcome::Inserted);
        assert_eq!(sink.commit(&device, "hello"), TextOutcome::Inserted);
        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec![
                "text:Paste:前端 UI".to_string(),
                "text:Type:hello".to_string()
            ]
        );
    }

    #[test]
    fn direct_mode_falls_back_to_paste_for_an_untypeable_suffix() {
        let backend = Arc::new(RecordingBackend::default());
        backend.ascii_only.store(true, Ordering::Relaxed);
        let sink = BackendTextSink::with_mode(backend.clone(), TextMode::Direct);
        let device = Device::new("phone", vec![5u8; 32]);

        assert_eq!(sink.commit(&device, "你好"), TextOutcome::Inserted);
        assert_eq!(sink.commit(&device, "你好吗"), TextOutcome::Inserted);
        assert_eq!(sink.commit(&device, "你好吗!"), TextOutcome::Inserted);

        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec![
                "text:Paste:你好".to_string(),
                "text:Paste:吗".to_string(),
                "text:Type:!".to_string(),
            ]
        );
    }

    #[test]
    fn mode_switches_without_restarting() {
        let backend = Arc::new(RecordingBackend::default());
        let sink = BackendTextSink::new(backend.clone());
        let device = Device::new("phone", vec![3u8; 32]);

        assert_eq!(sink.mode(), TextMode::Paste);
        sink.commit(&device, "first");
        sink.set_mode(TextMode::Type);
        assert_eq!(sink.mode(), TextMode::Type);
        sink.commit(&device, "second");

        assert_eq!(
            backend.calls.lock().unwrap().clone(),
            vec![
                "text:Paste:first".to_string(),
                "text:Type:second".to_string()
            ]
        );
    }
}
