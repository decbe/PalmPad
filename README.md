# PalmPad

**Turn your phone into a trackpad, keyboard, and audio endpoint for your computer.**

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Protocol v6](https://img.shields.io/badge/protocol-v6-blue.svg)](docs/protocol.md)
[![Platform: Linux · Windows · macOS](https://img.shields.io/badge/platform-Linux%20%7C%20Windows%20%7C%20macOS-lightgrey.svg)](#platform-support)

<p align="center">
  <img src="docs/assets/showcase.png" alt="PalmPad desktop console and phone PWA" width="900">
</p>

<p align="center">
  <a href="README.zh-CN.md">中文文档</a> ·
  <a href="#features">Features</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="docs/protocol.md">Protocol</a> ·
  <a href="docs/security.md">Security</a>
</p>

---

PalmPad pairs a phone with a PC over the local network. The phone's browser becomes a multi-touch trackpad, a text/dictation input method, a system-audio speaker, a microphone for the PC, and a remote screen viewer — all over one encrypted Noise IK connection. A native Rust desktop console manages pairing, permissions, settings, and diagnostics; no cloud service, account, or API key is involved.

> **Demo video**: [Add a short screen recording here (GIF/MP4 under `docs/assets/`) showing pairing → typing → touchpad → screen share.]

## Features

- **Trackpad** — full-screen multi-touch: sub-pixel pointer motion with acceleration and inertia, tap to click, long-press for right click, two-finger scroll (vertical and horizontal), pinch as Ctrl+wheel, three/four-finger swipes for Alt+Tab and navigation. Palm-sized contacts are ignored.
- **Text input** — type or dictate on the phone and commit to the PC's focused field through clipboard paste, Unicode key injection, or direct insertion. Attachments (images, files) are uploaded and inserted as paths.
- **Audio** — hear the PC's system audio on the phone, or use the phone as the PC's microphone via a virtual PipeWire source (Linux). WebRTC/Opus is the primary transport with an encrypted WebSocket Opus fallback.
- **Screen sharing** — view the PC desktop on the phone with H.264 over WebRTC (xdg-desktop-portal ScreenCast + PipeWire on Linux), with a WebSocket video fallback.
- **App shortcuts & commands** — expose selected PC apps to the phone's shortcut row and trigger predefined keyboard shortcuts.
- **Auto discovery** — mDNS, UDP beacon, and /24 scan find the PC on the LAN. Pairing uses a 6-digit SAS code; paired devices reconnect automatically.
- **Privacy by design** — per-device permission scopes (`text`, `pointer`, `files`, `audio`, `mic`, `asr`, `video`, `apps`, `commands`), revocable at any time; all traffic is encrypted; diagnostics produce redacted reports.

## Quick Start

### 1. Install the desktop console

**Linux (Debian/Ubuntu):**

```bash
# Download the latest .deb from Releases, then:
sudo apt install ./palm-pad_*.deb
```

On Wayland, input injection needs `uinput`; the deb package configures it automatically. When running from source, see [Linux input setup](docs/linux-input.md).

**Windows:** download `PalmPad_*_win64.zip` from Releases (or the package workflow artifacts), extract it, and run `PalmPad.cmd`.

**macOS (Apple Silicon):** download `PalmPad_*_arm64.dmg` from Releases (or the package workflow artifacts), drag PalmPad to Applications, then right-click → Open on first launch (ad-hoc signed, not notarized).

**From source:**

```bash
git clone https://github.com/decbe/PalmPad.git
cd PalmPad
cargo build --release -p palmpad-desktop
# Or build the full bundle:
scripts/build-bundle.sh deb          # Linux .deb
scripts/build-windows-bundle.ps1     # Windows zip (PowerShell on Windows)
scripts/build-macos-bundle.sh        # macOS .app/.dmg (on macOS)
```

See [packaging.md](docs/packaging.md) for bundle build and verification details on all platforms.

### 2. Pair your phone

1. Launch PalmPad on the computer. The console shows a QR code and a 120-second token.
2. On the **same Wi-Fi**, open the displayed `http://<pc-ip>:12000` URL (or scan the QR) in your phone's browser. Safari on iPhone requires HTTPS for microphone features — see [LAN HTTPS](docs/https-lan.md).
3. Confirm the same 6-digit code on both devices.
4. Grant the permissions you want; all scopes are open by default and can be tightened per device later.

The phone client is a PWA — nothing to install from an app store. Native mobile shells live under `apps/mobile/` for future M1/M2 work.

## Platform Support

| Platform | Desktop console | Input injection | Audio mic | Screen capture |
|---|---|---|---|---|
| Linux (X11/XWayland) | ✅ | XTEST | ✅ PipeWire | ✅ portal |
| Linux (Wayland) | ✅ | uinput | ✅ PipeWire | ✅ portal |
| Windows | ✅ | SendInput | ⚠️ in progress | ✅ DXGI + OpenH264 |
| macOS | ✅ | CGEvent | ⚠️ in progress | ⚠️ in progress |

Windows and macOS backends are compile-checked but need real-device acceptance. See [platform-matrix.md](docs/platform-matrix.md).

## Architecture

```
Phone (Svelte 5 PWA)  ──Noise IK / MessagePack──▶  PalmPad desktop console (GPUI)
        │                                               │
        └── WebRTC / WS media ◀──────────────────────────┘
                                                        │
                                          Embedded Rust server (axum)
                                                        │
                     ┌──────────────────────────────────┼───────────────┐
                 core/crypto/protocol  input/  media/webrtc/  discovery/  server/
```

- **`crates/palmpad-desktop`** — GPUI native console: QR pairing, SAS approval, device scopes, settings, HUD overlay, screen-share control, tray, single instance.
- **`crates/palmpad-server`** — in-process axum server: pairing, device registry, text pipeline, file transfer, WebRTC signaling, audio/video lanes, audit, OpenAI-compatible speech-to-text API.
- **`crates/palmpad-{core,crypto,protocol}`** — wire schema, Noise handshake + lane AEAD, fast pointer/media framing.
- **`crates/palmpad-{input,media,webrtc,discovery}`** — OS input backends and app switching; Opus/PipeWire/ScreenCast; str0m-based WebRTC; mDNS/beacon discovery.
- **`web/`** — the Svelte PWA (phone client).
- **`apps/desktop/`** — legacy Tauri shell (deprecated); **`apps/mobile/`** — native mobile shells (experimental).

Protocol version is **6**; see [protocol.md](docs/protocol.md) for the full wire format and compatibility notes.

## Documentation

| Topic | Document |
|---|---|
| Wire protocol v6 | [docs/protocol.md](docs/protocol.md) |
| Threat model, handshake, scopes | [docs/security.md](docs/security.md) |
| Build, bundle, verify | [docs/packaging.md](docs/packaging.md) |
| LAN HTTPS & iPhone CA | [docs/https-lan.md](docs/https-lan.md) |
| Wayland / uinput troubleshooting | [docs/linux-input.md](docs/linux-input.md) |
| Phone microphone design | [docs/mic-spike.md](docs/mic-spike.md) |
| Platform capability matrix | [docs/platform-matrix.md](docs/platform-matrix.md) |
| Milestone history & legacy README | [docs/plan-status.md](docs/plan-status.md) · [docs/README-legacy.md](docs/README-legacy.md) |

## Development

```bash
# Format, lint, test
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --exclude palmpad-desktop
cd web && npm run check && npm test && npm run build
```

Some live audio tests are ignored unless `pw-record`/`parec` is installed. Live GNOME portal screen capture must be checked manually in a desktop session.

## Contributing

Issues and pull requests are welcome. Please run the checks above before submitting, and keep protocol changes backward-compatible or document a version bump.

## License

Apache-2.0 — see [LICENSE](LICENSE). Third-party fonts and media libraries carry their own licenses; see `crates/palmpad-desktop/assets/fonts/LICENSE.txt`.
