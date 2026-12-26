# PalmPad Platform Matrix

Status: the contracts from M0 are now partly implemented. Linux X11 input,
clipboard and audio capture are wired; window capture was removed in protocol
v2. Protocol v6 adds WebRTC screen video (Linux GNOME Wayland portal + PipeWire
+ software H.264) and makes RTC Opus audio the default with the v4 WebSocket
audio lane as fallback. Windows (`SendInput`
+ Win32 clipboard) and macOS (`CGEvent` + `arboard`) are implemented and
type-check clean but have not been run on those systems. The table keeps the
honest distinction between "implemented and exercised" and "implemented, needs
hardware".

---

## 1. Capability matrix

| Capability | Windows | macOS | Linux X11 | Linux Wayland | iOS native | Android native | PWA |
|---|---|---|---|---|---|---|---|
| Text paste | ✅ SendInput + clipboard | ✅ CGEvent + clipboard | ✅ XTest + clipboard | ✅ wl-clipboard + uinput paste | ✅ host API | ✅ host API | ✅ (HTTP: clipboard restricted) |
| Attachment composer | ✅ upload + path text | ✅ upload + path text | ✅ upload + path text | ✅ upload + path text | n/a (phone is client) | n/a | ✅ (uploads via control lane) |
| Unicode typing | ✅ SendInput | ✅ CGEvent | ⚠️ xdotool/wtype | ⚠️ wtype/uinput keymap | ✅ host API | ✅ host API | ❌ |
| Direct preview typing | ✅ | ✅ | ⚠️ | ❌/limited | ✅ host API | ✅ host API | ❌ |
| Key/mouse injection | ✅ | ✅ Accessibility | ✅ XTest/uinput | ✅ uinput | n/a (phone is client) | n/a | n/a |
| Focus detection | ✅ GetForegroundWindow + GetGUIThreadInfo | ✅ AXUIElement | ✅ `_NET_ACTIVE_WINDOW` | ⚠️ compositor/AT-SPI | n/a | n/a | n/a |
| Clipboard text | ✅ | ✅ | ✅ | ✅ wl-clipboard | ✅ | ✅ | ⚠️ secure context |
| Clipboard image | ❌ not implemented | ❌ | ❌ | ❌ | n/a | n/a | n/a |
| Window preview | ❌ removed | ❌ removed | ❌ removed | ❌ removed | n/a | n/a | was frames |
| System audio | ⚠️ WASAPI loopback (implemented, needs Windows run) | ⚠️ ScreenCaptureKit 13+ (implemented, needs macOS run) | ✅ PipeWire/Pulse monitor | ✅ PipeWire | n/a | n/a | RTC Opus (WS fallback) |
| Screen video (RTC/WS fallback) | ✅ DXGI + Media Foundation/OpenH264 | ⚠️ ScreenCaptureKit + VideoToolbox/OpenH264 (implemented, needs macOS run) | ⚠️ portal + PipeWire if available | ✅ GNOME portal ScreenCast + PipeWire + H.264 | n/a | n/a | ✅ `<video>` H.264 (WS: WebCodecs/MSE → canvas) |
| Microphone capture (PC) | ✅ WASAPI | ✅ CoreAudio | ✅ PipeWire/Pulse | ✅ | n/a | n/a | n/a |
| Microphone capture (phone) | n/a | n/a | n/a | n/a | ⚠️ WebView `getUserMedia` (mic permission) | ⚠️ WebView `getUserMedia` (RECORD_AUDIO) | ⚠️ HTTPS `getUserMedia` |
| Phone mic as PC virtual microphone | ❌ backend unsupported | ❌ backend unsupported | ✅ PipeWire `pw-loopback`/`pw-cat` | ✅ PipeWire `pw-loopback`/`pw-cat` | n/a (phone is sender) | n/a | ⚠️ HTTPS + Linux PipeWire host |
| HUD click-through | ✅ | ✅ | ⚠️ | ⚠️ | n/a | n/a | n/a |
| Tray / minimize-to-tray | ✅ notification area (compile-checked) | ✅ menu bar (compile-checked) | ✅ AppIndicator (verified) | ✅ AppIndicator (verified; GNOME needs the extension) | n/a | n/a | n/a |
| Background audio | n/a | n/a | n/a | n/a | ⚠️ audio session + review | ✅ foreground service | ❌ |
| mDNS advertisement (PC) | ✅ | ✅ | ✅ | ✅ | n/a | n/a | n/a |
| LAN discovery (phone) | n/a | n/a | n/a | n/a | ⚠️ plist config; needs a macOS build | ✅ mDNS + beacon + deep scan | ⚠️ saved-address probe only |

