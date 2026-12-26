# PalmPad

**把手机变成电脑的触控板、键盘和音频端点。**

[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)
[![Protocol v6](https://img.shields.io/badge/protocol-v6-blue.svg)](docs/protocol.md)

<p align="center">
  <img src="docs/assets/showcase.png" alt="PalmPad 桌面控制台与手机 PWA" width="900">
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="#功能">功能</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="docs/protocol.md">协议文档</a> ·
  <a href="docs/security.md">安全模型</a>
</p>

---

PalmPad 通过局域网把手机与电脑配对。手机浏览器即成为一个多点触控触控板、文字/语音输入法、电脑音频播放器、电脑麦克风以及远程屏幕查看器 —— 全部运行在一条 Noise IK 加密连接之上。原生 Rust 桌面控制台负责配对、权限、设置与诊断；不需要云服务、账号或 API Key。

> **演示视频**：[在此处添加简短的录屏（GIF/MP4，放入 `docs/assets/`），展示配对 → 文字上屏 → 触控板 → 屏幕共享。]

## 功能

- **触控板** —— 全屏多点触控：亚像素指针移动（带加速与惯性）、轻点单击、长按右键、双指滚动（横纵双向）、捏合作为 Ctrl+滚轮、三指/四指滑动切换 Alt+Tab 与导航；自动忽略手掌大小的接触面。
- **文字输入** —— 在手机上输入或语音听写，提交后写入电脑当前焦点输入框；支持剪贴板粘贴、Unicode 按键注入、直接插入三种方式。附件（图片、文件）上传后以路径插入。
- **音频** —— 在手机上收听电脑系统音频，或把手机作为电脑麦克风（Linux 下通过 PipeWire 虚拟音源）。主传输为 WebRTC/Opus，失败时回退到加密 WebSocket Opus。
- **屏幕共享** —— 在手机上查看电脑桌面，H.264 over WebRTC（Linux 使用 xdg-desktop-portal ScreenCast + PipeWire），并有 WebSocket 视频兜底。
- **应用快捷方式与命令** —— 把选定的电脑应用暴露到手机快捷栏，并触发预定义的键盘快捷键。
- **自动发现** —— mDNS、UDP 广播与 /24 扫描在局域网内找到电脑。配对使用 6 位 SAS 验证码；已配对设备自动重连。
- **隐私优先** —— 每台设备独立权限范围（`text`、`pointer`、`files`、`audio`、`mic`、`asr`、`video`、`apps`、`commands`），随时可撤销；所有流量加密；诊断报告经过脱敏。

## 快速开始

### 1. 安装桌面控制台

**Linux（Debian/Ubuntu）：**

```bash
# 从 Releases 下载最新的 .deb，然后：
sudo apt install ./palm-pad_*.deb
```

Wayland 下的输入注入需要 `uinput`，deb 包会自动配置。从源码运行时参见 [Linux 输入设置](docs/linux-input.md)。

**Windows：** 从 Releases（或 package workflow 的 Artifacts）下载 `PalmPad_*_win64.zip`，解压后运行 `PalmPad.cmd`。

**macOS（Apple Silicon）：** 从 Releases（或 package workflow 的 Artifacts）下载 `PalmPad_*_arm64.dmg`，打开后把 PalmPad 拖入“应用程序”；首次启动请右键 → 打开（仅 ad-hoc 签名，未公证）。

**从源码构建：**

```bash
git clone https://github.com/decbe/PalmPad.git
cd PalmPad
cargo build --release -p palmpad-desktop
# 或构建完整安装包：
scripts/build-bundle.sh deb          # Linux .deb
scripts/build-windows-bundle.ps1     # Windows zip（在 Windows PowerShell 运行）
scripts/build-macos-bundle.sh        # macOS .app/.dmg（在 macOS 运行）
```

各平台安装包的构建与校验见 [packaging.md](docs/packaging.md)。

### 2. 配对手机

1. 在电脑上启动 PalmPad，控制台显示二维码和 120 秒有效的令牌。
2. 手机与电脑在**同一局域网**下，用浏览器打开显示的 `http://<电脑IP>:12000`（或扫描二维码）。iPhone Safari 使用麦克风需要 HTTPS，参见 [局域网 HTTPS](docs/https-lan.md)。
3. 两端确认相同的 6 位验证码。
4. 按需授予权限；新设备默认开放全部权限，之后可在设备管理页逐项收紧。

手机端是 PWA —— 无需从应用商店安装。`apps/mobile/` 下的原生移动壳为未来 M1/M2 工作保留。

## 平台支持

| 平台 | 桌面控制台 | 输入注入 | 麦克风 | 屏幕采集 |
|---|---|---|---|---|
| Linux（X11/XWayland） | ✅ | XTEST | ✅ PipeWire | ✅ portal |
| Linux（Wayland） | ✅ | uinput | ✅ PipeWire | ✅ portal |
| Windows | ✅ | SendInput | ⚠️ 进行中 | ✅ DXGI + OpenH264 |
| macOS | ✅ | CGEvent | ⚠️ 进行中 | ⚠️ 进行中 |

Windows 与 macOS 后端已通过目标平台编译检查，但仍需真机验收。参见 [platform-matrix.md](docs/platform-matrix.md)。

## 架构

```
手机（Svelte 5 PWA） ──Noise IK / MessagePack──▶ PalmPad 桌面控制台（GPUI）
        │                                               │
        └── WebRTC / WS 媒体 ◀──────────────────────────┘
                                                        │
                                          内置 Rust 服务端（axum）
                                                        │
                     ┌──────────────────────────────────┼───────────────┐
                 core/crypto/protocol  input/  media/webrtc/  discovery/  server/
```

- **`crates/palmpad-desktop`** —— GPUI 原生控制台：二维码配对、SAS 确认、设备权限、设置、HUD 浮层、屏幕共享控制、托盘、单实例。
- **`crates/palmpad-server`** —— 进程内 axum 服务端：配对、设备注册表、文字管线、文件传输、WebRTC 信令、音视频通道、审计、OpenAI 兼容语音识别 API。
- **`crates/palmpad-{core,crypto,protocol}`** —— 线上消息结构、Noise 握手 + 通道 AEAD、快速指针/媒体帧。
- **`crates/palmpad-{input,media,webrtc,discovery}`** —— 各系统输入后端与应用切换；Opus/PipeWire/ScreenCast；基于 str0m 的 WebRTC；mDNS/广播发现。
- **`web/`** —— Svelte PWA（手机客户端）。
- **`apps/desktop/`** —— 旧版 Tauri 壳（已弃用）；**`apps/mobile/`** —— 原生移动壳（实验性）。

协议版本为 **6**；完整线上格式与兼容性说明见 [protocol.md](docs/protocol.md)。

## 文档

| 主题 | 文档 |
|---|---|
| 协议 v6 | [docs/protocol.md](docs/protocol.md) |
| 威胁模型、握手、权限 | [docs/security.md](docs/security.md) |
| 构建、打包、校验 | [docs/packaging.md](docs/packaging.md) |
| 局域网 HTTPS 与 iPhone CA | [docs/https-lan.md](docs/https-lan.md) |
| Wayland / uinput 排障 | [docs/linux-input.md](docs/linux-input.md) |
| 手机麦克风设计 | [docs/mic-spike.md](docs/mic-spike.md) |
| 平台能力矩阵 | [docs/platform-matrix.md](docs/platform-matrix.md) |
| 里程碑历史与旧 README | [docs/plan-status.md](docs/plan-status.md) · [docs/README-legacy.md](docs/README-legacy.md) |

## 开发

```bash
# 格式、检查、测试
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --exclude palmpad-desktop
cd web && npm run check && npm test && npm run build
```

部分实时音频测试在未安装 `pw-record`/`parec` 时会被忽略；GNOME portal 屏幕采集需要在真实桌面会话中手动验证。

## 贡献

欢迎 Issue 与 Pull Request。提交前请运行上述检查；协议变更请保持向后兼容，或在文档中明确版本升级。

## 许可

Apache-2.0 —— 见 [LICENSE](LICENSE)。第三方字体与媒体库各有其许可，见 `crates/palmpad-desktop/assets/fonts/LICENSE.txt`。
