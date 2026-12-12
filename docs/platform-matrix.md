# PalmPad Platform Matrix

Status: the contracts from M0 are now partly implemented. Linux X11 input,
clipboard and audio capture are wired; window capture was removed in protocol
v2. Windows (`SendInput`
+ Win32 clipboard) and macOS (`CGEvent` + `arboard`) are implemented and
type-check clean but have not been run on those systems. The table keeps the
honest distinction between "implemented and exercised" and "implemented, needs
hardware".

---

## 1. Capability matrix

| Capability | Windows | macOS | Linux X11 | Linux Wayland | iOS native | Android native | PWA | WeChat mini program |
|---|---|---|---|---|---|---|---|---|
| Text paste | ✅ SendInput + clipboard | ✅ CGEvent + clipboard | ✅ XTest + clipboard | ✅ wl-clipboard + uinput paste | ✅ host API | ✅ host API | ✅ (HTTP: clipboard restricted) | ✅ `text_commit` |
| Unicode typing | ✅ SendInput | ✅ CGEvent | ⚠️ xdotool/wtype | ⚠️ wtype/uinput keymap | ✅ host API | ✅ host API | ❌ | ✅ host-side |
| Direct preview typing | ✅ | ✅ | ⚠️ | ❌/limited | ✅ host API | ✅ host API | ❌ | ✅ host-side |
| Key/mouse injection | ✅ | ✅ Accessibility | ✅ XTest/uinput | ✅ uinput | n/a (phone is client) | n/a | n/a | n/a |
| Focus detection | ✅ GetForegroundWindow + GetGUIThreadInfo | ✅ AXUIElement | ✅ `_NET_ACTIVE_WINDOW` | ⚠️ compositor/AT-SPI | n/a | n/a | n/a | n/a |
| Live text mirroring (field binding) | ❌ `unsupported` (UIA not wired) | ❌ `unsupported` (AX not wired) | ✅ AT-SPI: bind, read, caret/selection, mirror | ⚠️ AT-SPI bridge (GTK/Qt usually; Chromium needs a11y flags) | n/a | n/a | ✅ client when the host advertises `text_live_v1` and the device has `fields` | ❌ not implemented |
| Clipboard text | ✅ | ✅ | ✅ | ✅ wl-clipboard | ✅ | ✅ | ⚠️ secure context | ⚠️ `wx.getClipboardData` (system prompt) |
| Clipboard image | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ⚠️ | ❌ |
| Window preview | ❌ removed | ❌ removed | ❌ removed | ❌ removed | n/a | n/a | was frames | ❌ removed |
| System audio | ✅ WASAPI loopback | ⚠️ ScreenCaptureKit 13+ | ✅ PipeWire/Pulse monitor | ✅ PipeWire | n/a | n/a | plays frames | ✅ PCM, foreground only |
| Microphone capture (PC) | ✅ WASAPI | ✅ CoreAudio | ✅ PipeWire/Pulse | ✅ | n/a | n/a | n/a | n/a |
| Microphone capture (phone) | n/a | n/a | n/a | n/a | ⚠️ WebView `getUserMedia` (mic permission) | ⚠️ WebView `getUserMedia` (RECORD_AUDIO) | ⚠️ HTTPS `getUserMedia` | ❌ not implemented |
| HUD click-through | ✅ | ✅ | ⚠️ | ⚠️ | n/a | n/a | n/a | n/a |
| Tray / minimize-to-tray | ✅ notification area (compile-checked) | ✅ menu bar (compile-checked) | ✅ AppIndicator (verified) | ✅ AppIndicator (verified; GNOME needs the extension) | n/a | n/a | n/a | n/a |
| Background audio | n/a | n/a | n/a | n/a | ⚠️ audio session + review | ✅ foreground service | ❌ | ❌ 5 s suspend |
| mDNS advertisement (PC) | ✅ | ✅ | ✅ | ✅ | n/a | n/a | n/a | n/a |
| LAN discovery (phone) | n/a | n/a | n/a | n/a | ⚠️ plist config; needs a macOS build | ✅ mDNS + beacon + deep scan | ⚠️ saved-address probe only | ✅ UDP beacon + QR (no mDNS) |

Legend: ✅ first-class, ⚠️ conditional/needs a portal or permission, ❌ not
supported.

