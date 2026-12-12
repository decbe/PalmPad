# Plan status vs `plan-sess_1b5c1921`

This file maps the approved v4 plan to what actually exists in the workspace,
with the commands that verify it. It is deliberately conservative: anything not
built and exercised is marked as missing or blocked.

## Scope decision (2026-12-10)

This round is narrowed to the Linux + phone/PWA + HTML path. iOS shell, desktop
tray, real ASR engines, signing/updater, Windows/macOS installers and
Android/iOS release distribution remain blocked because the required resources
are not available (macOS + Xcode, the tray secret, ASR models or cloud keys,
signing certificates/update feed). They are documented below but out of scope
until those resources exist; no deployment is performed from this workspace.

## Phone client consolidation (2026-12-10, protocol v2)

The phone became "one home screen + a full-screen touchpad". This round is
complete in code and covered by the commands below; the items marked manual
need a real phone.

| Change | Status | Evidence |
|---|---|---|
| Remove ASR | done | `palmpad-asr` crate, `asr_*` messages, `web/src/lib/uplink.ts` and `docs/asr.md` are gone; `cargo test --workspace` |
| Remove window preview | done | preview messages, `web/src/lib/preview.ts`, X11/JPEG capture and the `image`/`x11rb` dependencies removed from `palmpad-media` |
| Remove clipboard control plane | done | three messages, watcher, scopes and desktop checkboxes removed; `InputBackend` clipboard primitives stay for paste insertion |
| Remove panels, joystick, letter keyboard, tab bar | done | `panels.rs`, `macro_run`, `joystick.ts`, `MAIN_ROWS`, 8-tab `App.svelte` removed |
| Hide file transfer, keep code | done | `file_*` messages, `transfer.rs`, `share.rs`, `files` scope and `m2_download.rs` untouched; no phone entry points |
| Protocol bump | done | `PROTOCOL_VERSION = 3` in `palmpad-core` and `web/src/lib/client.ts`; server tests assert 3 |
| Single-screen layout + gesture guards | done | `web/src/App.svelte`, `web/src/app.css`, `web/index.html` viewport, `web/src/main.ts` gesture guards |
| Telemetry HUD | done | `web/src/lib/telemetry.ts` (+6 tests), `settings.hud`, `config{key:"hud"}`, desktop selector; `pointer-events:none`, watermark default 0.22 |
| Full-screen laptop touchpad | done | `touchpad.ts` (drag-drag, pinch, horizontal scroll, swipes), `pointer.ts` (acceleration, sub-pixel carry, inertia, 8 tests), coalesced events, palm rejection |
| Horizontal wheel | done | `MouseEvent.hdelta`, `InputBackend::scroll_horizontal`, X11 buttons 6/7, uinput `REL_HWHEEL`, Windows `MOUSEEVENTF_HWHEEL`, macOS two-axis scroll; `wheel_carries_both_axes` |
| App shortcuts | done, Linux verified by tests; other OS runtime manual | `palmpad-input/src/apps.rs` (Linux `.desktop` + `gtk-launch`, Windows `.lnk` + `ShellExecuteW`), `palmpad-server/src/apps.rs`, `app_list`/`app_activate`, `apps` scope, desktop picker, phone row |
| Audio prebuffer/fade/coverage | done | `web/src/lib/audio.ts` 3-frame prebuffer, fade-in on underrun, frame/byte/underrun/coverage counters feeding the HUD |
| Verification | done where automatable | 217 Rust tests (223 with `audio`), 34 web tests, 8 desktop tests, clippy `-D warnings` on Linux and `x86_64-pc-windows-gnu` |

Manual checks still required on a phone: double-tap/page zoom is gone, HUD stays
readable and non-blocking in both modes, touchpad feel (slow precision vs fast
cross-screen), app activation on a GApplication app and on Firefox/Chrome,
audio continuity, and Windows `ShellExecuteW` runtime behaviour.

## Milestone checklist

### M0 — foundation

| Item | Status | Evidence |
|---|---|---|
| Rust workspace + crates | done | `cargo test --workspace` |
| Protocol schema + MessagePack codec | done | `palmpad-core` tests |
| Noise XX/IK + lane AEAD | done | `palmpad-crypto` tests, TS reference vector |
| Fast pointer/media header | done | `palmpad-protocol` tests |
| Platform matrix / ASR / security docs | done | `docs/*.md`, `docs/adr/0001` |
| CI template | done | `.github/workflows/ci.yml` (inside `palmpad`) |
| Tauri mobile + cpal + Opus spike | blocked | needs SDK/NDK (now installed) and a device/emulator; cpal/Opus not yet wired |
| sherpa-onnx / window capture spike | not started | no models; Wayland capture needs portal |

