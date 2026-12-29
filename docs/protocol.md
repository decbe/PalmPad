# PalmPad Wire Protocol v6

Status: implemented. v2 removed the old cloud-style ASR uplink, window-preview,
clipboard-control and panel messages, and added app switching. v4 drops the
audio source choice: `audio_start` always streams the PC's system audio, never
its microphone. v6 adds the WebRTC media plane (`rtc_*` signaling, `video`
scope, H.264 screen video, PC system audio and reverse phone-microphone Opus
audio over the same peer connection) while keeping the WebSocket media lane as
a fallback for **all three** media directions: H.264 screen video (kind 0x11),
Opus system audio (kind 0x10) and 48 kHz mono PCM phone-microphone (kind 0x12).
The `asr_*` messages (PC speech-to-text API, §4 Voice input)
and the phone-microphone offer/`mic` scope are additive on v6 and do not bump
the version. The Rust server, the PWA and the native host share this document.

This document is the single alignment source for the Rust server, the native
mobile host, and the PWA. The TypeScript types are generated from the Rust
`palmpad-core` definitions with `ts-rs`, so field names cannot drift.

---

## Terminology

The three media endpoints keep one name each in code, docs, and UI copy:

| Term | Endpoint | Do not write |
|---|---|---|
| `virtual mic` | The PC-side virtual microphone that apps record from | "virtual microphone" |
| `phone mic` | The phone microphone streamed to the PC | "手机麦克风" |
| `system audio` | The PC's system audio output streamed to the phone | — |

---

## 1. Principles

1. **Three lanes, three keys.** Control, media, and bulk use independent
   WebSocket connections and independent keys derived from the Noise transcript.
   A 1 GB file upload cannot delay a mouse event or an audio frame.
2. **One control message = one MessagePack map** with a `type` discriminator.
   Binary payloads use MessagePack `bin` (`serde_bytes`), never base64.
3. **High-rate input does not use MessagePack.** Pointer frames are a fixed
   10-byte binary layout on the control lane.
4. **Server state is authoritative.** The PC owns device pairing, permissions,
   config, command definitions, and insertion results.
5. **Idempotent commits.** `text_commit` and `file_complete` carry IDs; a
   reconnect retry must not insert or save twice.

---

## 2. Transport

| Lane | URL | Framing | Delivery |
|---|---|---|---|
| control | `ws://host:port/ws/control` (or `wss`) | MessagePack maps + fast binary frames | reliable, ordered |
| media (WS fallback for video/audio/mic) | `ws://host:port/ws/media?ticket=...` | media header + payload | audio/video may drop late frames; mic is client→host |
| rtc | UDP (ephemeral host port, browser→host) | DTLS-SRTP / RTP / RTCP | unreliable datagrams; loss/Drop tolerated |

File messages (`file_*`) travel on the control lane. A separate bulk lane is
not routed; the `bulk` key label is reserved for a future split.

- LAN default is plain `ws://` with Noise E2EE inside. TLS (`wss://`) is
  optional via the local-CA HTTPS listener (port 12443, `docs/https-lan.md`);
  it is required for browser `getUserMedia` (dictation and phone microphone).
- The control lane authenticates with the Noise handshake (plus an optional
  one-time token for first pairing); the media lane opens with a short-lived
  ticket issued on the control lane.
- Lane keys are derived from the Noise handshake hash with labels
  `b"control"` and `b"media"` (`b"bulk"` reserved), each suffixed `/i2r` or
  `/r2i` for the frame direction.
- Every lane frame is AEAD-protected; a frame from one lane or direction cannot
  be opened by another.
- RTC signaling (`rtc_offer` / `rtc_answer` / `rtc_error` / `rtc_stop`) rides
  on the control lane, so it inherits Noise encryption and authentication. RTC
  media itself is DTLS-SRTP over UDP with host-only ICE candidates.

### Reconnect

- Control lane reconnects first and re-runs Noise `IK` (paired device). IK is
  authenticated by the stored static key, so it does **not** show a SAS page or
  ask the PC user to approve again.
- A first pairing (`XX`) may walk every address of one discovery candidate; the
  phone checks the responder's static key after XX message 2 and abandons an
  address that now belongs to another PC (before sending its own static key).
  A hand-typed address has no announced key, so it stays a single attempt. If
  an attempt is aborted or superseded mid-walk, it never starts another address
  and never closes or overwrites the client of a newer attempt.
- The control lane is probed in the foreground every 5 s; 8 s without any
  inbound control frame on a visible page (including the pong to a ping) drops
  the half-open socket synchronously. While waiting for first-pairing approval
  (`pairing`), foreground resume never probes the control lane: the server is
  blocked in the desktop approval prompt and does not answer frames until
  `auth_ok`, so only a real WebSocket close, network loss/switch, or the
  approval timeout (the client waits about 125 s; foreground resume gives up at
  130 s) may interrupt that wait. Browser `online`/`offline`,
  `navigator.connection.change` (debounced; `effectiveType` jitter only probes
  a live session instead of rebuilding, while a real transport switch aborts a
  pending attempt or wakes a down session), visibility and `pageshow` triggers
  share the reconnect gate; duplicate `visibilitychange`/`pageshow` bursts are
  coalesced, offline pauses retries instead of burning backoff, and returning
  online/visible wakes immediately. A live session that fails the liveness
  probe, or whose media is already on fallback/failed, rebuilds the control
  session so the new session tries RTC media again before falling back to
  WebSocket media.
- A first pairing interrupted during the handshake or while waiting for PC
  approval retries the same QR token inside its TTL (bounded quick retries).
  The server only burns the token after `auth_ok` is sent; a retry reuses the
  existing non-revoked device record for the same static key. Expired/rotated
  tokens are reported as `invalid_token` and the phone clears the stale token
  and asks for a fresh QR.
