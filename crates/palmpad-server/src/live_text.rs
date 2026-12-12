//! Live text mirroring sessions.
//!
//! A session is bound to one concrete accessible field, not to an application.
//! It only writes while the field is focused, readable, has no selection and
//! the caret is at the end; every write is read back and the observed value
//! (not the intended one) becomes the new baseline. Any mismatch pauses the
//! session and asks the phone to choose.
//!
//! The worker thread lives here rather than on the WebSocket lane: a paste
//! takes ~300 ms and accessibility reads are blocking, so the control lane
//! only enqueues previews.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use palmpad_core::{
    ControlMessage, TextSync, TextSyncState, TextTargetInfo, TextTargetStatus, TextTargetValue,
};
use palmpad_input::{
    FieldAccess, FieldInfo, FieldList, FieldSnapshot, InputBackend, InputError, TextMode,
    MAX_FIELD_TEXT,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::devices::Device;
use crate::text::TextSink;

const POLL_INTERVAL: Duration = Duration::from_millis(400);
const COMPOSING_TIMEOUT: Duration = Duration::from_secs(2);
const READ_BACK_TIMEOUT: Duration = Duration::from_millis(700);
const READ_BACK_STEP: Duration = Duration::from_millis(50);
const FINISH_TIMEOUT: Duration = Duration::from_secs(8);
/// End a session that saw no phone input for this long; the already-written
/// text is kept. A phone that vanished without a clean disconnect must not
/// hold the field (or the "one session per host" slot) forever.
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const LIST_VALUE_SNIPPET: usize = 120;

type Notifier = Arc<dyn Fn(&str, ControlMessage) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveFinish {
    Keep,
    Restore,
    Clear { force: bool },
}

#[derive(Debug, Clone)]
pub struct BindResult {
    pub status: TextTargetStatus,
    pub live_id: Option<String>,
    pub target: Option<TextTargetInfo>,
    pub detail: Option<String>,
}

impl BindResult {
    fn failed(status: TextTargetStatus, detail: impl Into<String>) -> Self {
        Self {
            status,
            live_id: None,
            target: None,
            detail: Some(detail.into()),
        }
    }
}

enum Cmd {
    Preview {
        seq: u32,
        text: String,
        composing: bool,
    },
    Finish {
        mode: LiveFinish,
        reply: std::sync::mpsc::Sender<Result<bool, String>>,
    },
}

struct WorkerHandle {
    device: String,
    tx: std::sync::mpsc::Sender<Cmd>,
    join: Option<thread::JoinHandle<()>>,
    last_active: Instant,
}

#[derive(Default)]
struct Inner {
    by_device: HashMap<String, String>,
    workers: HashMap<String, WorkerHandle>,
}

pub struct LiveText {
    backend: Arc<dyn InputBackend>,
    /// Read for the configured insert mode; live writes obey the same setting
    /// as commit-time insertion.
    sink: Arc<dyn TextSink>,
    inner: Mutex<Inner>,
    notifier: Arc<Mutex<Option<Notifier>>>,
    next: AtomicU64,
}

impl LiveText {
    pub fn new(backend: Arc<dyn InputBackend>, sink: Arc<dyn TextSink>) -> Self {
        Self {
            backend,
            sink,
            inner: Mutex::new(Inner::default()),
            notifier: Arc::new(Mutex::new(None)),
            next: AtomicU64::new(1),
        }
    }

    /// Called by the desktop shell / CLI after the server state is created.
    pub fn set_notifier(&self, notifier: Notifier) {
        *self.notifier.lock().unwrap() = Some(notifier);
    }

    /// Bind `draft` to the focused field, or to a field id from a recent list.
    pub fn bind(&self, device: &Device, _draft: &str, field: Option<&str>) -> BindResult {
        let Some(access) = self.backend.field_access() else {
            return BindResult::failed(
                TextTargetStatus::Unsupported,
                "this computer cannot identify input fields",
            );
        };
        let snapshot = match field {
            Some(id) => match access.focus(id) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    return BindResult::failed(TextTargetStatus::Failed, error.to_string())
                }
            },
            None => match access.focused() {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    let status = match error {
                        InputError::Focus(_) => TextTargetStatus::NeedsFocus,
                        InputError::Unsupported => TextTargetStatus::Unsupported,
                        _ => TextTargetStatus::Failed,
                    };
                    return BindResult::failed(status, error.to_string());
                }
            },
        };
        if snapshot.info.secure {
            return BindResult::failed(
                TextTargetStatus::Unsupported,
                "password fields are not mirrored live",
            );
        }
        if !snapshot.info.editable {
            return BindResult::failed(
                TextTargetStatus::NeedsFocus,
                "the focused element is not an editable field",
            );
        }

        // One live session per host. Re-binding the same device replaces its
        // old session; another device gets `busy`.
        {
            let mut inner = self.inner.lock().unwrap();
            self.prune_idle(&mut inner);
            if let Some((owner, _)) = inner.by_device.iter().find(|(id, _)| *id != &device.id) {
                return BindResult::failed(
                    TextTargetStatus::Busy,
                    format!("another device is already mirroring text ({owner})"),
                );
            }
            if let Some(old) = inner.by_device.remove(&device.id) {
                if let Some(worker) = inner.workers.remove(&old) {
                    let _ = worker.tx.send(Cmd::Finish {
                        mode: LiveFinish::Keep,
                        reply: std::sync::mpsc::channel().0,
                    });
                }
            }
        }

        let value = snapshot.info.value.clone();
        let value_too_long = snapshot.info.value_chars() > MAX_FIELD_TEXT;
        let live = snapshot.live_capable() && !value_too_long;
        let seed = value.clone().unwrap_or_default();
        let target = TextTargetInfo {
            app: snapshot.app.app.clone(),
            title: snapshot.app.title.clone(),
            role: Some(snapshot.info.role.clone()),
            label: snapshot.info.label.clone(),
            value: if live || snapshot.readable {
                value.clone()
            } else {
                None
            },
            secure: snapshot.info.secure,
            live,
            readable: snapshot.readable,
            caret_at_end: snapshot.caret_at_end(),
            has_selection: snapshot.has_selection(),
        };
        let detail = if !live {
            Some(if value_too_long {
                "input field content is too long for live mirroring".to_string()
            } else if !snapshot.readable {
                "this field does not expose its value".to_string()
            } else if snapshot.has_selection() {
                "clear the selection and put the caret at the end to mirror live".to_string()
            } else if !snapshot.caret_at_end() {
                "put the caret at the end of the field to mirror live".to_string()
            } else {
                "this field is monitor-only".to_string()
            })
        } else {
            None
        };

        let live_id = format!(
            "L{}-{}",
            unix_millis(),
            self.next.fetch_add(1, Ordering::Relaxed)
        );
        let session = Session {
            live_id: live_id.clone(),
            device: device.id.clone(),
            field_id: snapshot.info.id.clone(),
            live,
            preferred: self.sink.insert_mode().unwrap_or(TextMode::Paste),
            base_text: seed.clone(),
            observed_text: seed.clone(),
            desired_text: seed,
            last_seq: 0,
            state: TextSyncState::Syncing,
            composing_until: None,
            last_phone_input: Instant::now(),
            last_pushed: None,
            focus_return_notified: false,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let backend = self.backend.clone();
        let notifier = self.notifier.clone();
        let join = thread::Builder::new()
            .name(format!("palmpad-live-{}", device.id))
            .spawn(move || worker_loop(backend, notifier, session, rx));
        let join = match join {
            Ok(join) => join,
            Err(error) => {
                return BindResult::failed(
                    TextTargetStatus::Failed,
                    format!("cannot start live text worker: {error}"),
                )
            }
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.by_device.insert(device.id.clone(), live_id.clone());
            inner.workers.insert(
                live_id.clone(),
                WorkerHandle {
                    device: device.id.clone(),
                    tx,
                    join: Some(join),
                    last_active: Instant::now(),
                },
            );
        }
        BindResult {
            status: TextTargetStatus::Bound,
            live_id: Some(live_id),
            target: Some(target),
            detail,
        }
    }

    pub fn fields(&self) -> Result<FieldList, String> {
        let Some(access) = self.backend.field_access() else {
            return Err("this computer cannot identify input fields".into());
        };
        access.list().map_err(|error| error.to_string())
    }

    /// The live session currently bound to this device, if any.
    pub fn active_for(&self, device_id: &str) -> Option<String> {
        let mut inner = self.inner.lock().unwrap();
        self.prune_idle(&mut inner);
        inner.by_device.get(device_id).cloned()
    }

    /// Enqueue a preview. Returns false when the session is stale.
    pub fn preview(
        &self,
        device: &Device,
        live_id: &str,
        seq: u32,
        text: &str,
        composing: bool,
    ) -> bool {
        let mut inner = self.inner.lock().unwrap();
        self.prune_idle(&mut inner);
        let Some(worker) = inner.workers.get_mut(live_id) else {
            return false;
        };
        if worker.device != device.id {
            return false;
        }
        worker.last_active = Instant::now();
        worker
            .tx
            .send(Cmd::Preview {
                seq,
                text: text.to_owned(),
                composing,
            })
            .is_ok()
    }

    /// Finalize a session. `Ok(true)` means the field was cleared and the
    /// Direct-mode memory must be reset before the normal commit runs.
    pub fn finish(&self, device: &Device, live_id: &str, mode: LiveFinish) -> Result<bool, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        {
            let mut inner = self.inner.lock().unwrap();
            self.prune_idle(&mut inner);
            let Some(worker) = inner.workers.get(live_id) else {
                return Err("live session is no longer active".into());
            };
            if worker.device != device.id {
                return Err("live session belongs to another device".into());
            }
            worker
                .tx
                .send(Cmd::Finish { mode, reply: tx })
                .map_err(|_| "live session worker stopped".to_string())?;
        }
        let result = rx
            .recv_timeout(FINISH_TIMEOUT)
            .map_err(|_| "live session did not finish in time".to_string())?;
        match result {
            Ok(cleared) => {
                self.remove(live_id);
                Ok(cleared)
            }
            Err(error) => Err(error),
        }
    }

    pub fn cancel(&self, device: &Device, live_id: &str, restore: bool) -> Result<(), String> {
        let mode = if restore {
            LiveFinish::Restore
        } else {
            LiveFinish::Keep
        };
        self.finish(device, live_id, mode).map(|_| ())
    }

    /// Drop every session owned by a disconnected device. Text already in the
    /// target is kept; the phone is gone, so no events are pushed.
    pub fn end_device(&self, device_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        let Some(live_id) = inner.by_device.remove(device_id) else {
            return;
        };
        if let Some(worker) = inner.workers.remove(&live_id) {
            let (reply, _rx) = std::sync::mpsc::channel();
            let _ = worker.tx.send(Cmd::Finish {
                mode: LiveFinish::Keep,
                reply,
            });
            // The worker owns the session and will exit after handling Keep;
            // do not join a thread that may be in the middle of a paste.
        }
    }

    /// End sessions that saw no phone input for `IDLE_TIMEOUT`. Text already
    /// written is kept; the phone is told the session ended.
    fn prune_idle(&self, inner: &mut Inner) {
        let now = Instant::now();
        let idle: Vec<String> = inner
            .workers
            .iter()
            .filter(|(_, worker)| now.duration_since(worker.last_active) >= IDLE_TIMEOUT)
            .map(|(live_id, _)| live_id.clone())
            .collect();
        for live_id in idle {
            if let Some(worker) = inner.workers.remove(&live_id) {
                push_state(
                    &self.notifier,
                    &worker.device,
                    &live_id,
                    TextSyncState::Ended,
                    Some("live sync timed out after inactivity"),
                );
                if inner.by_device.get(&worker.device).map(String::as_str) == Some(live_id.as_str())
                {
                    inner.by_device.remove(&worker.device);
                }
                let (reply, _rx) = std::sync::mpsc::channel();
                let _ = worker.tx.send(Cmd::Finish {
                    mode: LiveFinish::Keep,
                    reply,
                });
            }
        }
    }

    fn remove(&self, live_id: &str) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(worker) = inner.workers.remove(live_id) {
            if inner.by_device.get(&worker.device) == Some(&live_id.to_owned()) {
                inner.by_device.remove(&worker.device);
            }
            if let Some(join) = worker.join {
                let _ = join.join();
            }
        }
    }
}

