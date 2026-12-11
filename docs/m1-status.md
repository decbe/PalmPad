# M1 status — pairing, control lane, text pipeline, PWA

M1 turns the M0 skeleton into a working pair of clients: a phone browser can
scan a terminal QR, complete Noise `XX`, confirm a 6-digit SAS, and send text
over an encrypted control lane. Reconnects use `IK` and do not re-prompt.

## What works

| Area | Implementation |
|---|---|
| Pairing URI | `palmpad://pair?v=1&host=…&port=…&pk=…&fp=…&token=…` plus a browser URL `http://host:port/#token=…`; token is 128-bit, single-use, 120 s TTL, and optional (a native app may pair from the address alone) |
| QR | Terminal QR (Unicode) rendered by the CLI for the browser URL |
| First pairing | Noise `XX` + HKDF transcript → 6-digit SAS; approval happens before the device is stored. The QR token is verified when supplied but is not required |
| Reconnect | `Hello.device_id` → device lookup → Noise `IK`; peer static key must equal the stored key; revoked devices are refused |
| Control lane | `seq(8) ‖ nonce(24) ‖ XChaCha20-Poly1305`; per-direction keys (`control/i2r`, `control/r2i`); replay/out-of-order/tamper rejected |
| Text | `TextPreview` is fire-and-forget; `TextCommit` is idempotent by UUID and returns `TextResult`; insertion mode `Paste` (clipboard), `Type` (Unicode keysyms via a spare X11 keycode / ASCII on uinput), `Direct` (backspace diff + typed suffix) |
| Inputs | `Key` (with modifiers), `Mouse` (move/click/double/down/up/wheel), 10-byte pointer fast frame |
| Keepalive | `Ping`/`Pong` on the control lane; the PWA shows round-trip latency |
| Devices | SQLite registry with scopes, revoke, last-seen; `MemoryDeviceStore` for tests |
| PWA | Svelte 5 UI: auto-connect from the token, SAS display, reconnect with `IK`, text composer, error/clear-pairing actions |
| Static hosting | The server serves `web/dist` so the phone can load the PWA from the PC |
| Android shell | Tauri v2 debug APK built; emulator verified pairing, text commit, IK reconnect (see `apps/mobile/README.md`) |
| Token rotation | `POST /pairing/rotate` (loopback only) returns a fresh URI/URL/token; LAN clients get 403 |

## Wire flow

```
phone                                   PC
  │ Hello {protocol, device_name, id?} → │
  │ ← Hello {protocol, role=desktop}     │
  │ Auth(XX m1) →                        │
  │ ← AuthChallenge(XX m2)               │
  │ Auth(XX m3) →                        │
  │                        [SAS prompt]  │
  │ ← AuthOk + Config   (encrypted lane) │
  │ TextPreview / TextCommit →           │
  │ ← TextResult                         │
```

## Running

```bash
# 1. build the PWA (once, or after UI changes)
cd web && npm install && npm run build && cd ..

# 2. run the server on the LAN address
cargo run -p palmpad-cli -- 0.0.0.0:12000
```

The terminal prints `pair:` (native scheme), `open:` (browser URL), a QR of the
browser URL, the chosen input path, and the SAS prompt on first pairing.

Useful environment variables:

| Variable | Meaning |
|---|---|
| `PALMPAD_DATA_DIR` | where `devices.db` lives (default `$XDG_DATA_HOME/palmpad`) |
| `PALMPAD_WEB_DIR` | directory served as the PWA (default `web/dist` when present) |
| `PALMPAD_TEXT_SINK=log` | print committed text instead of injecting it (tests/CI) |
| `PALMPAD_AUTO_APPROVE=1` | accept pairings without the stdin prompt (tests only) |
| `PALMPAD_TEXT_MODE=paste\|type\|direct` | insertion mode; overrides `settings.json` for one run |
| `PALMPAD_DOWNLOAD_DIR` | where phone → PC uploads land (default `<data>/files`) |
| `PALMPAD_SHARE_DIR` | folder the phone may download from (default `<downloads>/share`) |
| `PALMPAD_AUDIO=off\|synthetic` | PC → phone audio source; on by default, `off` disables (needs a build with `--features audio`) |
| `PALMPAD_AUDIO_DEVICE` | `pw-record --target` / `parec --device` override (e.g. a sink or monitor source name) |