- The media lane reconnects with a fresh ticket; it cannot reuse the old one.
  WS media transport drops retry with backoff while the control session stays
  up; audio stream loss/stall also self-heals without a reconnect. Video open
  intent is restored across control reconnects only when the host reports
  video available or supports WS media; phone-mic intent is not restored (it
  stays off until the user turns it on).
- Text drafts are kept on the phone; stale text is never auto-sent after a
  reconnect. The user confirms.

---

## 3. Pairing and handshake

```
QR: palmpad://pair?v=1&host=192.168.1.20&port=12000&pk=<b64>&fp=<hex>&token=<one-time>
```

- `pk` is the PC's static X25519 public key; `fp` is a hash fingerprint.
- `token` is a one-time pairing token with a 2-minute TTL. It is optional: a
  page opened by scanning carries it automatically, while a native app that
  only knows the PC address may omit it. When supplied, it is checked at
  connection start and burned only after `auth_ok` is successfully sent; a
  transport drop, rejected approval or failed `auth_ok` send inside the TTL
  leaves it usable for a retry. First pairing is still gated by the SAS
  approval on the PC.
- When the LAN HTTPS listener is enabled, the URI may also carry optional
  `tls=1&tls_port=12443` parameters and the server publishes
  `https://host:tls_port/#token=<token>` alongside the HTTP `web_url`. The
  HTTPS listener serves the same PWA and `/ws/control` (as `wss://`). See
  `docs/https-lan.md`.
- First pairing: Noise `XX`, then both sides display a **6-digit SAS** derived
  from the handshake transcript. The user confirms they match on the PC.
- Paired reconnect: Noise `IK`; the phone knows the PC static key, the PC knows
  the phone static key. Every connection uses fresh ephemeral keys, so the
  session has forward secrecy.

Handshake messages are carried in `auth`, `auth_challenge`, `auth_proof`,
`auth_ok` control messages; the `message` field is opaque Noise bytes.

---

## 4. Control messages

All messages are defined in `crates/palmpad-core/src/protocol.rs`.

### Session

| type | direction | fields |
|---|---|---|
| `hello` | phone → PC | `protocol`, `device_id?`, `role`, `capabilities` |
| `auth` | both | `message` (Noise bytes) |
| `auth_challenge` | both | `message` |
| `auth_proof` | both | `message` |
| `auth_ok` | PC → phone | `device_id`, `server_time` |
| `config` | both | `key`, `value` |
| `ping` / `pong` | both | `t` |
| `error` | both | `code`, `message` |

### Text

| type | direction | fields |
|---|---|---|
| `text_preview` | phone → PC | `id`, `text` |
| `text_commit` | phone → PC | `id`, `text`, `auto_send`, `attachments?` |
| `text_result` | PC → phone | `id`, `status` (`inserted`/`command`/`failed`), `detail?`, `app?`, `entry_id?`, `at?` |

`text_preview` may arrive at IME frequency. It is not persisted and does not
produce a result. Only `text_commit` is idempotent and produces `text_result`;
successful results are cached per `(device, commit id)`, while failed attempts
may be retried with the same id (nothing was inserted).

`app` is the host's best-effort name of the foreground application at commit
time (empty/absent when the platform cannot tell, e.g. native Wayland). When
the host stores send history, `entry_id` and `at` (Unix milliseconds) identify
the row so the phone can insert it without asking again.

`attachments` is an optional, additive list of **absolute paths** the phone got
from `file_result.path` after uploading files for this commit. The host builds
the inserted text as `text.trim_end()` followed by one path per line (paths
only when `text` is blank), then hands that string to the normal text pipeline.
The target application therefore receives text, not a media object. The field
is accepted only when the device has `text` + `files` and a transfer root is
configured; at most 3 paths are accepted, each non-empty, ≤ 4096 characters,
single-line (no CR/LF/NUL), absolute, without `.`/`..` components and inside
the host's download root. Attachment commits never run configured commands (a
command action would replace the message and drop the media), while the
dictionary rewrites only `text`, never the paths. A host that predates the
field ignores it.

### History

| type | direction | fields |
|---|---|---|
| `history_list` | PC → phone | `entries: [{id, app, title?, text, status, at, device?}]` |

`history_list` is the host's sent-text history, newest first. The phone asks
for it with `config {key: "history", value: {limit}}` (1–200, default 40) after
`auth_ok` and whenever the history view opens. The request requires the `text`
scope; a device without it receives `error {code: "permission"}`. History can
be disabled on the PC (`history_limit = 0`), in which case nothing is stored and
the phone receives an empty list. The list lives only on the host: there is no
phone-side copy, so an offline phone shows no entries.

### Input

| type | direction | fields |
|---|---|---|
| `key` | phone → PC | `key`, `mods`, `action` |
| `mouse` | phone → PC | `action` (`move`/`click`/`double`/`down`/`up`/`wheel`), `dx`, `dy`, `button?`, `delta` (vertical wheel), `hdelta` (horizontal wheel) |

Fast pointer frames (kind `0x01`) are preferred for `move` at 60–120 Hz.

Every paired device with the `pointer` scope may send pointer and key input
concurrently; there is no exclusive per-device control lease. The control
owner is one of **the latest active device**, **the desktop**, or **idle**, and
is tracked for display/audit only. A newly connected phone can operate
immediately without a takeover step. Sending `config {key: "control", value:
"take"}` clears a desktop reclaim (and remains audited), and `value: "release"`
drops the owner label back to idle. Ending the latest active session releases
the label automatically; other devices keep controlling.

The host may also reclaim control for the desktop (tray action / topbar
"收回控制权"). This releases any pressed pointer/key state and pushes a
structured `config {key: "control", value: {owner: "desktop", label: "桌面端",
can_take: true}}` to every live phone. While `owner: "desktop"` the phone
drops pointer/key/text-preview/app-activate input **silently** (no per-frame
`lease` error) but keeps the session, video, audio, files and ASR working; the
phone shows a non-blocking "桌面端正在控制，可点此取回控制权" hint. Any phone
takes control back with the same `control=take` message, after which the host
pushes `owner: "device"` and **all** phones resume input. Other owner values
are `owner: "device"` (with `id` and `label`, the latest sender) and
`owner: "idle"`. Legacy clients that only understand the string values
`"taken"`/`"released"` remain supported; they simply don't see the
desktop-owner distinction.