struct Session {
    live_id: String,
    device: String,
    field_id: String,
    live: bool,
    /// Commit-time insertion setting captured at bind; a rebind picks up a
    /// changed setting.
    preferred: TextMode,
    base_text: String,
    observed_text: String,
    desired_text: String,
    last_seq: u32,
    state: TextSyncState,
    composing_until: Option<Instant>,
    last_phone_input: Instant,
    last_pushed: Option<TextSyncState>,
    focus_return_notified: bool,
}

impl Session {
    fn on_preview(&mut self, seq: u32, text: String, composing: bool) {
        if seq <= self.last_seq {
            return;
        }
        self.last_seq = seq;
        self.desired_text = text;
        self.last_phone_input = Instant::now();
        self.composing_until = if composing {
            Some(Instant::now() + COMPOSING_TIMEOUT)
        } else {
            None
        };
    }

    fn composing(&self) -> bool {
        self.composing_until
            .map(|until| until > Instant::now())
            .unwrap_or(false)
    }

    fn phone_idle(&self) -> bool {
        self.desired_text == self.observed_text
    }

    fn apply(&mut self, backend: &Arc<dyn InputBackend>, notifier: &Arc<Mutex<Option<Notifier>>>) {
        if !self.live
            || self.state != TextSyncState::Syncing
            || self.composing()
            || self.desired_text == self.observed_text
        {
            return;
        }
        let Some(access) = backend.field_access() else {
            self.pause(
                notifier,
                TextSyncState::PausedUnsupported,
                "a11y unavailable",
            );
            return;
        };
        let snapshot = match access.snapshot(&self.field_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.pause(notifier, TextSyncState::TargetLost, error.to_string());
                return;
            }
        };
        if !snapshot.info.focused {
            self.pause(notifier, TextSyncState::PausedFocus, "target lost focus");
            return;
        }
        if snapshot.info.secure || !snapshot.readable {
            self.pause(
                notifier,
                TextSyncState::PausedUnsupported,
                "target value is not readable",
            );
            return;
        }
        if snapshot.has_selection() || !snapshot.caret_at_end() {
            self.pause(
                notifier,
                TextSyncState::PausedCaret,
                "caret moved or a selection is active",
            );
            return;
        }
        let Some(observed) = snapshot.info.value.clone() else {
            self.pause(
                notifier,
                TextSyncState::PausedUnsupported,
                "target value is not readable",
            );
            return;
        };
        if observed != self.observed_text {
            if self.phone_idle() {
                self.adopt(notifier, &observed);
            } else {
                // Track the observed value so the poll loop does not push the
                // same conflict value every interval.
                self.observed_text = observed.clone();
                self.pause(
                    notifier,
                    TextSyncState::PausedConflict,
                    "the computer edited the field",
                );
                push_value(notifier, &self.device, &self.live_id, &observed);
            }
            return;
        }

