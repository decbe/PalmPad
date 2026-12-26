# Windows 虚拟麦克风工作交接文档

交接时间：2026-12-26 23:10（+08:00）
仓库：`/home/bbc/apps/palmpad`，分支 `develop`，当前 HEAD `f7690f5`
任务目标（原始 `/goal`）：**按方案实现 Windows 虚拟麦克风**

> 结论先行：**实现已落地、静态检查全绿、驱动安装与端点格式配置在 Win10 VM 已验证，但「手机 PCM → WASAPI render → Steam capture 出声」的端到端验收尚未通过。用户明确要求「测试没通过，不要进行打包」，所有远程打包已取消，CI 的默认捆绑改动已撤回。下一位接手者应先完成端到端验收，再讨论打包与发布。**

---

## 1. 原始方案与用户需求

用户要求调研并实现：

> 通过 Windows 的 Steam Streaming Microphone、Linux 的 PipeWire 或 macOS 的 BlackHole，将手机音频用于通话、游戏、直播与录音软件。Windows 安装包会一并安装 Valve 的 Steam Streaming Microphone 并配置为麦克风用途（双声道 48 kHz 32-bit PCM，与 MicYou 的双声道 48 kHz F32LE DSP 链对齐；采集增益 0 dB；禁用独占模式）。在 MicYou 输出设备与录音软件中均选择 Steam Streaming Microphone。

完整调研文档在 VM 共享目录：`/home/bbc/apps/palmpad-win-stage/plan-virtual-mic.md`。

方案要点：

| 平台 | 虚拟声卡 | PalmPad 写入端 | 目标软件选择 |
|---|---|---|---|
| Windows | Valve Steam Streaming Microphone（render/capture 原始字节环回） | `Speakers (Steam Streaming Microphone)` / `eRender` | `Microphone (Steam Streaming Microphone)` / `eCapture` |
| Linux | PipeWire（`pw-loopback` + `pw-cat`） | `palmpad_mic_in` | `palmpad_mic` |
| macOS | BlackHole 2ch | CoreAudio 写 BlackHole | `BlackHole 2ch` |

Windows 关键点：
- 驱动两侧必须同一字节几何 **2ch / 48 kHz / 32-bit PCM**，否则原始字节环回会变调、削波或爆音。
- capture 增益必须 **0 dB**（默认 +30 dB 会削波）；独占模式禁用。
- WASAPI 渲染格式 **2ch / 48 kHz / 32-bit IEEE float**（`WAVEFORMATEXTENSIBLE` + `KSDATAFORMAT_SUBTYPE_IEEE_FLOAT`）。
- `AudioSink::write(&[i16])` 与 `AudioFormat::VOICE`（48 kHz mono i16, 20 ms）保持不变，后端做 mono→stereo、i16/32768.0→f32。
- 不改 Windows 默认录音设备，由用户在通话/游戏/录音软件里手选。
- Valve 驱动为 ECL-2.0，WHQL 签名，2017 年内核驱动，存在稳定性/Win11 内存完整性风险；不宜静默强装。

---

## 2. 已完成的代码与提交

当前 `develop` 已推到 `origin`，工作区干净。相关提交：

| Commit | 内容 |
|---|---|
| `17f778b` | `feat(windows): Steam Streaming Microphone 虚拟麦克风后端与打包支持` |
| `48afb46` | `fix(windows): SteamVirtualMic 报告 supported 以启用手机麦克风入口` |
| `500d012` | `docs(windows): 更新虚拟麦克风后端注释` |
| `82535e0` | `build(windows): 远程 Windows 包默认包含 Steam 虚拟麦克风驱动`（**已被下一条撤回**） |
| `f7690f5` | `revert: 恢复 Windows 安装包不默认捆绑 Steam 驱动 [skip ci]` |

### 2.1 核心实现文件

