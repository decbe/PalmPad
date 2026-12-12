# PalmPad

手机即触控板、键盘与音频端点。Your phone is the trackpad for your PC.

Rust core + native mobile shell + PWA fallback + WeChat mini program for
PalmPad. This workspace is independent of the existing Python PhoneMic app; it
does not modify or replace it.

## Status: phone client reduced to one screen; protocol v4

The phone client is now **one home screen plus a full-screen touchpad**. The
home screen is the IME text box with a row of PC-selected app shortcuts and a
single system-audio on/off button in the top bar; the touchpad is the whole
screen, with laptop-like gestures and a small F-key/navigation keyboard drawer.
Telemetry (latency, audio frames
and bytes, underruns, input backend, event counters) is read-only and
semi-transparent: by default it is a field panel in the touchpad's top-right
corner (one right-aligned row per fact). The PC can switch it to a top strip
with the full `PALMPAD_*` line or turn it off (`settings.json` → `hud`).

What the phone does today:

- **Text**: phone IME voice/keyboard → encrypted `text_commit` → PC insertion
  (clipboard+paste, Unicode typing or direct diff). On Linux the phone can also
  **bind the PC's focused input field** (AT-SPI): as you type, correct or delete
  on the phone, the target field follows live; edits typed on the PC flow back
  to the phone while its draft is idle. Binding is explicit, requires the
  `fields` scope, never touches password fields, and pauses instead of
  overwriting when the PC user moves the caret or edits the same field.
- **App switching**: the PC discovers its applications and the user ticks the
  ones to expose; the phone shows only `{id, name, icon?}` and sends
  `app_activate`. Linux resolves each `.desktop` `Icon=` through the icon theme
  and sends a small `data:` URI so the phone row shows the real app mark (icons
  are omitted on Windows for now). Linux activates through `gtk-launch` (so
  GApplication apps raise their existing window), falling back to the parsed
  `Exec=`. Windows uses `ShellExecuteW` on Start Menu shortcuts. macOS
  discovery is not wired yet.
- **Touchpad**: single-finger sub-pixel motion with speed acceleration and an
  inertia tail, tap = left click, long press = right click, double-tap-hold =
  drag, two-finger scroll (vertical *and* horizontal), pinch = Ctrl+wheel,
  three-finger tap = middle click, three/four-finger swipes = Alt+Tab /
  Alt+Shift+Tab / Alt+← / Alt+→. Palm-sized contacts are ignored.
- **PC audio**: the PC streams its system audio (the default sink's monitor,
  never the microphone) as Opus, paced against an absolute 20 ms deadline (no
  slow drift), over TCP with `TCP_NODELAY`; the phone plays it with a 3-frame
  prebuffer, an adaptive 20–120 ms jitter cushion, fade-in after underruns, and
  coverage/underrun counters in the HUD. One top-bar button turns it on or off.
  The on/off choice is remembered per PC and restored after a reconnect,
  reload, or lock screen; when the browser refuses to resume without a gesture,
  the phone waits silently and resumes on the next touch/key press. A device
  has at most one audio stream: a newer session or ticket retires the old one,
  and a replaced tab receives `superseded` instead of reconnecting in a loop.
  The WeChat mini program cannot decode Opus, so it requests the same lane as
  PCM s16le (`kind 0x11`); the PWA/native path is unchanged.
- **WeChat mini program**: a full companion client in `apps/weapp` with text,
  the complete touchpad gesture set, app shortcuts, history, HUD, file upload
  from a WeChat chat and foreground PC audio. Its single-screen UI is a
  one-to-one port of the PWA (same palette, spacing, top pill, setup/pairing,
  pad, composer, sheets and preferences); the brand mark is the official
  web/iOS PNG. It reuses this repository's TypeScript core through an esbuild
  bundle, connects over the WeChat LAN `ws://` exception, and pairs via UDP
  discovery/QR/SAS. Audio is foreground-only (WeChat suspends the JS thread
  after ~5 s); see `docs/weapp.md`.

Removed from the phone (and from the protocol): speech recognition (ASR),
window preview/video capture, the clipboard control plane, declarative panels,
the virtual joystick, the letter keyboard page and the eight-tab navigation.
The `InputBackend` clipboard primitives stay because paste-mode insertion uses
them.

**File transfer is hidden in the PWA, not deleted.** The transfer/share code,
`file_*` messages, the `files` scope and their tests all remain; the PWA simply
has no entry point for them yet. The WeChat mini program does expose file
upload from a chat and uses the same messages.

`PROTOCOL_VERSION` is **4**: v4 drops the audio source choice, live text
(`text_live_v1`) is negotiated through Hello capabilities, and the optional
audio `codec` field (`opus`/`pcm_s16_le`) is additive, all without a version
bump. An old cached page receives an explicit `unsupported` only when the
versions differ; older phones simply do not see the binding UI.

What is implemented:

- `palmpad-core`: control message schema + MessagePack codec + tests.
- `palmpad-crypto`: Noise `XX`/`IK` handshake (via `snow`) + per-direction
  XChaCha20 lane ciphers with explicit sequence numbers + tests.