        let (backspaces, suffix) = diff(&observed, &self.desired_text);
        if backspaces == 0 && suffix.is_empty() {
            self.observed_text = observed;
            return;
        }
        let mode = write_mode(backend, &suffix, self.preferred);
        if let Err(error) = apply_diff(backend, backspaces, &suffix, mode) {
            self.pause(
                notifier,
                TextSyncState::PausedUnsupported,
                format!("target rejected input: {error}"),
            );
            return;
        }
        match read_back(access, &self.field_id, &self.desired_text, &observed) {
            ReadBack::Matched(value) => {
                self.observed_text = value;
                self.last_pushed = None;
            }
            ReadBack::Unchanged => {
                self.pause(
                    notifier,
                    TextSyncState::PausedUnsupported,
                    "the application did not accept the input",
                );
            }
            ReadBack::Rewritten(value) => {
                // Autocorrect/formatting: accept what the app actually has.
                self.adopt(notifier, &value);
            }
            ReadBack::Lost(error) => {
                self.pause(notifier, TextSyncState::TargetLost, error);
            }
        }
    }

    fn poll(&mut self, backend: &Arc<dyn InputBackend>, notifier: &Arc<Mutex<Option<Notifier>>>) {
        let Some(access) = backend.field_access() else {
            self.pause(
                notifier,
                TextSyncState::PausedUnsupported,
                "a11y unavailable",
            );
            return;
        };
        let snapshot = match access.snapshot(&self.field_id) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.pause(notifier, TextSyncState::TargetLost, error.to_string());
                return;
            }
        };
        if !snapshot.info.focused {
            if self.state != TextSyncState::PausedFocus {
                self.pause(notifier, TextSyncState::PausedFocus, "target lost focus");
            }
            self.focus_return_notified = false;
            return;
        }
        if self.state == TextSyncState::PausedFocus && !self.focus_return_notified {
            self.focus_return_notified = true;
            push_state(
                notifier,
                &self.device,
                &self.live_id,
                TextSyncState::PausedFocus,
                Some("the target is focused again; tap continue"),
            );
        }

        let Some(observed) = snapshot.info.value.clone() else {
            if self.state == TextSyncState::Syncing {
                self.pause(
                    notifier,
                    TextSyncState::PausedUnsupported,
                    "target value is not readable",
                );
            }
            return;
        };
        if self.state == TextSyncState::Syncing
            && self.live
            && (snapshot.has_selection() || !snapshot.caret_at_end())
        {
            self.pause(
                notifier,
                TextSyncState::PausedCaret,
                "caret moved or a selection is active",
            );
            return;
        }
        if observed == self.observed_text {
            return;
        }
        // The field changed under us. Decide before rebasing: the phone is
        // idle only when its desired text equals the previously applied value.
        let idle = self.phone_idle();
        // Record the observed value even while paused so the poll loop reports
        // a value once, not on every tick; the phone's draft is untouched until
        // the user decides.
        self.observed_text = observed.clone();
        if self.state == TextSyncState::Syncing && idle {
            self.adopt(notifier, &observed);
        } else {
            if self.state == TextSyncState::Syncing {
                self.pause(
                    notifier,
                    TextSyncState::PausedConflict,
                    "the computer edited the field",
                );
            }
            push_value(notifier, &self.device, &self.live_id, &observed);
        }
    }

    fn adopt(&mut self, notifier: &Arc<Mutex<Option<Notifier>>>, value: &str) {
        self.observed_text = value.to_owned();
        self.desired_text = value.to_owned();
        self.base_text = value.to_owned();
        push_value(notifier, &self.device, &self.live_id, value);
    }

    fn pause(
        &mut self,
        notifier: &Arc<Mutex<Option<Notifier>>>,
        state: TextSyncState,
        detail: impl Into<String>,
    ) {
        if self.state == state && self.last_pushed == Some(state) {
            return;
        }
        self.state = state;
        self.last_pushed = Some(state);
        let detail: String = detail.into();
        push_state(notifier, &self.device, &self.live_id, state, Some(&detail));
    }

    fn finish(
        &mut self,
        backend: &Arc<dyn InputBackend>,
        mode: LiveFinish,
    ) -> Result<bool, String> {
        match mode {
            LiveFinish::Keep => Ok(false),
            LiveFinish::Restore => {
                if !self.live {
                    return Ok(false);
                }
                self.rewrite_field(backend, &self.base_text.clone())?;
                Ok(false)
            }
            LiveFinish::Clear { force } => {
                if !self.live {
                    // Monitor-only sessions still verify that the bound field
                    // is focused before the normal commit runs.
                    let Some(access) = backend.field_access() else {
                        return Err("a11y unavailable".into());
                    };
                    let snapshot = access
                        .snapshot(&self.field_id)
                        .map_err(|error| error.to_string())?;
                    if !snapshot.info.focused {
                        return Err("the bound field is no longer focused".into());
                    }
                    return Ok(false);
                }
                if self.state != TextSyncState::Syncing && !force {
                    return Err(
                        "live sync is paused; choose overwrite or rebind before sending".into(),
                    );
                }
                self.rewrite_field(backend, "")?;
                Ok(true)
            }
        }
    }

    /// Rewrite the field to exactly `target`, verifying identity, focus,
    /// caret and read-back. Used by commit-clear and restore.
    fn rewrite_field(
        &mut self,
        backend: &Arc<dyn InputBackend>,
        target: &str,
    ) -> Result<(), String> {
        let Some(access) = backend.field_access() else {
            return Err("a11y unavailable".into());
        };
        let snapshot = access
            .snapshot(&self.field_id)
            .map_err(|error| error.to_string())?;
        if !snapshot.info.focused {
            return Err("the bound field is no longer focused".into());
        }
        if snapshot.info.secure || !snapshot.readable {
            return Err("the bound field value is not readable".into());
        }
        if snapshot.has_selection() || !snapshot.caret_at_end() {
            return Err("put the caret at the end of the field and clear the selection".into());
        }
        let observed = snapshot.info.value.unwrap_or_default();
        let (backspaces, suffix) = diff(&observed, target);
        if backspaces == 0 && suffix.is_empty() {
            return Ok(());
        }
        let mode = write_mode(backend, &suffix, self.preferred);
        apply_diff(backend, backspaces, &suffix, mode).map_err(|error| error.to_string())?;
        match read_back(access, &self.field_id, target, &observed) {
            ReadBack::Matched(value) => {
                self.observed_text = value;
                Ok(())
            }
            ReadBack::Unchanged | ReadBack::Rewritten(_) => {
                Err("the application did not accept the replacement, or rewrote it".into())
            }
            ReadBack::Lost(error) => Err(error),
        }
    }
}

