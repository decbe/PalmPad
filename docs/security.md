# PalmPad Security Model

Status: M0. The Noise handshake and lane AEAD are implemented and tested; device
registry, scopes, and audit are M1/M2.

---

## 1. Goals and non-goals

**Goals**

- Passive LAN observers cannot read text, keys, files, audio or screen video.
- An active attacker cannot impersonate the PC without the QR static key, and
  cannot MITM first pairing without the 6-digit SAS being noticed.
- Every device is individually identified and revocable.
- Compromise of a device key does not decrypt past sessions (forward secrecy).
- A relay/mini-program transport only ever sees ciphertext.

**Non-goals**

- Protecting a phone whose browser or OS is already compromised.
- Hiding metadata from the relay (connection timing, room id, frame sizes).
- Preventing a user from approving the wrong SAS if they do not look.
- Protecting a PWA whose HTML/JS was tampered with before it was loaded.

---

## 2. Threat model

| Threat | Mitigation |
|---|---|
| Same-Wi-Fi passive sniffing | Noise `IK`/`XX` + AEAD on every lane; RTC media is DTLS-SRTP |
| Active LAN attacker without QR key | Noise `IK` authentication; `XX` + SAS for first pairing |
| Attacker records and replays frames | Noise transport nonces + lane sequence numbers |
| Stolen phone / device key | Device revoke, per-device scopes, control lease, audit |
| Malicious paired device | Scope checks (including explicit `video` and `mic` scopes); commands are PC-defined IDs; no remote arbitrary exec; RTC offers validated and media-only |
| Compromised PC | Out of scope; the PC is the trust anchor |
| Malicious relay | Relay only forwards opaque ciphertext; E2EE terminates at the peer |
| Tampered PWA page | Documented E2EE ceiling; native shell bundles its own UI; optional HTTPS |

---

## 3. Handshake

We use the Noise Protocol Framework, not a custom handshake.

### First pairing: `Noise_XX_25519_ChaChaPoly_BLAKE2s`

- The phone scans a QR containing the PC static public key and host/port, or
  simply enters the address in the native app.
- The QR may also carry a one-time pairing token. The token is optional: it
  keeps unsolicited clients from opening the approval prompt, but the SAS
  comparison plus the explicit approval on the PC is the authentication gate.
  When a token is supplied it must be valid and is burned.
- `XX` exchanges both static keys with forward secrecy.
- Both sides derive a **6-digit SAS** from the completed handshake transcript
  and display it. The user confirms they match on the PC before the device is
  registered.
- The PC stores the phone static public key; the phone stores the PC static
  public key.

### Reconnect: `Noise_IK_25519_ChaChaPoly_BLAKE2s`

- The initiator (phone) knows the responder's (PC's) static key from the QR.
- The responder learns the initiator's static key, which must match a registered
  device.
- Fresh ephemeral keys per connection provide forward secrecy: stealing a
  static key later does not decrypt recorded sessions.

### Lane keys

After the handshake, both sides have the same transcript hash. Each lane and
direction gets its own key, so the two sequence counters never share a key and
a frame reflected back at its sender cannot be opened:

```
HKDF-SHA256(salt = "palmpad-noise-v1",
            ikm  = transcript_hash,
            info = "control" | "media" | "bulk"  ||  "/i2r" | "/r2i")
```

The initiator (phone) sends with `/i2r` and receives with `/r2i`; the responder
(PC) does the opposite. A frame sealed for `control/i2r` cannot be opened by
`media/i2r`, `control/r2i`, or any other combination.

### Lane frame

```
seq (8, BE) || nonce (24) || XChaCha20-Poly1305(ciphertext)
```

- `seq` must equal the receiver's next expected value; replay and reordering are
  rejected before decryption.
- `seq` is also the AEAD AAD, so tampering with it fails the MAC.
- Random 24-byte nonce per frame; the key never repeats a nonce.

### What is not used

- No 4-digit PIN chosen by the phone.
- No plaintext mode.
- No "decrypt failure means plaintext" fallback.
- No token in the URL path that can be logged by a reverse proxy; the QR
  fragment is not sent to the server.

---

## 4. Device identity and authorization

Each paired phone has a static X25519 keypair and a device record:

| Field | Meaning |
|---|---|
| `device_id` | random stable id |
| `name` | user-editable label |
| `public_key` | Noise static public key |
| `scopes` | `text`, `pointer`, `files`, `audio`, `asr`, `video`, `mic`, `apps`, `commands` |
| `created_at`, `last_seen` | audit |
| `revoked` | immediately rejected at handshake |

- New devices get the scopes the single-screen phone uses; `video` and `mic`
  are **not** granted by default and must be enabled explicitly per device.
  `audio` gates PC system audio sent to the phone, while `mic` gates the
  reverse direction (the phone microphone feeding the PC virtual microphone);
  neither is implied by the other. The `files` scope gates uploads and the
  attachment composer; the `apps` scope only allows activating ids the PC user
  selected, so it grants no new capability on its own.
- The phone never gets the ability to create or modify commands. It can execute
  a PC-defined command ID only.
- The `commands` scope gates text-command matching; a device without it gets
  dictionary text insertion but no key/exec action.
- The `asr` scope gates local speech-to-text (`asr_*` messages). A device
  without it receives `error {code:"permission"}` and audit `denied {scope:
  "asr"}`. Transcription stays on the PC (local transcribe-cpp + SenseVoice,
  no cloud service); the server passes audio to the Node helper only through
  a private (0600) temporary file that is removed after the request, and audit
  records only byte/character counts and language, never recognised text.
  Removing the scope, revoking the device or closing/replacing the control
  session cancels the capture and kills the helper process.
- `exec` actions are defined locally on the PC; the wire protocol has no
  arbitrary command payload.
- The app registry is the boundary for `app_activate`: the phone sends an opaque
  id, the PC refuses ids that are not selected, and only a local
  `.desktop`/`.lnk` file is ever launched. No path or command line travels.
- Transfer ids are client-chosen, so the server binds every upload and download
  to the device that created it: only that device may chunk, complete, cancel or
  ack, and `file_ack`/`file_cancel` also require the `files` scope.
- Attachment commits (`text_commit.attachments`) require both `text` and
  `files`. The host accepts at most 3 paths; each must be absolute, non-empty,
  at most 4096 characters, single-line (no CR/LF/NUL), free of `.`/`..`
  components and inside the host's own download root, so the field can only
  reference files the host just received. The composed text is inserted into
  the focused app exactly like ordinary text; a chat target therefore sees the
  PC's absolute path (including the download directory), which is the
  documented behavior of this feature. Attachment commits do not run
  configured commands, and the dictionary rewrites only the typed text.

### Control ownership and desktop reclaim

Every paired device with the `pointer` scope may control the pointer and
keyboard concurrently; there is no exclusive per-device lease. The owner label
tracks the latest active device for display and audit only, so adding a second
phone does not require a takeover. The desktop can reclaim control at any
time; it releases stuck input and pushes a structured `control` config with
`owner: "desktop"`. While the desktop owns control, every phone silently drops
input but keeps the session and non-control lanes alive. Any phone can take
control back (`control=take`, acknowledged and audited), which re-enables input
for all phones. Device authentication, the per-device `pointer` scope, revoke,
and the desktop reclaim gate remain the access-control boundary.

### Panic and audit

- A global hotkey and tray menu action disconnect all devices and stop input
  injection and audio capture immediately.
- Device administration (`GET /devices`, scope replacement, revoke) is
  loopback-only; revoking a device drops its open session on the next frame.
  Revoked records are kept for 3 or 7 days (default 7) and then purged from
  `devices.db`; the console's device page exposes the same retention choice
  (including "永久" to keep them). Legacy rows are backfilled with their revoke
  time on the first start after upgrading, so an upgrade never deletes an old
  record immediately.
- Every pairing, permission denial, control takeover, scope change, revoke,
  text commit (including its attachment count), file offer/result, app
  activation and audio start/stop is appended to `audit.jsonl` (JSON Lines,
  under the data dir). Entries carry a timestamp, device id/name and a small
  detail object; text and file bytes are never logged.