- `palmpad-protocol`: 10-byte pointer fast frame and 15-byte media header.
- `palmpad-input`: `InputBackend` contract plus Linux (XTEST/XWayland, uinput,
  clipboard+paste, horizontal wheel), Windows (`SendInput`, Win32 clipboard,
  `MOUSEEVENTF_HWHEEL`) and macOS (`CGEvent`, `arboard`); app discovery and
  activation (`AppControl`) for Linux and Windows. The Windows/macOS backends
  are compile-checked for their targets; runtime verification needs those
  systems.
- `palmpad-media`: Opus encode/decode and PipeWire/PulseAudio audio capture,
  plus synthetic audio for tests. Window/JPEG capture is gone.
- `palmpad-discovery`: DNS-SD advertisement/browsing, a UDP broadcast beacon,
  a `/health` probe and /24 deep scan, plus the candidate ranking rules.
- `palmpad-server`: pairing tokens, device registry with scopes
  (`text/pointer/files/audio/apps/commands`), idempotent text pipeline,
  resumable BLAKE3-verified file receive, shared-folder downloads, one-time
  media tickets, `/ws/control` and `/ws/media` loops, dictionary/commands,
  app registry, audit log, SQLite device store, PWA hosting, HUD/pointer
  settings pushed to the phone.
- `palmpad`: prints the pairing URI/URL and a terminal QR, prompts for SAS
  approval, serves, persists pairings under `$XDG_DATA_HOME/palmpad`, has a
  `migrate` subcommand that imports the Python app's config, a `diagnose`
  subcommand that prints a redacted, shareable summary (version, platform,
  config counts, settings, audit tail, devices) with `--json` and `--export`,
  and an `audit` subcommand (`status`, `export [FILE]`, `rotate`) that works on
  the log without starting the server.
- `apps/desktop`: Tauri v2 shell that embeds the server, shows the pairing QR,
  approves SAS codes, edits scopes, picks app shortcuts, chooses the HUD style
  and keeps the audit controls. `cd apps/desktop && npm run bundle`
  produces a Linux deb and AppImage with the PWA bundled; `npm run verify` checks
  them (`docs/packaging.md`).
- `web/`: Svelte 5 PWA with a TypeScript Noise/IK implementation, lane cipher,
  MessagePack client, SAS display, one home screen, the full-screen touchpad,
  the HUD, the app row and the system-audio toggle. Cross-language tests cover
  pairing, text, upload, download and the audio lane; unit tests cover the
  touchpad
  gesture model, pointer acceleration/inertia, the HUD formatter and the
  keyboard model.
- `apps/weapp`: native WeChat mini program (WXML/WXSS/JS) reusing the
  TypeScript core through an esbuild bundle. Full feature set including
  foreground PCM audio; runtime polyfills for real-device `TextEncoder` and
  synchronous randomness; fake-`wx` end-to-end tests against the real CLI.
  `web/src/weapp/` holds the adapter/session/audio code; `docs/weapp.md`
  covers the build, DevTools flow and device limits.

## Layout

```
crates/
  palmpad-core/        protocol types + codec
  palmpad-crypto/      Noise handshake + lane AEAD
  palmpad-protocol/    fast pointer + media framing
  palmpad-input/       InputBackend + app discovery: Linux, Windows, macOS
  palmpad-media/       Opus, PipeWire/PulseAudio capture, synthetic audio
  palmpad-server/      axum server: pairing, devices, lanes, files, apps, HUD
  palmpad-host/        host transport contract
apps/
  desktop/              Tauri v2 PC shell: QR, approval, scopes, apps, HUD
  mobile/               Tauri v2 Android/iOS shell (M1/M2)
  weapp/                native WeChat mini program (generated core bundle)
web/                    Svelte 5 PWA: home screen, full-screen touchpad, HUD
  src/weapp/            mini-program adapter, session controller, PCM player
docs/
  protocol.md           wire protocol v4
  weapp.md              mini-program build, DevTools, features and limits
  adr/0002-weapp-companion.md  why a native mini program and PCM audio
  security.md           threat model + handshake + scopes
  platform-matrix.md    per-OS capability matrix and fallbacks
  m0-status.md          toolchain and spike status
  m1-status.md          pairing, lane, PWA, tests, how to run
  m2-status.md          files, lease, audit, commands, app shortcuts
  m3-status.md          audio lane, media tickets, blockers
  migration.md          importing the Python app's config
  diagnostics.md        the redacted bug-report summary
  security-review.md    M4 audit: findings, fixes and residual risks
  packaging.md          building/verifying the Linux deb and AppImage
  linux-input.md        Wayland/uinput permissions and injection troubleshooting
  plan-status.md        milestone-by-milestone completion audit
```

## 自动发现（mDNS / UDP 广播 / 深度扫描）

桌面端和 CLI 在绑定非回环地址后会自动广播；已配对的手机打开即连，不再需要
输入 IP。二维码和手填地址仍然保留，是发现失败时的兜底。

- **mDNS**：服务类型 `_palmpad._tcp.local.`，SRV 携带真实端口，TXT 携带
  `v/proto/fp/pk/name/path/pair`。电脑换 IP 或端口后，手机仍能认出同一台电脑。