enum ReadBack {
    Matched(String),
    Unchanged,
    Rewritten(String),
    Lost(String),
}

fn read_back(access: &dyn FieldAccess, field_id: &str, expected: &str, previous: &str) -> ReadBack {
    let deadline = Instant::now() + READ_BACK_TIMEOUT;
    loop {
        match access.snapshot(field_id) {
            Ok(snapshot) => {
                let value = snapshot.info.value.unwrap_or_default();
                if value == expected {
                    return ReadBack::Matched(value);
                }
                if Instant::now() >= deadline {
                    if value == previous {
                        return ReadBack::Unchanged;
                    }
                    return ReadBack::Rewritten(value);
                }
            }
            Err(error) => return ReadBack::Lost(error.to_string()),
        }
        thread::sleep(READ_BACK_STEP);
    }
}

/// Common-prefix diff in grapheme clusters. The live path only edits the end
/// of the field, so everything after the common prefix is retyped.
fn diff(previous: &str, next: &str) -> (usize, String) {
    let previous: Vec<&str> = previous.graphemes(true).collect();
    let next: Vec<&str> = next.graphemes(true).collect();
    let prefix = previous
        .iter()
        .zip(next.iter())
        .take_while(|(left, right)| left == right)
        .count();
    let backspaces = previous.len().saturating_sub(prefix);
    let suffix = next[prefix..].concat();
    (backspaces, suffix)
}