After `auth_ok` the PC sends `config {key: "auto_send"}`. On Linux it may also
send `config {key: "input_warning", value: "..."}` when the active injection
backend cannot reach the current desktop session (Wayland without
`/dev/uinput`); the phone displays it as a warning but still allows input.
Scope edits on the PC take effect on the next frame, without a reconnect.

The phone resolves the RTC capability before announcing `connected` with
`config {key: "rtc", value: "status"}`; the PC answers with the `rtc` config
object described below. The phone then subscribes to the read-only HUD facts
with `config {key: "telemetry", value: "on"}`. The PC answers with configs:
`input {backend, detail?}`, `audio` (capture backend name, when configured),
`hud {mode: "off"|"watermark"|"strip", opacity: 0.1–0.6}`,
`magnifier {size: "small"|"medium"|"large"}`, `rtc` and `pointer`. `watermark`
(the default) draws the field panel in the touchpad's top-right corner; `strip`
is the top bar with the full `PALMPAD_*` line; `off` hides both, and `opacity`
is the text transparency. The same keys are pushed again when the PC user
changes them. A `config {key: "pointer"}` carries
`{sensitivity, acceleration, inertia, gestures}` so the phone can apply the
touchpad feel without a settings screen of its own. `magnifier` selects the
phone screen-viewer PiP base size (default `medium`); the phone may locally
resize the rectangular PiP on top of that preset.

While an RTC video session is active, the host may push
`config {key: "cursor", value: {available, x, y, visible}}`. `x` and `y` are
the PC pointer hotspot normalized to the captured video (`0..1`), and
`visible` is false when the pointer leaves the shared monitor or the cursor is
hidden. The initial message carries `available: false` when the capture backend
cannot expose cursor metadata; the phone then disables the pointer-following
magnifier mode. Cursor positions are sent at most once per video frame and only
when they change.

### Shortcuts

The PC console keeps a list of custom shortcut buttons (`id`, optional `label`,
`key`, `mods`) in `settings.json` and shares it with connected phones. The phone
asks after `auth_ok` with `config {key: "shortcuts", value: "on"}` and the PC
answers `config {key: "shortcuts", value: {shortcuts: [...]}}`; the desktop
console broadcasts the same key after every add/edit/delete. No extra scope is
required to read the list (it carries only labels and keys); actually sending a
key still requires the `pointer` scope and the control lease.

```jsonc
{
  "shortcuts": [
    {
      "id": "shortcut-1",          // non-empty, unique within the list
      "label": "Orca 语音",         // optional, trimmed, ≤ 12 Unicode chars
      "key": "e",                  // serde name of palmpad_core::Key
      "mods": { "ctrl": true, "alt": false, "shift": false, "meta": false }
    }
  ]
}
```

The list holds at most 12 entries and an empty list is sent as
`{"shortcuts": []}` so the phone clears its copy. `key` must be the Rust `Key`
enum's serde name (`a`–`z`, `digit0`–`digit9`, `enter`, `escape`, `tab`, `space`,
`backspace`, `delete`, `up`/`down`/`left`/`right`, `home`, `end`, `page_up`,
`page_down`, `insert`, `f1`–`f12`, `volume_up`/`volume_down`/`volume_mute`,
`print_screen`, `comma`, `period`, `slash`, `semicolon`, `quote`,
`left_bracket`, `right_bracket`, `backslash`, `minus`, `equal`, `backtick`) — not
the platform `wire_name()` spellings (`esc`, `0`, `pageup`). A key whose name
does not deserialize would make the whole `key` control message undecodable.
The phone keeps the PC list in memory only and asks again after reconnecting.
This is an additive `config` key (like `pointer`/`hud`/`apps`): no new control
message type is added and the protocol version stays at 6.

### Apps

| type | direction | fields |
|---|---|---|
| `app_list` | PC → phone | `apps[] {id, name, icon?}` |
| `app_activate` | phone → PC | `id` |
| `config` (`key: "app"`) | PC → phone | `value {id, status}` |

The phone asks with `config {key: "apps", value: "on"}`; the PC answers with the
selected subset (at most 12). Only ids, names and an optional icon cross the
wire: the phone can never send a path or a command, and the registry refuses an
id the PC user did not select. `icon` is a `data:image/{png,svg+xml,webp,jpeg};base64,…`
URI the PC resolved from its own icon theme (Linux `.desktop` `Icon=`); files
over 64 KiB and unsupported formats are omitted, so the field is `null` when
the host cannot resolve one. The phone accepts only those image MIME types and
renders the URI with `<img>`, which cannot execute SVG scripts. Activation
needs the `apps` scope and is audited as `app_activate{app,status}`. On Linux
the id is a `.desktop` file id and activation goes through `gtk-launch`
(GApplication apps raise their existing window) with the parsed `Exec=` as
fallback; Windows launches Start Menu shortcuts with `ShellExecuteW` (icons are
not extracted there yet). `status` is `launched` or a readable failure.

### Files

| type | direction | fields |
|---|---|---|
| `file_offer` | phone → PC | `id`, `name`, `size`, `mime?`, `hash?` |
| `file_accept` | PC → phone | `id`, `offset` (resume point) |
| `file_chunk` | phone → PC | `id`, `offset`, `data` (bin) |
| `file_ack` | PC → phone | `id`, `offset` (bytes durably written) |
| `file_complete` | phone → PC | `id`, `hash` |
| `file_result` | PC → phone | `id`, `status`, `path?`, `detail?` |
| `file_cancel` | both | `id` |
| `file_list` | phone → PC | `path?` (relative folder; `null` = share root) |
| `file_list_result` | PC → phone | `entries` (`name`, `size`, `modified`, `dir`), `detail?` |
| `file_fetch` | phone → PC | `id`, `name`, `path?` (folder containing `name`) |