- `crates/palmpad-media/src/windows/virtual_mic.rs`（新增，主实现）
  - `SteamVirtualMic::probe()`：COM MTA 初始化，枚举 `eRender`/`eCapture` 的 Steam Streaming Microphone 端点（排除 `Steam Streaming Speakers`），调用 `configure_pair()` 幂等配置，成功后构造对象。
  - `configure_pair()`：
    - 读 `PKEY_Device_FriendlyName` / `PKEY_DeviceInterface_FriendlyName` / `PKEY_Device_DeviceDesc` 匹配端点。
    - 读 `{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0` 的 `WAVEFORMATEXTENSIBLE` blob；若非 `(2, 48000, 32)`，通过未文档化 `IPolicyConfig::SetDeviceFormat`（vtable slot 3）设置 2ch/48k/32-bit PCM。
    - 独占模式属性 `{b3f8fa53-0004-438e-9003-51a46e139bfc},3/4` 写 0；普通用户 `STGM_READWRITE` 被拒时仅记日志并继续（由 elevated 安装脚本负责）。
    - `IAudioEndpointVolume::SetMasterVolumeLevel(0.0)` 设置采集 0 dB；被拒时记日志继续。
  - `RenderStream::open()`：WASAPI shared + `AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`，100 ms 缓冲，2ch/48k/32-bit IEEE float，`SetEventHandle` + `Start`。
  - `owner_loop()`：MTA 独立线程 `palmpad-steam-mic`，事件驱动 + 20 ms tick，遇 `AUDCLNT_E_DEVICE_INVALIDATED` 等可恢复错误重建流，维护 `VirtualMicNodeState`（Starting/Running/Degraded/Error/Stopped）。
  - 有界队列 `MAX_QUEUED_FRAMES = 8`（160 ms），drop-oldest，underrun 静音填充 + 5 ms fade-in/decay；`set_active_epoch` 保证旧 epoch 的 PCM 被丢弃。
  - `supported()` 返回 `true`（`48afb46` 的关键修复，见 §5）。
- `crates/palmpad-media/src/lib.rs`：`platform_virtual_mic()` 增加 Windows 分支返回 `SteamVirtualMic::probe()`。
- `crates/palmpad-media/src/windows/mod.rs`：`#[cfg(feature = "audio")] pub(crate) mod virtual_mic;`
- `crates/palmpad-media/Cargo.toml`：Windows features 增加 `Win32_Devices_FunctionDiscovery`、`Win32_UI_Shell_PropertiesSystem`、`Win32_Security`、`Win32_System_Variant`。
- `crates/palmpad-desktop/src/runtime.rs`：`configure_mic()` 日志注释更新为跨平台。

### 2.2 驱动与打包（可选，默认关闭）

- `scripts/steam-audio/`：vendored Valve ECL-2.0 驱动（`LICENSE-SteamAudio.txt`、`README.md`、`configure.ps1`、`install.ps1`、`x64/*.{inf,sys,cat}`）。INF 已转 CRLF，CAT/SYS 哈希与 MicYou README 一致；`pnputil` 需本地路径而非 `Z:\` 路径。
- `scripts/build-windows-bundle.ps1` / `.sh`：`PALMPAD_BUNDLE_STEAM_AUDIO=1` 时把 `steam-audio/` 和 `Install-Steam-Microphone.cmd`（UAC 提权）打进 zip。默认 **关闭**。
- `docs/packaging.md`：新增「Phone microphone (Windows virtual audio device)」小节，说明驱动来源、ECL-2.0、端点配置、opt-in 构建开关与目标软件选择。
- `.github/workflows/package.yml`：**已恢复原状**，不设置 `PALMPAD_BUNDLE_STEAM_AUDIO`。

### 2.3 顺带修复的客户端 Bug

用户反馈：

> 客户端：点击回车之后，按钮会变成发送的按钮，实际上回车的按钮不会改变的。因为发送的功能已经由 麦克风、完成、发送 在同一个位置不通时间实现链

已移除 `enterReady` / 语音键「回车」变形态：
- `web/src/lib/voiceKey.ts`：`VoiceKeyMode = "mic" | "busy" | "done"`，仅语音键三态。
- `web/src/lib/app/state.svelte.ts`、`web/src/lib/app/composer.ts`、`web/src/components/AppComposer.svelte`、`web/src/app.css`：删除 `enterReady`、`pressEnterFromVoice`、`dismissEnterReady`、`.voice-key.enter` 及展开态临时插入的回车键。发送仍由独立发送按钮 / 键盘 Enter 完成。
- `web/tests/voice-key.test.ts` 更新；`npm run check`、`npm test` 全过。
- `web/src/lib/micSession.ts`： PipeWire 专属错误文案改成平台中性（Linux PipeWire / Windows Steam Streaming Microphone）。

---

## 3. 验证现状（非常重要）

### 3.1 已通过

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo clippy --target x86_64-pc-windows-gnu -p palmpad-media --features audio,video --all-targets -- -D warnings`
- `cargo test --workspace`（全绿）
- `cd web && npm run check && npm test`（33 文件 / 376 测试全绿）
- `PALMPAD_BUNDLE_STEAM_AUDIO=1 ./scripts/build-windows-bundle.sh --skip-web`：交叉构建通过，zip 含 `Install-Steam-Microphone.cmd` 与 `steam-audio/x64/*`。
- Win10 VM 驱动安装与配置：
  - `pnputil /add-driver` 安装两个 INF（exit 3010 reboot required 接受），`configure.ps1` 成功。
  - 当前端点（`/home/bbc/apps/palmpad-win-stage/probe-mic-config.ps1` 验证）：
    ```
    Render Steam Streaming Microphone fmt=2ch 48000Hz 32-bit exclusive_allow=0 priority=0
    Capture Steam Streaming Microphone fmt=2ch 48000Hz 32-bit exclusive_allow=0 priority=0
    ```
  - 注意： capture 端点曾被改回 `1ch 44100Hz 32-bit`，重新运行 `Z:\palmpad-win-stage\steam-audio\configure.ps1` 才恢复 2ch/48k/32。**每次换配置/重启后务必复查**。