fn write_mode(backend: &Arc<dyn InputBackend>, suffix: &str, preferred: TextMode) -> TextMode {
    if matches!(preferred, TextMode::Type | TextMode::Direct)
        && !suffix.is_empty()
        && suffix.is_ascii()
        && backend.can_type(suffix)
    {
        TextMode::Type
    } else {
        TextMode::Paste
    }
}

fn apply_diff(
    backend: &Arc<dyn InputBackend>,
    backspaces: usize,
    suffix: &str,
    mode: TextMode,
) -> Result<(), InputError> {
    for _ in 0..backspaces {
        backend.inject_key("backspace", 0)?;
    }
    if !suffix.is_empty() {
        backend.inject_text(suffix, mode)?;
    }
    Ok(())
}

fn push_state(
    notifier: &Arc<Mutex<Option<Notifier>>>,
    device: &str,
    live_id: &str,
    state: TextSyncState,
    detail: Option<&str>,
) {
    let message = ControlMessage::TextSync(TextSync {
        live_id: live_id.to_owned(),
        state,
        detail: detail.map(str::to_owned),
    });
    push(notifier, device, message);
}

fn push_value(notifier: &Arc<Mutex<Option<Notifier>>>, device: &str, live_id: &str, text: &str) {
    let message = ControlMessage::TextTargetValue(TextTargetValue {
        live_id: live_id.to_owned(),
        text: text.to_owned(),
        at: unix_millis(),
    });
    push(notifier, device, message);
}

