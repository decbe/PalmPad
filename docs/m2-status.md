# M2 status — remote control, clipboard, file transfer

> **Update 2026-12-10 (protocol v2).** The phone client is now one home screen
> plus a full-screen touchpad. The clipboard control plane, declarative panels,
> the joystick and the letter keyboard page were removed; file transfer stays
> implemented but has no phone entry point. The touchpad gained
> double-tap-drag, horizontal scroll, pinch, swipe mappings and PC-configured
> feel; app shortcuts replaced panels. The sections below describe the pre-v2
> state and are kept as history.

This milestone slice implements the parts of M2 that need no new platform
toolchain: pointer/key control from the PWA, clipboard text in both directions,
file upload/download with resume and BLAKE3 verification, the control lease with
an audit log, and the dictionary/command pipeline plus declarative panels. The
iOS/macOS halves and the device-management GUI remain open.

## What works

| Area | Implementation |
|---|---|
| Remote UI | `遥控` tab with three modes: touchpad (tap = left click, drag = relative move, long press = right click, two-finger drag = scroll, two-finger tap = right click, three-finger tap = middle click), a virtual joystick (deadzone + fine-control curve, 30 Hz relative steps), and a toggleable on-screen keyboard (main / F1–F12 / navigation pages with Ctrl/Alt/Shift latches and shifted digit labels). Quick rows still provide left/right click, scroll, Esc/Tab, arrows, Enter and Backspace |
| Pointer transport | 10-byte fast frames (`kind/seq/dx/dy/buttons/mods`) sealed into the control lane; falls back to `mouse` messages for clicks and wheels |
| Key transport | `key` messages with the modifier bitfield; the server maps `Key` to the platform backend |
| Clipboard read | `clipboard_get` → `clipboard_push` with the text currently on the PC clipboard |
| Clipboard write | `clipboard_set` → server writes, then echoes the authoritative value as `clipboard_push` |
| Clipboard consent | `clipboard_read` / `clipboard_write` stay off by default; `PALMPAD_CLIPBOARD=1` grants both to devices paired after that flag is on, and the desktop device page can grant or remove them for an existing device (the live session reloads the record on the next frame) |
| File upload | `file_offer` → `file_accept{offset}` → acknowledged `file_chunk`s → `file_complete{hash}` → `file_result{path}` |
| Resume | Partial data lives in `<root>/.incoming/<name>.<size>.part`; re-offering the same name/size/hash returns the existing length as the offset |
| Integrity | BLAKE3 of the whole file is recomputed at completion; size or hash mismatch removes the partial file and fails the transfer |
| Name safety | Only the final path component is kept, illegal characters and control characters are replaced, leading dots are stripped; the final name is made unique (`report (1).txt`) |
| Limits | 8 GiB per file, 4 MiB per chunk, 4 MiB frame ceiling enforced server-side |
| PWA UI | `文件` tab with upload picker + progress and a download list; folders can be entered and left (breadcrumb + 上一级), downloads carry the current subpath; `剪贴板` tab with read/write buttons and a text box |
| PC → phone download | `file_list` → `file_list_result`, `file_fetch` → `file_offer` + acknowledged `file_chunk`s → `file_result`; both messages carry an optional `path` for subdirectories; the phone verifies BLAKE3 and saves via a blob link |
| Shared folder | `PALMPAD_SHARE_DIR` (default `<downloads>/share`); lists files and subdirectories (folders first), and `file_list.path` / `file_fetch.path` navigate below the root. Every path component is validated (no empty, `.`, `..`, dotfiles or backslashes), the canonical target must stay inside the root, symlinks are never listed and cannot be followed out, and each file keeps the 512 MiB cap |
| Control lease | First pointer/key acquires; other devices get `code: "lease"`; `config control=take` takes over, `release` drops it; the lease is freed when the owner disconnects. The PWA shows a `接管控制` button on a lease error |
| Device admin API | `GET /devices` (list), `POST /devices/{id}/scopes` (replace scopes, validated list), `POST /devices/{id}/revoke`; loopback only. Each device carries live `online` (open control session) and `controlling` (holds the lease) flags from `device_summary`, so a management UI does not have to infer presence from `last_seen`. Revocation drops an open session on its next frame; scope edits apply on the next frame too (the session reloads the device record) |
| Desktop device page | `apps/desktop/ui`: every paired device with online/offline and "控制中" badges, paired/online/lease summary chips, a name/ID filter, per-scope checkboxes that save immediately (and replace the record in place so a background poll does not undo a click), and a revoke confirmation dialog. Ordering is online first then newest (`sort_devices_for_ui`) |
| Server push | Each authenticated session registers an unbounded channel; the control loop selects between inbound frames and server pushes (clipboard now, preview/audio later) |
| Clipboard change watch | Optional (`PALMPAD_CLIPBOARD_WATCH=1`, 1.5 s poll) pushes `clipboard_push` to devices with `clipboard_read`. The watcher adopts values this process wrote itself (phone `clipboard_set`, the temporary and restored text of a paste), so typing never echoes the phone's own text back, and it skips the read entirely while no `clipboard_read` device has a live session. The PWA still applies pushes live, but holds them behind a `载入更新` button while the clipboard box is focused, has unsaved edits, or is mid-IME composition |
| Audit log | Append-only JSON Lines at `<data>/audit.jsonl`: pairing, denials, takeovers, text commits (char count only), clipboard access, file offers/results, macro runs and session errors — never content. Rotates by size (8 MiB per file, keep 5; `PALMPAD_AUDIT_MAX_BYTES` / `PALMPAD_AUDIT_KEEP` override `RotationPolicy`) into `audit.1.jsonl`, …; `palmpad audit status|export|rotate`, loopback `GET /audit`, `GET /audit/export`, `POST /audit/rotate`, and desktop-shell buttons cover inspection, export (all segments oldest first) and manual rotation |
| Settings | `<data>/settings.json`: insertion mode, phone send mode, record cap, quick-bar preferences; `palmpad migrate` imports the Python app's file (`docs/migration.md`) |
| Dictionary | `<data>/dictionary.json`: literal / whole-word / regex rules, case-insensitive, applied before insertion and before commands |
| Commands | `<data>/commands.json`: exact / prefix / regex triggers with `key` or `exec` actions; templates `{time}`, `{date}`, `{all_text}`, `{prefix}`, `{content}`, `{1}`…`{9}`; `exec` runs only from the PC's own config |
| Declarative panels | `<data>/panels.json`: `{id, name, buttons[] {id, label, steps}}`; `steps` is a key/text sequence (`ctrl+s`, `"hi there", enter`). Only ids and labels travel; `macro_run` runs the steps on the PC under the control lease |
| PWA panels | `面板` tab renders `panel_list` and sends `macro_run`, with a busy state and the error surfaced inline |

