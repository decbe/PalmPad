//! Clipboard access through the session's native tool.
//!
//! We spawn `wl-copy`/`wl-paste` on Wayland and `xsel`/`xclip` on X11 instead of
//! linking another clipboard library: the helper owns the selection correctly
//! in both sessions, and a missing tool is reported as an explicit error rather
//! than a silently empty paste.

use std::io::Write;
use std::process::{Command, Stdio};

use crate::{InputError, InputResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardTool {
    Wl,
    Xsel,
    Xclip,
}

impl ClipboardTool {
    /// Pick a tool for the current session. Wayland tools are ignored when no
    /// Wayland display is set (and vice versa) so we do not hang on a socket
    /// that does not exist.
    pub fn detect() -> Option<Self> {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();

        if wayland && has("wl-copy") && has("wl-paste") {
            return Some(Self::Wl);
        }
        if x11 && has("xsel") {
            return Some(Self::Xsel);
        }
        if x11 && has("xclip") {
            return Some(Self::Xclip);
        }
        None
    }

    pub fn get(self) -> InputResult<String> {
        let output = match self {
            Self::Wl => run("wl-paste", &["--no-newline"], None)?,
            Self::Xsel => run("xsel", &["--clipboard", "--output"], None)?,
            Self::Xclip => run("xclip", &["-selection", "clipboard", "-o"], None)?,
        };
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    pub fn set(self, text: &str) -> InputResult<()> {
        let args: &[&str] = match self {
            Self::Wl => &[],
            Self::Xsel => &["--clipboard", "--input"],
            Self::Xclip => &["-selection", "clipboard", "-i"],
        };
        run(
            match self {
                Self::Wl => "wl-copy",
                Self::Xsel => "xsel",
                Self::Xclip => "xclip",
            },
            args,
            Some(text),
        )?;
        Ok(())
    }
}

fn has(binary: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|dir| {
                let candidate = dir.join(binary);
                candidate.is_file()
            })
        })
        .unwrap_or(false)
}

fn run(binary: &str, args: &[&str], stdin: Option<&str>) -> InputResult<Vec<u8>> {
    // `wl-copy`/`xsel` fork a child that keeps owning the selection and may
    // inherit stdout/stderr. Piping those descriptors and calling
    // `wait_with_output()` would then block until the daemon exits, so a write
    // (stdin present) must not capture output at all.
    let capture = stdin.is_none();
    let mut child = Command::new(binary)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|e| InputError::Clipboard(format!("{binary}: {e}")))?;

    if let Some(text) = stdin {
        let mut pipe = child
            .stdin
            .take()
            .ok_or_else(|| InputError::Clipboard("stdin unavailable".into()))?;
        pipe.write_all(text.as_bytes())
            .map_err(|e| InputError::Clipboard(format!("{binary}: {e}")))?;
        drop(pipe);
    }

    if capture {
        let output = child
            .wait_with_output()
            .map_err(|e| InputError::Clipboard(format!("{binary}: {e}")))?;
        if !output.status.success() {
            return Err(InputError::Clipboard(format!(
                "{binary} exited with {}",
                output.status
            )));
        }
        Ok(output.stdout)
    } else {
        let status = child
            .wait()
            .map_err(|e| InputError::Clipboard(format!("{binary}: {e}")))?;
        if !status.success() {
            return Err(InputError::Clipboard(format!(
                "{binary} exited with {status}"
            )));
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn writes_do_not_wait_for_a_forked_child() {
        // `wl-copy`-style helpers fork a child that keeps the selection; the
        // write path must return even if that child inherits the descriptors.
        let start = Instant::now();
        run("/bin/sh", &["-c", "sleep 2 & exit 0"], Some("x")).unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "clipboard write waited for the forked child"
        );
    }

    #[test]
    fn reads_stdout() {
        let output = run("/bin/sh", &["-c", "printf hi"], None).unwrap();
        assert_eq!(output, b"hi");
    }

    #[test]
    fn tool_selection_respects_session() {
        // The test process's own environment is the fixture: we only assert
        // that detection agrees with the display variables, never that a
        // specific tool is installed.
        let tool = ClipboardTool::detect();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        match tool {
            Some(ClipboardTool::Wl) => assert!(wayland),
            Some(ClipboardTool::Xsel | ClipboardTool::Xclip) => assert!(x11),
            None => {
                assert!(!(wayland && has("wl-copy")) && !(x11 && (has("xsel") || has("xclip"))))
            }
        }
    }
}
