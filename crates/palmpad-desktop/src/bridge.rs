//! Bridges between the server threads and the GPUI main thread.
//!
//! The server side is synchronous and blocking (the Noise handshake calls
//! `approve` inline), so the approver parks a worker thread on a channel. The
//! UI side drains one `async_channel` receiver from a GPUI task — no polling,
//! unlike the WebView shell's 3–4 s interval loops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use palmpad_input::TextMode;
use palmpad_server::{Device, TextOutcome, TextSink};

/// One pairing approval request as the UI renders it.
#[derive(Clone, Debug)]
pub struct PairingRequest {
    pub sas: String,
    pub name: String,
}

/// Events the UI task reacts to. Kept deliberately small: everything else
/// (device lists, counters) stays on pull, and the UI refreshes on explicit
/// invalidation events from this enum.
#[derive(Clone, Debug)]
pub enum UiEvent {
    /// A phone wants to pair; the main window must surface the SAS dialog.
    PairingRequest(PairingRequest),
    /// Live phone input preview for the desktop HUD overlay.
    HudPreview(String),
    /// Something changed that the devices page shows (connect, lease, revoke).
    DevicesChanged,
    /// The control lease changed hands.
    ControlChanged,
    /// Tray menu asked for the main window to come back.
    ShowMain,
    /// Tray check item toggled the desktop HUD switch.
    ToggleInputHudFromTray,
    /// Tray menu asked to restart the shell process.
    RestartApp,
}

pub struct PairingBridge {
    pending: Mutex<Option<Pending>>,
    events: async_channel::Sender<UiEvent>,
}

struct Pending {
    sas: String,
    name: String,
    reply: std::sync::mpsc::Sender<bool>,
}

impl PairingBridge {
    pub fn new(events: async_channel::Sender<UiEvent>) -> Arc<Self> {
        Arc::new(Self {
            pending: Mutex::new(None),
            events,
        })
    }

    /// The request currently awaiting a decision, if any. Used when the UI
    /// (re)loads so a prompt survives a re-render.
    pub fn current(&self) -> Option<PairingRequest> {
        self.pending
            .lock()
            .unwrap()
            .as_ref()
            .map(|pending| PairingRequest {
                sas: pending.sas.clone(),
                name: pending.name.clone(),
            })
    }

    /// Resolve the pending request. Returns whether one existed.
    pub fn decide(&self, approved: bool) -> bool {
        match self.pending.lock().unwrap().take() {
            Some(pending) => pending.reply.send(approved).is_ok(),
            None => false,
        }
    }
}

impl palmpad_server::PairingApprover for PairingBridge {
    fn approve(&self, sas: &str, device_name: &str) -> bool {
        let (sender, receiver) = std::sync::mpsc::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if let Some(previous) = pending.take() {
                // Only one dialog can be answered at a time; the older phone
                // is denied so it can retry instead of hanging 120 s.
                let _ = previous.reply.send(false);
            }
            *pending = Some(Pending {
                sas: sas.to_owned(),
                name: device_name.to_owned(),
                reply: sender,
            });
        }
        // Even if the main window is hidden in the tray, the SAS prompt must
        // be seen within the 120 s pairing window.
        let _ = self
            .events
            .try_send(UiEvent::PairingRequest(PairingRequest {
                sas: sas.to_owned(),
                name: device_name.to_owned(),
            }));
        match receiver.recv_timeout(Duration::from_secs(120)) {
            Ok(approved) => approved,
            Err(RecvTimeoutError::Timeout) => {
                let _ = self.pending.lock().unwrap().take();
                false
            }
            Err(RecvTimeoutError::Disconnected) => false,
        }
    }
}

/// Tracks whether one of the shell's own windows currently owns the keyboard
/// focus. Text is pasted into the focused window, so committing while a
/// PalmPad window is focused silently loses the text.
#[derive(Clone)]
pub struct ShellFocus {
    main: Arc<AtomicBool>,
    hud: Arc<AtomicBool>,
}

impl Default for ShellFocus {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellFocus {
    pub fn new() -> Self {
        Self {
            main: Arc::new(AtomicBool::new(false)),
            hud: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn observe_main(&self, focused: bool) {
        self.main.store(focused, Ordering::SeqCst);
    }

    pub fn observe_hud(&self, focused: bool) {
        self.hud.store(focused, Ordering::SeqCst);
    }

    pub fn blocked(&self) -> bool {
        self.main.load(Ordering::SeqCst) || self.hud.load(Ordering::SeqCst)
    }
}

/// The outermost text sink: mirrors previews into the HUD overlay and blocks
/// commits that would land inside a PalmPad window.
pub struct HudTextSink {
    inner: Arc<dyn TextSink>,
    events: async_channel::Sender<UiEvent>,
    focus: ShellFocus,
}

impl HudTextSink {
    pub fn new(
        inner: Arc<dyn TextSink>,
        events: async_channel::Sender<UiEvent>,
        focus: ShellFocus,
    ) -> Self {
        Self {
            inner,
            events,
            focus,
        }
    }
}

impl TextSink for HudTextSink {
    fn preview(&self, device: &Device, id: &str, text: &str) {
        let _ = self.events.try_send(UiEvent::HudPreview(text.to_owned()));
        self.inner.preview(device, id, text);
    }

    fn commit(&self, device: &Device, text: &str) -> TextOutcome {
        if self.focus.blocked() {
            // The phone keeps the draft on a failed result, so the user can
            // click the target field and send again.
            return TextOutcome::Failed(
                "电脑焦点在 PalmPad 窗口上，请先在电脑上点一下要输入的位置".into(),
            );
        }
        let outcome = self.inner.commit(device, text);
        if !matches!(outcome, TextOutcome::Failed(_)) {
            let _ = self.events.try_send(UiEvent::HudPreview(String::new()));
        }
        outcome
    }

    fn insert_mode(&self) -> Option<TextMode> {
        self.inner.insert_mode()
    }
}