- WASAPI 环回通路探针 `pp-probe.exe`（独立 1 kHz 正弦写入 render + 同时 capture）：
  ```
  captured frames=50880 peak=0.2500 rms=0.1741 exit=0
  ```
  说明 Steam 驱动环回本身、2ch/48k/32-bit 几何、0 dB 增益都正确。
- `SteamVirtualMic` 在 VM 启动：
  ```
  INFO palmpad_desktop::runtime: virtual microphone ready backend="steam-streaming-microphone (WASAPI)"
  INFO palmpad_server::mic_lifecycle: virtual microphone node started backend="steam-streaming-microphone (WASAPI)"
  ```
- 真实 PWA 手机会话已出现 `mic=true` 且 `mic_packets` 非零：
  ```
  INFO palmpad_server::rtc: RTC session started device=PWA 路 iOS ... mic=true
  INFO palmpad_server::rtc: RTC session ended ... mic_packets=2337 mic_bytes=153271
  ```
  说明客户端麦克风按钮已恢复、RTC 手机麦克风包确实抵达服务端。

### 3.2 **未通过 / 待查的核心问题**

**端到端声音未确认**：真实手机会话开启 `mic=true` 期间，用 `pp-capture-only.exe`（只从 Steam capture 端点读，不写 1 kHz 正弦）抓 2–8 秒，结果静音：

```
captured frames=96000 peak=0.0000 rms=0.0000
captured frames=384960 peak=0.2500 rms=0.0037   # 8s 那次出现 0.25 峰值，rms 很低；疑似 phone 偶发语音或残留 tone，需复现确认
```

多次 2s 复测均为 `peak=0.0000`。**因此不能认定"手机 PCM 真的从 Steam 麦克风出来"**。

可能原因（按优先级排查）：
1. **capture 格式曾被重置为 1ch/44100Hz**：已重新运行 configure.ps1 修好；修好后 8s 那次 capture 出现 `peak=0.2500 rms=0.0037`，但 2s 复测又静音，可能是手机端当时没说话 / 麦克风采集静音 / 采样窗口错过。
2. **WASAPI render 流虽然 `Start()` 但端点环回需要 render 端持续有非零数据**：`RenderStream::write_frame()` 在 `state.frames.is_empty() && !state.was_speaking` 时用 `AUDCLNT_BUFFERFLAGS_SILENT` 发布缓冲。某些 WASAPI/Steam 驱动组合可能把 SILENT 标志当成"不向环回搬运字节"，导致 capture 端读不到 render 时钟/数据。可试去掉 SILENT 标志、始终写显式 0.0 f32。
3. **epoch 过滤**：`take_frame()` 只消费 `front.epoch == state.active_epoch`。若 mic_lifecycle 启动 node 与 `set_active_epoch` / `open_writer` 时序错位，所有帧会被丢弃。可在 `enqueue_frame` / `take_frame` 加临时 tracing 计数验证。
4. **render 格式与端点格式不一致**：render 用 IEEE float 2ch/48k/32，端点配的是 PCM 2ch/48k/32，但 Steam 原始字节环回只关心字节几何（都是 32-bit/frame），`AUTOCONVERTPCM` 在 shared 模式下把 f32 转端点 PCM 时是否引入额外重采样/丢帧值得确认。可试 render 也用 PCM 32-bit（或端点改 IEEE float）做 A/B。
5. **capture 探针独占/共享冲突**：确认 `RenderStream` 与 capture 探针同时打开时没有互相踢掉。

