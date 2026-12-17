# palmpad-web

Svelte 5 + TypeScript scaffold for the PalmPad PWA.

## Status: M0

Only layout and state placeholders. The protocol client, Noise handshake,
lane transports, touchpad/joystick/keyboard panels, preview PiP, and audio
player land in M1–M3.

## Scripts

```bash
npm install
npm run dev       # http://localhost:5173
npm run build
npm run check
```

## Notes

- The PWA is the zero-install fallback. Microphone capture (the composer's
  dictation button), clipboard read, Wake Lock, and Service Worker require a
  secure context (HTTPS or localhost), so they are hidden or disabled on plain
  LAN HTTP; the native shell (`tauri.localhost`) counts as secure.
- Protocol types will be generated from Rust with `ts-rs`; the current
  `src/lib/protocol/types.ts` is a placeholder.
