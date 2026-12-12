# PalmPad WeChat Mini Program

`apps/weapp` is a native WeChat mini program client for PalmPad. It reuses the
same protocol and TypeScript core as the PWA: one control socket and, while
audio is on, one media socket. No extra server endpoint is needed.

Status: development/experience build for self-use. It is not submitted for
review. Full feature set: text, voice input (WechatSI speech recognition), all
touchpad gestures, app shortcuts, send history, HUD, file upload from a WeChat
chat, and PC system audio.

---

## 1. What runs where

| Piece | Path | Notes |
|---|---|---|
| Mini-program project | `apps/weapp/` | Open this folder in DevTools |
| Pages / WXSS | `apps/weapp/miniprogram/` | single `pages/home`; sheets for session/apps/history |
| Icon PNGs | `apps/weapp/miniprogram/assets/icons/` | PWA tones × light/dark, official brand PNG |
| Voice recognition | WechatSI plugin | speech-to-text, text only, real device |
| Runtime polyfills | `apps/weapp/miniprogram/lib/runtime.js` | UTF-8, base64, synchronous random pool |
| Generated core bundle | `apps/weapp/miniprogram/lib/palmpad.js` | esbuild CJS, committed |
| Bundle entry | `web/src/weapp/index.ts` | exports the session/audio/transport API |
| Session controller | `web/src/weapp/session.ts` | connection, pairing, touchpad, text, files, audio intent |
| Build script | `scripts/build-weapp.mjs` | `npm run build:weapp` |
| Icon script | `scripts/build-weapp-icons.mjs` | copies the brand PNG, rasterizes the PWA vectors |
| Bundle check | `scripts/check-weapp-bundle.mjs` | `npm run check:weapp` |

The bundle is committed so the Win10 virtual machine can open the shared
folder without Node or npm. Rebuild it on the Linux side after changing
`web/src/**`; DevTools hot-reloads the file.

---

## 2. Build

```bash
cd web
npm ci
npm run build:weapp          # writes apps/weapp/miniprogram/lib/palmpad.js
npm run check:weapp          # size, exports, no node built-ins
```

The bundle is ~303 KiB. The check fails above 2 MiB or if the core starts
referencing Node built-ins. The build script also replaces @noble/curves'
BigInt exponentiation with precomputed X25519 range constants: DevTools' ES6
transform rewrites `**` to `Math.pow`, which throws for BigInt, and the check
rejects the pattern if it ever comes back.

The UI is a one-to-one port of the PWA: same `app.css` tokens (orange light /
amber dark accent, neutral surfaces, exact touchpad dot grid), same top pill,
setup/pairing screens, full-screen pad, bottom composer, pad quick keys, app
wall, history and preferences. Native WeChat components handle the popups:
`wx.showActionSheet` for the `+` menu and error actions, `wx.showModal` for
confirmations, `wx.showToast` for feedback, and the native `page-container`
for the preferences drawer. The app wall and history stay full-screen WXML
views so the PWA grid/list layout is preserved. The only additions are the
QR scan entry point; browser-only controls (fullscreen, live text binding)
are omitted.

Icons are PNGs because WeChat cannot recolor inline SVG. The brand mark is
copied unchanged from the official web/iOS PNGs: `apps/weapp/assets/app-icon.png`
is the 1024px launcher icon for the WeChat console, and
`miniprogram/assets/icons/brand-logo.png` is the web PWA's
`apple-touch-icon.png`. The line icons keep the exact Lucide geometry used by
the web/iOS UI. Lucide officially publishes SVG only, so
`scripts/build-weapp-icons.mjs` rasterizes those same vectors in the five PWA
tones for light and dark. Run `npm run build:weapp:icons` after changing an
icon; it needs Python 3 with PyGObject (`gi`), librsvg and pycairo on the
Linux dev host. The generated PNGs are committed, so normal builds do not.