### M1 — pairing, control lane, text, PWA, Linux input

| Item | Status | Evidence |
|---|---|---|
| QR + one-time token | done | CLI prints `palmpad://` and browser URL; terminal QR; `POST /pairing/rotate` loopback-only |
| Noise XX first pairing + 6-digit SAS | done | `m1_session.rs`, cross-language test |
| Persistent PC identity | done | `identity.key` (0600, atomic rename) loaded by CLI + desktop shell via `Identity::load_or_create` → `AppState::with_identity`; restart keeps `pk=` stable (`identity_cli.rs`, 3 tests) |
| Noise IK reconnect + device binding | done | `paired_device_reconnects_with_ik` |
| Control lane with per-direction keys | done | `palmpad-crypto` lane tests |
| Text preview/commit idempotency | done | `first_pairing_then_text_commit_is_idempotent` |
| Three insertion modes | done on Linux | `Paste` (clipboard), `Type` (Unicode keysyms / uinput ASCII), `Direct` (backspace diff); `PALMPAD_TEXT_MODE` |
| Linux input (X11/Wayland) | done | XTEST + uinput + clipboard; X11 fallback keeps pointer/keys/paste when the keymap has no spare keycode (only Unicode typing needs one); unit tests |
| Windows SendInput | implemented, unverified at runtime | `windows.rs`; `cargo check/clippy --target x86_64-pc-windows-gnu` clean |
| macOS CGEvent | implemented, unverified at runtime | `macos.rs`; `cargo check/clippy --target aarch64-apple-darwin` clean; focus fingerprint needs Accessibility |
| SQLite device registry | done | `store.rs` reopen/revoke tests |
| PWA (pair, SAS, text, reconnect) | done | `web/src/lib/*`, `npm test`, `npm run build` |
| PWA remote/files/clipboard tabs | superseded by the v2 consolidation: single home screen; files UI hidden, clipboard UI removed |
| PWA preview tab | removed in v2 |
| Rust↔TS cross-language tests | done | `web/tests/cross-language.test.ts` |
| Android native shell | partial | Tauri v2 debug APK built; emulator verified XX pairing, text commit, IK reconnect. Transport still in WebView; QR scan/foreground service/Rust host pending |
| iOS native shell | blocked | requires macOS + Xcode |
| Desktop shell/tray | done (Linux) | `apps/desktop`: Tauri v2 window with pairing QR, SAS approval, scope editing, HUD style and app shortcut picker; embedded server verified (health, pairing, audit). Tray icon with close/minimise-to-tray, HUD toggle and quit; icon creation + hide behaviour verified on Linux, menu needs the GNOME appindicator extension enabled; Windows/macOS code-level only |

### M2 — remote, files, clipboard, multi-device

| Item | Status |
|---|---|
| Touchpad + keyboard panel | superseded by the v2 consolidation: full-screen touchpad with acceleration/inertia/pinch/swipes, F-key/nav drawer only; joystick and panels removed. Historical detail below |
| File transfer with resume + BLAKE3 | done both directions (`transfer.rs`, `share.rs`, `.part` resume, tests); downloads can navigate subdirectories while staying inside the share root |
| Bidirectional clipboard (text) | removed in v2 (control plane deleted; paste insertion still uses the backend primitives) |
| Control lease + audit log | done (exclusive lease with takeover, JSONL audit; tests in `m2_session.rs`). The log rotates by size (8 MiB per file, 5 segments, `RotationPolicy`; `PALMPAD_AUDIT_MAX_BYTES` / `PALMPAD_AUDIT_KEEP` override it) and is inspectable/exportable/rotatable three ways: `palmpad audit status|export|rotate`, loopback `GET /audit` + `GET /audit/export` + `POST /audit/rotate`, and buttons in the desktop shell's 审计日志 card. Exports concatenate all segments oldest first; `audit status`/`export` never create a log on a fresh install |
| Multi-device management UI | done in the desktop shell (`apps/desktop/ui`): device list with online/offline and "controlling" badges, name/ID filter, per-device scope checkboxes that save in place, and a revoke confirmation dialog; the summary bar shows paired/online/lease counts. Backed by `GET /devices` + `palmpad_server::device_summary`, which adds live `online` (open session) and `controlling` (lease) fields. `AppState::is_online`/`online_devices` come from the session table. Sorting (online first, then newest) is `sort_devices_for_ui`, unit-tested; the loopback shape is covered by `tests::device_list_reports_presence_and_the_control_lease` |
| Per-device scope editing | done via loopback HTTP API (`POST /devices/{id}/scopes`) and the desktop device page (checkbox per scope, saved immediately); open sessions reload the device record on the next frame, so grants/revocations apply without re-pairing. No PWA page |
| Device revoke while connected | done (open session drops on its next frame) |
| PC → phone file download | done (`file_list`/`file_fetch`, BLAKE3-verified chunk stream, PWA download list with folder navigation; `path` is validated per component and symlinks cannot escape the share root) |
| Dictionary + commands | done (`commands.rs`: dictionary → command → insert, `{time}`/`{date}`/`{all_text}` templates, key/exec actions, 15 tests) |
| Declarative panels | removed in v2; replaced by app shortcuts (`app_list`/`app_activate`) |
| iOS shell, macOS input | blocked (macOS); Windows/macOS backends written and clippy-clean, not run on hardware |

