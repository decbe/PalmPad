//! Linux audio capture. Window capture was removed with the preview feature.

use std::sync::OnceLock;

#[cfg(feature = "audio")]
mod audio;
mod virtual_mic;

#[cfg(feature = "audio")]
pub use audio::{CommandAudioFactory, CommandSource};
pub use virtual_mic::PipeWireVirtualMic;

/// Whether `pw-cat`/`pw-record` on this host accepts `--raw`.
///
/// PipeWire 1.4 (Debian testing, Arch, …) requires `--raw` to stream raw PCM
/// from stdin/stdout and otherwise hands `-` to sndfile. PipeWire 1.0.x
/// (Ubuntu 24.04) always streams raw PCM for `-` and rejects `--raw` as an
/// unknown option, so probe `--help` once instead of hardcoding either style.
pub(crate) fn pw_supports_raw_flag(tool: &str) -> bool {
    static PW_CAT: OnceLock<bool> = OnceLock::new();
    static PW_RECORD: OnceLock<bool> = OnceLock::new();
    let slot = match tool {
        "pw-record" => &PW_RECORD,
        _ => &PW_CAT,
    };
    *slot.get_or_init(|| {
        let Ok(output) = std::process::Command::new(tool).arg("--help").output() else {
            return false;
        };
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        text.contains("--raw")
    })
}
