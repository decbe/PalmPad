# ADR 0002: WeChat mini program companion

Date: 2026-12-13
Status: accepted

## Context

The PWA works, but opening it means finding the LAN URL, accepting a
certificate or the insecure-context limits, and adding it to the home screen.
The native shells cover Android/iOS, but installing an app is still friction,
and the iOS build is not available for everyday use. WeChat is already open on
most phones; a mini program can pair by scanning the PC's QR code or by
discovering it on the LAN, then be used immediately.

The constraints are real:

- `wx.connectSocket` may use plain `ws://IP:PORT` to a same-subnet, non-local
  IP without the server-domain allowlist (WeChat's LAN exception). TLS is not
  required on that path.
- Over a `ws://` LAN connection, a mini program cannot use WebCodecs, has no
  Opus decoder, and cannot load `http://192.168.x.x` in `web-view`.
- `wx.createWebAudioContext` can play raw PCM with roughly 150–300 ms of
  latency. WeChat suspends the JS thread about 5 s after backgrounding.
- mDNS is unavailable; `wx.createUDPSocket` broadcast and `wx.scanCode` are.
- Real devices lack `TextEncoder`/`TextDecoder`/`btoa`/`atob`, and
  `wx.getRandomValues` is asynchronous while Noise needs synchronous random
  bytes during module evaluation.
- Publishing needs an enterprise entity and a category/privacy review.

## Decision

Build a native WXML/WXSS/JS mini program in `apps/weapp`, reusing the shared
TypeScript protocol core through an esbuild CommonJS bundle. Do not use Taro,
uni-app or a `web-view` wrapper. Reuse every existing control message; extend
the media lane with PCM s16le (`kind 0x11`) and an optional `codec` field on
`audio_start`/`audio_ticket` instead of adding endpoints.

Ship the full feature set (text, touchpad, apps, history, HUD, files, PC
audio) as a development/experience build for self-use, not a submitted
release.

## Consequences

- The PWA, native shell and mini program share one protocol, one Noise/lane
  implementation and one set of touchpad/pointer models. A protocol change is
  still a single-source change in `palmpad-core` plus the TS mirror.
- The package stays small (~300 KiB) and has no runtime dependency beyond
  WeChat. The generated bundle is committed so the Win10 DevTools VM does not
  need Node.
- Audio is foreground-only and has 150–300 ms of latency. That is documented
  as a limitation, not hidden; the native app remains the low-latency option.
- The mini program cannot bind live text fields or capture the microphone in
  this version. Chinese input uses a send model to avoid IME composition
  intermediate states crossing the bridge.
- LAN discovery depends on UDP broadcast and QR fallbacks because mDNS is
  blocked on iOS WeChat. Guest Wi-Fi/AP isolation remains an environmental
  blocker with a readable diagnostic.
- The runtime needs polyfills and a synchronous random pool; this is isolated
  in `apps/weapp/miniprogram/lib/runtime.js` and covered by Node tests that
  delete the native globals.
- A public release would need an enterprise entity, an appropriate category,
  remote-control wording review and a privacy policy for clipboard, files and
  LAN access. Until then, only developers/experience members can open it.

## Alternatives

- **`web-view` wrapper**: cannot load the LAN `http://` PWA; requires HTTPS
  with an ICP domain, which defeats the self-hosted LAN model.
- **Taro/uni-app**: adds a build toolchain and framework runtime for one
  client, and still needs native APIs for sockets, UDP, files and audio.
  Native WXML keeps DevTools debugging and the bundle inspectable.
- **Text/control-only, no audio**: would avoid the PCM protocol addition, but
  the user explicitly asked for the full product, and the change is additive
  (the PWA/native Opus path is untouched).
- **Opus decoder WASM in the mini program**: larger bundle, WASM loading
  restrictions and CPU cost on low-end phones; PCM costs ~192 KB/s on the LAN
  and is simpler and deterministic.

## Related

- [`0001-native-first.md`](0001-native-first.md)
- [`../weapp.md`](../weapp.md)
- [`../protocol.md`](../protocol.md)