### 3.3 专门踩过的坑

- `SteamVirtualMic` 默认 `supported()` 继承 `VirtualMic` trait：调用 `available()`→`is_running()`→`node_state()`，而节点懒启动前是 `Stopped`，导致 `rtc.mic=false`，手机端「更多操作」里**没有麦克风按钮**。已用 `48afb46` 显式 `fn supported(&self) -> bool { true }` 修复，并已在 VM 验证 `RTC session ... mic=true`。
- 自写 WS 控制探针配对卡在 SAS「确认配对」弹窗，自动点击坐标反复未命中；最后放弃自写探针，改用真实 PWA 手机会话（已在 VM 在线且 `mic=true`）验证服务端收包，再用 capture-only 探针回读 Steam 端点。
- 跨编译/部署的 VM 进程曾出现双实例（单实例 socket 拒绝访问、12000/12001 端口冲突），清理后单实例正常。
- `probe-mic-config.ps1` 读注册表检测端点格式；`steam-audio/configure.ps1` 用 elevated 权限配置。二者结果要一致。

---

## 4. 环境与操作速查

### 4.1 Win10 VM

- libvirt domain `win10`，`virsh -c qemu:///system ...`
- `/tmp/win-guest-exec.sh <local.ps1>`：经 QGA 在 **session 0 SYSTEM** 执行 PowerShell；GUI/点击/窗口探针必须走交互计划任务：
  ```powershell
  $user = 'DESKTOP-VEDBI7T\bbc'
  $action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument "/c `"powershell.exe -NoProfile -ExecutionPolicy Bypass -File `"Z:\palmpad-win-stage\xxx.ps1`"`""
  $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
  Register-ScheduledTask -TaskName '...' -InputObject (New-ScheduledTask -Action $action -Principal $principal) -Force
  Start-ScheduledTask -TaskName '...'
  ```
- 共享目录 `/home/bbc/apps/palmpad-win-stage/` ↔ `Z:\palmpad-win-stage`（仅交互会话可见）。
- 当前 VM 桌面端部署在 `C:\PalmPadNew\PalmPad\palmpad.exe`（由 `PalmPad_0.1.0_win64_cross.zip` 解压，含 `48afb46` 及之后；注意它是 `PALMPAD_BUNDLE_STEAM_AUDIO=1` 的本地交叉包）。
- 日志：`C:\Users\bbc\AppData\Local\PalmPad\logs\palmpad.log`。
- 端点配置检查：`/tmp/win-guest-exec.sh /home/bbc/apps/palmpad-win-stage/probe-mic-config.ps1`
- 端点重新配置（elevated）：`Z:\palmpad-win-stage\steam-audio\configure.ps1`
- capture-only 探针：`/home/bbc/apps/palmpad-win-stage/pp-capture-only.exe`（源 `/tmp/pp-capture-only/src/main.rs`，写 0 或极短 render，只读 Steam capture；当前版本 sleep 2s 后统计）。
- 1 kHz 通路探针：`/home/bbc/apps/palmpad-win-stage/pp-probe.exe`（源 `/tmp/pp-probe/src/main.rs`），同时写 render + capture，用来验证驱动环回本身。
- 配对 token：`POST http://127.0.0.1:12000/pairing/rotate`（VM 本机 loopback）；`/devices` 和 `POST /devices/{id}/scopes` 可查/改权限。
- 注意：VM 的 WLAN 地址 `192.168.110.193`，virbr0 `192.168.122.40`；访问 HTTPS 需 `curl --noproxy '*'`。