`<data>/dictionary.json` and `commands.json` are loaded at
startup; the startup banner prints how many rules were found. (Clipboard
consent, preview and ASR variables were removed with those features in protocol
v2.)

Insertion modes:

- `paste` (default): set the clipboard, send Ctrl+V, restore the previous
  clipboard after 200 ms.
- `type`: map each character to a keysym and press it. On X11 the backend uses
  a spare keycode and `ChangeKeyboardMapping`, so arbitrary Unicode works
  (including Chinese); uinput supports ASCII only.
- `direct`: remember the last text per device, backspace the changed suffix and
  type the replacement. This is the incremental mode; it does not paste.

Input selection on Linux:

- **Wayland** → `uinput` if `/dev/uinput` is writable, otherwise XTEST.
- **X11** → XTEST.

XTEST reaches X11 and XWayland clients only; native Wayland windows need
uinput. That needs write access to `/dev/uinput`, e.g. a udev rule with
`TAG+="uaccess"` or membership in the `input` group; `scripts/setup-uinput.sh`
installs the rule, and the CLI prints `input: linux-x11` / `linux-uinput` (plus
the fallback reason) so the active path is visible. XWayland maps every keycode
8–255, so the X11 backend no longer treats a missing scratch keycode as fatal:
pointer/key/paste injection still works, and only Unicode `type_text` reports
that it needs paste mode. See `docs/linux-input.md`.

## Tests

Rust: `cargo test --workspace` covers the M1 path, including
`crates/palmpad-server/tests/m1_session.rs`:

- `first_pairing_then_text_commit_is_idempotent` — token burn, XX, SAS captured
  by the approver, preview, commit, cached duplicate commit, one device record.
- `paired_device_reconnects_with_ik` — burned token, `IK` reconnect, text commit,
  no second SAS prompt.
- `unknown_device_and_bad_token_are_rejected` — both paths close the socket.
- Crypto tests cover direction isolation, replay, tamper, and XX/IK transcripts.
- `store` tests cover persistence across reopen, revoke, and key replacement.
- Input unit tests cover the key table (QWERTY-row evdev codes), Unicode
  keysyms, modifier bits, virtual-device capability coverage, button mapping,
  and clipboard selection.
- `direct_plan` / `BackendTextSink` tests cover backspace-diff replacement and
  paste mode.
- `loopback_can_rotate_pairing_token` and
  `lan_client_cannot_rotate_pairing_token` cover the rotation endpoint.

Web: `cd web && npm test`:

- `noise-vectors.test.ts` — official cacophony vector for
  `Noise_XX_25519_ChaChaPoly_BLAKE2s`; the initiator must reproduce message 1,
  decrypt message 2, reproduce message 3, and match the final handshake hash.
- `cross-language.test.ts` — starts the real `palmpad`, pairs over `XX`
  with a real 6-digit SAS, commits text, then reconnects with `IK` and commits
  again. This is the guard against Rust↔TypeScript protocol drift.

`web` also runs `npm run check` (svelte-check) and `npm run build`.

## Not yet done

- Windows `SendInput` and macOS `CGEvent` backends exist and are
  compile-checked for their targets, but have not been run on those systems.
  macOS `focus()` still needs the Accessibility API.
- Scope editing UI (M2 partial: clipboard/file scopes are granted at pairing
  only). The audit log and control lease now exist; see `docs/m2-status.md`.
- iOS shell (needs macOS/Xcode); the Android shell still uses the WebView for
  transport and has no QR scanner or foreground service yet.
- Media/bulk lanes (preview and audio are delivered; see `docs/m3-status.md`).
- Desktop system tray (the Tauri window shell exists; the tray needs
  `libayatana-appindicator3-dev`).

## Next

1. Pairing token rotation on demand + desktop shell QR window.
2. Windows/macOS input backends; Unicode `Type`/`Direct` modes.
3. Audit log + control lease + per-device scope editing.
4. M2 remaining: joystick input, image clipboard. Delivered so far (files both
   ways, panels, commands, audit, lease) is documented in `docs/m2-status.md`.