---

## 2. Platform notes

### Windows

- Input: `SendInput` with `KEYEVENTF_UNICODE`; UIPI blocks injection into
  elevated windows unless PalmPad also runs elevated.
- Live text: `InputBackend::field_access()` returns `None`; `text_bind`
  answers `unsupported` and the phone falls back to a single insertion at send
  time. The `FieldAccess` trait is the seam for a future UIA implementation.
- Audio: WASAPI loopback captures system audio; some DRM-protected audio is
  excluded by the OS.
- Capture: Windows Graphics Capture is the primary path; fall back to
  `PrintWindow`/BitBlt only if needed.
- Packaging: MSI or NSIS; WebView2 is required for the Tauri shell.
- Tray: the shell uses Tauri's cross-platform tray API (notification area);
  closing/minimising hides the window while the server keeps running. This
  path is compile-checked only until a Windows host runs it.
- Status: `palmpad-input/src/windows.rs` implements SendInput keys/pointer/
  wheel, `KEYEVENTF_UNICODE` text, paste with clipboard restore and the Win32
  clipboard. It passes `cargo check/clippy --target x86_64-pc-windows-gnu`;
  runtime checks (UIPI, clipboard timing) still need a Windows host.

### macOS

- Input: CGEvent requires the **Accessibility** permission; re-prompt if the
  user revokes it.
- System audio and window capture require **Screen recording** permission and
  ScreenCaptureKit (macOS 13+). On older macOS, system audio needs a virtual
  device; document this instead of pretending it works.
- Mic requires `NSMicrophoneUsageDescription`.
- Packaging: signed and notarized DMG; TestFlight/Ad Hoc for the phone app.
- Tray: a menu-bar item using the same Tauri tray API; close/minimise hides
  the window and keeps the server resident. Compile-checked only for now.
- Status: `palmpad-input/src/macos.rs` implements CGEvent keys/pointer/wheel,
  chunked Unicode text, Cmd+V paste with clipboard restore and `arboard`
  clipboard access. It passes `cargo check/clippy --target
  aarch64-apple-darwin`; the focus fingerprint needs AXUIElement and is not
  wired yet, and runtime checks need macOS.
- Live text: `field_access()` is not implemented yet (AXUIElement is the
  intended backend), so binding answers `unsupported` without affecting the
  commit path.

### Linux X11

- Input: XTest or `uinput`; clipboard via `arboard`/`xclip`.
- Focus: `_NET_ACTIVE_WINDOW` from EWMH.
- Live text: AT-SPI2 (`palmpad-input/a11y`, desktop shell enabled by default)
  binds the focused accessible field, reads its value/caret/selection and
  mirrors previews with read-back verification. See `docs/linux-input.md` for
  enabling accessibility in Chromium/Electron and GNOME.
- Capture: X11 window capture; no portal needed.
- Audio: PipeWire `pw-record` (or PulseAudio `parec`) captures the default
  sink's monitor (system audio only; the microphone is never captured);
  `PALMPAD_AUDIO_DEVICE` overrides the target.
- Status: implemented and exercised. `palmpad-media/src/linux/capture.rs`
  reads the active window (or the root region as a fallback), scales to ≤960 px
  and encodes JPEG; `palmpad-media/src/linux/audio.rs` drains raw `s16le`
  48 kHz mono from `pw-record`/`parec` on a reader thread. On this Wayland host
  the X11 `GetImage` path returns `BadMatch`, so end-to-end preview was verified
  with `PALMPAD_PREVIEW=synthetic`; system-audio capture was verified against
  the live PipeWire sink (see the ignored `live_*` tests).

### Linux Wayland

- Input: `uinput` injection works for keys/mouse (requires `/dev/uinput`
  permission, typically a udev rule).
- Focus detection is intentionally restricted; direct typing cannot reliably
  verify the target. Fall back to paste mode.
- Window capture requires the desktop portal (PipeWire). Automatic "current
  window" capture may show a picker or be unavailable; the UI must say so.