- **Uploads back the phone's attachment composer; browsing/download stays
  hidden.** The `+` picker starts `file_offer`/`file_chunk`/`file_complete` as
  each file is chosen; the returned absolute `path` values are held in the
  composer and committed in `text_commit.attachments`. The PC → phone shared
  folder (`file_list`/`file_fetch`) still has no phone entry point, so those
  messages stay stable for a future UI.
- Chunk size is chosen by the phone; the server accepts at most 4 MiB per
  chunk and 8 GiB per file. The server writes the chunk, then acks;
  `file_complete` flushes with `sync_all()` before hashing.
- `offset` must equal the current end of the partial file. Re-offering the same
  `name`+`size` with the same `hash` resumes at `file_accept.offset`, read from
  `<root>/.incoming/<name>.<size>.part`.
- A download reverses the direction: `file_fetch` is answered with `file_offer`
  (size + BLAKE3), one `file_chunk` per `file_ack` from the phone, then
  `file_result`. The phone recomputes BLAKE3 before saving.
- `path` is a `/`-separated relative folder: empty components, `.`, `..`,
  dot-prefixed names and backslashes are rejected, the resolved directory must
  stay inside the share root, and symlinks are never listed or followed out.
  `file_list_result.entries.dir` marks a folder (`size` is 0 for folders); the
  phone renders it as navigation rather than a download.
- `file_complete` verifies BLAKE3 (64 hex chars); a size or hash mismatch
  deletes the `.part` file and returns `failed`. Names are reduced to their
  final path component, sanitised, and made unique before the atomic rename.

### Attachments (phone composer)

The phone asks for the host's policy with
`config {key:"attachments", value:"on"}` after `auth_ok`. The host replies
`config {key:"attachments", value:{available, max_files, max_bytes, detail}}`.
`available` requires the device's `text` + `files` scopes and a configured
transfer root; `max_files` is 3 and `max_bytes` is 1 GiB for the composer (the
transfer lane itself still accepts up to 8 GiB); `detail` explains an
unavailable host in Chinese. A host that predates the request echoes the
unknown config; the phone treats attachments as unavailable and shows the
reason when `+` is tapped.

The flow is upload-then-commit: a file is saved under the host's download root
and its absolute path appears in `file_result.path`; the phone keeps that path
with the draft and sends it in `text_commit.attachments` when the user sends,
and the host inserts the composed text. Upload success alone does not insert
anything. A failed commit inserts nothing, so the phone keeps its draft and
paths and may retry; successful commits are cached by `(device, commit id)`
exactly like text-only commits.

### Voice input (PC speech recognition)

The phone can dictate into the composer, and the recognition runs on the PC
through a pluggable ASR engine. The host calls an OpenAI-compatible
`POST {base_url}/audio/transcriptions` endpoint (`multipart/form-data` WAV
upload, `Authorization: Bearer`); the former local Node/transcribe-cpp/
SenseVoice engine was removed. Without a saved API configuration the host
reports the lane as disabled. The phone's system IME and `text_*` path are
unchanged: recognised text is appended to the draft and the user still taps
send.

| type | direction | fields |
|---|---|---|
| `asr_start` | phone → PC | `id` |
| `asr_chunk` | phone → PC | `id`, `data` (bin) |
| `asr_stop` | phone → PC | `id` |
| `asr_cancel` | phone → PC | `id` |
| `asr_result` | PC → phone | `id`, `text`, `language?` |
| `asr_error` | PC → phone | `id`, `code`, `message` |

- **Audio format.** 16 kHz mono signed 16-bit little-endian PCM in MessagePack
  `bin` (never base64), streamed while recording. One capture per device; a
  new `asr_start` replaces the previous one. Captures are capped at 60 s
  (`1 920 000` bytes); exceeding it returns `asr_error {code:"too_long"}` and
  drops the capture.
- **Scope and audit.** Every ASR message requires the `asr` scope; a missing
  scope returns the existing `error {code:"permission"}` and is audited as
  `denied {scope:"asr"}`. Events `asr_start`, `asr_stop {bytes}`,
  `asr_result {chars, language, ms}`, `asr_error {code, ms}` and
  `asr_cancel {reason, phase}` are audited without storing recognised text.
- **Capability and availability.** `hello.capabilities` includes `"asr"`.
  After `auth_ok` the phone may ask `config {key:"asr", value:"on"}` and the
  PC answers `config {key:"asr", value:{available, detail}}`; `detail` is a
  readable Chinese explanation when no backend is configured.
- **Processing.** `asr_stop` queues a transcription off the control loop and
  pushes `asr_result` or `asr_error` carrying the same `id`. An engine trims
  leading/trailing silence and returns the recognised text; `language` is
  optional.
- **Lifecycle.** `asr_cancel`, a control-session close/replacement, device
  revocation or removing the `asr` scope cancels the capture and any running
  transcription. `asr_error` codes are `asr_unavailable` (no engine
  configured), `too_long`, `empty_audio` (empty/too short/silent),
  `invalid_state` (chunk/stop without a matching capture), `not_ready` (stale
  control session), `engine_timeout` and `engine_error`.
- **Host configuration.** No local runtime or model is required. The desktop
  console (`触控与显示` → `语音识别 API`) edits API base URL, model, key and
  optional language; they persist in `<data>/asr.json` (mode 0600 on Unix).
  The key stays on the host: it is never sent to phones, broadcast in
  `config`, or written to the audit log. `base_url` accepts either the API
  root (`https://api.openai.com/v1`) or the full `/audio/transcriptions`
  endpoint. Saving or clearing the config immediately reconfigures the engine
  and broadcasts `config {key:"asr"}` to live sessions. HTTP failures map to
  `engine_error` (401/403 auth, 404 endpoint, 429 quota, 5xx service) and a
  45 s request timeout maps to `engine_timeout`; responses must be JSON with
  a `text` string (optional `language`).