### 4.2 本地交叉构建

```bash
PALMPAD_BUNDLE_STEAM_AUDIO=1 ./scripts/build-windows-bundle.sh --skip-web
```
需要 `GPUI_SHADERS_DIR=/tmp/gpui-shaders OPUS_STATIC=1 OPUS_LIB_DIR=/tmp/opus-win/lib` 及 mingw 工具链（脚本内默认环境已有）。产物 `target/windows/PalmPad_0.1.0_win64.zip`。

### 4.3 打包状态（用户明确要求暂停）

- 已取消所有远程 `package.yml` 运行：`51963673906`、`51964120635`、`51964351077`（均 `cancelled`）。
- `f7690f5` 已把 `.github/workflows/package.yml` 中 `PALMPAD_BUNDLE_STEAM_AUDIO: "1"` 撤回并 `[skip ci]` 推送；GitHub 上不再自动打包。
- `v0.1.0` Release 尚未更新，仍是旧 Windows zip（不含托盘修复、不含虚拟麦克风）。**不要发布新包/新 tag，直到端到端测试通过并获得用户同意。**

---

## 5. 给下一位 AI 的建议执行顺序

1. **复现并定位静音**（最高优先级）：
   - 确认 VM 中 `probe-mic-config.ps1` 仍是两侧 2ch/48k/32；必要时运行 `configure.ps1`。
   - 确认真实 PWA 电话会话在线、`mic=true`，且正在持续出声（手机端麦克风权限、浏览器录音、手机实际说话/播放测试音）。
   - 同时运行 `pp-capture-only.exe`，对比 `mic_packets` 日志与 capture 峰值。
   - 在 `virtual_mic.rs` 临时加 tracing（enqueue/take_frame 帧数、active_epoch、render padding/ReleaseBuffer 返回值、node_state），定位是「服务端没写入」还是「Steam 环回没搬运」。
   - 重点 A/B：`RenderStream::write_frame()` 去掉 `AUDCLNT_BUFFERFLAGS_SILENT`（始终写显式 0.0）；以及 render 格式改用 PCM 32-bit 与端点一致。
2. 修复后重新跑端到端：手机 PCM 发 1 kHz 或持续语音 → Steam capture 探针读到对应频率/非零峰值。
3. 清理临时探针与调试日志，跑全套检查（`cargo fmt/clippy/test --workspace`、`cargo clippy --target x86_64-pc-windows-gnu -p palmpad-media --features audio,video`、`cd web && npm run check && npm test`）。
4. **先向用户汇报测试结果并等待许可**，再决定是否恢复 `.github/workflows/package.yml` 的 `PALMPAD_BUNDLE_STEAM_AUDIO=1`、是否重新打包/发布 GitHub Release。
5. 客户端语音键修复和 `supported()` 修复已经提交并验收，不需要重做；但注意 `82535e0` 的 CI 捆绑改动已被撤回，不要误以为远程包已带驱动。

---

## 6. 相关文件索引

- 方案调研：`/home/bbc/apps/palmpad-win-stage/plan-virtual-mic.md`
- Windows 后端：`crates/palmpad-media/src/windows/virtual_mic.rs`
- 生命周期：`crates/palmpad-server/src/mic_lifecycle.rs`、`crates/palmpad-server/src/state.rs`（`mic_supported`、`rtc_config_json`）
- 客户端入口：`web/src/components/AppTopbar.svelte`（`app.rtcStatus?.mic === true` 控制麦克风按钮）、`web/src/lib/app/connect.ts`（解析 `config {key:"rtc"}`）
- 驱动与脚本：`scripts/steam-audio/`、`docs/packaging.md`
- 打包脚本：`scripts/build-windows-bundle.sh`、`scripts/build-windows-bundle.ps1`
- 客户端语音键修复：`web/src/lib/voiceKey.ts`、`web/src/components/AppComposer.svelte`
- VM 调试要点：记忆 `win10-vm-debugging`、`windows-cursor-follow-plan`、`desktop-ui-verify-x11`