- Media lanes are authorized by one-time tickets (60 s, single use, bound to the
  session transcript and the per-kind media epoch); a revoked device is refused
  on its next frame, including mid-stream audio, video or mic. WebSocket video
  (`video_start`/`video_ticket`), audio (`audio_start`/`audio_ticket`) and phone
  microphone (`mic_start`/`mic_ticket`) each carry their own epoch, so opening
  one stream never supersedes another. Every media frame is sealed with a
  Noise-transcript-derived `media` lane cipher; tickets are additive on v6 and
  only sent to hosts advertising the `ws_media` capability. The mic fallback
  still requires HTTPS and `getUserMedia`; WebSocket does not relax that rule.
- WebRTC media is gated by the `video`/`audio`/`mic` scopes, the desktop
  screen-share switch, the current control session, and the device's lease. A
  paired phone with the `video` scope may open the share prompt by requesting
  the screen, but capture only starts after the local user approves the system
  portal dialog; the screen-share switch still stops any running video session.
  SDP signaling travels on the Noise-encrypted control lane; RTC offers are
  capped at 32 KiB, must be video/audio only (no `application`/DataChannel
  m-lines), may contain at most one `audio sendonly` phone-microphone m-line in
  addition to `recvonly` video/audio, and answers are `sendonly`/`recvonly`/
  `inactive` as appropriate. A mic m-line requires the explicit `mic` scope and
  an available local virtual-microphone backend (`mic_unavailable` otherwise);
  a device without `mic` receives `rtc_error {code:"permission"}` and audit
  `rtc_denied {scope:"mic"}`. Received Opus is decoded only on the PC and fed
  to the local virtual source; it is not forwarded, recorded or logged. On
  Linux the virtual source is a PipeWire `Audio/Source` (`palmpad_mic`, shown
  as `PalmPad 手机麦克风`) whose per-session feed is killed when the session
  stops, is replaced, or the scope/device is revoked, and whose helper
  processes also die with the parent (`PR_SET_PDEATHSIG`). Browser capture
  needs a secure context (HTTPS) and the OS/browser microphone permission.
  Media uses DTLS-SRTP over UDP with host-only ICE candidates (no STUN/TURN, no
  relay). Stopping sharing cancels video sessions without cancelling audio-only
  or mic-only RTC sessions; revoking a device, removing the required scope, or
  replacing/closing the control session cancels the RTC session on the next
  500 ms lease check and via immediate cancellation. RTC start/stop (including
  `"mic": true|false`), share prompts and denials are audited (`rtc_start`,
  `rtc_stop`, `rtc_stop_request`, `rtc_share_requested`, `rtc_denied`).
- The log is local-only; export is explicit. The panic hotkey/tray actions are
  part of the desktop shell (not yet built).

### Sent-text history (text content is stored on purpose)

The audit trail answers "who did what" and therefore never stores content. The
send history is the one deliberate exception, because the phone shows the user
their own recent text back:

- One row per successful `text_commit` is written to `<data dir>/history.db`
  (SQLite, WAL). Failed commits store nothing.
- A row holds the text, the device name, the timestamp and the host's
  best-effort foreground app name/window title. It never holds a path, pid or
  command line.
- Retention is `settings.history_limit` (default 200, 20–1000, `0` disables the
  feature and clears existing rows). The oldest rows are trimmed on every write
  and on any settings change.
- Reading requires the `text` scope over the encrypted control lane. A revoked
  or scope-less device gets `error {code: "permission"}` and no payload.
- The list is shared by every paired device; the desktop console shows the
  newest rows and can wipe the table in one click ("清空全部"). There is no
  phone-side clear, so the PC owner keeps the final say.
- The phone keeps no copy: an offline phone shows an empty list.
- `audit.jsonl` still records only `{chars, status}` for a commit, so the audit
  trail remains content-free even when history is on.

Foreground attribution is best-effort: X11/XWayland windows expose their pid,
`WM_CLASS` and title; Windows uses the foreground window's process image;
macOS uses the frontmost on-screen window's owner name. A native Wayland
session has no portable way to answer, so those rows show "未知应用" rather
than guessing.

---

## 5. Key storage