### Audio (legacy WebSocket fallback)

RTC audio is the preferred path when both sides support v6; the ticket lane
below remains fully supported and is the automatic fallback when RTC signaling,
ICE, or the host audio capture fails. The PC → phone stream uses a one-time
ticket:

| type | direction | fields |
|---|---|---|
| `audio_start` | phone → PC | `sample_rate`, `channels`, `frame_ms`, `bitrate` |
| `audio_ticket` | PC → phone | `ticket`, `sample_rate`, `channels`, `frame_ms`, `bitrate`, `expires_ms` |
| `audio_stop` | phone → PC | `stream` |
| `audio_level` | PC → phone | `stream`, `rms` |

Audio packets travel on the media lane as Opus (`kind 0x10`), 20 ms frames at
48 kHz mono. There is no source field: the PC always captures the default
sink's monitor (system audio), never a microphone. `audio_start` requires the
`audio` scope; the ticket is spent by a `/ws/media?ticket=…` upgrade and cannot
be replayed. A build without the `audio` cargo feature answers with a text
frame saying the encoder is missing instead of opening the lane.

A media ticket is a lease on the control session that minted it: closing that
session, replacing it with a newer session, or issuing a newer ticket for the
same device ends the older stream. A device has at most one active audio
stream; the newest ticket wins. A replaced control session receives
`error {code:"superseded"}` before its lane closes, and should not reconnect
automatically.

If audio cannot start, `audio_start` answers with one of:

- `audio_unavailable`: this host has no capture backend/encoder configured;
- `audio_not_ready`: the control session is not current (usually a reconnect
  race); the phone may retry after reconnecting;
- `permission`: the device lacks the `audio` scope.

### WebRTC media plane (v6)

The RTC media plane carries screen video and PC system audio in one
`RTCPeerConnection`, and can additionally carry the phone's microphone in the
reverse direction (browser `audio sendonly` → PC virtual microphone). The
`/ws/media` lane is the fallback for **all three**: `video_start`/`video_ticket`
(H.264), `audio_start`/`audio_ticket` (Opus), and `mic_start`/`mic_ticket`
(PCM). WebRTC remains the preferred path; only transport/negotiation failures
(`unsupported`, `ice_failed`, `rtc_unavailable`, …) switch a capability to its
WebSocket lane. Business errors (permissions, user stop, revoked, …) keep their
existing handling and never trigger a fallback.

Support is advertised in both directions: the phone includes `ws_media` in
`hello.capabilities` when it can open the media lane, and the PC includes
`"ws_media": true` in the `config` message with key `rtc` so the phone knows
the host supports the fallback before attempting any `*_start` request.

| type | direction | fields |
|---|---|---|
| `rtc_offer` | phone → PC | `request_id?`, `sdp`, `options? {max_fps?, max_width?, max_height?, max_bitrate_kbps?}` |
| `rtc_answer` | PC → phone | `request_id?`, `sdp` |
| `rtc_error` | PC → phone | `request_id?`, `code`, `message` |
| `rtc_stop` | both | `request_id?`, `reason?` |

#### WebSocket video fallback control messages

| type | direction | fields |
|---|---|---|
| `video_start` | phone → PC | `request_id?`, `options? {max_fps?, max_width?, max_height?, max_bitrate_kbps?}` |
| `video_ticket` | PC → phone | `request_id?`, `ticket`, `expires_ms`, `codec`, `width`, `height`, `max_width`, `max_height`, `fps`, `bitrate_kbps` |
| `video_error` | PC → phone | `request_id?`, `code`, `message` (required) |
| `video_keyframe` | phone → PC | `request_id?` (requests a fresh IDR; coalesced host-wide to one per 500 ms) |
| `video_stop` | phone → PC | `request_id?` |

`video_start` is rejected with `video_error` when the device lacks the
`video` scope (`permission`), the session is not current (`not_ready`), or the
host has no screen-capture/H.264 backend (`rtc_unavailable`). A ticket is
single-use, expires after 60 s and is bound to the current session generation
and a per-kind epoch; `video_stop` cancels the video stream only, leaving any
audio or microphone stream untouched. `video_ticket` reports the host's
capture cap (`width`/`height`/`fps`) and the actual SPS-derived `codec`
(`avc1.xxxxxx`), so the phone can configure WebCodecs or MSE without guessing.

#### WebSocket microphone fallback control messages

| type | direction | fields |
|---|---|---|
| `mic_start` | phone → PC | `request_id?` |
| `mic_ticket` | PC → phone | `request_id?`, `ticket`, `expires_ms`, `codec`, `sample_rate`, `channels`, `frame_ms` |
| `mic_error` | PC → phone | `request_id?`, `code`, `message` (required) |
| `mic_stop` | phone → PC | `request_id?` |

`mic_start` is rejected with `mic_error` when the device lacks the `mic`
scope (`permission`) or the session is not current (`not_ready`). Its ticket
is likewise single-use, 60 s TTL, session-bound and independent of the audio
and video tickets. The PC writes accepted PCM frames into the host virtual
microphone only while the device is current, the `mic` scope is present and
the ticket epoch is live; revocation or scope removal stops the stream
immediately.

- **Offer validation.** The SDP is capped at 32 KiB (a 32 KiB limit protects
  the control lane from junk). Only `video` and `audio` m-lines are accepted.
  For receive media the phone offers `recvonly` (disabled port=0 m-lines are
  skipped; active `inactive` is rejected) and the PC answers
  `sendonly`/`inactive`. For the phone microphone the phone offers one
  `audio sendonly` m-line carrying its local track; the PC answers `recvonly`
  (or `inactive`). One `audio recvonly` and one `audio sendonly` m-line may
  coexist in the same offer/session; duplicates per direction are rejected.
  Any `application`/SCTP m-line (DataChannel) is rejected. Video uses H.264
  Constrained Baseline with packetization-mode 1; the profile-level-id
  follows the host capture cap: `42c01f` for ≤720p, `42c028` for 1080p, and
  `42c032` for 2K/1440p. The host defaults to the monitor's native resolution
  capped at 2560×1440 @ 30 fps, so a 1080p screen stays 1080p and a 2K screen
  stays 2K (never upscaled). Both audio directions use Opus 48 kHz mono. No
  STUN/TURN servers are configured: the PC answers with a single host IPv4 UDP
  candidate and runs ICE-lite; the browser gathers its own host candidate too.
  There is no DataChannel or relay.
