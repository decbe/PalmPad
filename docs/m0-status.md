# M0 Status — Toolchain and Spikes

Updated: 2026-12-10 · Workspace: `palmpad/`

## Done

| Item | Result |
|---|---|
| Rust toolchain | Rust 1.100.1, rustfmt + clippy installed via rustup |
| Workspace | 8 crates + web scaffold, `cargo check` clean |
| Protocol core | MessagePack schema + codec, 6 tests |
| Crypto | Noise `XX`/`IK` handshake, lane AEAD, replay/tamper tests, 11 tests |
| Framing | 10-byte pointer frame, 15-byte media frame, 8 tests |
| Contracts | Input/media/ASR/host traits + mocks, 5 tests |
| Server | axum `/health`, 1 test |
| CLI | `palmpad 127.0.0.1:12001` serves `/health` → `{"protocol":1,"service":"palmpad","status":"ok"}` |
| Web | `npm install`, `npm run build` (40.04 kB JS / 2.75 kB CSS), `npm run check` 0 errors |
| Total | **32 tests pass**, `cargo clippy --all-targets -D warnings` clean |

## Local environment

| Dependency | Status |
|---|---|
| Rust | ✅ 1.100.1 |
| Node / npm | ✅ Node 24.22.2 / npm 11.19.1 |
| Linux session | Wayland (`XDG_SESSION_TYPE=wayland`) |
| Clipboard | ✅ `wl-copy` present |
| `/dev/uinput` | ✅ present (`crw-rw---- root input`) |
| PulseAudio `parec` | ❌ absent; PipeWire path must be tested instead |
| Android SDK/NDK | ❌ not configured |
| Xcode | ❌ unavailable (Linux host) |

## Blocked / needs environment

1. **Tauri v2 mobile + cpal + Opus.** Requires Android SDK/NDK and a device;
   iOS requires Xcode/macOS. The contract crates compile, but the mobile spike
   cannot run on this host yet.
2. **sherpa-onnx / whisper.cpp.** No model or runtime installed; the ASR trait
   compiles. The M0 spike must download a small Chinese model and measure first
   token / final latency on this CPU.
3. **Window capture on Wayland.** X11 capture is straightforward; Wayland needs
   the desktop portal + PipeWire. This host is Wayland, so the spike should
   verify the portal path or record it as unavailable.
4. **System audio on PipeWire.** `parec` is absent; use `pw-record`/PipeWire
   monitor or install `pulseaudio-utils`.

## Next actions

1. Install Android SDK/NDK (command-line tools) and create a Tauri v2 mobile
   project; validate `cpal` mic capture + Opus encode + foreground service.
2. Download a small sherpa-onnx Chinese model and run a latency benchmark with a
   synthetic/recorded WAV.
3. Add a Wayland portal capture spike (`xdg-desktop-portal` + PipeWire) and
   record the exact fallback message.
4. Add Rust↔JS cross-vectors for the lane frame and Noise handshake once the web
   crypto module is implemented.

## Commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