- **UDP 广播**：UDP 12001 收到 `PALMPAD_DISCOVER/1` 后单播回复一条 JSON。
  路由器过滤组播时广播通常仍能通过；回复里带真实 TCP 端口。
- **深度扫描**：手机端点「深度扫描」时，对本地 /24 逐个请求 `/health`
  （12000–12009 + 已保存端口），用于组播和广播都被挡住的网络。
- **匹配**：手机以服务端静态公钥为身份锚点。发现结果只参与排序，真正身份由
  Noise IK 校验。恰好一台已配对电脑在线时零点击直连；多台时列表选择；未配对
  电脑永远需要手动点选，并在电脑上确认 6 位配对码。
- **重连**：前台无限重试（0.5s→10s 退避），发现到同一台电脑立即唤醒；电脑
  IP/端口变化后通常 2 秒内恢复。

| 变量 | 默认 | 作用 |
|---|---|---|
| `PALMPAD_MDNS` | 开 | `0`/`off` 关闭 mDNS 广播 |
| `PALMPAD_BEACON` | 开 | `0`/`off` 关闭 UDP 广播应答 |
| `PALMPAD_DISCOVER_PORT` | 12001 | 广播应答 UDP 端口 |
| `PALMPAD_NAME` | 主机名 | 手机列表里显示的电脑名 |

端口：未设置 `PALMPAD_PORT` 时使用 12000，被占用则依次尝试 12001–12099，全满
才退回临时端口；二维码、mDNS SRV 和广播回复都会带上实际端口。

PWA 不支持 mDNS/广播，只能用已保存地址做连通性探测和无限重连；首次配对仍靠
电脑上的二维码。

## 微信小程序

`apps/weapp` 是原生微信小程序客户端：文本、触控板全手势、应用快捷方式、发送
历史、HUD、从微信聊天选文件上传、PC 系统音频（PCM，仅前台）。它复用同一套
TypeScript 协议核心（esbuild 打成 CommonJS bundle，产物已提交），因此 Win10
虚拟机里的开发者工具通过共享文件夹直接打开即可，不需要安装 Node。

```bash
cd web
npm ci
npm run build:weapp && npm run check:weapp

# 服务端；音频需要 audio feature（桌面壳已启用）
cargo run -p palmpad-cli --features audio -- 0.0.0.0:12000
```

在开发者工具中打开 `apps/weapp`（AppID `wx6d8e33143b3e4b89`），本地设置勾选
“不校验合法域名…”、开启 ES6/增强编译；手机与电脑同一 Wi-Fi，防火墙放行
TCP 12000–12099 与 UDP 12001，iOS 首次连接允许“本地网络”。首次配对在电脑上
确认 6 位 SAS，之后自动 IK 重连。音频约 150–300ms 延迟，微信切后台约 5 秒后
暂停；详细步骤、限制与真机清单见 [`docs/weapp.md`](docs/weapp.md)。

## Linux input on Wayland

Wayland compositors do not deliver XTEST events to native windows. The deb
installs `/etc/udev/rules.d/99-palmpad-uinput.rules` and its `postinst` reloads
udev, loads `uinput` and grants the active desktop user access, so `apt install`
needs no extra configuration step.

When running from source or from the AppImage, run once:

```bash
sudo bash scripts/setup-uinput.sh
```

Then restart PalmPad and check the desktop shell's settings card says
`输入注入：linux-uinput`. Without this, text/pointer/keys only reach XWayland
apps and the phone shows a warning. See `docs/linux-input.md`.

## Verify

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace                      # 277 tests
cargo test --workspace --all-features       # 286 tests (ignored live tests need pw-record or parec)
cargo clippy --target x86_64-pc-windows-gnu -p palmpad-input --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml   # 8 tests
cd web && npm run check && npm test && npm run build           # 112 tests
npm run build:weapp && npm run check:weapp                     # mini-program bundle

# Discovery smoke test: start the server in one terminal, then
cargo run -p palmpad-cli -- 0.0.0.0:12000
cargo run -p palmpad-discovery --example discover

# Linux installers (deb + AppImage) and their payload checks
cd apps/desktop && npm ci && npm run bundle && npm run verify
```

277 Rust tests (286 with the `audio` feature), 8 desktop-shell tests and 112 web
tests run today. See `docs/m1-status.md`, `docs/m2-status.md` and
`docs/m3-status.md` for usage, limits and what is still missing;
`docs/packaging.md` covers the installers, `docs/weapp.md` the mini program and
`docs/plan-status.md` audits every milestone.

## Scope guard

- Default voice input is still the phone IME; there is no ASR pipeline in this
  workspace any more.
- The PWA UI is deliberately single-screen; file transfer and clipboard
  controls are not exposed there, though their implementation (files) or
  primitives (clipboard) remain. The mini program does expose file upload.
- The WeChat mini program is a development/experience build for self-use, not
  a submitted release. It is foreground-only for audio and cannot bind live
  text fields or capture the microphone.
- No production deployment is performed by this workspace.