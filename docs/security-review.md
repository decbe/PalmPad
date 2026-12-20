# Security review — M4

Date: 2026-12-10. Scope: the Rust server (`palmpad-server`), the handshake and
lane crypto (`palmpad-crypto`), the CLI/diagnostics surface, and the trust
boundary they present to a paired phone. The PWA and the Tauri shells were
reviewed only where they call into that boundary.

Method: manual reading of every handler on the control and media lanes, the
transfer/share/command code, the device registry and the audit/diagnostics
writers, checked against the threats in `docs/security.md`. Findings were
reproduced with the integration tests named below. This is not an external
penetration test, and no dependency-advisory scan was run.

## Result

| ID | Severity | Issue | Status |
|---|---|---|---|
| F1 | High | Upload transfer ids are client-chosen, but a second paired device could write to, complete or cancel another device's transfer | fixed |
| F2 | High | `file_ack` / `file_cancel` had no `files` scope check and no ownership check; any authenticated device could acknowledge a download it did not request | fixed |
| F3 | Medium | `macro_run` required only the `pointer` scope; a device trusted to type but not to run PC actions could execute panel buttons | fixed |
| F4 | Medium | Command matching ran for every text commit; the `commands` scope existed but was never checked | fixed |
| F5 | Low | A symlink inside the share folder could point outside it; `list` also advertised such entries | fixed |
| F6 | Low | The PC identity key is a plaintext `0600` file rather than an OS keychain entry | accepted, documented in `docs/security.md` §5 |
| F7 | Low | `exec` actions can carry `{cwd:…}` and text templates as arguments | accepted, PC config is the trust anchor |
| F8 | Informational | PWA HTML/JS is served over plain HTTP; no rate limit on pairing attempts | accepted, documented ceiling |

No open High/Medium finding remains in the code reviewed here.

## Findings and fixes

### F1 — Transfer ids are not capabilities (High, fixed)

`FileOffer.id` is chosen by the client and was used as the only key into
`TransferManager`. The `files` scope proves the caller may transfer files, not
that this id belongs to it. A second paired phone that learned or guessed an id
could `file_chunk` into the `.part` file, `file_complete` it under its own hash,
or `file_cancel` it, i.e. corrupt, hijack or destroy another phone's upload.

Fix: each in-flight upload records its owner and every later operation compares
it.

- `Receive.owner` — `crates/palmpad-server/src/transfer.rs:33`.
- `chunk` rejects a foreign owner before touching the file —
  `crates/palmpad-server/src/transfer.rs:150`.
- `complete(client hash)` distinguishes "unknown transfer" from "belongs to
  another device" — `crates/palmpad-server/src/transfer.rs:177`.
- `cancel` only removes the transfer when the owner matches —
  `crates/palmpad-server/src/transfer.rs:196`.
- `ws.rs` passes `device.id` as the owner for offer/chunk/complete —
  `crates/palmpad-server/src/ws.rs:488`, `:510`, `:535`.

Tests: `transfer::tests::another_device_cannot_touch_an_in_flight_transfer`
(unit) and `tests/m2_session.rs::a_second_device_cannot_steer_a_transfer_it_does_not_own`
(real session: second device's chunk and complete fail, its cancel is a no-op,
the owner still finishes and the bytes match).

### F2 — Download acks were unrestricted (High, fixed)

`file_ack` carries a client-chosen id and an offset. The download task waits for
one ack before sending the next chunk. Without a scope and ownership check, any
authenticated device could ack another device's download at an arbitrary offset,
which makes the streamer skip data or end early (a denial of service on the
download, and a way to truncate a file the victim then saves).

Fix:

- `state.rs` stores the requesting device with the pending ack
  (`FetchAck` — `crates/palmpad-server/src/state.rs:75`), and `ack_fetch`
  delivers only to that device, leaving the channel armed on a mismatch —
  `crates/palmpad-server/src/state.rs:394`.
- `ws.rs` checks the `files` scope and audits a mismatch as
  `denied / not the transfer owner` — `crates/palmpad-server/src/ws.rs:621`.
- `file_cancel` gets the same `files` check and the `TransferManager` ownership
  check — `crates/palmpad-server/src/ws.rs:634`.

`file_cancel` has no reply frame by design; a denied cancel is recorded in the
audit log rather than answered (answering would let a prober distinguish
"unknown id" from "not yours").