`npm test` also builds the bundle for `web/tests/weapp-session.test.ts`, which
loads the real generated file and talks to the real Rust CLI.

---

## 3. Server

Audio needs the `audio` cargo feature. The desktop shell enables it; the CLI
does not by default:

```bash
# Linux PC, listen on all interfaces so the phone can reach it
cargo run -p palmpad-cli --features audio -- 0.0.0.0:12000

# or the desktop shell (QR + SAS approval UI, audio already enabled)
cd apps/desktop && npm run dev
```

Without `--features audio`, the mini program still does text/pointer/apps/
files; starting audio returns a readable "this build has no audio encoder"
error.

The PC must be reachable from the phone on the same subnet:

- TCP 12000 (or whichever port the server bound in 12000–12099).
- UDP 12001 for discovery.
- Linux firewall example: `sudo ufw allow 12000:12099/tcp && sudo ufw allow 12001/udp`.
- Windows Firewall: allow inbound TCP on the PalmPad port and UDP 12001.
- Guest Wi-Fi and AP isolation block LAN traffic; use a normal private SSID.

---

## 4. DevTools on the Win10 virtual machine

The repository is mounted into the VM as a shared folder (for example
`Z:\palmpad`). Open `Z:\palmpad\apps\weapp` in WeChat DevTools.

Check:

1. AppID `wx6d8e33143b3e4b89` (already in `project.config.json`).
2. Details → Local Settings:
   - "Do not verify valid domain names, web-view domains, TLS versions and
     HTTPS certificates" (the project sets `urlCheck: false` too).
   - ES6 → ES5 and enhanced compilation on.
3. Base library 2.24.0 or newer (the project pins 3.10.0). BigInt-backed
   X25519 needs iOS 14+ on a real phone.
4. Compile. The console should show no `TextEncoder`/`crypto` errors; the
   runtime installs its polyfills before the bundle loads.

For real-device preview, add your WeChat account as a developer or experience
member of the mini program on mp.weixin.qq.com. Otherwise the preview QR code
is rejected.

The VM must be able to reach the PC's LAN IP:
- NAT: the phone usually cannot reach services inside the VM. Prefer bridged
  networking, or run the Rust server on the Windows host itself.
- Bridged: the VM gets its own LAN address; start the server with
  `0.0.0.0:12000` and allow it through the VM's firewall.

The DevTools simulator can use "manual address" to reach the Linux host; the
phone and PC must be on the same Wi-Fi for a real device.

---

## 5. Connecting

The home page offers, in order:

1. **Automatic discovery** — the client broadcasts `PALMPAD_DISCOVER/1` to UDP
   12001, then ranks replies and saved servers. A paired PC connects without a
   tap; several paired PCs show a picker.
2. **QR** — `wx.scanCode` accepts the PC's pairing QR. `palmpad://pair?...`
   and `http://host:port/#token=...` are both parsed; `pk`/`fp` are verified
   against the Noise handshake when present.
3. **Manual address** — `192.168.1.20:12000` or a full `ws://` URL, for
   networks where discovery is blocked.

First pairing runs Noise `XX`; the phone shows a large 6-digit SAS and the PC
asks the user to confirm it. Later connections use Noise `IK` and reconnect
automatically with 0.5 s → 10 s backoff. A saved PC that answers with a
different static key is rejected rather than re-paired silently.

WeChat's "5 seconds in background" rule closes the sockets; the client stops
them on hide and reconnects on show. Text drafts are kept locally, but nothing
is auto-sent after a reconnect.

---

## 6. Features and limits

### Touchpad

- Single-finger motion with speed acceleration and inertia; tap = left click,
  long press (550 ms) = right click, double-tap-hold = drag.
- Two-finger scroll (vertical + horizontal), pinch = Ctrl+wheel,
  three-finger tap = middle click, three/four-finger swipes = Alt+Tab /
  Alt+Shift+Tab / Alt+← / Alt+→.
- Palm-sized contacts are ignored; short vibration feedback on gestures; the
  screen stays on while connected.

