# PalmPad

手机即触控板、键盘与音频端点。Your phone is the trackpad for your PC.

Rust core + native mobile shell + PWA fallback for PalmPad. This workspace is
independent of the existing Python PhoneMic app; it does not modify or replace
it.

## Status: phone client reduced to one screen; protocol v6 with WebRTC media plane

The phone client is now **one home screen plus a full-screen touchpad**. The
home screen is the IME text box with a row of PC-selected app shortcuts and
top-bar toggles for PC system audio and (when the host advertises it) the
phone microphone; the touchpad is the whole screen, with laptop-like gestures
and a small F-key/navigation keyboard drawer.
Telemetry (latency, audio frames
and bytes, underruns, input backend, event counters) is read-only and
semi-transparent: by default it is a field panel in the touchpad's top-right
corner (one right-aligned row per fact). The PC can switch it to a top strip
with the full `PALMPAD_*` line or turn it off (`settings.json` → `hud`).

What the phone does today:

- **Text**: phone IME voice/keyboard → encrypted `text_commit` → PC insertion
  (clipboard+paste, Unicode typing or direct diff).
- **Local voice input**: the composer's microphone button records 16 kHz mono
  PCM and streams it to the PC (`asr_start` / `asr_chunk` / `asr_stop`); the PC
  transcribes it locally with the transcribe-cpp engine and SenseVoice model
  that Orca already installed (`scripts/asr-helper.mjs`, no cloud service, no
  API key, Orca desktop does not need to run). The recognised text is appended
  to the current draft; it is never sent automatically, and the phone IME
  path is unchanged. Needs the `asr` scope (granted by default; toggle in the
  desktop device page). Also expects Node.js (`PALMPAD_ASR_NODE` or `node` on
  PATH, falling back to `/opt/Orca/orca-ide`) and the model under
  `~/.config/orca/speech-models` (override with `PALMPAD_ASR_ENGINE_PATH`,
  `PALMPAD_ASR_MODEL`, `PALMPAD_ASR_HELPER`; `PALMPAD_ASR=off` disables it).
  Recordings are capped at 60 s; the helper splits >30 s audio into ≤29 s
  pieces at low-energy points. The model understands Mandarin/Cantonese/English/
  Japanese/Korean. On iPhone Safari the microphone requires a secure context:
  PalmPad also serves LAN HTTPS (port 12443) with a local CA and `wss`; see
  `docs/https-lan.md` for installing/trusting the CA and pairing over HTTPS.
- **Attachments**: the composer's `+` picks images, videos or any file (one
  file ≤ 1 GB, up to three per draft). Each picked file uploads immediately
  with the existing resumable `file_*` lane and the host returns its absolute
  path in `file_result`; the chip stays in the composer until the draft is sent
  or removed. Sending commits the typed text plus `attachments`; the host
  appends one path per line and inserts the result through the same text
  pipeline (current focus, HUD guard, history), and a paths-only send is valid.
  The target app receives a text path, not an embedded media object; the files
  stay in the PC's download directory. Requires the `text` + `files` scopes
  (both granted by default).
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
- **PC audio**: WebRTC is the default transport: Opus travels on the same
  `RTCPeerConnection` as video with DTLS-SRTP, and the phone picks it first when
  the host advertises audio. If negotiation, ICE, or capture fails, playback
  falls back automatically to the legacy encrypted `/ws/media` Opus lane
  (one-time ticket, 20 ms deadline pacing, 3-frame prebuffer, adaptive jitter
  cushion) without losing the audio intent. One top-bar button turns it on or off.
  The on/off choice is remembered per PC and restored after a reconnect,
  reload, or lock screen; when the browser refuses to resume without a gesture,
  the phone waits silently and resumes on the next touch/key press. A device
  has at most one audio stream: a newer session or ticket retires the old one,
  and a replaced tab receives `superseded` instead of reconnecting in a loop.
