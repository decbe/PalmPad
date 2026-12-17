//! Restarting the desktop shell without losing the single-instance guard.
//!
//! A GNOME-launched app lives in a transient `app-gnome-*` systemd scope.
//! Spawning the replacement as a plain child and exiting would let systemd
//! tear that scope down (and kill the child) before it starts. The replacement
//! is therefore launched through `systemd-run --user --scope` when the user
//! manager is available, and the old process only exits after the new one has
//! signalled that its startup code is running.
//!
//! The replacement itself inherits `PALMPAD_RESTART_WAIT_PID` and waits for
//! the old process to exit before it tries to take the single-instance socket
//! or bind the server port.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Set on the replacement process: PID of the instance being replaced.
const WAIT_PID_ENV: &str = "PALMPAD_RESTART_WAIT_PID";
/// Set on the replacement process: file it touches once startup code runs.
const READY_FILE_ENV: &str = "PALMPAD_RESTART_READY_FILE";
const WAIT_LIMIT: Duration = Duration::from_secs(10);
const READY_LIMIT: Duration = Duration::from_secs(8);

/// Let the old process know the replacement actually started. This runs before
/// waiting for the old process so the old one can exit without deadlocking.
pub fn mark_replacement_ready() {
    let Some(path) = std::env::var_os(READY_FILE_ENV).map(PathBuf::from) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(&path, b"ready") {
        eprintln!("PalmPad restart: cannot write {}: {error}", path.display());
    } else {
        tracing::info!("replacement acknowledged startup");
    }
}

/// Wait until the process that spawned this replacement has released its
/// sockets. Returns `true` when it is gone; a normal start (no env var) also
/// returns `true` immediately.
pub fn wait_for_predecessor() -> bool {
    let Some(pid) = predecessor_pid() else {
        return true;
    };
    tracing::info!(predecessor = pid, "replacement waiting for the old process");
    let started = Instant::now();
    while process_alive(pid) {
        if started.elapsed() >= WAIT_LIMIT {
            tracing::warn!("previous instance {pid} is still running; continuing");
            return false;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    tracing::info!(predecessor = pid, "old process exited; starting");
    true
}

fn predecessor_pid() -> Option<u32> {
    std::env::var(WAIT_PID_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
}

/// Whether this process was launched as a restart replacement.
pub fn is_replacement() -> bool {
    predecessor_pid().is_some()
}

/// Spawn a fresh copy of this executable and exit the current process.
///
/// Returns an error without exiting when the replacement cannot be started,
/// so the caller can surface it in the console instead of leaving the user
/// with a dead application.
pub fn restart() -> Result<(), String> {
    let executable = executable_path()?;
    let ready_file = std::env::temp_dir().join(format!(
        "palmpad-restart-{}-{}.ready",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&ready_file);

    let mut command = replacement_command(&executable);
    for argument in std::env::args_os().skip(1) {
        // A manual restart should show the console, even if this instance was
        // started in the background by autostart.
        if argument == "--minimized" || argument == "--background" {
            continue;
        }
        command.arg(argument);
    }
    command.env(WAIT_PID_ENV, std::process::id().to_string());
    command.env(READY_FILE_ENV, &ready_file);
    let child = command.spawn().map_err(|error| {
        format!(
            "无法启动新的 PalmPad 进程：{error}{}",
            if uses_systemd() {
                "（systemd-run 不可用，请检查用户 systemd 会话）"
            } else {
                ""
            }
        )
    })?;
    tracing::info!(
        child = child.id(),
        systemd = uses_systemd(),
        "replacement launched"
    );

    // The replacement writes this marker from `run()` before it waits for us.
    // Do not exit until it exists: systemd stops our app scope on exit, and a
    // child that has not entered the new scope yet would be killed with it.
    let started = Instant::now();
    while !ready_file.exists() {
        if started.elapsed() >= READY_LIMIT {
            let _ = std::fs::remove_file(&ready_file);
            return Err("新的 PalmPad 进程未能启动，已取消重启".to_string());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = std::fs::remove_file(&ready_file);

    tracing::info!("replacement PalmPad is running; exiting for restart");
    std::process::exit(0);
}

fn replacement_command(executable: &Path) -> std::process::Command {
    if uses_systemd() {
        let mut command = std::process::Command::new("systemd-run");
        command
            .args(["--user", "--scope", "--quiet", "--collect"])
            .arg("--")
            .arg(executable);
        command
    } else {
        std::process::Command::new(executable)
    }
}

/// Transient scopes are a systemd user-manager feature. The private socket
/// also tells us the app was launched in a scope that would otherwise be
/// stopped together with this process.
fn uses_systemd() -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .map(|runtime| runtime.join("systemd").join("private").exists())
        .unwrap_or(false)
}

fn executable_path() -> Result<PathBuf, String> {
    // AppImages execute from a temporary mount; spawning current_exe() again
    // would race the old mount being torn down. The launcher path in
    // $APPIMAGE re-mounts the same bundle.
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let path = PathBuf::from(appimage);
        if path.is_file() {
            return Ok(path);
        }
    }
    std::env::current_exe().map_err(|error| format!("无法定位 PalmPad 可执行文件：{error}"))
}

#[cfg(target_os = "linux")]
fn process_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // The process name is parenthesised and may itself contain spaces or
    // parentheses; the state character follows the final ')'.
    let state = stat
        .rfind(')')
        .and_then(|end| stat[end + 1..].split_whitespace().next())
        .and_then(|state| state.chars().next());
    !matches!(state, Some('Z' | 'X' | 'x'))
}

#[cfg(not(target_os = "linux"))]
fn process_alive(_pid: u32) -> bool {
    // The GPUI shell is packaged for Linux; other builds get a short grace
    // period instead of reading a platform-specific process table.
    std::thread::sleep(Duration::from_millis(300));
    false
}