Legend: ✅ first-class, ⚠️ conditional/needs a portal or permission, ❌ not
supported.

---

## 2. Platform notes

### Windows

- Input: `SendInput` with `KEYEVENTF_UNICODE`; UIPI blocks injection into
  elevated windows unless PalmPad also runs elevated.
- Audio: WASAPI loopback on the default render endpoint captures system audio
  (48 kHz mono PCM for the Opus lane); some DRM-protected audio is excluded by
  the OS. Endpoint switches and `AUDCLNT_E_DEVICE_INVALIDATED` reopen the new
  default device. Implemented in `palmpad-media/src/windows/audio.rs`.
- Capture: DXGI Desktop Duplication (primary monitor by default;
  `PALMPAD_VIDEO_DISPLAY=<index|\\.\DISPLAYn>` selects another) with a GDI
  BitBlt fallback when duplication is unavailable (remote/virtual adapters).
  H.264 uses a Media Foundation MFT first (hardware async MFT preferred, then
  software MFT) and falls back to OpenH264. The mouse cursor is composited into
  each captured frame (DXGI textures and GDI BitBlt exclude the hardware
  cursor; the capture worker draws it with `GetCursorInfo`/`DrawIconEx` and
  skips drawing in DWM software-cursor modes to avoid a double cursor), while
  its position is also sent as metadata for the phone's pointer-following
  magnifier. A monitor bounds change rebuilds the capture. Requires an
  interactive desktop session;
  service/session-0 capture is not supported. Implemented in
  `palmpad-media/src/windows/`; cross-compiles for
  `x86_64-pc-windows-gnu` and still needs a live Windows desktop run.
- Packaging: portable x64 zip (`scripts/build-windows-bundle.ps1`, or
  `scripts/build-windows-bundle.sh` cross-compiled from Linux); the GitHub
  Actions package workflow uploads it as an artifact. MSI/NSIS installers and
  code signing are not configured.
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
- System audio and screen video require **Screen recording** permission.
  Video uses ScreenCaptureKit (macOS 12.3+) with VideoToolbox H.264; system
  audio uses a dedicated ScreenCaptureKit audio stream on macOS 13+ and is
  resampled to 48 kHz mono PCM. A missing permission is reported through
  `status.detail` (never by calling `SCShareableContent` before preflight). The
  app bundle needs `NSScreenCaptureUsageDescription` (see
  `crates/palmpad-desktop/macos/Info.plist`); an unpackaged terminal run inherits
  Terminal's Screen Recording permission. Implemented in
  `palmpad-media/src/macos/` plus `native/macos_capture.m`; the Rust side
  type-checks, while the Objective-C bridge still needs a real macOS build.
- Mic requires `NSMicrophoneUsageDescription`.
- Packaging: ad-hoc signed `.app`/`.dmg` (`scripts/build-macos-bundle.sh`, or
  the GitHub Actions package workflow); not notarized. TestFlight/Ad Hoc is
  for the phone app.
- Tray: a menu-bar item using the same Tauri tray API; close/minimise hides
  the window and keeps the server resident. Compile-checked only for now.
- Status: `palmpad-input/src/macos.rs` implements CGEvent keys/pointer/wheel,
  chunked Unicode text, Cmd+V paste with clipboard restore and `arboard`
  clipboard access. It passes `cargo check/clippy --target
  aarch64-apple-darwin`; the focus fingerprint needs AXUIElement and is not
  wired yet, and runtime checks need macOS.

### Linux X11

- Input: XTest or `uinput`; clipboard via `arboard`/`xclip`.
- Focus: `_NET_ACTIVE_WINDOW` from EWMH.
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
- Virtual microphone: `palmpad-media/src/linux/virtual_mic.rs` creates a
  persistent PipeWire `Audio/Source` (`palmpad_mic`, description
  `PalmPad 手机麦克风`) with `pw-loopback` and feeds it per RTC session through
  `pw-cat --playback --raw ... -` (raw PCM must use stdin on PipeWire 1.4).
  Writes are queued and drop the oldest frames instead of blocking; each
  helper is spawned/owned by a long-lived owner thread and killed on stop,
  drop, replacement, or parent death (`PR_SET_PDEATHSIG`, per thread).
  Concurrent sessions mix into the same source, and two processes using the
  default names create duplicate nodes. Requires `pw-loopback` and `pw-cat`;
  `PALMPAD_MIC=off` disables the source. Other platforms report
  `mic_unavailable`.

### Linux Wayland

- Input: `uinput` injection works for keys/mouse (requires `/dev/uinput`
  permission, typically a udev rule).
- Focus detection is intentionally restricted; direct typing cannot reliably
  verify the target. Fall back to paste mode.