### M3 — preview, audio, ASR

| Item | Status |
|---|---|
| Target-window JPEG preview | removed in v2 (capture, messages and PWA tab deleted) |
| PC→phone Opus audio | done behind `--features palmpad-server/audio`: `audiopus` 48 kHz mono 20 ms, `cpal` capture on its own thread, `MediaFrame` 0x10, WebCodecs playback in the PWA; verified with a synthetic source |
| Phone→PC audio + ASR uplink | removed in v2 (crate, messages and tab deleted) |
| VAD/endpointing, partial/final, post-processor hook | removed in v2 with the ASR crate |
| Real ASR engines (sherpa/whisper/cloud) | no longer planned in this workspace |

### M4 — productization

| Item | Status |
|---|---|
| Linux installers (deb + AppImage) | done: `cd apps/desktop && npm run bundle` builds the PWA, then Tauri's bundler emits `PalmPad_0.1.0_amd64.deb` (6.6 MB) and `PalmPad_0.1.0_amd64.AppImage` (96 MB) with the binary, desktop entry, icons and the PWA at `usr/lib/PalmPad/web`. `scripts/verify-bundle.sh` checks deb metadata/payload, the executable ELF, the AppImage runtime and extracted payload, and prints SHA-256 digests (`docs/packaging.md`) |
| Signing / updater; Windows/macOS installers; Android/iOS release distribution | not started (the bundler config only lists Linux targets; signing needs certificates and an update feed) |
| Migration importer | done: `palmpad migrate` converts the Python app's `dictionary.json` / `commands.json` / `settings.json`, with `--dry-run`, `--replace` and `--report`; 15 unit tests, 3 CLI end-to-end tests, 4 server-level tests (`docs/migration.md`) |
| Diagnostics / log export | done: `palmpad diagnose` prints version, platform, file/size summary, config counts, loaded settings, the audit tail and paired devices; `--json`, `--export FILE`, `--audit-tail N`, `--data-dir DIR`. Content is redacted (recognised text, clipboard, file bytes, full device keys) so the report is safe to paste into a bug report. 9 unit tests + 7 CLI end-to-end tests (`docs/diagnostics.md`) |
| Security review | done: `docs/security-review.md` audits the control/media lanes, `transfer.rs`, `share.rs`, `commands.rs`, the device registry and the audit/diagnostics writers with file:line evidence. Fixed: per-device ownership for uploads and download acks, `files` scope on `file_ack`/`file_cancel`, `commands` scope for text commands and panel macros (plus `pointer` for macros), and symlink containment in the shared folder. Regression tests in `transfer.rs`, `share.rs`, `m1_commands.rs`, `m2_panels.rs` and `m2_session.rs`; residual risks (plaintext identity key, `exec` config trust, PWA HTTP ceiling) are documented rather than hidden |

## Toolchain installed for the native shells

| Component | Path | Notes |
|---|---|---|
| Temurin JDK 17 | `~/.local/opt/jdk17` | user-local, no root |
| Android cmdline-tools | `~/Android/Sdk/cmdline-tools/latest` | licenses accepted |
| Android platform 35 / build-tools 35 | `~/Android/Sdk` | installed |
| Android NDK r26b (26.1.10909125) | `~/Android/Sdk/ndk/26.1.10909125` | installed; 2.1 GB |
| Rust Android targets | rustup | aarch64/armv7/x86_64/i686 |
| Emulator + system image | `~/Android/Sdk` | installing via sdkmanager |
| GTK3 + WebKitGTK 4.1 + libsoup3 dev | installed | `pkg-config` reports gtk+-3.0 3.24, webkit2gtk-4.1 2.54, libsoup-3.0 3.6; desktop shell builds |
| `libayatana-appindicator3` runtime | installed | loaded at runtime via dlopen by `libappindicator-sys` |
| `libayatana-appindicator3-dev` | installed | the Tauri CLI needs it (pkg-config) to add the deb tray dependency; the Rust build itself does not |
| Xcode / iOS simulator | missing | requires macOS |