- **Authorization.** A video m-line needs the `video` scope. Opening the phone's
  screen viewer while sharing is off is the passive share request: the host
  starts the capture backend (on Linux this opens the system ScreenCast picker),
  answers the offer, and begins sending frames once the PC user approves. A
  cancelled or failed prompt ends the session with `capture_denied`. A
  `recvonly` audio m-line needs the `audio` scope and a configured audio capture
  backend (`audio_unavailable` otherwise). A `sendonly` microphone m-line
  needs the explicit `mic` scope (not granted by default; enable it per device
  in the desktop device page) and an available virtual-microphone backend
  (`mic_unavailable` otherwise); a mic-only session does not require the
  video or audio backends. Missing `mic` returns `rtc_error {code:"permission"}`
  and audits `rtc_denied {scope:"mic"}`. Audio-only and mic-only sessions work
  without screen sharing being on. `rtc_offer` requires the current control
  session (`not_ready` otherwise). Permission denials, share prompts, starts
  and stops are audited (`rtc_denied`, `rtc_share_requested`, `rtc_start`
  with `"mic": true|false`, `rtc_stop`, `rtc_stop_request`).
- **Lease and lifecycle.** A device has one active RTC session; a new offer
  replaces the old one (`reason: "replaced"`). Closing/replacing the control
  session, revoking the device, removing the required scope (including `mic`
  while a mic session runs), or stopping screen sharing (video sessions only)
  cancels the session and pushes `rtc_stop {reason}` to the phone.
  `reason: "permission"` carries no scope field (removing any required
  `video`/`audio`/`mic` scope can produce it), so the phone shows neutral
  permission guidance when the session media is mixed. A session cancels on
  client `rtc_stop` without a server push; stopping, replacing,
  revoking or cancelling a mic session stops the Opus decoder and closes the
  virtual-microphone feed (the persistent source node stays available for the
  next session). The host binds a concrete host IPv4 address (`state.host`,
  then `PALMPAD_RTC_BIND`, then a route lookup) on an ephemeral UDP port; the
  same address is advertised as the host candidate.
- **Media.** The PC encodes H.264 (OpenH264 software, Annex-B access units,
  SPS/PPS prepended to IDR) and Opus 20 ms frames (`audio` feature). The
  default capture cap is 2560×1440 @ 30 fps with a 10 000 kbps initial
  bitrate; the actual resolution is the monitor's native size up to that cap
  (no upscaling). RTCP PLI/FIR requests trigger an IDR; TWCC/REMB estimates
  adapt the video encoder bitrate within the offer's cap (clamped
  300–12000 kbps). On Linux capture uses xdg-desktop-portal ScreenCast +
  PipeWire (monitor source, restore token under the data dir) for video and the
  existing `pw-record`/`parec` sink monitor for audio.
- **Phone microphone receive (Linux virtual source).** Incoming host-to-phone
  Opus packets arrive on the `sendonly` audio m-line and are emitted by
  `palmpad-webrtc` as `HostOutput::MediaData`, decoded by `OpusDecoder`
  (48 kHz mono, 20 ms frames) and written as raw s16le PCM to an `AudioSink`.
  On Linux the media layer exposes a persistent PipeWire `Audio/Source` named
  `palmpad_mic` (description `PalmPad 手机麦克风`) via `pw-loopback`, plus a
  per-session `pw-cat --playback --raw ... -` feed into the `palmpad_mic_in`
  node; PCM goes through stdin because PipeWire 1.4 ignores file operands in
  raw mode. Writes are non-blocking through a small bounded queue that drops
  the oldest frames. `pw-loopback` and each session's `pw-cat` are spawned and
  owned by long-lived owner threads, which kill/reap them on stop/drop; the
  owner thread also carries `PR_SET_PDEATHSIG` (which is per-thread, not
  per-process) so a process crash still reaps the helpers. The default source
  is never changed. Hosts without the `audio` feature, without
  `pw-loopback`/`pw-cat`, or on non-Linux platforms report `mic_unavailable`.
  Limitations: concurrent mic sessions feed the same source and mix; running
  two processes with the same default names (for example desktop and a CLI
  built with `--features audio`) creates duplicate PipeWire nodes; the 150 ms
  startup probe only confirms the helper did not exit immediately, and later
  failures surface through `available()`/`write()` (the feed reports
  `mic_failed` when a write fails). See `docs/mic-spike.md` for the validated
  PipeWire/str0m findings.
- **Transport preference.** The PWA opens the RTC session first for audio when
  `rtc.audio` is true; if negotiation, ICE, timeout, or the host rejects it,
  the controller falls back automatically to the legacy `audio_start` ticket +
  `/ws/media` lane for that control session and does not retry RTC audio on the
  same connection. Video and the phone microphone use the same pattern: an
  RTC transport failure (or a browser without WebRTC) switches that capability
  to its WebSocket ticket + `/ws/media` lane for the current control session and
  does not retry RTC on the same connection. A new control session starts with
  RTC again. Business failures never trigger a fallback; a failed video toggle
  leaves touch, text and audio working. The phone microphone is an explicit top-bar toggle
  shown only when `rtc.mic` is true; it is off by default, is not persisted and
  is not re-enabled automatically after reload or reconnect. Turning it on
  requires a secure context (`https://…:12443`) and `navigator.mediaDevices.getUserMedia`
  (mono audio with echo cancellation, noise suppression and auto gain); the
  local track is sent on a `sendonly` audio transceiver alongside any
  `recvonly` audio/video transceivers. Turning it off, disconnecting, host
  stop, or closing the page immediately calls `track.stop()`. Any renegotiation
  while a session is active (mic on/off, video/PC audio toggles) is staged and
  committed only after the host accepts the new offer: a pre-commit failure
  (permission/device, `requestRtc` timeout, `bad_offer`, `rtc_unavailable`,
  `mic_unavailable`) preserves the existing session, and the UI is synced from
  the tracks that session actually retains. While the mic is active, changing
  only video/audio reuses the existing local mic track rather than calling
  `getUserMedia` again. If a staged switch that would turn the mic off fails,
  the client stops the old local mic track so it cannot keep capturing/sending
  while the UI shows off. A failure after the committed shared session is
  active (`mic_failed`, ICE failure, or timeout) ends that shared session;
  touch/text/dictation remain independent.