- Screen video uses xdg-desktop-portal ScreenCast (Monitor source, embedded
  cursor) + PipeWire; enabling it in the console or opening the viewer on the
  phone opens the portal screen picker (the local user must approve).
  Capture defaults to the monitor's native resolution up to 2560×1440 (2K) at
  30 fps, with 10 Mbps initial bitrate and TWCC adaptation. A 1080p monitor
  therefore sends 1080p and a 2K monitor sends 2K; small screens are never
  upscaled. OpenH264 Constrained Baseline uses SPS profile-level-id `42c01f`
  for ≤720p, `42c028` for 1080p, and `42c032` for 2K, matching the WebRTC
  answer. Automatic "current window" capture is intentionally not attempted;
  the UI explains when the portal or PipeWire is unavailable
  (`PALMPAD_VIDEO=off|synthetic` override for demos/CI).
- Clipboard: `wl-clipboard`.
- Tray: AppIndicator via `libayatana-appindicator3-1` (dlopen'd at
  runtime; the Tauri bundler additionally needs
  `libayatana-appindicator3-dev` at release-build time to detect the
  library and add the deb dependency). GNOME only shows the icon with the
  `gnome-shell-extension-appindicator` extension enabled (Debian UUID
  `ubuntu-appindicators@ubuntu.com`; upstream
  `appindicatorsupport@rgcjonas.gmail.com`); KDE shows it natively. Closing or
  minimising hides the window, the server keeps running, and the tray menu
  restores it, restarts the app, or quits. If the icon cannot be created,
  closing the window falls back to exiting.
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

- The composer microphone button captures through the WebView: the manifest
  declares `RECORD_AUDIO`/`MODIFY_AUDIO_SETTINGS` and the generated Tauri
  `RustWebChromeClient` maps the WebView's audio-capture request to them, so the
  OS prompt appears on the first tap. Moving capture into the Rust host with
  `cpal` plus a foreground service is still the plan for background use.
- Permissions: `RECORD_AUDIO`, `INTERNET`, `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_MICROPHONE`, and local network access as required by the
  target Android version.
- Distribution: signed APK first; Play Store later.

### PWA

- Over HTTP: text/remote/files/preview/PC→phone audio playback work; microphone
  (dictation and phone-as-PC-microphone), clipboard read, Wake Lock, and Service
  Worker do not (secure context). The top-bar phone-microphone button is still
  visible when the host advertises `rtc.mic`, but tapping it explains that HTTPS
  (`https://…:12443`) or the native app is required.
- Over HTTPS with a local CA: all web APIs become available, but the CA install
  is a manual step. On a Linux host with PipeWire, the phone microphone button
  captures through `getUserMedia` and feeds the `palmpad_mic` virtual source;
  the device also needs the explicit `mic` scope on the PC and the host's
  `audio`/PipeWire backend. It is off by default and never re-opens on reload
  or reconnect. PC system audio playback is independent and keeps its fallback.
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
- Firewall: the first launch must prompt the user to allow inbound TCP on the
  chosen port. Windows Firewall and macOS application firewall are the common
  blockers.
- Guest Wi-Fi / AP isolation breaks LAN connections; the phone shows a
  diagnostic (including "try deep scan") instead of a generic timeout.

---

## 4. Mini program (future, not MVP)

| Item | Fact |
|---|---|
| LAN WebSocket | `wx.connectSocket` can use `ws://IP:PORT` when same subnet and IP != phone IP; no wss/domain check |
| Concurrency | 5 WebSocket connections |
| Background | JS thread suspended after 5 s; socket dies; reconnect on foreground |
| iOS discovery | WeChat 7.0.18+ disables mDNS; QR/manual IP only |
| `web-view` | Cannot load `http://192.168.x.x`; requires HTTPS + ICP domain |
| Composition events | Only Skyline + base library 3.2.0+; WebView has none |
| PC→phone audio | Not viable for real-time: `live-player` is RTMP/FLV + category-gated; WebAudio PCM has 150–300 ms latency |
| Voice | `RecorderManager` + `onFrameRecorded` → PC ASR; WechatSI real-time partials are deprecated |
| Review | Enterprise entity, category fit, remote-control wording risk |

Conclusion: a future mini program can be a text/control/files companion, not a
full audio client.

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
| Phone mic → PC virtual source | n/a | n/a | session + ignored live PipeWire test | session + ignored live PipeWire test | n/a | n/a | manual HTTPS browser + Linux host |
| Background audio | n/a | n/a | n/a | n/a | device | device |
| PWA | Playwright | Playwright | Playwright | Playwright | Chrome | Safari |

CI runners cannot exercise interactive input or capture reliably; those rows are
manual release checks with a recorded checklist.
