//! Single-instance guard: a namespaced local socket owned by the first
//! process. A second launch delivers `show` and exits before any server, HUD
//! or tray is created.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{GenericNamespaced, ListenerOptions, Name};

const SOCK_NAME: &str = "palmpad.sock";

fn socket_name() -> anyhow::Result<Name<'static>> {
    Ok(SOCK_NAME.to_ns_name::<GenericNamespaced>()?)
}

/// True when another instance currently accepts the wake-up socket. Unlike
/// [`wake_existing`] this only probes the socket; it does not ask the other
/// instance to show its window.
pub fn owner_alive() -> bool {
    let Ok(name) = socket_name() else {
        return false;
    };
    interprocess::local_socket::Stream::connect(name).is_ok()
}

/// Wait for a previous instance's listener to disappear. Used by the restart
/// replacement: the old process can be gone from `/proc` for a moment before
/// its abstract socket stops accepting connections. Returns `true` when the
/// name is free.
pub fn wait_for_release(timeout: Duration) -> bool {
    let started = Instant::now();
    while owner_alive() {
        if started.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Returns `true` when another instance is alive and has been asked to show
/// its window. The caller must exit immediately.
pub fn wake_existing() -> bool {
    let Ok(name) = socket_name() else {
        return false;
    };
    let mut stream = match interprocess::local_socket::Stream::connect(name) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    stream.write_all(b"show").is_ok()
}

/// Bind the instance socket and handle wake-ups on a background thread.
/// Never returns an error twice: a failure to bind is logged and ignored so a
/// stale socket file cannot brick startup.
pub fn bind(on_show: impl Fn() + Send + 'static) {
    let name = match socket_name() {
        Ok(name) => name,
        Err(error) => {
            tracing::warn!(%error, "cannot format the instance socket name");
            return;
        }
    };
    let listener = match ListenerOptions::new().name(name).create_sync() {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(%error, "cannot bind the single-instance socket");
            return;
        }
    };
    std::thread::Builder::new()
        .name("palmpad-instance".into())
        .spawn(move || {
            while let Ok(mut conn) = listener.accept() {
                let mut buf = [0u8; 16];
                match conn.read(&mut buf) {
                    Ok(n) if &buf[..n] == b"show" => on_show(),
                    Ok(_) => {}
                    Err(error) => tracing::debug!(%error, "instance socket read failed"),
                }
            }
            tracing::warn!("single-instance listener stopped");
        })
        .ok();
}