- Clipboard: `wl-clipboard`.
- Tray: AppIndicator via `libayatana-appindicator3-1` (dlopen'd at
  runtime; the Tauri bundler additionally needs
  `libayatana-appindicator3-dev` at release-build time to detect the
  library and add the deb dependency). GNOME only shows the icon with the
  `gnome-shell-extension-appindicator` extension enabled (Debian UUID
  `ubuntu-appindicators@ubuntu.com`; upstream
  `appindicatorsupport@rgcjonas.gmail.com`); KDE shows it natively. Closing or
  minimising hides the window, the server keeps running, and the tray menu
  restores it or quits. If the icon cannot be created, closing the window
  falls back to exiting.
- HUD click-through depends on the compositor. The desktop shell maps the
  input HUD once, after its page loads, and keeps it mapped: GNOME/Wayland
  gives a newly mapped `always_on_top` toplevel keyboard focus even with
  `focusable(false)`, so re-mapping it on the first text preview would make
  the commit's Ctrl+V paste into the HUD instead of the focused input. If
  click-through is unavailable, fall back to a notification. The HUD can be
  hidden in settings, and its drag-to-position mode temporarily disables
  click-through while the card is moved, then restores it (hiding the HUD if
  that fails, so no invisible strip blocks desktop clicks).

### iOS native shell

- Rust host uses `cpal` for mic capture and playback; configure an audio session
  for background audio.
- Local network usage description is required for LAN discovery/connection.
- App Store review: remote-control apps are allowed but need a clear purpose,
  privacy policy, and encryption export compliance. TestFlight/Ad Hoc first.
- Background mic is limited by iOS; the app must show an active indicator and
  stop when the system suspends it.

### Android native shell

- The ASR tab captures through the WebView: the manifest declares
  `RECORD_AUDIO`/`MODIFY_AUDIO_SETTINGS` and the generated Tauri
  `RustWebChromeClient` maps the WebView's audio-capture request to them, so the
  OS prompt appears on the first tap. Verified on the emulator (812 frames
  streamed). Moving capture into the Rust host with `cpal` plus a foreground
  service is still the plan for background use.
- Permissions: `RECORD_AUDIO`, `INTERNET`, `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_MICROPHONE`, and local network access as required by the
  target Android version.
- Distribution: signed APK first; Play Store later.

### WeChat mini program

- Runs in WeChat's dual-thread JS runtime. The control socket and the media
  socket are the only connections; the UI sends pointer frames directly from
  `touchmove` without a `setData` round-trip.
- LAN `ws://` to a same-subnet, non-local IP is allowed by the WeChat
  exception, so no TLS or domain allowlist is needed. TLS and server domain
  checks are not involved on that path.
- Text, pointer, apps, history, files and PC audio work. File input comes from
  `wx.chooseMessageFile`, not a file picker. Live text binding
  (`text_live_v1`) and microphone capture are not implemented.
- Audio is PCM s16le (`kind 0x11`) played with `wx.createWebAudioContext`;
  `live-player` cannot carry the stream and there is no Opus decoder. Output
  latency is roughly 150–300 ms. WeChat suspends the JS thread after ~5 s in
  the background, so audio is foreground-only; the client stops it on hide
  and re-requests a ticket on show.
- No mDNS: discovery uses the UDP beacon on 12001, `/health` probes, QR and a
  typed address. iOS asks for local-network permission; guest Wi-Fi/AP
  isolation blocks everything.
- Base library 2.24.0+ is required (BigInt-backed X25519, UDP sockets). The
  runtime polyfills `TextEncoder`/`TextDecoder` and a synchronous random pool.
  `wx.createWebAudioContext` is feature-detected; without it audio is disabled
  and the rest keeps working.
- Publishing needs an enterprise entity, a suitable category and a privacy
  policy (clipboard/files). The current build is for development/experience
  use only.

### PWA

- Over HTTP: text/remote/files/preview/PC→phone audio playback work; microphone,
  clipboard read, Wake Lock, and Service Worker do not (secure context).
- Over HTTPS with a local CA: all web APIs become available, but the CA install
  is a manual step.
- The native shell is the recommended full-featured client.

---

## 3. Network and discovery

- Default port: 12000, falling back to the next free port in 12000–12099. The
  actually bound port is what the QR, mDNS SRV record and beacon reply carry,
  so the phone never needs to know the range.
- The PC advertises `_palmpad._tcp.local.` with SRV + TXT
  (`v`, `proto`, `fp`, `pk`, `name`, `path`, `pair`). `enable_addr_auto`
  publishes every non-loopback interface address; the client prefers addresses
  on its own subnet.
