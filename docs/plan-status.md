# Plan status vs `plan-sess_1b5c1921`

This file maps the approved v4 plan to what actually exists in the workspace,
with the commands that verify it. It is deliberately conservative: anything not
built and exercised is marked as missing or blocked.

## Scope decision (2026-12-10)

This round is narrowed to the Linux + phone/PWA + HTML path. iOS shell, desktop
tray, real ASR engines, code signing/notarization, the updater and Android/iOS
release distribution remain blocked because the required resources are not
available (macOS + Xcode, the tray secret, ASR models or cloud keys, signing
certificates/update feed). Windows and macOS console packages are now built by
the packaging workflow and scripts in [packaging.md](packaging.md), but remain
ad-hoc/unsigned. They are documented below but out of scope until those
resources exist; no deployment is performed from this workspace.

## Phone client consolidation (2026-12-10, protocol v2)

The phone became "one home screen + a full-screen touchpad". This round is
complete in code and covered by the commands below; the items marked manual
need a real phone.

| Change | Status | Evidence |
|---|---|---|
| Remove ASR | done | `palmpad-asr` crate, `asr_*` messages, `web/src/lib/uplink.ts` and `docs/asr.md` are gone; `cargo test --workspace` |
| Restore local ASR (v6 additive) | done | `scripts/asr-helper.mjs` (transcribe-cpp + SenseVoice), `palmpad-server/src/asr.rs`, `asr_*` control messages + `asr` scope, composer mic button (`web/src/lib/asr.ts`), `m6_asr.rs` + ignored real-audio test, vitest dictation/resampler tests; no cloud/API key |
| Remove window preview | done | preview messages, `web/src/lib/preview.ts`, X11/JPEG capture and the `image`/`x11rb` dependencies removed from `palmpad-media` |
| Remove clipboard control plane | done | three messages, watcher, scopes and desktop checkboxes removed; `InputBackend` clipboard primitives stay for paste insertion |
| Remove panels, joystick, letter keyboard, tab bar | done | `panels.rs`, `macro_run`, `joystick.ts`, `MAIN_ROWS`, 8-tab `App.svelte` removed |
| Hide file transfer, keep code | done | `file_*` messages, `transfer.rs`, `share.rs`, `files` scope and `m2_download.rs` untouched; no phone entry points |
| Protocol bump | done | `PROTOCOL_VERSION = 6` in `palmpad-core` and `web/src/lib/client.ts`; server tests assert 6 |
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
| PWA remote/files/clipboard tabs | superseded by the v2 consolidation: single home screen; uploads live in the composer as attachments, the PC → phone file browser and clipboard UI remain removed |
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
| Linux installers (deb + AppImage) | done for the pure-Rust GPUI shell (`crates/palmpad-desktop`): `scripts/build-bundle.sh` builds the PWA, release binary, `target/debian/palm-pad_0.1.0-1_amd64.deb` (15 MB, via cargo-deb) and `target/appimage/PalmPad_0.1.0_amd64.AppImage` (23 MB, via appimagetool), both carrying the binary, desktop entry, icons and the PWA at `usr/lib/PalmPad/web`, without GTK/WebKitGTK/AppIndicator dependencies. `scripts/verify-bundle.sh` checks deb metadata/deps/payload, the ELF's `NEEDED` libraries, the udev rule + postinst, PWA markers, AppImage runtime/extracted payload, and prints SHA-256 digests (`docs/packaging.md`). The legacy Tauri flow remains in `apps/desktop` until field acceptance |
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

