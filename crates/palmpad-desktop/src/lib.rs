//! PalmPad desktop shell.
//!
//! The shell owns the Rust server in-process: it serves the PWA for phones,
//! shows the pairing QR, asks the local user to approve new devices, and
//! edits device scopes. A system-tray icon keeps the server resident while
//! the window is hidden; the desktop input HUD mirrors phone drafts.

pub mod app;
pub mod bridge;
pub mod platform;
pub mod restart;
pub mod runtime;
pub mod single_instance;
pub mod tray;
pub mod ui;

/// The process entry point: single-instance guard, server assembly, then the
/// GPUI main loop.
pub fn run() -> anyhow::Result<()> {
    app::run()
}
