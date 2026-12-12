# PalmPad Wire Protocol v4

Status: implemented. v2 removed the ASR, window-preview, clipboard-control and
panel messages, and added app switching. v4 drops the audio source choice:
`audio_start` always streams the PC's system audio, never its microphone. The
Rust server, the PWA, the native host and the WeChat mini program share this
document. Audio gained an optional `codec` field (`opus` or `pcm_s16_le`)
without a version bump; clients that omit it keep the Opus stream. The
mini program asks for PCM because it has no Opus decoder.

This document is the single alignment source for the Rust server, the native
mobile host, and the PWA. The TypeScript types are generated from the Rust
`palmpad-core` definitions with `ts-rs`, so field names cannot drift.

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
| media | `ws://host:port/ws/media?ticket=...` | media header + payload | audio may drop late frames |
| bulk | `ws://host:port/ws/bulk?ticket=...` | control-style maps with `File*` messages | reliable, flow-controlled |

- LAN default is plain `ws://` with Noise E2EE inside. TLS is optional.
- Each lane opens with a short-lived ticket issued by the control handshake.
- Lane keys: HKDF-SHA256 over the Noise handshake hash with labels
  `b"control"`, `b"media"`, `b"bulk"`, each suffixed `/i2r` or `/r2i` for the
  frame direction.
- Every lane frame is AEAD-protected; a frame from one lane or direction cannot
  be opened by another.

### Reconnect

- Control lane reconnects first and re-runs Noise `IK` (paired device).
- Media/bulk lanes reconnect with a fresh ticket.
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
  only knows the PC address may omit it. When supplied, it must be valid and is
  burned; first pairing is still gated by the SAS approval on the PC.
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
| `text_preview` | phone → PC | `id`, `text`, `seq`, `live_id?`, `composing` (default false) |
| `text_commit` | phone → PC | `id`, `text`, `auto_send`, `live_id?`, `force` (default false) |
| `text_cancel` | phone → PC | `id`, `live_id?`, `restore` (default false) |
| `text_result` | PC → phone | `id`, `status` (`inserted`/`command`/`failed`), `detail?`, `app?`, `entry_id?`, `at?` |
| `text_bind` | phone → PC | `request`, `draft`, `field?` |
| `text_target` | PC → phone | `request`, `draft`, `status` (`bound`/`needs_focus`/`unsupported`/`busy`/`failed`), `live_id?`, `target?`, `detail?` |
| `text_field_list` | phone → PC | `request` |
| `text_field_list_result` | PC → phone | `request`, `app`, `title?`, `fields: [{id, role, label?, value?, focused, secure}]`, `detail?` |
| `text_sync` | PC → phone | `live_id`, `state` (`syncing`/`paused_focus`/`paused_caret`/`paused_conflict`/`paused_unsupported`/`target_lost`/`ended`), `detail?` |
| `text_target_value` | PC → phone | `live_id`, `text`, `at` |

`text_preview` may arrive at IME frequency. It is not persisted and does not
produce a result. Only `text_commit` is idempotent and produces `text_result`;
successful results are cached per `(device, commit id)`, while failed attempts
may be retried with the same id (nothing was inserted).

`app` is the host's best-effort name of the foreground application at commit
time (empty/absent when the platform cannot tell, e.g. native Wayland). When
the host stores send history, `entry_id` and `at` (Unix milliseconds) identify
the row so the phone can insert it without asking again.

#### Live text (`text_live_v1`)

Live mirroring is negotiated by capability: the host advertises
`text_live_v1` in `hello.capabilities`; phones without it keep the old
preview/commit behavior, and old hosts simply never offer it. The protocol
version stays at 4.

A live session is bound to one concrete input field, not to an application.
Binding requires the `fields` scope (default off; preview/commit only need
`text`). The phone binds the field that currently has OS focus (`field: null`)
or a field id from a recent `text_field_list_result`; ids are opaque,
short-lived handles and are never interpreted by the phone.

`text_target.target` describes the field: `app`, `title?`, `role?`, `label?`,
`value?` (seed value, omitted for password fields), `secure`, `live`,
`readable`, `caret_at_end`, `has_selection`. `live` is true only when the host
can read the value, there is no selection and the caret is at the end. With
`live: false` the session is monitor-only: the field value is read and external
edits are pushed to the phone, but previews are never written; the text is
inserted once at commit. Password fields are never bound.