# desktop shell (workspace member: pure-Rust GPUI)
RUSTFLAGS="-L $HOME/.local/lib-dev" cargo test -p palmpad-desktop   # 15 unit tests
scripts/build-bundle.sh      # web build + release binary + deb + AppImage
scripts/verify-bundle.sh
#   -> target/debian/palm-pad_0.1.0-1_amd64.deb
#   -> target/appimage/PalmPad_0.1.0_amd64.AppImage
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
share folder, and Linux installers (`scripts/build-bundle.sh` → deb + AppImage for the
pure-Rust GPUI shell, checked by `scripts/verify-bundle.sh`; `docs/packaging.md`).
Code signing, the updater,
Windows/macOS installers and Android/iOS release distribution are not started.
The Windows/macOS input backends are written and type-check clean but have not
run on hardware; the tray exists on Linux and is compile-level only on
Windows/macOS; the iOS shell still needs the missing macOS toolchain. The
plan's own estimate is 9–13 months for two people; this workspace is not there
yet.

## M5: WebRTC media plane (v6)

- Added `crates/palmpad-webrtc` (str0m, ICE-lite, DTLS-SRTP, host-only
  candidates, SDP validation) and `rtc_*` control messages in protocol v6.
- `palmpad-media` now has a Linux xdg-desktop-portal ScreenCast + PipeWire +
  OpenH264 backend (`video` feature) and synthetic video/audio backends for
  tests. `palmpad-server` runs one RTC session per device carrying H.264 video
  and Opus audio (audio-only sessions do not require screen sharing), gated by
  `video`/`audio` scopes, the desktop share switch, and the control lease.