fn push(notifier: &Arc<Mutex<Option<Notifier>>>, device: &str, message: ControlMessage) {
    if let Some(notifier) = notifier.lock().unwrap().as_ref() {
        notifier(device, message);
    }
}

fn worker_loop(
    backend: Arc<dyn InputBackend>,
    notifier: Arc<Mutex<Option<Notifier>>>,
    mut session: Session,
    rx: std::sync::mpsc::Receiver<Cmd>,
) {
    loop {
        match rx.recv_timeout(POLL_INTERVAL) {
            Ok(Cmd::Preview {
                seq,
                text,
                composing,
            }) => {
                session.on_preview(seq, text, composing);
                // Latest wins: previews that arrived while the previous write
                // was in flight collapse into the newest one.
                while let Ok(command) = rx.try_recv() {
                    match command {
                        Cmd::Preview {
                            seq,
                            text,
                            composing,
                        } => session.on_preview(seq, text, composing),
                        Cmd::Finish { mode, reply } => {
                            let _ = reply.send(session.finish(&backend, mode));
                            return;
                        }
                    }
                }
                session.apply(&backend, &notifier);
            }
            Ok(Cmd::Finish { mode, reply }) => {
                let result = session.finish(&backend, mode);
                let stop = result.is_ok();
                let _ = reply.send(result);
                if stop {
                    return;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                session.poll(&backend, &notifier);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Map a platform field list into the wire shape, trimming values and hiding
/// password contents.
pub fn wire_field_list(
    list: FieldList,
) -> (String, Option<String>, Vec<palmpad_core::TextFieldInfo>) {
    let fields = list.fields.into_iter().map(wire_field).collect();
    (list.app.app, list.app.title, fields)
}

fn wire_field(field: FieldInfo) -> palmpad_core::TextFieldInfo {
    let value = if field.secure {
        None
    } else {
        field.value.map(|value| {
            let mut snippet: String = value.chars().take(LIST_VALUE_SNIPPET).collect();
            if value.chars().count() > LIST_VALUE_SNIPPET {
                snippet.push('…');
            }
            snippet
        })
    };
    palmpad_core::TextFieldInfo {
        id: field.id,
        role: field.role,
        label: field.label,
        value,
        focused: field.focused,
        secure: field.secure,
    }
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Expose the current target description for diagnostics.
pub fn target_from_snapshot(snapshot: &FieldSnapshot, live: bool) -> TextTargetInfo {
    TextTargetInfo {
        app: snapshot.app.app.clone(),
        title: snapshot.app.title.clone(),
        role: Some(snapshot.info.role.clone()),
        label: snapshot.info.label.clone(),
        value: snapshot.info.value.clone(),
        secure: snapshot.info.secure,
        live,
        readable: snapshot.readable,
        caret_at_end: snapshot.caret_at_end(),
        has_selection: snapshot.has_selection(),
    }
}
