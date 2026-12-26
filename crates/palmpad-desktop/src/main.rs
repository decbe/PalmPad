//! PalmPad desktop console — pure Rust + GPUI.
//!
//! The shell owns the Rust server in-process: it serves the PWA for phones,
//! shows the pairing QR, asks the local user to approve new devices, and
//! edits device scopes. A system-tray icon keeps the server resident while
//! the window is hidden; the desktop input HUD mirrors phone drafts.

// Release builds on Windows are GUI apps: don't allocate a console window for
// an app launched from Explorer or the packaged launcher.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    if let Err(error) = palmpad_desktop::run() {
        eprintln!("error while running PalmPad: {error:#}");
        std::process::exit(1);
    }
}