- **Phone as PC microphone (WebRTC reverse audio)**: on a Linux/PipeWire host
  with the `audio` feature, the top bar exposes a phone-microphone toggle when
  the host advertises `rtc.mic`. The PWA asks for `getUserMedia` mono audio
  (requires HTTPS, e.g. `https://…:12443`) and sends one `audio sendonly` Opus
  transceiver in the shared `RTCPeerConnection` alongside any received video or
  PC audio. The host decodes it into a virtual PipeWire source `palmpad_mic`
  (shown as `PalmPad 手机麦克风`); the default input device is not changed.
  Requires the explicit per-device `mic` scope (not default; tick 「麦克风」 in
  the desktop device page). The toggle is off by default, is not persisted and
  does not auto-reopen after reload/reconnect; turning it off, disconnecting or
  closing the page immediately stops the local track, and revoking the scope
  stops the feed. RTC renegotiations while a session is active (adding or
  removing the mic, toggling video/PC audio) are staged and committed only
  after the host accepts the new offer: a pre-commit failure (permission,
  device access, insecure HTTP, `requestRtc` timeout, `bad_offer`,
  `rtc_unavailable`, or `mic_unavailable`) leaves the existing session's
  tracks untouched and syncs the UI from what that old session actually
  retains. Changing video/audio while the mic is active reuses the existing
  local mic track instead of calling `getUserMedia` again. If a staged switch
  that was turning the mic off fails, the client stops the old local mic track
  so it never keeps capturing/sending while the UI shows off. A failure after
  the committed shared session is already active (`mic_failed`, ICE failure,
  timeout) ends that shared session and shows an error; touch/text and
  dictation remain independent. Other platforms report the backend as
  unavailable. See `docs/mic-spike.md` and `docs/protocol.md`.
- **Screen video (WebRTC)**: the PC's desktop shell has a Screen Sharing card
  (scope `video` per device, explicit on/off switch, portal screen picker on
  GNOME Wayland). Capture uses xdg-desktop-portal ScreenCast + PipeWire and
  software H.264 (OpenH264, Constrained Baseline) encoded per-device; the phone
  opens a media-only WebRTC session over Noise-encrypted signaling, renders
  H.264 in a native `<video>` element with live stats, and handles
  PLI/FIR keyframe requests and TWCC/REMB bitrate adaptation. No DataChannel,
  no TURN/STUN, no relay. If WebRTC is unavailable or its negotiation/ICE
  fails, the phone switches to the WebSocket media lane (`video_start` ticket,
  H.264 Annex-B in media frames) for the current session; business failures
  such as a denied screen share never trigger the fallback. Failed video never
  blocks touch, text, or audio.

Removed from the phone (and from the protocol): the old cloud-style ASR
uplink/tab, window preview/video capture, the clipboard control plane,
declarative panels, the virtual joystick, the letter keyboard page and the
eight-tab navigation. The `InputBackend` clipboard primitives stay because
paste-mode insertion uses them. The local `asr_*` control-lane messages and
the `asr` scope were restored additively in v6 (see `docs/protocol.md`).

**File upload is exposed through the composer; browsing/download is still
hidden.** The `file_offer`/`file_chunk`/`file_complete` messages and their tests
now back the attachment picker, including `.part` resume and BLAKE3
verification. The PC → phone shared folder (`file_list`/`file_fetch`) still has
no phone entry point.

`PROTOCOL_VERSION` is **6**: v6 adds the WebRTC media plane (`rtc_offer`,
`rtc_answer`, `rtc_error`, `rtc_stop`), the `video` device scope, H.264 screen
video and RTC Opus audio with the `/ws/media` lane as fallback for all three
media directions (H.264 video, Opus audio, PCM phone microphone). The
`ws_media` capability is advertised additively; the phone only sends the new
`video_*`/`mic_*` control messages when the host declares it. The
phone-microphone additions are additive on v6: an `audio sendonly` m-line, the
`mic` scope (explicit, not default), `mic`/`mic_active`/mic metrics in
`config {key:"rtc"}`, and the `mic` capability. v5
removed live text (the `text_live_v1` capability, the `text_bind`/`text_target`/
`text_sync` message family and the `fields` scope) along with the
`live_id`/`force`/`composing`/`seq` fields on the text messages. The optional
`text_commit.attachments` field and the `config {key:"attachments"}` request
are additive, so the version stays 6.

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
- `palmpad-media`: Opus encode/decode, PipeWire/PulseAudio audio capture,
  xdg-desktop-portal ScreenCast + PipeWire + OpenH264 screen video encoding,
  Linux PipeWire virtual microphone (`pw-loopback` source `palmpad_mic` +
  per-session `pw-cat` feed) with a `VirtualMic`/`AudioSink` contract
  (synthetic video/audio backends for tests), and audio/video traits.
- `palmpad-webrtc`: sans-IO WebRTC host engine built on `str0m` (ICE-lite,
  DTLS-SRTP, RTP/RTCP, H.264/Opus), including reverse receive of a browser
  `audio sendonly` microphone m-line via `HostOutput::MediaData`, SDP
  validation and loopback tests (three-m-line video/audio/mic negotiation and
  real Opus encode/decode).
- `palmpad-discovery`: DNS-SD advertisement/browsing, a UDP broadcast beacon,
  a `/health` probe and /24 deep scan, plus the candidate ranking rules.