The touch events cross WeChat's render→logic bridge. On mid-range phones this
is usable, but it is not as tight as the native/PWA touchpad. The session sheet
shows RTT and the input backend; the HUD/telemetry panel shows pointer/key
counters.

### Text

The composer is a send model (not live IME binding): type in the WeChat
keyboard, then press send or the return key. This avoids pushing pinyin
composition intermediate states to the PC. `maxlength="-1"`, paste from the
clipboard, send history and the 17-key F-key/navigation drawer are available.
`auto_send` follows the PC's config.

Live text binding (`text_live_v1`), clipboard images and microphone audio
uplink to the PC are not implemented in the mini program; voice input is
converted to text on the phone through WechatSI instead (see below).

### Voice input (ASR)

The mic button uses the official **微信同声传译 / WechatSI** plugin
(`wx069ba97219f66d99`). Speech stays on WeChat's recognition service; the mini
program never uploads microphone audio to the PalmPad PC. Partial results are
written into the composer as they arrive, and the final result replaces them
when the user taps the mic again or the 60 s limit is reached. Nothing is sent
automatically — edit the text, then press send.

Prerequisites:

1. On mp.weixin.qq.com open 设置 → 第三方设置 → 插件管理 → 添加插件 and add
   “微信同声传译” (`wx069ba97219f66d99`).
2. Keep `app.json`'s `plugins.WechatSI.version` equal to a version the console
   lists (currently `0.3.5`; the official sample still shows `0.0.7`).
3. The `scope.record` permission is declared in `app.json`; the first tap asks
   for microphone access. If it was denied, the client offers 去设置.
4. Add the microphone/recording purpose to the mini program's privacy guide
   (用户隐私保护指引). Development builds usually work without it, but review
   and release builds require it.

The WechatSI plugin does not run in the DevTools simulator. Test voice input
with 预览/真机调试 on a phone. If `requirePlugin("WechatSI")` throws (plugin
not added to the account), tapping the mic shows the console setup steps as a
native modal instead of failing silently. The server-side ASR pipeline
described in `docs/m3-status.md` was removed in protocol v2 and is unrelated
to this path.

### Files

`wx.chooseMessageFile` picks a file from a WeChat chat. The client reads it in
64 KiB chunks with `FileSystemManager.readFile(position, length)`, hashes with
BLAKE3 and uploads with the normal `file_offer/chunk/ack/complete` messages.
The progress pill floats above the composer and can cancel the upload; the PC
verifies the hash and returns the saved path. Open it from the composer's `+`
panel (`发送文件`). The simulator has limited `chooseMessageFile` support;
verify file transfer on a real phone.

### Audio

- The client sends `audio_start {codec: "pcm_s16_le"}` and receives media-lane
  frames with kind `0x11` (960 i16 samples = 1920 bytes per 20 ms).
- Playback uses `wx.createWebAudioContext` with a 3-frame prebuffer, a 20–120 ms
  adaptive cushion, fade-in after underruns and sample-scaled volume. It works
  in the foreground only and adds roughly 150–300 ms of output latency; it is
  suitable for music/video, not for monitoring.
- On hide the client closes the media socket; on show it requests a new ticket.
  A call/alarm interruption also stops the stream and fetches a fresh ticket
  when it ends; the WebAudio clock freezes while suspended, so resuming the
  old queue would replay seconds late.
- `wx.createWebAudioContext` is feature-detected. If missing, the audio button
  explains that the WeChat version does not support real-time audio and the
  rest of the app keeps working.
- The PWA and native clients keep Opus; PCM is additive and does not change
  their behavior.

---

## 7. Development

```bash
cd web
npm run check                # svelte-check / TypeScript
npm test                     # 112 tests; includes weapp-*.test.ts
npm run build                # PWA production build
npm run build:weapp && npm run check:weapp
npm run build:weapp:icons    # only after changing an icon
```

Mini-program-specific tests:

- `web/tests/weapp-runtime.test.ts` — UTF-8/emoji, base64, async random pool
  with `TextEncoder`, `btoa` and `crypto` deleted.
- `web/tests/weapp-core.test.ts` — URL query building, `StorageLike` injection,
  identity persistence.
- `web/tests/weapp-session.test.ts` — real generated bundle + fake `wx` +
  real Rust CLI: XX pairing, SAS, Chinese text, 180 KB file upload verified
  byte-for-byte.
- `web/tests/weapp-audio.test.ts` — lane-sealed PCM `kind 0x11` frames through
  a fake `WebAudioContext`; verifies decryption, prebuffer and scheduling.

Rust-side PCM tests:

```bash
cargo test -p palmpad-server --features audio --test m3_audio
```

`pcm_ticket_streams_1920_byte_frames` checks the ticket codec, frame
kind, size and that the payload is not silence.

### Why the runtime polyfills exist

Real devices lack `TextEncoder`/`TextDecoder` and `btoa`/`atob`, and
`wx.getRandomValues` is asynchronous while Noise needs synchronous randomness
during module evaluation. `runtime.js`:

1. Installs `TextEncoder`, `TextDecoder`, `btoa`, `atob`.
2. Installs a placeholder `globalThis.crypto` object before the core bundle
   loads (@noble captures the object, not the method).
3. Refills a 512 KiB random pool from `wx.getRandomValues`, consuming
   synchronously. The first 256 KiB are awaited in `app.js` via
   `runtime.seed(wx)`; refills start below 64 KiB.

Do not `require("./lib/palmpad.js")` before `runtime.install()` and
`await runtime.seed(wx)` in `app.js`.

---

## 8. Troubleshooting

| Symptom | Check |
|---|---|
| `url not in domain list` | Same subnet? IP is not the phone's own? `urlCheck: false` and "do not verify domains" are on. Some Android builds still block; use the QR/manual path or the PWA fallback |
| Discovery empty | UDP 12001 allowed? Same SSID? iOS local-network permission granted? Try QR or manual address |
| Pairing fails with "auth" | SAS not confirmed on the PC, token expired, or a stale saved key. Forget the server and pair again |
| Connects then drops every few seconds | Another session took the lease (`superseded`); close the other tab/phone. Check PC firewall/port changes |
| Audio button says unsupported | Base library < 2.19 or `wx.createWebAudioContext` unavailable; update WeChat/DevTools |
| Audio error "not PCM" | Server is old; rebuild with the PCM codec and enable `--features audio` |
| Audio silent | PC audio feature enabled? `PALMPAD_AUDIO=off`? System is playing to the default sink? Volume/audio focus? |
| File picker empty in simulator | `chooseMessageFile` needs a real WeChat chat; test on a phone |
| Bundle errors about `TextEncoder` / `crypto` | `app.js` must install/seed the runtime before requiring `lib/palmpad.js` |
| `Cannot convert a BigInt value to a number` at `montgomery` | DevTools transpiles `**` to `Math.pow`, which rejects BigInt. Rebuild with `npm run build:weapp` (it precomputes @noble/curves' X25519 range constants); `npm run check:weapp` rejects any BigInt `**` regression |

Diagnostics are available from the home page and Settings: SDK version, local
IP, capabilities, RTT, audio frame/underrun counters, last error.

---

## 9. Security and review

- Transport is plain `ws://` on the LAN, with Noise `XX`/`IK` inside; the
  first pairing is gated by the 6-digit SAS on the PC. Discovery is only a
  ranking hint and never authenticates a server.
- Scopes (`text`, `pointer`, `files`, `audio`, `apps`) are enforced by the PC.
  The mini program cannot bypass the PC's app selection or file share root.
- If this is ever published: expect an enterprise entity requirement, a
  suitable category, remote-control wording review, and a privacy policy
  covering clipboard, files and LAN access. The current build is for
  development/experience use only.