`~/.bashrc` exports `JAVA_HOME`, `ANDROID_HOME`, `ANDROID_SDK_ROOT` and adds the
SDK/JDK tools to `PATH` (block marked `PALMPAD_TOOLCHAIN`).

## Test commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # 246 tests

# audio lane (audiopus + cpal); on this host the dev packages live in /tmp
PKG_CONFIG_PATH=/tmp/debs/root/usr/lib/x86_64-linux-gnu/pkgconfig:/tmp/debs/root/usr/share/pkgconfig \
LIBRARY_PATH=/tmp/audiolibs CPATH=/tmp/debs/root/usr/include RUSTFLAGS="-L /tmp/audiolibs" \
cargo test --workspace --features palmpad-server/audio    # 251 tests

cd web && npm run check && npm test && npm run build   # 18 tests (2 protocol/E2E + 16 input models)

# desktop shell (separate workspace)
cargo build --manifest-path apps/desktop/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml   # 8 tests (resource lookup, device ordering, embedded UI)

# Linux installers: build both bundles, then check metadata/payload/digests
cd apps/desktop && npm ci && npm run bundle && npm run verify
#   -> bundle/deb/PalmPad_0.1.0_amd64.deb
#   -> bundle/appimage/PalmPad_0.1.0_amd64.AppImage
#   docs/packaging.md has prerequisites and the checked properties

# cross-compile checks for the other input backends
cargo clippy --target x86_64-pc-windows-gnu -p palmpad-input --all-targets -- -D warnings
cargo clippy --target aarch64-apple-darwin -p palmpad-input --all-targets -- -D warnings
```

## Honest completion statement

M0 and M1 (Linux + PWA path) are implemented and tested. M2 is largely done on
the Linux + PWA path: remote touchpad/keys, bidirectional text clipboard,
resumable BLAKE3-verified upload and download, the exclusive control lease, the
JSONL audit log, the dictionary/command pipeline and declarative panels all work
end to end, and the desktop shell has a multi-device management page (presence,
control-lease badge, per-device scope checkboxes, revoke confirmation, filter),
and the audit log can be inspected, exported and rotated from the shell, the CLI
and the loopback API. On Linux the input path now reports its active backend
and fallback reason in the desktop shell and on the phone; XWayland works over
XTEST, while native Wayland windows need the one-time uinput rule from
`scripts/setup-uinput.sh` (`docs/linux-input.md`).
Still missing in M2: clipboard images. M3 has preview,
PC → phone Opus audio and the phone → PC
ASR uplink working (preview with a synthetic source here because the host is
Wayland; audio with a synthetic source because no sound server is running;
recognition with a model-free `echo` engine because no ASR model is installed).
VAD/endpointing and the `PostProcessor` seam are implemented; a real sherpa/
whisper/cloud engine is not. M4 productization has four pieces so far: the
configuration migration importer (`palmpad migrate`), diagnostics
(`palmpad diagnose`, a redacted report with `--json` and `--export`), a
security review (`docs/security-review.md`) that fixed per-device transfer
ownership, the missing `files`/`commands` scope checks and symlink escapes in the
share folder, and Linux installers (`npm run bundle` → deb + AppImage, checked by
`scripts/verify-bundle.sh`; `docs/packaging.md`). Code signing, the updater,
Windows/macOS installers and Android/iOS release distribution are not started.
The Windows/macOS input backends are written and type-check clean but have not
run on hardware; the tray exists on Linux and is compile-level only on
Windows/macOS; the iOS shell still needs the missing macOS toolchain. The
plan's own estimate is 9–13 months for two people; this workspace is not there
yet.
## Addendum 2026-12-13 — WeChat mini program

Out of the original milestone plan, a full WeChat mini program client was
added on branch `decbe/wechat-mini-program`: `apps/weapp` (native
WXML/WXSS/JS), `web/src/weapp` (adapter, session, PCM player), an esbuild
bundle pipeline, and a PCM s16le media branch on the server. It covers text,
the full touchpad gesture set, apps, history, HUD, file upload and foreground
PC audio; live text binding and microphone capture are not implemented.
Automated coverage: 112 web tests (including a fake-`wx` end-to-end run against
the real CLI and a fake-WebAudio PCM player test) and 286 Rust tests with all
features. The remaining work is manual: DevTools in the Win10 VM, a physical
phone on the same Wi-Fi, firewall/local-network permissions and the WeChat
developer/experience membership. See `docs/weapp.md`.