- `palmpad-server`: pairing tokens, device registry with scopes
  (`text/pointer/files/audio/asr/video/mic/apps/commands`), idempotent text pipeline,
  resumable BLAKE3-verified file receive, shared-folder downloads, one-time
  media tickets, `/ws/control` and `/ws/media` loops, WebRTC signaling and
  session tasks (`rtc` module), local ASR control messages and the persistent
  Node helper (`asr` module + `scripts/asr-helper.mjs`), reverse phone-mic
  Opus decode into the virtual microphone (with `mic` permission/availability
  gates and audit/metrics), dictionary/commands, app registry, audit log,
  SQLite device store, PWA hosting, HUD/pointer settings pushed to the phone.
- `palmpad`: prints the pairing URI/URL and a terminal QR, prompts for SAS
  approval, serves, persists pairings under `$XDG_DATA_HOME/palmpad`, has a
  `migrate` subcommand that imports the Python app's config, a `diagnose`
  subcommand that prints a redacted, shareable summary (version, platform,
  config counts, settings, audit tail, devices) with `--json` and `--export`,
  and an `audit` subcommand (`status`, `export [FILE]`, `rotate`) that works on
  the log without starting the server.
- `crates/palmpad-desktop`: pure-Rust GPUI desktop shell (wgpu; no GTK or
  WebKitGTK) that owns the in-process server: pairing QR with 120 s token TTL
  and multi-NIC address switcher, SAS approval modal, device management, settings
  (insert/send modes, touchpad sliders and presets, phone HUD), app shortcuts
  (12-app quota), history/audit/diagnostics, the always-visible semi-transparent
  HUD overlay (compact idle pill that auto-collapses about 5 s after focus/
  hover leaves, expanding on hover or preview) with desktop hover-drag/lock
  controls, close recovery and
  focus-guarded commit, screen-sharing control/status card, tray integration,
  single-instance wake-up and close-to-hide. `scripts/build-bundle.sh` produces the Linux deb and
  AppImage with the PWA bundled; `scripts/verify-bundle.sh` checks them;
  `scripts/install-desktop.sh` installs the deb without the apt `_apt` sandbox
  warning and `scripts/run-desktop.sh` starts a dev checkout without root
  (`docs/packaging.md`).
- `apps/desktop`: legacy Tauri v2 shell kept until the GPUI shell passes full
  field acceptance with a real phone; its `npm run bundle` / `npm run verify`
  pipeline is deprecated.
- `web/`: Svelte 5 PWA with a TypeScript Noise/IK implementation, lane cipher,
  MessagePack client, SAS display, one home screen, the full-screen touchpad,
  the HUD, the app row, the system-audio toggle, the top-bar phone-microphone
  toggle (`web/src/lib/micSession.ts`), the screen-video panel and the composer
  microphone button for local PC dictation (`web/src/lib/asr.ts`). RTC
  signaling rides the encrypted client; unit tests cover the RTC controller
  (including `audio sendonly` mic transceiver, coexist with PC audio, secure
  context and track cleanup), audio RTC-first/fallback state machine, dictation
  controller and PCM resampler (mocked microphone), touchpad gesture model,
  pointer acceleration/inertia, the HUD formatter and keyboard model;
  cross-language tests cover pairing, text, upload, download and audio.

## Layout