- The GPUI overview page has a Screen Sharing card (plus the per-device `video`
  scope pill/checkbox); the video pipeline defaults to the monitor's native
  resolution up to 2560×1440 (2K) at 30 fps with a 10 Mbps initial bitrate, so
  1080p screens stay 1080p and 2K screens stay 2K without upscaling. The PWA
  has a `<video>` screen viewer with local
  pinch zoom (1–4×), bounded pan, double-tap/reset, and a rectangular
  magnifier picture-in-picture that samples the current video frame. The PiP
  has a finger-following mode and a pointer-following mode driven by host
  cursor metadata; the desktop Settings page selects its base size
  (小/中/大, default 中), and the phone can drag the PiP corner grip to resize
  it locally (double-click/Home resets). Linux screen capture requests
  portal cursor metadata and composites the sprite itself, falling back to the
  embedded cursor when metadata is unavailable. The PipeWire stream subscribes
  `SPA_META_Cursor` during format negotiation (with a size range that matches
  Mutter's 384×384 cursor meta) before the producer allocates its shared
  buffers; subscribing later cannot add the meta because links reuse the
  producer's existing buffers. AudioController prefers RTC Opus with automatic
  fallback to the existing `/ws/media` audio lane.
- Verified with `palmpad-webrtc` loopback tests, `palmpad-media` H.264 encoder
  and cursor-compositing tests, `palmpad-server` m5_rtc tests (real DTLS-SRTP
  video/audio RTP over loopback, Opus payload decode to audible samples,
  scope/sharing gates, cursor config push, share-stop cancellation), web unit
  tests for the RTC controller, audio bridge and viewer geometry/gesture/size
  tests, and svelte-check.
- End-to-end browser verification on this GNOME Wayland host: the real
  xdg-desktop-portal ScreenCast picker (monitor selected via AT-SPI) fed
  PipeWire/OpenH264 into a headless Google Chrome PWA; the `<video>` element
  decoded H.264 and advanced in real time (that run used the then-default
  1280×720; the current default now targets native 1080p/2K), and RTC Opus audio produced
  non-silent WebAudio PCM (RMS ~0.17). With UDP dropped at the Chrome process,
  ICE stayed `checking` until the 8 s timeout and the PWA automatically fell
  back to legacy `/ws/media` audio (decoded AudioBufferSource frames, server
  `audio_stream`/`audio_stop` audit counters) without losing the audio intent.

## Audio Studio — P1 + P2 (2026-12-28)

`crates/palmpad-audio` is a pure-Rust, zero-heap-allocation audio engine inserted
between the phone microphone and the virtual microphone, driven from
`palmpad-server` (`feature = "audio"`). Protocol stays v6; settings migrate
through `settings.json` with `#[serde(default)]` and a lossless
P1→P2 migration test.

### P1 — denoise MVP + desktop Audio page

- `nnnoiseless` (48 kHz / 480-sample hops, `[-32768, 32767]` i16 scale) with
  strength/floor-preserve mixing; `/debug/audio` loopback-only snapshot;
  `audio_fx` config broadcast to the phone for the "降噪中" badge.
- Desktop Audio page: master switch, presets (会议/直播/安静/自定义), HPF /
  Denoise / AGC / Limiter chain, and an advanced debug card.

### P2 — OBS-style filters, 31-band EQ, chain reordering, optional DFN

- New self-written stages (param names/ranges/defaults aligned with OBS):
  `gate` (open/close threshold, attack/hold/release), `comp` (ratio,
  threshold, attack, release, output gain), `expander`, `upward`, `eq3`
  (low/mid/high shelf/peak), `polarity` (10 ms fade-safe inversion), and
  `eq31` (ISO 1/3-octave 20 Hz–20 kHz RBJ peaking biquads, ±24 dB, low/high
  cut). Coefficients are computed off the realtime thread in
  `AtomicHotParams::store` and glide in at 25%/hop, so hot parameter changes
  are click-free.
- Synthetic-signal unit tests cover the dynamics stages' thresholds and time
  constants, the HPF / 3-band / 31-band frequency responses (±0.5 dB) and
  adjacent-sample click detection on hot parameter changes; acceptance
  includes a counting-allocator zero-allocation check for `process_hop`,
  `FrameAdapter` and `process_phone_mic_i16`.
- Desktop Audio page rebuilt: the processing chain shows every stage as a
  row with a drag handle (GPUI drag-and-drop reorder), ↑/↓ buttons, a switch
  and collapsible parameters (38 sliders); the 31-band EQ renders an
  interactive horizontal band bar (drag a dot ±24 dB, double-click for a
  numeric input, 平坦/人声/低音/高音 presets) with low/high cut toggles.
- Optional `dfn` feature (`deep-filter-rt`, MIT/Apache-2.0, pure Rust tract
  inference): a 48 kHz DeepFilterNet3 engine (30 ms latency) behind a UI
  switch that is hidden when the feature is off. It prefers a local model
  directory `<data_dir>/models/DeepFilterNet3/` (or directly under
  `<data_dir>/models/`) and falls back to the embedded model; a failed or
  over-budget hop degrades to `nnnoiseless` for the session instead of
  bypassing the stage. Default builds stay pure Rust with no heavy deps.

### Theme fix (known issue)

The Settings-page controls (scrollbar, switches, sliders, inputs, progress
bars, lists/tables/tabs) kept the stock gpui-component defaults because
`apply_theme` only mapped a subset of `ThemeColor` tokens. `theme.rs` now
maps every token to the PalmPad palette via `apply_palette`, so stock controls
follow the appearance/accent, with a unit test that asserts the scrollbar,
slider, switch, list and tab tokens differ between light and dark.

### Verification (run on develop, 2026-12-28)

- `cargo fmt --check`; `cargo clippy --workspace --all-targets`;
  `cargo clippy -p palmpad-server --features audio --all-targets`;
  `cargo clippy -p palmpad-audio --features dfn --all-targets` — clean.
- `cargo test -p palmpad-audio`: 58 lib + 5 acceptance tests pass
  (release acceptance re-run: zero-allocation and SNR tests pass).
- `cargo test -p palmpad-audio --features dfn`: 61 lib tests pass
  (incl. DeepFilterNet3 delay/finite smoke test).
- `cargo test -p palmpad-server --features audio`: 207 lib + all m1–m9
  integration suites pass.
- `cargo test -p palmpad-desktop`: 61 tests pass (incl. EQ31 bar math and
  theme token mapping).
- `cargo check -p palmpad-audio --target x86_64-pc-windows-gnu`, also with
  `--features dfn` — clean.