| Side | Storage |
|---|---|
| PC static key | `<data dir>/identity.key` — one 32-byte X25519 private key as hex, written atomically (temp file + rename) with mode `0600` on unix |
| Phone static key (native) | iOS Keychain / Android Keystore |
| Phone static key (PWA) | IndexedDB, origin-bound; clearing site data requires re-pairing |
| Pairing token | memory only, 2-minute TTL |
| App registry | PC `settings.json` (selected ids only; discovery is in-memory) |

### The PC identity is persistent, and that matters

The QR carries the PC public key; every phone stores it and reconnects with
Noise `IK` against it. A server that generated a fresh key on each boot would
invalidate every pairing at the next restart, so the key is loaded once and
reused:

- `Identity::load_or_create(<data dir>/identity.key)` is called by both the
  headless CLI and the desktop shell before `AppState::with_identity`.
- The file holds **only** the private key; the public key is re-derived on load
  (`Identity::from_private`), so a truncated file cannot silently produce a
  different public key.
- A missing file is the normal first run and is created. A **malformed** file is
  an error that stops startup with `cannot use … (delete it to re-pair every
  device)` — silently rotating the key would be worse than refusing to start.
- The temp file is chmod `0600` before the rename, so the key is never readable
  by another user even for an instant on a permissive umask.

Tests: `palmpad-crypto` unit tests cover restart stability, the `0600` mode,
an IK handshake against the reloaded key, a corrupt/short file being refused,
and private-key → public-key derivation. `crates/palmpad-cli/tests/identity_cli.rs`
drives the real binary twice against one data dir and asserts the `pk=` in the
printed pairing URI is unchanged, that two data dirs are two different PCs, and
that a corrupt key file aborts startup.

Private keys are never logged, never put in QR codes, and never sent over the
wire. The QR only contains the PC **public** key and fingerprint.

**Known gap:** the key is a plaintext file, not an OS-keychain entry. That is
the documented fallback, and it is what both shells do today; keyring support is
not implemented.

---

## 6. E2EE boundaries

### LAN HTTP + E2EE (PWA)

The WebSocket payloads are E2EE, but the HTML/JS itself is delivered over plain
HTTP. An attacker who can modify that response can inject JS and exfiltrate the
QR key or the IndexedDB key. This is the same browser-E2EE ceiling the existing
PalmPad documents. It protects against passive sniffing and against active
handshake attackers who cannot modify the page, not against a page-tampering
attacker.

### Native shell

The native shell bundles its own UI and runs the Rust host; the WebView never
needs to load the PC's HTML. This removes the page-tampering ceiling for the
full-featured client.

### Optional HTTPS

For users who want a true secure context (Service Worker, Clipboard API, Wake
Lock, `getUserMedia`), the server can generate a local CA and certificate. The
phone installs the CA once. This is optional because it adds friction; the
native shell does not need it.

### Relay / mini program (future)

A relay only forwards opaque lane frames. It can see room IDs, timing, and
frame sizes, but not text, keys, files or audio content. The pairing
QR for relay mode carries the PC static key, so the relay cannot MITM the
handshake.

---

## 7. Failure handling

- Handshake failure: close the lane with a specific reason; never downgrade to
  plaintext.
- AEAD failure: drop the frame; repeated failures close the lane.
- Replay/sequence regression: drop and log; do not advance the sequence.
- Unknown message type: `error(code:"malformed")`; do not execute.
- Permission denied: `error(code:"permission")`; the phone shows which scope is
  missing. Microphone backend failures (`mic_unavailable`) are reported without
  affecting audio playback, video, touch/text or dictation.
- Revoked device: reject at handshake with `auth`; do not reveal whether the
  device id exists.

---

## 8. Open risks

1. **User ignores the SAS.** Mitigation: large type, PC-side confirmation, and a
   short pairing window. This is a detection control, not prevention.
2. **PWA page tampering on HTTP.** Documented; native shell or optional HTTPS.
3. **iOS local network permission.** If WeChat/system denies it, a LAN
   connection can time out silently; the client needs a 3-second timeout and a
   clear permission hint (relevant to the future mini program, not the native
   shell).
4. **No post-quantum protection in v2.** X25519/ChaCha20 only. A hybrid
   X25519+ML-KEM handshake can be added later without changing the message
   schema.

The M4 audit with per-finding evidence, fixes and residual risks is in
`docs/security-review.md`.