## Enabling it

```bash
# serve the rebuilt PWA, enable clipboard consent, and choose a download dir
PALMPAD_CLIPBOARD=1 PALMPAD_CLIPBOARD_WATCH=1 \
PALMPAD_DOWNLOAD_DIR="$HOME/Downloads/PalmPad" \
PALMPAD_SHARE_DIR="$HOME/Downloads/PalmPad/share" \
PALMPAD_WEB_DIR=web/dist \
cargo run -p palmpad-cli -- 0.0.0.0:12000
```

Admin (loopback only):

```bash
curl -s http://127.0.0.1:12000/devices
curl -s -X POST http://127.0.0.1:12000/devices/<id>/scopes \
  -H 'content-type: application/json' \
  -d '{"scopes":["text","pointer","files","clipboard_read","clipboard_write"]}'
curl -s -X POST http://127.0.0.1:12000/devices/<id>/revoke
```

Startup prints `files:` (download dir), `share:` (shared folder), `panels:`
(loaded panels/buttons), `audit:` (log path) and `clipboard:` (off/on).
Clipboard scopes are granted at pairing time. A phone that paired before the
flag was set can get them through `POST /devices/{id}/scopes` (the desktop
shell has a checkbox UI; the PWA does not), and the change applies to its open
session on the next frame without re-pairing.

## Wire details

- `file_ack.offset` is the number of bytes written so far. The server writes
  the chunk to the OS and acks; `file_complete` flushes with `sync_all()` before
  hashing, so a crash can lose the tail but never yields a "done" file that was
  not hashed.
- Chunks must be sequential: `offset` has to equal the current end. A client
  that resumes uses the offset from `file_accept`.
- `hash` is lowercase hex (64 chars). `file_offer.hash` and `file_complete.hash`
  are both accepted; a mismatch with the `.part` sidecar discards stale data.