- **`config {key: "rtc"}` status object.** Fields: `available` (video backend
  usable), `video` (video capability), `audio` (audio backend + feature
  configured), `mic` (virtual-microphone backend + `audio` feature usable),
  `codecs` (`["h264","opus"]`), `sharing` (desktop share switch),
  `capturing` (frames flowing), `active` (any RTC session), `video_active`
  (a video RTC session), `mic_active` (a phone-microphone RTC session),
  `viewers` (session count), `viewer` (device name), `width`, `height`,
  `max_width`, `max_height`, `fps`, `bitrate_kbps`, `detail`, `cursor`,
  `connected`, `frames_sent`, `bytes_sent`, `mic_packets_received`,
  `mic_bytes_received`. `cursor` reports whether the capture backend can expose
  pointer positions for the pointer-following magnifier. The PC pushes this
  object when sharing state, session state, or cap changes.
- **Errors.** `bad_offer` (invalid/oversized/forbidden SDP or codec),
  `permission` (missing scope), `capture_denied` (the share prompt was
  cancelled/failed or sharing stayed off), `rtc_unavailable` (no video
  backend/UDP bind), `audio_unavailable` (no audio capture/encoder),
  `mic_unavailable` (virtual-microphone backend unavailable or build without
  `audio`), `not_ready` (stale control session). The phone treats audio/video
  errors as a media-path failure and falls back to legacy WS audio for audio;
  microphone errors are surfaced with guidance and never stop audio playback.

---

## 5. Binary frames

### Fast pointer (control lane)

```
offset  size  field
0       1     kind = 0x01
1       4     seq (u32 BE)
5       2     dx  (i16 BE)
7       2     dy  (i16 BE)
9       1     flags = buttons (bits 0-2) | mods (bits 3-6)
```

`buttons`: bit 0 left, bit 1 right, bit 2 middle.
`mods`: bit 3 ctrl, bit 4 alt, bit 5 shift, bit 6 meta.
Total: 10 bytes. At 120 Hz that is ~1.2 KB/s before AEAD.

### Media frame (media lane)

```
offset  size  field
0       1     kind (0x10 Opus, 0x11 H.264 video, 0x12 PCM microphone)
1       1     stream id
2       4     seq (u32 BE)
6       8     pts_ms (u64 BE)
14      1     flags
15      ...   payload
```

Total header: 15 bytes.

Payload layouts:

- `0x10` (Opus, PC → phone): the Opus packet bytes as produced by the host
  encoder; `stream` is the audio stream id, `flags` is reserved (0).
- `0x11` (H.264, PC → phone): `width: u32 BE || height: u32 BE ||
  Annex-B access unit`. The first 8 bytes of the payload are the coded
  dimensions; the rest is one or more NAL units separated by 3- or 4-byte
  Annex-B start codes (SPS, PPS and IDR for a keyframe). `flags` bit 0 (`0x01`)
  marks an IDR access unit; the receiver must drop non-keyframes until it has
  seen one and may request a fresh keyframe on the control lane.
- `0x12` (PCM, phone → PC): 48 kHz mono signed 16-bit little-endian samples,
  20 ms per frame (960 samples / 1920 bytes). Payloads must be non-empty,
  even-length and at most 4096 bytes; `flags` is reserved (0).

---

## 6. Discovery (mDNS + UDP beacon)

Discovery is an optimization: QR and a typed address always work. Nothing
announced here is trusted; it only ranks connection candidates. The Noise
handshake still proves the server's static key.

### 6.1 DNS-SD

- Service type: `_palmpad._tcp.local.` (trailing dot required).
- Instance: `PalmPad-<sanitized hostname>-<fp6>`.
- Host: `<hostname>.local.`; `enable_addr_auto` publishes every non-loopback
  IPv4 interface address, so multi-homed PCs work without a fixed address.
- SRV port: the TCP port the HTTP server actually bound.
- TXT records (UTF-8 strings, one packet):

| key | value |
|---|---|
| `v` | advert schema, `1` |
| `proto` | `PROTOCOL_VERSION` (`6`) |
| `fp` | 16 uppercase hex chars: first 8 bytes of SHA-256(server static key) |
| `pk` | base64url (unpadded) 32-byte X25519 static public key |
| `name` | display name (`PALMPAD_NAME`, default hostname) |
| `path` | `/ws/control` |
| `pair` | `1` when first pairing is allowed |

`fp` is `Identity::short_fingerprint()`; the client recomputes
`SHA-256(pk)[..8]` rather than trusting a mismatched pair.

### 6.2 UDP beacon

- UDP port 12001 (`PALMPAD_DISCOVER_PORT`), IPv4 broadcast.
- Request: exactly `PALMPAD_DISCOVER/1`.
- Reply: `PALMPAD/1 ` followed by one JSON object:

```json
{"v":"1","service":"palmpad","name":"Desk","fp":"0123456789ABCDEF",
 "pk":"<base64url>","port":12007,"protocol":6}
```