`live_id` is issued by the host and identifies the session. Previews carry it
plus a monotonically increasing `seq`; previews with a stale id or sequence are
dropped. `composing: true` updates the draft on the host without writing it
(the host times out a stalled composition after ~2 s). Every host-side write
is preceded by a focus/caret/selection re-check and followed by a read-back;
the observed value, not the intended one, becomes the next baseline. The write
primitive follows the host's insert mode: Paste by default, Unicode typing for
ASCII suffixes when Type/Direct is selected and the backend can type them, and
Paste as the fallback when it cannot.

`text_sync` is pushed on health transitions. On `paused_*` and `target_lost`
the host stops writing and does not resume silently: the phone either rebinds
(a new `text_bind`/`live_id`), ends the session, or sends
`text_commit {force: true}` to explicitly overwrite a paused field. A `force`
commit still requires the field to be focused, readable, selection-free and
with the caret at the end. `text_target_value` carries a value the user typed
on the PC; the phone may adopt it while its draft is idle, otherwise it shows
a "load" affordance.

Committing with a live id first stops the session, verifies the same field and
clears the mirrored text, then runs the normal commit path (dictionary,
commands, Paste/Type/Direct, history). If the field cannot be cleared the
commit fails and nothing is inserted twice. Committing while another live
session is active with a missing or different `live_id` is rejected.
`text_cancel` with `restore: true` rewrites the field to its bind-time value
when the field is still healthy; the default keeps whatever is there.

`text_field_list` enumerates up to 32 editable fields of the focused window.
Values are short snippets, password fields omit them, and the list itself
requires the `fields` scope.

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

Only one device holds the control lease. The first pointer/key event acquires
it; a second device receives `error {code: "lease"}`. Sending
`config {key: "control", value: "take"}` transfers the lease (ack
`value: "taken"`), and `value: "release"` drops it. Ending the session releases
it automatically.

After `auth_ok` the PC sends `config {key: "auto_send"}`. On Linux it may also
send `config {key: "input_warning", value: "..."}` when the active injection
backend cannot reach the current desktop session (Wayland without
`/dev/uinput`); the phone displays it as a warning but still allows input.
Scope edits on the PC take effect on the next frame, without a reconnect.

The phone then subscribes to the read-only HUD facts with
`config {key: "telemetry", value: "on"}`. The PC answers with three configs:
`input {backend, detail?}`, `audio` (capture backend name, when configured) and
`hud {mode: "off"|"watermark"|"strip", opacity: 0.1–0.6}`. `watermark` (the
default) draws the field panel in the touchpad's top-right corner; `strip` is
the top bar with the full `PALMPAD_*` line; `off` hides both, and `opacity` is
the text transparency. The same keys are pushed
again when the PC user changes them. A `config {key: "pointer"}` carries
`{sensitivity, acceleration, inertia, gestures}` so the phone can apply the
touchpad feel without a settings screen of its own.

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

- File transfer is currently **hidden in the phone UI but fully implemented**;
  the messages below stay stable so it can be re-exposed without protocol work.
- Chunk size is chosen by the phone from the link profile and the server's
  `max_frame_size` (server cap: 4 MiB, file cap: 8 GiB). The server writes the
  chunk, then acks; `file_complete` flushes with `sync_all()` before hashing.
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

### Audio

The PC → phone stream uses a one-time ticket:

| type | direction | fields |
|---|---|---|
| `audio_start` | phone → PC | `sample_rate`, `channels`, `frame_ms`, `bitrate`, `codec?` |
| `audio_ticket` | PC → phone | `ticket`, `sample_rate`, `channels`, `frame_ms`, `bitrate`, `expires_ms`, `codec` |
| `audio_stop` | phone → PC | `stream` |
| `audio_level` | PC → phone | `stream`, `rms` |

`codec` is `opus` (the default when omitted) or `pcm_s16_le`. The PWA and the
native shell omit it and receive Opus (`kind 0x10`). The WeChat mini program
sends `pcm_s16_le` and receives raw little-endian signed 16-bit samples
(`kind 0x11`), because it has no Opus decoder; the PC skips the encoder in that
mode and the ticket echoes the chosen codec so the client can verify it.