- A second offer for the same file replaces the previous in-flight transfer.
- The server knows who owns a transfer. Transfer ids are chosen by the client,
  so uploads record the offering device and downloads record the requesting
  device; only that device may chunk, complete, cancel or ack. `file_ack` and
  `file_cancel` also require the `files` scope (see `docs/security-review.md`).
- Clipboard is text only in this slice; `kind: image` returns `unsupported`.

## Tests

Rust (`cargo test --workspace`, 246 tests; 251 with
`--features palmpad-server/audio`, which needs `libasound2-dev` +
`libopus-dev`. M2 added the tests below, M3 adds the media-lane tests in
`docs/m3-status.md`):

- `share::tests::*` (6): listing hides dotfiles, folders and symlinks, traversal
  resolves only inside the share, symlinks that point out of it are refused,
  hashing + chunked re-read round-trips, and subdirectory listing/resolution
  stays inside the root (including a symlinked directory).
- `palmpad-input` (Linux): a full XWayland keymap still yields a usable
  backend (no spare keycode), clipboard writes do not wait for a forked
  selection owner, and clipboard reads capture stdout.
- `tests/m2_session.rs` also covers live scope edits: a scope removed from a
  connected device is denied on the next frame and works again when re-granted.
- `tests/m2_download.rs` (3): list + download a 300 KiB file with BLAKE3 check,
  path-traversal refusal, `permission` without the `files` scope, and a
  subdirectory list + download with `../` refused.
- `tests/m2_panels.rs` (4): `panel_list` announced after the session config,
  `macro_run` executing PC-defined key/text steps, unknown ids refused, and a
  device without `pointer` or without `commands` getting `code=permission`.
- `tests/m1_commands.rs` (3): dictionary rewrite then command, a failing command
  reported instead of typed, and a device without `commands` getting the
  dictionary rewrite but no command action.
- `commands::tests::*` (15): dictionary literal/whole/regex matching,
  case-insensitivity, command exact/prefix/regex, template placeholders,
  back-references, key-sequence parsing, exec argument parsing, home expansion.
- `panels::tests::*` (4): duplicate id rejection, key/text step parsing,
  registry lookup, shared-store reload.
- `state::tests::stale_session_drop_keeps_the_newer_one` (1).
- `tests/m2_session.rs::a_reconnect_survives_the_previous_sockets_close` (1).
- `transfer::tests::*` (10): verified transfer, resume across manager restarts,
  out-of-order chunk rejection, size/chunk limits, hash mismatch cleanup,
  incomplete transfer, path-traversal sanitisation, duplicate-name suffixing,
  malformed hash, and a foreign device being unable to write/complete/cancel an
  in-flight transfer.
- `audit::tests::*` (9): one JSON object per line with device metadata, the
  disabled no-op, a configuration-time error for an unwritable path, size-based
  rotation with segment bounds, segment ordering after repeated rotations,
  rotating an empty log, export of every segment oldest first, an export
  repairing a crash-truncated final line, and the env override parsing.
- `tests/audit_cli.rs` (6): `audit status` reports path/policy/segments without
  creating a log, `export` writes every segment oldest first (explicit and
  default target), `rotate` moves the live log and is idempotent, a missing log
  makes export fail without creating files, and help/unknown-command handling.
- `state::tests::control_lease_is_exclusive_until_takeover` (1),
  `clipboard_push_reaches_only_readers` (1), `revoke_marks_the_device_and_active_sessions` (1),
  `scopes_can_be_replaced` (1).
- `devices`/`store` tests: scope replacement on memory and SQLite stores (2).
- `lib.rs` HTTP tests: loopback list/scope/revoke incl. unknown scope and missing id (2);
  LAN callers get 403 (2); a presence/lease test asserting `online` and
  `controlling` in the list and the scope response, and that they follow the
  session rather than the device record (1); `/audit` + `/audit/export` +
  `/audit/rotate` on loopback (rotate moves the file, a second rotate is a
  no-op, export still returns the rotated entries) (1); an audit endpoint with
  no log reporting `enabled: false` and `409` (1); LAN clients refused on all
  three audit routes (1).
- `apps/desktop/src-tauri`: `sort_devices_for_ui` ordering (online first, newest
  first, stable on equal timestamps, records untouched) (4), the PWA resource
  lookup (3), and a test that reads the embedded window UI through
  `tauri::Assets` and asserts the device management page and audit-control
  markers are what got compiled in (1).