Tests: `tests/m2_session.rs::acks_and_cancels_need_the_files_scope` (scope
removed → `error.code == "permission"` for both messages) and the second-device
test above (owner audit line `not the transfer owner`).

### F3 — Panel buttons bypassed the `commands` scope (Medium, fixed)

`macro_run` executed PC-defined key/text steps but only checked `pointer`. A
device deliberately granted `pointer` but not `commands` (the two are separate
scopes in `docs/security.md` §4) could still trigger every panel button, which
is exactly the "preconfigured action" class the `commands` scope describes.

Fix: require both, `pointer` for the injection and `commands` for the action —
`crates/palmpad-server/src/ws.rs:657` and `:660`. The check runs before the
panel lookup and before the control lease, so a denial has no side effect.

Tests: `tests/m2_panels.rs::macro_requires_the_pointer_scope` and
`::macro_requires_the_commands_scope` (reconnect with `["text"]` and with
`["text","pointer"]`; both get `code=permission` and the mock backend records no
input).

### F4 — Commands ran without the `commands` scope (Medium, fixed)

`CommandTextSink::commit` always matched `commands.json` and could press keys or
start a process (`exec`). Only `text` was required, so revoking `commands` had no
effect.

Fix: command matching is gated on `device.has_scope("commands")`; without it the
dictionary rewrite is still applied and the text is still inserted, so a locked
down device is degraded rather than broken —
`crates/palmpad-server/src/commands.rs:611`.

Test: `tests/m1_commands.rs::commands_need_the_commands_scope` (scope
`["text"]`, input `扣的` → inserted as `code`, no `ctrl+o`).

### F5 — Symlinks in the share could escape it (Low, fixed)

`ShareFolder::resolve` used only the final path component, which stops `../`
traversal, but `fs::metadata` follows symlinks. A symlink placed in the share
could serve any file the PC user can read; `list` also showed it.

Fix: canonicalize the candidate and require it to stay under the canonical share
root — `crates/palmpad-server/src/share.rs:139`. `list_in` checks the directory
entry's own type and skips symlinks — `crates/palmpad-server/src/share.rs:61`.
Symlinks that resolve inside the share still work. Subdirectory downloads reuse
the same checks: `resolve_dir` rejects empty, `.`, `..`, dot-prefixed and
backslash components (`relative_dir_parts`,
`crates/palmpad-server/src/share.rs:218`) and canonicalizes the directory
before `resolve_in` joins the final name, so `file_list.path` and
`file_fetch.path` cannot leave the root.

Test: `share::tests::symlinks_cannot_escape_the_share` (escaping link is not
listed, `resolve`/`prepare` fail; an inside link resolves) and
`share::tests::subdirectory_paths_cannot_escape` (including a symlinked
directory and `../` in both listing and fetching).

### F6 — Identity key storage (Low, accepted)

`<data dir>/identity.key` is a plaintext 32-byte X25519 private key, written to
a temp file, chmod `0600` before an atomic rename
(`crates/palmpad-crypto/src/handshake.rs:130`). This is the documented fallback;
an OS keychain entry is not implemented. Anyone who can read the user's data
directory can impersonate the PC to paired phones, but that is already inside
the threat model (the PC is the trust anchor and the data dir holds the device
registry and audit log too). No change.

### F7 — `exec` argument surface (Low, accepted)

`exec` runs `Command::new(program).args(args)` with **no shell**, and never
inherits the phone's text as environment or stdin
(`crates/palmpad-server/src/commands.rs:498`–`:503`). It does expand templates
such as `{all_text}` and `{content}` into arguments, and supports a leading
`{cwd:…}` marker — `crates/palmpad-server/src/commands.rs:514`.

This is intended: the only way to create an `exec` action is to edit
`commands.json` in the PC data directory. The wire protocol can name a command
id, not define or modify one, and the loopback admin API only edits device
scopes. A phone can therefore choose *which* configured program runs, not what
it is or where. Residual risk belongs to whoever can write the config file, i.e.
already the PC user. Documented rather than changed; callers should still avoid
configs that place user text in a position the target program interprets as a
flag or path.

### F8 — Browser and pairing boundary (Informational, accepted)

- PWA assets are served over plain HTTP; an attacker who can modify the page can
  exfiltrate the QR key. Documented in `docs/security.md` §6; the native shell
  bundles its own UI.