- A UDP beacon on 12001 answers `PALMPAD_DISCOVER/1` with the real TCP port. It
  keeps discovery working when multicast is filtered, and only replies to
  private/link-local sources.
- Android holds a `WifiManager.MulticastLock` while the activity is resumed and
  declares `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`,
  `CHANGE_WIFI_MULTICAST_STATE` and `ACCESS_LOCAL_NETWORK` (targetSdk 37).
- The phone ranks candidates by saved key, reachability and subnet. First
  pairing still needs the SAS approval on the PC (or a QR token); discovery
  never authenticates a server by itself.
- The PWA cannot do mDNS or broadcast. It probes saved addresses, relies on the
  Noise IK handshake for identity, and still uses the QR for first pairing.
- The WeChat mini program cannot do mDNS either. It sends the UDP broadcast
  beacon, probes `/health`, scans a QR with `wx.scanCode`, or accepts a typed
  `host:port`; saved servers reconnect with IK. The beacon reply carries the
  real TCP port, so the 12000–12099 fallback stays invisible.
- Firewall: the first launch must prompt the user to allow inbound TCP on the
  chosen port. Windows Firewall and macOS application firewall are the common
  blockers.
- Guest Wi-Fi / AP isolation breaks LAN connections; the phone shows a
  diagnostic (including "try deep scan") instead of a generic timeout.

---

## 4. WeChat mini program (implemented)

`apps/weapp` is a full companion client: text, full touchpad gestures, app
shortcuts, history, HUD, files and foreground PC audio. It reuses the shared
TypeScript core (Noise/lanes/touchpad/pointer) bundled by esbuild; no Taro or
uni-app build step is involved.

| Item | Fact |
|---|---|
| LAN WebSocket | `wx.connectSocket` can use `ws://IP:PORT` when same subnet and IP != phone IP; no wss/domain check |
| Concurrency | 5 WebSocket connections (the client uses 2) |
| Background | JS thread suspended after 5 s; socket dies; reconnect on foreground |
| iOS discovery | WeChat 7.0.18+ disables mDNS; UDP beacon, QR/manual IP |
| `web-view` | Cannot load `http://192.168.x.x`; requires HTTPS + ICP domain |
| Composition events | Only Skyline + base library 3.2.0+; WebView has none. The client uses a send model, not live IME binding |
| PC→phone audio | PCM s16le `kind 0x11` via `wx.createWebAudioContext`; 150–300 ms latency, foreground only |
| File input | `wx.chooseMessageFile` from a WeChat chat; `readFile(position,length)` + BLAKE3 upload |
| Voice | Not implemented; `RecorderManager` + `onFrameRecorded` remains a possible later uplink |
| Review | Enterprise entity, category fit, remote-control wording and clipboard/file privacy policy risk |

The client is self-use (development/experience build) for now; see
`docs/weapp.md` for the DevTools workflow and the physical-device checklist.

---

## 5. Test matrix

| Area | Windows | macOS | Linux X11 | Linux Wayland | Android | iOS |
|---|---|---|---|---|---|---|
| Input injection | CI + manual | manual | CI + manual | manual | n/a | n/a |
| Clipboard text/image | CI | manual | CI | manual | manual | manual |
| Focus guard | CI | manual | CI | manual | n/a | n/a |
| Window preview | removed | removed | removed | removed | n/a | n/a |
| System audio | CI | manual | CI | manual | n/a | n/a |
| Mic → PC ASR | n/a | n/a | n/a | n/a | emulator + device | simulator + device |
| Background audio | n/a | n/a | n/a | n/a | device | device |
| PWA | Playwright | Playwright | Playwright | Playwright | Chrome | Safari |

CI runners cannot exercise interactive input or capture reliably; those rows are
manual release checks with a recorded checklist.

The WeChat mini program is exercised automatically against the real Rust CLI
with a fake `wx` object (`web/tests/weapp-session.test.ts`: XX pairing, SAS,
Chinese text, file upload byte-for-byte) plus isolated tests for the runtime
polyfills, pairing parser, storage and the PCM player. DevTools, emulator and
physical-device runs are manual; the checklist lives in `docs/weapp.md`.