```
crates/
  palmpad-core/        protocol types + codec
  palmpad-crypto/      Noise handshake + lane AEAD
  palmpad-protocol/    fast pointer + media framing
  palmpad-input/       InputBackend + app discovery: Linux, Windows, macOS
  palmpad-webrtc/      str0m host WebRTC engine (ICE-lite/DTLS-SRTP/RTP)
  palmpad-media/       Opus, PipeWire/PulseAudio capture, ScreenCast/H.264
  palmpad-server/      axum server: pairing, devices, lanes, files, apps, HUD
  palmpad-host/        host transport contract
  palmpad-desktop/      pure-Rust GPUI PC shell: QR, approval, scopes, apps, HUD
apps/
  desktop/              legacy Tauri v2 PC shell (pending removal after acceptance)
  mobile/               Tauri v2 Android/iOS shell (M1/M2)
web/                    Svelte 5 PWA: home screen, full-screen touchpad, HUD
docs/
  protocol.md           wire protocol v6 (RTC media plane, WS audio, local ASR)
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
  https-lan.md          LAN HTTPS (local CA, iPhone trust steps, wss, ports)
  mic-spike.md          phone mic reverse-WebRTC + PipeWire spike findings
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
  IP/端口变化后通常 2 秒内恢复。控制通道每 5 秒心跳、前台 8 秒无任何入站帧
  即判定半开并重建；浏览器 `offline`/`online`、网络变化（`navigator.connection`，
  300ms 去抖；仅 `effectiveType` 抖动只做存活探测不重建，真正接口切换才中止
  进行中的尝试或重建）、回前台与 `pageshow`（合并重复触发）都会立即唤醒重连。
  等待桌面确认配对码（SAS）期间回前台不会用控制通道探测误杀健康等待，只有
  实际断线/断网/切网或审批超时才重试。断网期间不刷退避，恢复后重建控制会话
  以便重新优先尝试 WebRTC、失败再走 WS 媒体。首次配对在等待电脑确认期间断线
  会在令牌 TTL 内用同一二维码重试；令牌只在 `auth_ok` 成功发送后失效，过期
  或被轮换时手机清除旧令牌并提示重新扫码。音频流断开/卡住会自动退避自愈，
  已打开的视频在控制重连后按电脑端视频能力恢复；手机麦克风按隐私约定不自动
  重开。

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

## Linux input on Wayland

Wayland compositors do not deliver XTEST events to native windows. The deb
installs `/usr/lib/udev/rules.d/99-palmpad-uinput.rules` and its `postinst`
reloads udev, loads `uinput` and grants the active desktop user access, so
`apt install` needs no extra configuration step.

When running from source or from the AppImage, run once:

```bash
sudo bash scripts/setup-uinput.sh
```

Then restart PalmPad and check the desktop shell's settings card says
`输入注入：linux-uinput`. Without this, text/pointer/keys only reach XWayland
apps and the phone shows a warning. See `docs/linux-input.md`.

## 控制权归属

同一时刻只有一个控制者：某台手机、桌面端，或空闲。手机发来首个指针/按键事件时取得控制权；其他手机会收到 `lease` 提示，可用「接管控制权」显式抢占。桌面端可随时点击顶部栏「收回控制权」，立即释放残留按键/鼠标状态并把控制权拉回桌面：手机端静默暂停所有输入（指针、按键、文字预览/上屏、应用切换），但连接、画面、音频、文件与语音识别保持正常，屏幕角落出现非阻断提示「桌面端正在控制，可点此取回控制权」。手机点「取回控制权」后桌面端释放，输入恢复。控制权变更通过结构化 `config {key: "control"}` 广播给所有在线设备，旧客户端的 `"taken"`/`"released"` 字符串保持兼容。

## Verify

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --exclude palmpad-desktop   # live audio tests need pw-record or parec
cargo test --workspace --exclude palmpad-desktop --all-features  # includes H.264/Opus RTC tests
cd web && npm run check && npm test && npm run build           # 207 tests

# Real local-ASR end-to-end check (needs Orca's transcribe-cpp + SenseVoice
# model and /home/bbc/.omnivoice/outputs/2e42f81a.wav; ignored by default)
cargo test -p palmpad-server --test m6_asr -- --ignored real_speech

# Phone mic RTC receive/Opus decode/cleanup tests (use --features audio for the
# real Opus success path); live PipeWire virtual-source tests are ignored by
# default (the second waits >12 s to outlive tokio's blocking-pool idle window)
cargo test -p palmpad-server --features audio --test m8_mic
cargo test -p palmpad-media --lib -- --ignored live_virtual_mic

# Discovery smoke test: start the server in one terminal, then
cargo run -p palmpad-cli -- 0.0.0.0:12000
cargo run -p palmpad-discovery --example discover

# Linux installers (deb + AppImage) and their payload checks
scripts/build-bundle.sh
scripts/verify-bundle.sh

# Install the local deb (copies it to /tmp first, avoiding the _apt warning)
scripts/install-desktop.sh --run
# Or start the GUI from this checkout without root
scripts/run-desktop.sh
```

The workspace test suite passes today (a few live audio tests are ignored
without `pw-record`/`parec`; linking `palmpad-desktop` needs the
`libxkbcommon-x11` dev symlink described in `docs/packaging.md`), and 207 web
tests run. See `docs/m1-status.md`, `docs/m2-status.md`, `docs/m3-status.md`
and `docs/protocol.md` for usage and limits; `docs/packaging.md` covers the
installers and `docs/plan-status.md` audits every milestone. Live GNOME portal
screen capture must be checked manually on a desktop session (it prompts for a
screen to share).

## Scope guard

- Default voice input is still the phone IME; the composer additively offers
  local PC transcription (transcribe-cpp + SenseVoice on this machine, no cloud
  or API key), and the recognised text is only appended to the draft. Phone
  microphone → PC virtual source is a separate explicit toggle behind the
  non-default `mic` scope, only available with HTTPS and a Linux PipeWire host.
- The phone UI is deliberately single-screen; the composer can upload
  attachments, but the PC → phone file browser and clipboard controls are not
  exposed (their implementation or primitives remain).
- The WeChat mini program is **not** in the MVP. The LAN `ws://` exception is
  documented for a future text/control/files companion, not for audio.
- No production deployment is performed by this workspace.