Audio packets travel on the media lane, 20 ms frames at 48 kHz mono. Opus
frames (`kind 0x10`) carry the encoded packet; PCM frames (`kind 0x11`) carry
960 samples = 1920 bytes. There is no source field: the PC always captures the
default sink's monitor (system audio), never a microphone. `audio_start`
requires the `audio` scope; the ticket is spent by a `/ws/media?ticket=…`
upgrade and cannot be replayed. A build without the `audio` cargo feature
answers with a text frame saying the encoder is missing instead of opening the
lane. `sample_rate`/`channels` are advisory: the current server always produces
48 kHz mono and clients must follow the ticket.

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
0       1     kind (0x10 Opus, 0x11 PCM s16le LE)
1       1     stream id
2       4     seq (u32 BE)
6       8     pts_ms (u64 BE)
14      1     flags
15      ...   payload
```

Total header: 15 bytes. PCM payloads are `channels × samples_per_channel × 2`
bytes with no container header; the ticket supplies the format.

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
| `proto` | `PROTOCOL_VERSION` (`3`) |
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
 "pk":"<base64url>","port":12007,"protocol":4}
```

The responder ignores non-matching datagrams, rate-limits one reply per source
per 250 ms, and only answers private/link-local addresses. The reply carries
the real TCP port, so a 12000–12099 fallback is invisible to the phone.

### 6.3 `/health`

`GET /health` is unauthenticated and returns the identity discovery matches on:

```json
{"status":"ok","protocol":4,"service":"palmpad","name":"Desk",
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
| `decrypt` | AEAD failure | drop frame; repeated failures close the lane |
| `replay` | sequence regression | drop frame, log |
| `malformed` | unknown type / bad fields | drop, log |
| `permission` | device lacks the scope | show a clear prompt on the phone |
| `unsupported` | platform/engine unavailable | fall back to the documented alternative |
| `audio_unavailable` | host has no audio capture/encoder | show the reason, do not retry in a loop |
| `audio_not_ready` | control session was replaced (reconnect race) | keep the intent and retry after reconnect |
| `superseded` | another control session took over | stop auto-reconnecting; reconnect only on user action |
| `ratelimit` | too many pairing attempts | back off |

---

## 8. Versioning

- `hello.protocol` carries `PROTOCOL_VERSION` (currently 4).
- A mismatch is rejected with `error(code:"unsupported")` before any feature
  negotiation. The PWA and the native shell are bundled with the same version
  as the server they connect to, so this only matters for stale pages.
- New optional fields are additive; unknown fields are ignored by both sides.
- Removing a field or changing semantics bumps the protocol version.

---

## 9. WeChat mini program client

`apps/weapp` is a full companion client built with native WXML/WXSS/JS. It
speaks the same v4 protocol: `hello` carries `role: "phone"` and
`capabilities: ["text", "pointer", "apps", "files", "audio_pcm_v1"]`.
There is no separate endpoint and no Origin/User-Agent check.

- **Transport**: `wx.connectSocket` to `ws://IP:port/ws/control` and, after the
  ticket, `/ws/media`. The WeChat LAN exception permits plain `ws://` to a
  same-subnet, non-local IP; TLS and server-domain checks are not involved.
- **Crypto**: the shared TypeScript Noise/lane implementation, bundled with
  esbuild. A runtime polyfill installs `TextEncoder`/`TextDecoder` and a
  synchronous `crypto.getRandomValues` backed by an asynchronously refilled
  pool from `wx.getRandomValues`. X25519 requires BigInt, so the target base
  library is 2.24.0.
- **Audio**: requests `codec: "pcm_s16_le"` and plays `kind 0x11` frames with
  `wx.createWebAudioContext`. It is foreground-only: WeChat suspends the JS
  thread about 5 s after backgrounding, so the client closes the media socket
  on hide and re-requests a ticket on show. Output latency is roughly
  150–300 ms, fine for music and video, not for monitoring.
- **Discovery**: mDNS is unavailable; the client sends the UDP beacon on
  12001 and probes `/health`. QR (`wx.scanCode`) and a typed `host:port`
  remain fallbacks. First pairing still needs the PC's SAS approval.
- **Files**: `wx.chooseMessageFile` picks a chat file, chunks are read with
  `FileSystemManager.readFile(position, length)` and uploaded with the normal
  `file_*` messages and BLAKE3 verification.

The client keeps at most two WebSocket connections (control + media), well
under WeChat's limit of five. See `docs/weapp.md` for building, DevTools
setup and the device checklist.
