# ADR 0001: Native shell first, PWA fallback

Date: 2026-12-10
Status: accepted

## Context

The original PalmPad is a Windows-only Python/PySide6 app that serves a single
HTML client over LAN. The next version targets Windows/macOS/Linux servers and
iOS/Android/desktop clients, with microphone ASR, background audio, target
window preview, clipboard, files, and multi-device security.

Two client strategies were considered:

1. PWA-only. Zero install, but on LAN HTTP the browser withholds
   `getUserMedia`, Clipboard read, Wake Lock, and Service Worker because the
   page is not a secure context. A local CA install adds friction; a native app
   avoids it.
2. Native shell first. Tauri v2 mobile + Rust host can capture audio with
   `cpal`, keep a foreground service/audio session, read the clipboard, and use
   the OS keychain. The PWA remains the zero-install text/remote/files fallback.

## Decision

Build the full-featured client as a Tauri v2 native shell (Android first, iOS
second). Keep the PWA as the zero-install fallback for text, remote control,
files, preview display, and PC→phone audio playback. Share the Rust protocol,
crypto, and host crates across the server, desktop shell, and mobile shell.

## Consequences

- The product no longer claims every feature is install-free. The PWA is the
  instant entry; the native app is the full client.
- Android/iOS signing, permissions, and review become part of the roadmap.
- The microphone ASR mode is native-first and does not depend on browser
  secure-context rules.
- If Tauri v2 mobile cannot deliver background audio reliably, fall back to a
  thin Kotlin/Swift shell exposing the Rust core via UniFFI.

## Mini program note

The WeChat LAN exception allows `ws://IP:PORT` for same-subnet, non-local IPs,
which makes a text/control/files companion technically viable. It cannot carry
the Opus stream (`live-player` is RTMP/FLV and category-gated), it suspends
after 5 s in the background, and review requires an enterprise entity. It was
therefore not in the original MVP. **Superseded for the mini program by
[ADR 0002](0002-weapp-companion.md):** a PCM s16le branch makes foreground
audio possible, and the full companion client was built.