- `tests/m2_session.rs` (10): clipboard set/get round trip with a mock backend,
  scoped file upload end to end, resume after an IK reconnect, a paired device
  without the clipboard scope receiving `code=permission`, two devices fighting
  over control (lease error, takeover, release on disconnect, audit lines),
  server push + the clipboard watcher, mid-session revocation closing the
  socket, scope edits taking effect on the next frame without a reconnect, `file_ack`/`file_cancel`
  without `files` being refused, and a second device unable to steer a transfer
  it does not own.

Web (`cd web && npm test`, 18 tests):

- `cross-language.test.ts` now also asserts the clipboard scope error and
  uploads a 600 KiB file in 128 KiB chunks against the real CLI, then compares
  the bytes on disk. It also checks the announced panel list, the preview
  stream, the audio lane, a 400 KiB BLAKE3-verified download, and a download
  from a nested folder (`docs/2026`) with `../` refused.
- `input.test.ts` (16 tests) covers the DOM-free input models: touchpad tap /
  drag / long-press right click / two-finger scroll / two- and three-finger
  taps / cancel, joystick deadzone, clamping and speed curve, and the on-screen
  keyboard layout (protocol key names only, page cycling, shifted labels).

## Browser verification

Verified in the in-app browser against a real server with
`PALMPAD_TEXT_SINK=log` (no injection into the desktop):

- Pairing over the token URL reached `已连接`; the tabs rendered enabled.
- `文件` tab accepted a generated 300 KiB file, uploaded it to 100%, and showed
  `已保存到电脑：/tmp/phe2/files/浏览器上传.bin`; the bytes on disk matched the
  generated pattern exactly (300 KiB, BLAKE3 accepted by the server). The
  download list fetched a 120000-byte file from the share folder and reported
  it saved.
- Text commit still worked after the UI rewrite (`已上屏`).
- Clipboard tab rendered; read/write were not exercised against the real
  desktop clipboard to avoid touching the user's clipboard.

## Fixed while testing

- A phone that reconnected while its old socket was still closing had the new
  session's push channel removed by the old session's drop, so the fresh session
  died immediately. Sessions now carry a generation and a stale drop only
  unregisters itself.
- The Linux backend could end up as `linux-none` even on a working XWayland
  session: XWayland maps every keycode 8–255, and `X11Injector::connect` treated
  the missing scratch keycode (only needed for Unicode `type_text`) as fatal.
  The scratch keycode is now optional, so pointer/key/paste injection works and
  only `TextMode::Type/Direct` reports the limitation. Verified by injecting
  keys into `xterm` and pasting into a `zenity` entry through the real backend.
- Clipboard writes could hang forever: `wl-copy`/`xsel` fork a child that keeps
  the selection and inherits stdout/stderr, so `wait_with_output()` never saw
  EOF. The write path now uses null descriptors and waits only for the parent,
  plus an 80 ms settle before Ctrl+V. Regression tests cover both the daemon
  case and stdout capture.
- Scope edits used to apply only after a reconnect. The session now reloads the
  device record on every frame, so clipboard/audio/ASR/files grants and
  revocations take effect immediately (`scope_edits_apply_to_a_live_session`).
- Reloading the PWA replayed the single-use pairing token from the URL and
  showed `未连接`; with a stored device it now reconnects with the saved
  identity (and the token is ignored unless entered manually). A dropped socket
  also retries with backoff (5 attempts, 2–15 s), and a successful reconnect
  clears the previous error card so an old "input is not supported" message
  cannot mask the current backend.
- The desktop shell's dialogs never disappeared: `.modal { display: flex }`
  overrode the browser's `[hidden]` rule, so the empty confirm dialog (and its
  full-window backdrop) sat on top of the page and swallowed every click —
  including the device 撤销, 取消, 允许 and 拒绝 buttons. `style.css` now has
  `.modal[hidden] { display: none; }`; verified by launching the shell, opening
  the revoke dialog, cancelling it and revoking an offline device.

## Not yet done

- Clipboard image support; the change watch is polling text only.
- Native Wayland input needs the one-time uinput rule
  (`sudo bash scripts/setup-uinput.sh`, `docs/linux-input.md`); XWayland works
  without it. Window preview under Wayland and packaged audio are documented in
  `docs/m3-status.md`.
- Android APK needs a rebuild to package this UI; the transport is still in the
  WebView for the native shell.
- Windows/macOS input backends are written and cross-checked but not run on real
  hardware; iOS shell and desktop tray remain blocked.