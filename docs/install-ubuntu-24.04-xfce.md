# Ubuntu 24.04 + XFCE（X11）安装记录

记录主机：`192.168.110.2`（hostname `ubuntu`），Ubuntu 24.04 LTS，XFCE 桌面，X11 显示 `:10`，用户 `bbc`。

## 本次安装结果

- 安装包：`palm-pad_0.1.0-1_amd64.deb`
  - deb sha256：`fad889a185aba96831f104dc375fb17692b4ecb6755a66fd9204bf542d058dec`
  - 安装后 `/usr/bin/palmpad-desktop` sha256：`6c25a370cb7dfffad4ebaf2f15a8012089446c483d4a3b49ca4d2b08b7081f72`
- 安装方式：在桌面会话中通过 `pkexec` 提权安装（`dpkg -i`）。从 SSH 会话直接调用 `pkexec` 会因没有对应的 polkit 会话认证代理而失败（`No session for cookie` / `No authentication agent found`），这也是之前改用桌面终端或桌面会话发起授权的原因。
- 安装后启动日志：
  - `input backend backend="linux-x11"`
  - `audio backend backend="pipewire (pw-record)"`
  - `virtual microphone ready backend="pipewire (pw-loopback)"`
  - `ASR disabled: local engine removed, API backend not configured`
  - `video backend ready width=1920 height=1032 fps=30`
  - HTTP `0.0.0.0:12000`、HTTPS `0.0.0.0:12443` 正常监听，`/health` 返回 `{"status":"ok","protocol":6,...}`。

## 本次包含的功能改动

1. **XFCE 屏幕共享**：Ubuntu 24.04 的 XFCE/X11 没有可用的 `org.freedesktop.portal.ScreenCast` 后端。新增 Linux X11 直接采集后端（MIT-SHM，失败回退 `XGetImage`），不依赖 portal；保留 Wayland 下的 portal/PipeWire 路径。
2. **鼠标指针**：X11 根窗口采集本身不含指针，使用 XFixes `GetCursorImage` 读取光标 sprite 与位置并合成到帧中，指针移动也会产生新帧；未改其他平台。
3. **虚拟麦克风**：兼容 Ubuntu 24.04 的 PipeWire 1.0.5：
   - `pw-loopback` 使用短选项 `-m` 传 channel map（1.0.5 拒绝长选项 `--channel-map`）。
   - `pw-cat` / `pw-record` 通过探测 `--help` 决定是否追加 `--raw`（1.0.5 默认输出裸 PCM 且不接受 `--raw`；1.4.x 需要 `--raw`）。
4. **依赖元数据**：`gnome-shell-extension-appindicator` 从 `Recommends` 改为 `Suggests`，避免 XFCE/KDE 上 `apt install ./deb` 拉入整套 GNOME。
5. **移除本地 ASR**：删除本地 Node + transcribe-cpp + SenseVoice 引擎及 `scripts/asr-helper.mjs`，安装包不再携带该脚本；ASR 协议与手机端入口保留，主机当前明确返回禁用，等待后续 API 接入。

## 依赖统计

安装前探测结果与处理：

| 包 / 能力 | 安装前状态 | 处理与说明 |
|---|---|---|
| `xclip` | 未安装 | 已安装 `0.13-3`，X11 下剪贴板粘贴需要 |
| `xsel` | 未安装 | 不需要，X11 使用 `xclip` |
| `wl-clipboard` | 未安装 | 不需要，当前是 X11 会话 |
| `nodejs` | 未安装 | 不需要；本地 ASR 已移除，不安装 Node |
| `transcribe-cpp` | 未安装 | 不需要；本地 ASR 已移除 |
| `pipewire` / `pipewire-bin` | 已安装 `1.0.5-1ubuntu3.3` | 满足虚拟麦克风与系统音频采集 |
| `wireplumber` | 已安装 `0.4.17-1ubuntu4` | 满足 PipeWire 会话管理 |
| `xdg-desktop-portal` | 已安装 `1.18.4-1ubuntu2.24.04.3` | Wayland 路径使用；X11 屏幕共享不再依赖它 |
| `xdg-desktop-portal-gtk` | 已安装 `1.15.1-1build2` | 现有安装，不提供 ScreenCast |
| `xdg-desktop-portal-xapp` | 未安装 | 不需要安装；XFCE/X11 不能靠它提供 ScreenCast，已改用 X11 直采 |
| `libpipewire-0.3-0t64`、`libopus0`、`libxcb1`、`libwayland-client0`、`libxkbcommon0`、`libxkbcommon-x11-0`、`libfontconfig1`、`libfreetype6`、`libstdc++6`、`libc6` | 已安装 | PalmPad deb 的 `Depends` 已满足 |
| `/dev/uinput` 权限 | 需要授权 | 包内 udev 规则 + postinst 为 `bbc` 添加 ACL；`getfacl` 确认 `user:bbc:rw`，`bbc` 也在 `input` 组 |

本地 ASR 误装的残留已在 2026-12-24 18:31 清理并确认不存在：

- `/opt/palm-pad-asr`
- `/opt/Orca`
- `/usr/local/bin/node`（指向 `/opt/palm-pad-asr/node` 的链接）
- `/usr/lib/PalmPad/scripts/asr-helper.mjs`（及空的 `scripts/` 目录）
- `/home/bbc/.config/orca`（含 SenseVoice 模型）
- `/tmp/palmpad-asr-install`

验证结果：`dpkg -L palm-pad | grep -iE 'asr|scripts'` 无输出；`node`、`transcribe-cpp` 均不存在；手机语音识别状态为“语音识别已改为后续 API 接入（当前未配置）”。

## 复现步骤

```bash
# 1. 在工作区构建（web/dist 已构建时可跳过前端）
scripts/build-bundle.sh deb --skip-web

# 2. 上传 deb 到目标主机
scp target/debian/palm-pad_0.1.0-1_amd64.deb bbc@192.168.110.2:/tmp/

# 3. 在 110.2 的桌面会话/桌面终端中执行（会弹出 pkexec 密码框）
pkexec dpkg -i /tmp/palm-pad_0.1.0-1_amd64.deb

# 4. 启动并检查日志
palmpad-desktop &
tail -n 20 ~/.local/share/palmpad/logs/palmpad.log
curl -sS http://127.0.0.1:12000/health
```