- Pairing uses a one-time in-memory token (2-minute TTL) plus a 6-digit SAS
  confirmed on the PC. There is no per-IP rate limit on pairing attempts; the
  SAS and the manual approval are the control. A LAN attacker who can reach the
  port can make the PC display approval prompts, which is a nuisance, not a
  compromise.

## Checks that passed

- **Handshake**: Noise `XX` for first pairing and `IK` for reconnects; the SAS is
  derived from the transcript and shown on both sides; lane keys are per lane
  and per direction (`HKDF-SHA256`, `control|media|bulk` × `i2r|r2i`); a frame
  sealed for one lane cannot open another. Replay/reorder is rejected on `seq`
  before decryption, and `seq` is the AEAD AAD.
- **Per-frame revocation**: `handle_frame` rejects a revoked device before
  dispatch (`crates/palmpad-server/src/ws.rs:298`); the media loops do the same
  (`crates/palmpad-server/src/media.rs:98`, `:225`, `:421`).
- **Scopes**: every control message that touches the host checks its scope —
  text `:320`/`:330`, pointer `:305`, files offer/chunk/complete/fetch/cancel
  (`:473`–`:635`), clipboard read/write `:740`/`:763`, preview/audio/ASR at
  ticket issue, panels and commands as above.
- **Control ownership**: pointer, keys, clicks and macros check the `pointer`
  scope and the desktop-reclaim gate; multiple paired devices may control
  concurrently (no exclusive per-device lease).
- **Uploads**: name sanitization strips directory components, control characters
  and leading dots (`transfer.rs:302`); 8 GiB file and 4 MiB chunk caps; writes
  go to `.incoming/*.part`, `sync_all()` before hashing, BLAKE3 verified, then
  renamed; a hash or size mismatch deletes the partial file.
- **Downloads**: only the final component is used, dotfiles are hidden, the
  symlink containment above, 512 MiB cap, chunk offsets bounded.
- **Media**: tickets are 60 s, single use, and bound to the session transcript
  hash (`state.rs:29`, `:463`); the lane re-derives keys from that hash, so a
  ticket stolen from the URL of a different session does not decrypt anything.
- **Admin API**: `/pairing/rotate`, `/devices`, scope edits and revoke are
  loopback-only (`crates/palmpad-server/src/lib.rs:114`), and scope input is
  validated against `ALLOWED_SCOPES`.
- **Audit**: JSON Lines under the data dir; text, clipboard content and file
  bytes are never logged (counts and ids only). Diagnostics additionally
  redacts any detail key containing text/content/clipboard/payload/keys/secret/
  token/password and prints only a 4-byte prefix of a device key
  (`crates/palmpad-server/src/diagnostics.rs:35`, `:565`).
- **Audit export/rotation**: `GET /audit`, `GET /audit/export` and
  `POST /audit/rotate` are loopback-only like the device admin API; a LAN caller
  gets `403` and cannot move or read the log. Rotation bounds disk use (8 MiB
  per segment, 5 kept by default, `PALMPAD_AUDIT_MAX_BYTES` /
  `PALMPAD_AUDIT_KEEP`); the CLI works on the files directly, so it needs
  filesystem access to the data dir, not the HTTP port. An export is a plain
  concatenation of the existing segments — the same content the log already
  holds, no extra data is collected.
- **Identity**: one persistent key, public key re-derived on load, malformed file
  stops startup instead of silently re-keying, `0600` on unix.

## Not covered

- No dynamic analysis (fuzzing, `cargo-fuzz`, `proptest`) of the MessagePack
  decoder or the Noise/MessagePack boundary in this review; the codec has
  golden/round-trip tests only.
- No dependency advisory scan (`cargo-audit` / `cargo-deny`) was run.
- Windows/macOS input backends were not executed on those systems.
- Cloud ASR consent/proxy code does not exist yet, so its review is deferred to
  the engine implementation.

## Verify

```bash
cargo test -p palmpad-server               # includes the tests above
cargo test -p palmpad-server --features audio
```

The specific regressions: `transfer::tests::another_device_cannot_touch_an_in_flight_transfer`,
`tests/m2_session.rs::{acks_and_cancels_need_the_files_scope,a_second_device_cannot_steer_a_transfer_it_does_not_own}`,
`tests/m2_panels.rs::{macro_requires_the_pointer_scope,macro_requires_the_commands_scope}`,
`tests/m1_commands.rs::commands_need_the_commands_scope`,
`share::tests::symlinks_cannot_escape_the_share`.