The responder ignores non-matching datagrams, rate-limits one reply per source
per 250 ms, and only answers private/link-local addresses. The reply carries
the real TCP port, so a 12000–12099 fallback is invisible to the phone.

### 6.3 `/health`

`GET /health` is unauthenticated and returns the identity discovery matches on:

```json
{"status":"ok","protocol":6,"service":"palmpad","name":"Desk",
 "fp":"0123456789ABCDEF","pk":"<base64url>","port":12000,
 "input":"linux-uinput","input_detail":null}
```

Only the public key and fingerprint are exposed; both already travel in the QR
and on the LAN. The phone uses `/health` for the on-demand deep scan and for
probing a saved address.

### 6.4 Phone policy

- Rank: saved key + reachable, saved key, same subnet, reachable, remembered.
- Auto-connect only when exactly one saved PC is present; several saved PCs
  show a picker; an unpaired PC always needs a tap.
- First pairing still goes through `XX` + the 6-digit SAS approval (or a QR
  token). Discovery can never approve a device.
- A saved PC that answers with a different static key is rejected, not
  re-paired silently.
- Reconnect is unlimited while the app is in the foreground (0.5 s → 10 s
  backoff) and is woken immediately when discovery sees the same key again.

### 6.5 Port selection

`PALMPAD_PORT` (desktop) or an explicit CLI address is strict. Without it the
server tries 12000, then 12001–12099, then an ephemeral port. The bound port is
used for the QR URI, mDNS SRV and beacon reply.

---

## 7. Error codes

| code | meaning | client action |
|---|---|---|
| `auth` | handshake failed / SAS mismatch | stop reconnecting, re-pair |
| `unknown_device` | the saved device id is not on this PC | stop retrying; scan the current QR |
| `device_revoked` | the PC removed this phone | stop retrying; re-pair |
| `device_mismatch` | IK proved a static key that differs from the stored device | stop retrying; re-pair |
| `pairing_rejected` | the user declined the SAS prompt on the PC | do not auto-retry (it would prompt again) |
| `invalid_token` | QR token expired, rotated or burned after a successful AuthOk | phone clears the stale token; refresh the QR and scan again |
| `identity_mismatch` | (client-side) XX found a different static key than the announcement | try the next address of the same candidate |
| `decrypt` | AEAD failure | drop frame; repeated failures close the lane |
| `replay` | sequence regression | drop frame, log |
| `malformed` | unknown type / bad fields | drop, log |
| `permission` | device lacks the scope | show a clear prompt on the phone |
| `lease` | legacy: another device owned the exclusive control lease (no longer emitted for a second device; the desktop owner drops input silently instead) | show the non-blocking "接管控制权" hint; `config control=take` to take over; do not treat as a disconnect |
| `unsupported` | platform/engine unavailable | fall back to the documented alternative |
| `audio_unavailable` | host has no audio capture/encoder | show the reason, do not retry in a loop |
| `mic_unavailable` | host virtual-microphone backend is unavailable (non-Linux, missing `pw-loopback`/`pw-cat`, or `audio` feature off) | show the reason; keep audio/video/ASR working; do not retry in a loop |
| `audio_not_ready` | control session was replaced (reconnect race) | keep the intent and retry after reconnect |
| `asr_unavailable` | host has no ASR API configured (`<data>/asr.json` missing or incomplete) | show the reason (`detail`) and point the user to the desktop `触控与显示` page; do not retry in a loop |
| `too_long` | voice capture exceeded the 60 s cap (`1 920 000` bytes) | stop recording; let the user retry shorter |
| `empty_audio` | capture was shorter than 0.2 s or silent | show "没有识别到语音"; let the user retry |
| `invalid_state` | `asr_chunk`/`asr_stop` for an unknown or replaced capture | restart dictation |
| `engine_timeout` | local transcription exceeded the 60 s job timeout | show the reason; let the user retry |
| `engine_error` | helper or model failed while transcribing | show the reason; let the user retry |
| `bad_offer` | invalid/oversized/unsupported RTC SDP | fall back to legacy audio; close/share UI shows error |
| `capture_denied` | the share prompt was cancelled/failed or sharing stayed off | show the reason; let the user retry from the phone |
| `rtc_unavailable` | RTC video backend/UDP bind unavailable | hide/disable video; keep audio fallback |
| `not_ready` | RTC offer arrived for a stale control session | reconnect the phone |
| `rtc_failed` | ICE/media connection failed or timed out (client-side) | fall back to WS audio; let the user retry video |
| `superseded` | another control session took over | stop auto-reconnecting; reconnect only on user action |
| `ratelimit` | too many pairing attempts | back off |

---

## 8. Versioning

- `hello.protocol` carries `PROTOCOL_VERSION` (currently 6).
- A mismatch is rejected with `error(code:"unsupported")` before any feature
  negotiation. The PWA and the native shell are bundled with the same version
  as the server they connect to, so this only matters for stale pages.
- New optional fields are additive; unknown fields are ignored by both sides.
  The optional `text_commit.attachments` field, the
  `config {key:"attachments"}` request/reply, and the additive `asr_*` message
  family + `asr` scope / `config {key:"asr"}` / `"asr"` capability do not bump
  the version. Likewise the phone-microphone additions are additive on v6: an
  `audio sendonly` m-line in the same `rtc_offer`, the `mic` scope (not in
  default scopes), the `"mic"` capability, and `mic`/`mic_active`/
  `mic_packets_received`/`mic_bytes_received` fields in `config {key:"rtc"}`.
- Removing a field or changing semantics bumps the protocol version.

---

## 9. Mini program note (future, not MVP)

The WeChat LAN exception lets a released mini program connect to
`ws://192.168.x.x:port` when the phone and PC are on the same subnet and the IP
is not the phone's own. That is enough for text/control/files. It is **not**
enough for the full product: WeChat suspends the JS thread 5 s after background,
`live-player` cannot carry our Opus stream, and iOS has no mDNS. If a mini
program client is built later, it should reuse the control/bulk messages and
leave audio playback to the native app.
