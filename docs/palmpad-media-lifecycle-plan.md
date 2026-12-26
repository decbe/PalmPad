# PalmPad 视频生命周期与“物理麦克风级”虚拟麦克风全面审计与实施方案

> **文档性质**：基于当前代码库（分支 `develop`，HEAD `c711f20`）的深度代码审核与可实施落地技术方案。**本文档不修改仓库源码**，所有代码路径、行号与现状结论均已逐行核对。
>
> **交付目标**：
> 1. 没有存活客户端时，自动停止视频相关采集、编码与解码链路，压低空闲 CPU、内存、耗电、风扇噪音与系统隐私指示灯占用；
> 2. 虚拟麦克风改为**按需启用**（仅在存在存活且具备授权的客户端时创建节点），允许多个授权客户端同时存活，但**同一时刻仅从 1 个客户端获取音频**，并保持输出流连续不断链、切换无爆音，达到接近物理麦克风的使用体验。

---

## 一、核心定位、受众与目标对齐

### 1.1 应用核心与主要受众

PalmPad 是一个**局域网优先、隐私零云端**的跨平台随身桌面伴侣（手机 PWA + 桌面常驻端 + CLI），核心能力包括触控板/键鼠控制、手机语音输入与文本推送、系统音频回传、屏幕画面预览、以及“手机当作电脑麦克风”（`palmpad_mic`）。主要受众画像与两项需求的直接关联如下：

| 核心受众 | 典型使用场景 | 对“无客户端停视频”的刚需 | 对“物理麦克风级体验”的刚需 |
| --- | --- | --- | --- |
| **笔记本轻办公 / 隐私敏感用户** | 后台常驻桌面端，偶尔掏出手机滑一下或传句话 | 手机锁屏/断网/关页后绝不能继续录屏、编码、常亮绿点/橙点或偷跑风扇与电量 | 没连手机或未授权时，系统音量面板与会议软件里不该凭空多出常驻虚拟麦节点 |
| **语音听写 / AI 对话重度用户** | 手机贴近嘴边当无线麦，配合桌面端输入法/AI/录音工具 | 不看屏幕时无需占用视频编解码资源，手机端后台标签页也不该继续发热耗电 | 每次说话必须即开即用、不丢首字；Wi-Fi 短暂抖动不能让应用丢失输入设备 |
| **多设备极客 / 桌面+平板+手机并行用户** | 同时配对并在线打开手机与平板，随时在设备间切换 | 一端关画面或断连后，若无其他观看者必须彻底停流；多端并发时观看计数必须准确 | 允许两台已授权设备同时在线，但绝不能把两台手机的声音混进同一个麦克风通道 |
| **会议 / 直播 / 远程演示用户** | OBS、Zoom、Discord、浏览器会议选中 `PalmPad 手机麦克风` | 演练完毕锁屏离开，电脑端不应持续编码画面拖累演示或电池 | 切换拾音手机或短暂停说时，OBS/Zoom/Discord 里不能断流、掉设备、爆音或产生 `underrun` |

### 1.2 关键术语澄清：PC 端编码 vs 手机端解码

在展开审计前必须先对齐一个架构事实——这直接决定了需求 1 的落地边界：

- **PC 宿主端**：只做**屏幕采集 + H.264 编码**（Linux `PortalVideoBackend` / Windows `DXGI + MF/OpenH264` / macOS `ScreenCaptureKit + VideoToolbox`），**PC 端没有视频解码器**。
- **手机/PWA 客户端**：做**视频解码与渲染**（WebRTC `RTCPeerConnection` → `<video>`，或 `/ws/media` 兜底路径上的 `WsVideoController` → WebCodecs `VideoDecoder` / MSE `<video>`）。

因此，需求 1 “在没有客户端存活的时候，自动停止视频解码，以实现资源占用低” 必须覆盖**闭环两端**：
1. **PC 宿主端**：一旦没有**真实存活**的视频观看者（含半开连接、ICE 卡死、控制连接失活等情况），及时停止屏幕采集与 H.264 编码，并彻底回收线程与缓冲。
2. **手机/PWA 客户端**：一旦断连、关闭预览、`pagehide` 或页面进入后台不可见（`visibilitychange`），主动停止视频解码、取消 `requestAnimationFrame` 检查循环与视频上行/订阅，避免后台白白发热耗电。

---

## 二、代码全景审计（双链路现状 + 精确问题清单）

### 2.1 现状架构与关键链路

```mermaid
flowchart LR
    subgraph PhoneA["手机 A (PWA)"]
        PA_V["WebRTC / WS VideoDecoder + MSE"]
        PA_M["getUserMedia 麦采集"]
    end
    subgraph PhoneB["手机 B (PWA)"]
        PB_M["getUserMedia 麦采集"]
    end

    subgraph Server["palmpad-server"]
        WS["ws.rs 控制通道\n无服务端心跳超时"]
        RTC["rtc.rs WebRTC 会话\nNew/Checking 无超时\n静态屏 1s 强制 IDR"]
        MEDIA["media.rs /ws/media\n无心跳 / IDR 未限流"]
        IDLE["video_idle.rs\n250ms 轮询 / 10s 宽限\n存在 TOCTOU 竞态"]
        STATE["state.rs\n无 MicOwner 租约\nmic_available 耦合运行态"]
    end

    subgraph Host["palmpad-media (PC)"]
        VID["Portal / Win / Mac\n采集 + H.264 编码\nportal set_enabled(false) 直接 abort"]
        LOOP["pw-loopback (开机即常驻!)\npalmpad_mic / palmpad_mic_in"]
        CAT1["pw-cat #1 (手机 A 独占子进程)"]
        CAT2["pw-cat #2 (手机 B 独占子进程)"]
    end

    Apps["OBS / Zoom / Discord / 语音输入"]

    PA_V <-- "无观看者宽限 10s" --> RTC
    PA_V <-- "静屏发不出包则永不触发断连" --> MEDIA
    PA_M -->|"RTC Opus"| RTC --> CAT1 --> LOOP
    PB_M -->|"WS/RTC"| MEDIA --> CAT2 --> LOOP
    LOOP -->|"两路音频直接混音!"| Apps
    WS -.-> STATE
    IDLE -.->|"无锁间隙可能误杀新观看者"| VID
```

### 2.2 审计发现的问题清单（按严重度分级）

#### A. 视频采集 / 编码 / 解码生命周期（需求 1）

| 级别 | 位置 | 现状问题 | 实际后果 |
| --- | --- | --- | --- |
| **P0** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L1051-L1066), [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L609-L613) | `begin_rtc` 在发送 SDP Answer 时就登记 `has_video: true`；但 `IceConnectionState::New \| Checking => {}` **没有设置超时**，4 秒 `disconnect_deadline` 仅在进入 `Disconnected` 后才启动。 | 客户端在 ICE 建立前掉线且 WS 控制面处于半开状态时，`video_active()` 永久为 `true`，屏幕采集与编码**永不自动停止**。 |
| **P0** | [ws.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L331-L351), [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L432-L539) | 控制通道 `/ws/control` 与视频通道 `/ws/media` 均**没有服务端 Ping/Pong 心跳与读超时**。 | 手机直接切飞行模式/走出 Wi-Fi（无 TCP FIN）且 Linux Mutter 静态屏幕无新帧触发发送失败时，WS 视频会话永久挂死，触发不了 `video_idle`。 |
| **P0** | [video_idle.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/video_idle.rs#L28-L37) | **TOCTOU 竞态**：检查 `state.video_active()` 返回 `false` 并释放内部锁后，才调用 `cancel_video_grace()` 和 `backend.set_enabled(false)`。 | 极短窗口内若新客户端刚好调用 `ensure_video_sharing` 并登记观看者，会在看到 `enabled == true` 后立刻被 `set_enabled(false)` 误杀。 |
| **P1** | [portal.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/video/portal.rs#L152-L168), [portal.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/video/portal.rs#L549-L556) | `set_enabled(false)` 设置 `stop=true` 后直接 `task.abort()`，跳过 `run_pipeline` 尾部的 `capture_thread.join()` 与 `encoder_thread.join()`，且未唤醒 `keyframe_wake`。 | 关闭时 PipeWire 采集线程与 `palmpad-h264` 编码线程变为“野线程”异步退出；快速关开共享时旧新管线可能短时重叠竞争资源。 |
| **P1** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L658-L672), [portal.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/video/portal.rs#L446-L463) | `bump.tick()` 每 1000ms 若无新视频帧发送，就强制调用 `backend.request_keyframe()`，唤醒 `_wake_task` 把 `cached_raw` 重新喂给 `palmpad-h264` 编码 IDR。 | 即使电脑屏幕**完全静止**，每 1 秒仍要全帧软编一次 H.264 IDR 并发送，造成无谓 CPU 唤醒与耗电（仅需首帧与丢帧恢复时补发 IDR）。 |
| **P1** | [session.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/session.ts#L127-L135), [wsVideo.ts](file:///home/bbc/apps/palmpad/web/src/lib/wsVideo.ts#L784-L810) | `onVisibility()` 在页面进入后台时只释放了拖拽锁定，显式保留媒体流存活；MSE 模式下 `startPlaybackCheck` 还以 60fps `requestAnimationFrame` 持续轮询帧状态。 | 手机切到其他 App 或锁屏前切后台时，解码器与服务端编码端都继续跑满；回到桌面时也缺少显式恢复节奏。 |
| **P2** | [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L506-L511) | WS 视频通道收到客户端任意可解码 `MediaFrame` 都**无限流**直接调用 `backend.request_keyframe()`（对比 [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L457-L460) 的序列号断档保护已做了 500ms 限流）。 | 异常或频繁重同步的客户端可打满编码器 CPU。 |
| **P2** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1718-L1722), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1759) | `rtc_config_json()` 中 `"viewers": rtc.len() + ws_video_count` 把**纯音频 / 纯麦克风** RTC 会话也算作观看者；`latest_video` 使用 `HashMap::iter().last()`，结果非确定。 | 桌面 UI 观看人数失真，多会话并存时上报的 `viewer`、`frames_sent` 等指标随机跳变。 |
| **P2** | [video_idle.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/video_idle.rs#L39) | 审计日志硬编码 `"grace_secs": 10`，未读取真实的 `video_grace_period`。 | 后续调整宽限期或做分级宽限期后，审计记录失真。 |

#### B. 虚拟麦克风生命周期与多端独占（需求 2）

| 级别 | 位置 | 现状问题 | 实际后果 |
| --- | --- | --- | --- |
| **P0** | [runtime.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/runtime.rs#L297-L308), [cli/main.rs](file:///home/bbc/apps/palmpad/crates/palmpad-cli/src/main.rs#L212-L225), [lib.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/lib.rs#L132-L142) | 桌面端与 CLI 启动时无条件调用 `platform_virtual_mic()` → `PipeWireVirtualMic::start()`，立刻拉起 `pw-loopback`。 | **0 台手机在线、0 台授权**时，系统就已常驻 `pw-loopback` 进程与 `PalmPad 手机麦克风` 节点。 |
| **P0** | [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L24-L29), [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L252-L270), [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L588-L622) | 每次 RTC 麦克风会话和 WS 麦克风流都独立调用 `mic.open(AudioFormat::VOICE)`，各自 `spawn` 一个 `pw-cat --target palmpad_mic_in -`。 | **多客户端同时开麦会直接混音**进同一个 `palmpad_mic`；同时开启多个 `pw-cat` 子进程，与“仅获取一个客户端音频”的要求直接冲突。 |
| **P0** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L116-L124)（对照缺失） | 键鼠控制有完整的 `ControlOwner` 租约（`Free / Device / Desktop`），但麦克风**完全没有 `MicOwner` 独占仲裁状态**。 | 无法表达“谁正在说话、谁在待机、谁有权抢占、断连后如何切换”。 |
| **P0** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1343-L1345) | `mic_available()` 直接返回 `cfg!(feature = "audio") && virtual_mic.is_some_and(\|mic\| mic.available())`，把**能力可用性**与**节点运行态**混为一谈。 | 若按需延迟启动 `pw-loopback`，启动前 `mic.available()` 会返回 `false`，导致下发 `rtc.mic = false`，手机端麦克风按钮直接被隐藏或报错！ |
| **P1** | 协议缺失 + [ws.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs) | 服务端只校验 PC 端 `device.has_scope("mic")`，**不知道手机浏览器是否已获得 `getUserMedia` 权限**。 | 用户只在 PC 端勾了权限但手机端拒权/尚未授权时，无法按“客户端已获得麦克风使用授权”精确门控节点启动。 |
| **P1** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L253), [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L598) | **提前打开 feed**：RTC 在 SDP Answer 阶段（ICE 连接前）就拉起 `pw-cat` 和 `OpusDecoder`；WS 在收到首包 PCM 前就拉起 `pw-cat`。 | 握手失败或仅待机时也白白占用子进程和 PipeWire 图链接。 |
| **P1** | [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L55), [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L444-L501) | 队列上限 `MAX_QUEUED_FRAMES = 12`（240ms），超限丢最旧帧；`feed_writer` 在无数据时阻塞等待而不输出静音；切换或停麦直接 `kill` 并重建 `pw-cat`。 | 导致下游应用（OBS/Zoom/Discord/语音输入）遭遇**断流、重链接、`underrun`、首尾爆音/咔嗒声**，缺乏物理麦克风的连续性。 |
| **P2** | [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L25-L27), [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L44-L48) | 默认固定节点名 `palmpad_mic` / `palmpad_mic_in`，无单实例锁或冲突检测。 | 桌面端与 CLI（带 `--features audio`）同时运行时会在 PipeWire 中生成同名重复麦克风节点。 |
| **P2** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1713), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1771-L1774) | `rtc_config_json()` 只有布尔值 `mic_active`，且 `mic_packets_received` / `mic_bytes_received` 错误地读取了 `latest_video` 的指标再加任意最后一个 `ws_mic`。 | 多端并发或纯麦场景下统计数据严重不准确，也无法告诉前端当前哪个设备占用着麦克风。 |
| **P2** | [ws.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L1707-L1720) | `ControlGuard::drop` 注销会话后释放了控制权并调用 `broadcast_control_config()`，但没有同步触发媒体/麦克风 demand 重算与 `broadcast_rtc_config()`。 | 当最后一个有授权的客户端控制通道断开时，麦克风生命周期状态感知存在滞后。 |

---

## 三、方案一：无存活客户端时自动停止视频采集 / 编码 / 解码

### 3.1 目标状态机

```mermaid
stateDiagram-v2
    [*] --> Stopped: 启动默认关闭 (零采集/零编码)
    Stopped --> Starting: 客户端发起 video offer / ticket\n或桌面端临时预授权
    Starting --> Active: 存在已登记且存活的观看者\n(video_active == true)
    Active --> GraceShort: 最后观看者离开 且 sessions.is_empty()\n(建议 2s 宽限)
    Active --> GraceNormal: 最后观看者离开 但仍有存活控制端\n(建议 10s 宽限，兼容切页/重连)
    GraceShort --> Active: 新观看者原子登记 (取消倒计时)
    GraceNormal --> Active: 新观看者原子登记 (取消倒计时)
    GraceShort --> Stopping: 超时且锁内复核 !video_active()
    GraceNormal --> Stopping: 超时且锁内复核 !video_active()
    Stopping --> Stopped: 置 stop=true + notify + await join 线程\n释放 frames_tx / cached_raw
    Starting --> GraceNormal: 预授权后无观看者
    Starting --> Stopped: 授权失败/取消
```

### 3.2 逐项改造方案（改哪里 / 怎么改 / 为什么改 / 预期效果）

| 序号 | 改造位置 | 怎么改 | 为什么改 | 预期效果 |
| --- | --- | --- | --- | --- |
| **1.1** | [video_idle.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/video_idle.rs#L22-L41), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1644-L1697) | **消除 TOCTOU 竞态**：新增 `video_lifecycle_lock: Mutex<()>`（或合并 `video_grace` 与启停决策到同一把互斥锁）。提供 `AppState::try_idle_stop_video()`：在锁内复核 `deadline` 已过期、`enabled == true` 且 `!video_active()`，原子清空 `grace` 后才标记停止并释放锁（随后异步等待后端停机）；`ensure_video_sharing` 和 `begin_rtc`/`begin_ws_media` 获取同一把状态锁并取消 `grace`。同时把审计里的 `"grace_secs": 10` 改为实际 `period.as_secs_f64()`。 | 修复现行检查 `video_active()` 与 `backend.set_enabled(false)` 之间的无锁空窗。 | 彻底杜绝“刚接入的新观看者被空转守护协程瞬间误杀”，审计日志与真实策略一致。 |
| **1.2** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L38), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1644-L1658) | **分级宽限期**：区分两种无人观看态：<br>• `sessions.is_empty()`（完全无客户端存活）：使用短宽限 `VIDEO_NO_CLIENT_GRACE = 2s`（保留 2s 防 Wi-Fi 瞬断重连抖动）；<br>• 仍有其他存活客户端（切标签/临时关预览）：保留 `VIDEO_IDLE_GRACE = 10s`。 | 无任何手机连接时无需白等 10s 空转编码。 | 关掉/断开最后一台手机后约 2s 内熄灭屏幕共享指示灯并释放编码资源；多端或单端短时切换画面仍能零闪烁秒开。 |
| **1.3** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L1051-L1066), [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L609-L613) | **补齐 ICE `New \| Checking` 超时**：在 `begin_rtc` 启动会话时就记录 `connect_deadline = Instant::now() + Duration::from_secs(12)`；进入 `Connected \| Completed` 后清零；若超期仍未连接，按 `"ice_timeout"` 结束会话并释放 `has_video`。 | 堵住半开控制连接 + ICE 建链卡死导致 `video_active()` 永不为 `false` 的 P0 漏洞。 | 任何未能真正建立媒体通畅的僵尸 RTC 会话最多 12s 自动回收。 |
| **1.4** | [ws.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L331-L351), [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L432-L539) | **服务端心跳保活**：在 `/ws/control` 与 `/ws/media` 增加应用层或协议层 `Message::Ping` 探活（建议每 `10s` 发送一次 Ping，连续 `25s` 无任意入站帧/Pong 则判定对端失活并断开清理）；`/ws/media` 视频流同时校验控制通道 `session_current` 与自身 `last_pong`。 | 解决 Wi-Fi 半开断连 + 静态屏幕（damage-driven Mutter 不产新帧，导致 `send` 不会报错）引起的永久假存活。 | 手机直接断网/杀进程/切飞行模式时，即便屏幕完全静止，25s 内服务端必然断开会话并触发 `video_idle` 停采。 |
| **1.5** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L658-L672) | **取消静态屏幕 1s 强制 IDR 心跳**：仅在 `!video_gate.sent_first_frame()`、`video_gate.needs_keyframe()`、收到客户端 PLI/FIR 或刚完成 `ice_just_connected` 时调用 `backend.request_keyframe()`；若画面无变化，可把保活兜底间隔拉长至 `5s–10s` 或彻底关闭（因为新订阅者加入时本身会立即触发首帧 IDR）。 | 消除静态办公/阅读场景下每秒白编一帧全分辨率 H.264 IDR 的无意义 CPU 与电量浪费。 | 静止屏幕时 `palmpad-h264` 几乎零唤醒、零码率消耗。 |
| **1.6** | [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L506-L511) | **WS 视频客户端关键帧请求限流**：复用 `last_keyframe_request`（500ms 最小间隔，或升级为 1s 令牌桶），防止任意 `MediaFrame` 无限制触发 `backend.request_keyframe()`。 | 与同文件 457-460 行断档保护保持一致，避免异常客户端拖垮编码器。 | 杜绝关键帧请求风暴。 |
| **1.7** | [portal.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/video/portal.rs#L152-L168), [portal.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/video/portal.rs#L549-L577), [windows/video.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/windows/video.rs#L320), [macos/video.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/macos/video.rs#L268) | **优雅回收管线线程（避免 `abort` 跳过 join）**：<br>1. Linux `PortalVideoBackend::set_enabled(false)` 先置 `stop=true` 并调用 `keyframe_wake.notify_waiters()`，不要立即 `task.abort()`，改由 `run_pipeline` 退出循环后自然执行 `capture_thread.join()` + `encoder_thread.join()` + 清理 `frames_tx`/`cached_raw`（仅在后台带 2s 超时兜底 `abort`）；<br>2. 引入 `generation: u64` 防止旧线程退出时覆盖新启动管线的 `status` / `frames_tx`；<br>3. Windows/macOS 已围绕 `context.stop` 退出循环（分别在 `windows/video.rs:521-534` 与 `macos/video.rs:427-443` 清理），统一接入同样 `generation` 保护即可。 | 确保关闭后无残留采集/编码野线程，且快速“关→开”不出现双实例竞争 PipeWire/DXGI/ScreenCaptureKit。 | 停采后进程线程数、RSS（`cached_raw` 释放）与系统采集句柄干净回落到空闲基线。 |
| **1.8** | [session.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/session.ts#L127-L135), [wsVideo.ts](file:///home/bbc/apps/palmpad/web/src/lib/wsVideo.ts#L784-L810), [connect.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/connect.ts#L253-L275) | **手机端后台标签页自动暂停解码**：<br>1. 在 `onVisibility()` 进入 `hidden` 时，记录 `videoPausedByVisibility = app.videoOpen` 并启动本地短宽限计时器（默认 `3s–5s`，防止下拉控制中心或瞬切输入法误关）；超时仍隐藏则暂停/关闭视频解码并向服务端发送 `rtc_stop`（无麦需求时）或仅停止 video 轨道/关闭 `WsVideoController`，同时**立即** `stopPlaybackCheck()` 停掉 60fps `rAF`；<br>2. 回到 `visible` 时若 `videoPausedByVisibility` 为真，自动按原意重新协商视频并恢复解码；<br>3. 注意保留已有 `connect.ts:269` 的 `detachRtcMedia()` 行为——断连时已立即释放解码器，无需重复造轮子。 | 手机切后台/息屏场景下，之前 `onVisibility()` 明确让视频流继续存活，白耗 PC 编码与手机解码电量。 | 手机锁屏或切去其他 App 超过几秒后，双端均停止解码与编码；切回 PWA 自动无感恢复。 |
| **1.9** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1718-L1722), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1759) | **修正 `viewers` 与指标聚合**：<br>• `viewers` 只统计 `rtc.values().filter(\|e\| e.has_video).count() + ws_video_count`；<br>• `latest_video` 按确定顺序（如 `rtc_id` / `started_at`）选取；<br>• `mic_packets_received` / `mic_bytes_received` 只从当前 `MicOwner` 会话读取（见方案二）。 | 避免音频/麦克风会话虚增观看者人数，保证指标确定性。 | 桌面状态面板与调试信息准确反映真实视频观看者数量。 |

---

## 四、方案二：按需启用 + 多端存活单端独占的“物理麦克风级”架构

### 4.1 节点生命周期三种方案对比

| 维度 | 方案 A：进程启动常驻（现状） | 方案 B：严格按“有人开麦才启停节点” | **方案 C：两级按需 + 节点宽限期 + 单例平滑输出泵（推荐）** |
| --- | --- | --- | --- |
| 0 客户端在线时是否有 `pw-loopback` 节点 | 有（违反按需目标） | 无 | **无** |
| 已有存活且已授权客户端，但未点击说话 | 有节点 | 无节点 → 点说话时才拉起 `pw-loopback`（丢首字 150–400ms，OBS/Zoom 还没刷新出设备） | **已就绪节点**（静音待机），点说话 0ms 瞬启，下游软件提前可见并选中 |
| 短暂 Wi-Fi 抖动（3–10s 重连） | 不断设备 | 立刻销毁节点，OBS/Zoom **掉设备并回落到笔记本自带麦** | **防抖宽限期（推荐 20s，可配置）**内保持节点并输出舒适静音，重连无感 |
| 多台已授权手机同时存活 | 直接混音（Bug） | 需另写仲裁 | **`MicOwner` 独占租约**，同时仅采集 1 台手机，其余手机完全释放 `getUserMedia` |
| 切换拾音手机 / 停麦 | 杀进程重建 `pw-cat`，易爆音断流 | 重建节点更卡 | **单例常驻 `pw-cat` + 20ms 静音时钟 + 5–10ms 淡入淡出**，切换丝滑如物理切换开关 |

### 4.2 双层授权门控：“什么时候启动 `pw-loopback`？”

要求原文：“麦克风按需启用（**已经有存活的客户端时，并且客户端已经获得了麦克风使用授权的情况下**）”。

必须将两个概念彻底解耦：
1. **PC 侧能力判定 `mic_supported()`**（替代现有的 [state.rs:1343](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1343-L1345) `mic_available()`）：
   - 编译启用 `--features audio`
   - 环境变量 `PALMPAD_MIC` 不为 `off`/`0`
   - 平台为 Linux 且 `PATH` 中存在 `pw-loopback` 与 `pw-cat`（仅做**零副作用探测**，不 spawn 任何子进程）
   - 下发 `rtc.mic = mic_supported()`，确保手机端 UI 仍能正常显示麦克风开关与引导授权！
2. **节点按需运行条件 `should_run_virtual_mic_node()`**：
   满足**至少 1 个存活控制会话**同时具备以下双层授权：
   - **PC 端授权**：`device.has_scope("mic")` 为 `true`；
   - **客户端授权**：`session.client_mic_permission == ClientMicPermission::Granted`（由客户端上报）。

> [!IMPORTANT]
> **关于 iOS Safari / 跨浏览器权限探测限制的兼容处理**：
> - Chrome / Edge / Android PWA / 桌面浏览器可通过 `navigator.permissions.query({ name: "microphone" })` 读取 `"granted" | "prompt" | "denied"` 并监听 `status.onchange`。
> - 部分旧版 iOS Safari 或受限 WebView 调用 `permissions.query` 可能抛出 `TypeError` 或不支持 `"microphone"`。此时前端上报 `"unknown"`。
> - **推荐兜底规则**：若收到 `"unknown"`，默认**不**主动拉起节点（保持零常驻）；只有当用户在该端成功完成一次 `getUserMedia`（证明系统级已授权）后，前端立即上报 `"granted"` 并持久化标记（`localStorage`，下次启动前再做安全复核，若实际调用报 `NotAllowedError` 立刻回写 `"denied"`），服务端随即启动节点。这样既严格满足“获得客户端授权才启用”，又不会在 iOS 上误判失效。

### 4.3 两级架构全景图

```mermaid
flowchart TB
    subgraph Level0["Level 0: 能力探测 (进程启动)"]
        Probe["检查 feature=audio + PALMPAD_MIC!=off\n+ which(pw-loopback, pw-cat)\n零子进程 / 零 PipeWire 节点"]
    end

    subgraph Level1["Level 1: 虚拟麦克风节点按需生命周期 (pw-loopback)"]
        Demand["合格会话集合 Q =\n{ s ∈ live_sessions | s.has_scope('mic') && s.client_mic_perm == 'granted' }"]
        Off["Node: Stopped"]
        Ready["Node: Running (含单例 pw-cat 20ms 静音输出泵)\n节点名: palmpad_mic / PalmPad 手机麦克风"]
        Grace["Node: TeardownGrace (默认 20s)\n继续输出静音，防 Wi-Fi 抖动掉麦"]
    end

    subgraph Level2["Level 2: MicOwner 独占租约 (多端存活，仅取 1 端音频)"]
        Free["MicOwner::Free\n输出泵持续写 20ms 零帧"]
        OwnedA["MicOwner::Device(A)\n仅 A 开启 getUserMedia + 解码送泵\nB/C 处于 Standby（关麦无红点）"]
        OwnedB["MicOwner::Device(B)\n淡出 A (5-10ms) → 淡入 B (5-10ms)\npw-cat 与 pw-loopback 全程不断链"]
    end

    Probe --> Off
    Off -->|"|Q| >= 1"| Ready
    Ready -->|"|Q| == 0"| Grace
    Grace -->|"|Q| >= 1"| Ready
    Grace -->|"20s 超时且 |Q| == 0"| Off

    Ready --- Free
    Free -->|"A 开麦 / 申请"| OwnedA
    OwnedA -->|"B 抢占 (Takeover 模式)"| OwnedB
    OwnedA -->|"A 主动关麦 / 断连 / 撤权"| Free
    OwnedB -->|"B 主动关麦 / 断连 / 撤权"| Free
```

### 4.4 `MicOwner` 独占仲裁策略

参考已有的 `ControlOwner`（[state.rs:116-124](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L116-L124)），在 `AppState` 新增 `mic_owner: Mutex<MicOwner>`：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicOwner {
    /// 无人拾音，单例 pw-cat 输出舒适静音。
    Free,
    /// 当前唯一允许向虚拟麦克风输送音频的设备与会话代际。
    Device {
        device_id: String,
        generation: u64,
        transport: MicTransport, // Rtc | Ws
        session_id: u64,
    },
}
```

**推荐仲裁规则（与键鼠 `ControlOwner` 体验保持一致）**：
1. **默认模式：显式接管（Takeover on Tap，推荐）**
   - A 正在开麦时，B 若点击自己手机上的麦克风按钮（显式操作），或 PC 控制台点击“切换至 B”：服务端先对 A 发起 5–10ms 淡出并向 A 推送 `config { key: "rtc", mic_owner_id: B, ... }` 与控制通知 `mic_preempted`（A 端**立刻停止 `getUserMedia` 轨道**、熄灭系统录音红点、UI 显示“已切换至 B，点按可接管”），再接纳 B 推流并做 5–10ms 淡入。
   - **禁止静默抢麦**：B 仅上线、重连或后台恢复时**绝不能**自动抢走 A 的麦克风，必须由用户主动点击。
2. **备选模式：先占先得（First-Claim / Lock）**
   - 若未来场景需要严格防误触（如多人共用），可在设置项中提供开关：B 点击时提示“当前由 A 正在使用，是否接管？”，二次确认后才抢占。
3. **所有者退出 / 断连 / 撤权时的处理**
   - **推荐**：直接回到 `MicOwner::Free`（输出静音），**绝不**在用户不知情的情况下自动打开另一台手机的麦克风（**隐私红线**：未经过用户本次意图确认，不应在后台静默开启另一台手机的录音红点！）。
   - 同时保留“另一台已授权手机仍存活”的状态：`pw-loopback` 节点保持 Running，待机手机随时一键即可开始拾音。
4. **同设备新代际替换与多传输切换**
   - 同一台设备从 WebRTC 降级到 `/ws/media` 麦克风时，凭 `(device_id, generation)` 允许无缝接替自己的 `MicOwner` 租约，不触发“被他人抢占”提示；
   - 同一台设备重新连接（`generation` 递增）时，自动销毁旧会话租约，避免旧 `Drop` 误清（对齐 [ws.rs:1707-1720](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L1707-L1720) 的代际守卫）。
5. **消除提前开流（Eager Feed）**
   - RTC 路径（[rtc.rs:252-270](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L252-L270)）：先完成 `MicOwner` 租约预占（若被拒绝则返回 `mic_busy` 或按抢占逻辑处理），**等 ICE 进入 `Connected` 且收到音频包**时才真正绑定写入句柄至单例输出泵；
   - WS 路径（[media.rs:588-622](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L588-L622)）：同样不再各自 `mic.open()` 创建新 `pw-cat`，而是获取一个轻量的 `MicWriterHandle`（带 `owner_epoch: u64` 令牌，过期句柄写入会被静音丢弃）。

### 4.5 单例常驻 `pw-cat` + “物理麦克风级”平滑输出泵设计

重构 [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs)：将“节点生命周期”与“写入句柄”合并为**一套节点 + 单例 pumper 线程**，对外暴露 `open_writer(epoch) -> Box<dyn AudioSink>`（不再每次 `spawn pw-cat`）：

- **固定 20ms 节拍时钟**：pumper 线程以 `960 samples @ 48kHz mono s16le`（1920 字节 / 20ms，与 [lib.rs:34-42](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/lib.rs#L34-L42) `AudioFormat::VOICE` 完全对齐）的稳定单调时钟 `Instant` 向**唯一一个** `pw-cat` stdin 持续写帧。
- **自适应小抖动缓冲（Soft Jitter Buffer）**：
  - 当前活跃 `owner` 的目标缓冲 depth 为 **2–3 帧（40–60ms）**，硬上限 **8 帧（160ms，比现状 240ms 更跟手）**，超出时只做轻柔追帧（丢最旧帧并做 2ms 衔接）。
  - 首次起播时先等 2 帧预缓冲（40ms），防首字断续。
- **舒适静音与丢包隐藏（Comfort Silence / PLC）**：
  - 当 `MicOwner::Free` 或当前 `owner` 队列短暂欠载（网络抖动丢包）时：
    - 若上一帧刚有语音，用 1 帧衰减到零（余弦/线性淡出），而不是直接硬截断为 0 产生咔嗒爆音；
    - 之后持续输出全零静音帧，保持 PipeWire 图、OBS、Zoom、Discord 处于恒定 `Running` 状态，不出现 `underrun` 或设备挂起。
- **切换防爆音斜坡（5–10ms Ramp / Crossfade）**：
  - **起播（Free → Device）**：首个 240–480 采样（5–10ms）乘以线性/Hann 淡入系数 `0.0 → 1.0`。
  - **停播（Device → Free）**：最后残留缓冲或当前帧尾部做 5–10ms 淡出 `1.0 → 0.0`。
  - **切麦（Device A → Device B）**：提升 `active_epoch` 后，A 句柄写入立即失效；pumper 在 5ms 内淡出 A 末帧、5ms 内淡入 B 首帧，全程 `pw-cat` 与 `pw-loopback` 不断链。
- **节点异常自愈与防重名**：
  - 保留已有的 `PR_SET_PDEATHSIG` 机制（[virtual_mic.rs:111-132](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L111-L132)），由常驻 owner 线程托管 `pw-loopback` 和单例 `pw-cat`。
  - 若 `pw-cat` 意外退出而节点仍应运行，执行退避重启（`250ms → 1s → 3s`，上限 3 次后将 `node_state` 置为 `Error` 并广播 `detail`）。
  - **多进程防重名**：启动 `pw-loopback` 前通过 `$XDG_RUNTIME_DIR/palmpad-mic.lock` 获取 `flock`（非阻塞）；若已被另一 PalmPad 进程持有，则追加实例后缀（如 `palmpad_mic_<pid>` 与描述 `"PalmPad 手机麦克风 (<端口>)"`），或显式报错提示避免冲突。

### 4.6 逐项改造表（改哪里 / 怎么改 / 为什么改 / 预期效果）

| 序号 | 改造位置 | 怎么改 | 为什么改 | 预期效果 |
| --- | --- | --- | --- | --- |
| **2.1** | [lib.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/lib.rs#L132-L142), [runtime.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/runtime.rs#L297-L308), [cli/main.rs](file:///home/bbc/apps/palmpad/crates/palmpad-cli/src/main.rs#L212-L225) | 将 `platform_virtual_mic()` 改为构造**惰性控制器** `LazyPipeWireVirtualMic::probe()`（只检查 `pw-loopback`/`pw-cat` 可用性，不拉起进程）；新增 `ensure_started()` / `stop()` / `is_running()` 与 `node_state()` 方法。 | 彻底杜绝 0 客户端时启动即常驻 `pw-loopback` 进程与虚拟设备。 | 空闲启动桌面端或 CLI 时，PipeWire 图干净无多余节点、零辅助子进程。 |
| **2.2** | [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L1-L58), [virtual_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L444-L501) | 重构为“节点 + 单例 20ms 输出泵 + `open_writer(epoch)` 句柄”；加入 40–60ms 抖动缓冲、舒适静音、5–10ms 淡入淡出、退避自愈及 `flock` 多进程防重名。 | 根除多客户端并发 `pw-cat` 混音、频繁启停爆音、`underrun` 以及双实例同名节点冲突。 | 下游软件看到的是一支恒定在线、无爆音、不混音、不断链的“物理麦克风”。 |
| **2.3** | [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1343-L1345), [state.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1700-L1776) | 拆分 `mic_supported()` vs `mic_node_running()`；新增 `MicOwner` 租约、`client_mic_permission` 状态、`mic_teardown_grace`（默认 20s）；`rtc_config_json()` 保留全部旧字段并向后兼容地新增 `mic_node_state` / `mic_owner_id` / `mic_owner_name` / `mic_standby_count` / `mic_mode`；`mic_packets_received` 仅聚合当前 `MicOwner` 指标。 | 避免延迟启动节点时把按钮隐藏，使多端状态可观测、可仲裁、指标准确。 | 手机端正确显示按钮并准确获知谁正在麦上；桌面端“设备/状态”页一眼看清麦克风归属。 |
| **2.4** | 新模块 `crates/palmpad-server/src/mic_lifecycle.rs`（参照 `video_idle.rs`） | 常驻轻量守护任务（250ms–500ms tick），订阅需求变更通知（会话上线/下线、客户端上报授权变化、`set_scopes`、撤权）：有人合格立即异步 `ensure_started()`；无人合格进入 20s `TeardownGrace`，到期复核后 `stop()`；同步调用 `broadcast_rtc_config()`。 | 把节点生命周期从零散调用点收拢成单一权威状态机（与 `video_idle.rs` 镜像对称）。 | 无遗漏路径，避免 `ControlGuard::drop` 或 `set_scopes` 漏停/漏启节点。 |
| **2.5** | [ws.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L1707-L1720) & 控制消息分发 | 新增控制消息 `mic_permission`（上报 `"granted" \| "prompt" \| "denied" \| "unknown"`）与可选 `mic_release`；在 `ControlGuard::drop`、`set_scopes`、撤销设备时统一触发 `state.notify_mic_demand()` + `state.broadcast_rtc_config()`。 | 建立完整的客户端授权感知闭环，确保最后合格客户端离开时立刻进入宽限计时。 | 授权变化秒级生效，撤权/断连即时释放租约。 |
| **2.6** | [rtc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L252-L270), [media.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L588-L622) | 接入 `MicOwner` 租约：抢占前向旧 owner 发 `mic_preempted` 并递增 `owner_epoch`；若用户未持租约直接推流，立即拒写并下发提示；仅在 ICE `Connected` 或收到 PCM 后绑定写入句柄。 | 保障任意时刻（无论走 WebRTC 还是 WS 兜底，或一端 RTC 一端 WS）都只有 1 个客户端往 `palmpad_mic` 送音。 | 彻底杜绝跨传输（RTC+WS）混音漏洞与提前开流浪费。 |
| **2.7** | [micSession.ts](file:///home/bbc/apps/palmpad/web/src/lib/micSession.ts#L6-L23), [rtcMedia.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/rtcMedia.ts#L88-L150), [wsMic.ts](file:///home/bbc/apps/palmpad/web/src/lib/wsMic.ts) | 启动/连接就绪及权限变化时探测并上报 `mic_permission`（含 iOS Safari `unknown` 降级策略）；新增 `PhoneMicState` 中的 `"standby"`（其他设备占用中）提示；收到 `mic_preempted` 时**立刻停止 `getUserMedia` 的 `MediaStreamTrack`**、关闭采集并熄灭系统录音指示灯，UI 文案清晰展示“已由「某某设备」接管，点按切换回本机”。 | 完成“多端存活但仅一端真实拾音”的端到端隐私闭环（未获麦权手机绝不保持红点）。 | 隐私透明、状态克制极简、多机切换零心智负担。 |

---

## 五、数据结构、接口契约与伪代码设计

### 5.1 Rust Trait 与核心状态（设计示意，不写入仓库）

```rust
// crates/palmpad-media/src/lib.rs（扩展建议）
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VirtualMicNodeState {
    Unsupported,
    Stopped,
    Starting,
    Running,
    Degraded, // pw-cat 正在退避重连
    Error,
}

pub trait VirtualMic: Send + Sync {
    fn name(&self) -> &'static str;
    /// 静态能力探测：编译特性 + 工具存在 + 未被 env 禁用（零副作用）。
    fn supported(&self) -> bool;
    /// 节点当前状态（向后兼容：available() 可保留为 supported() || is_running()，或显式迁移调用方）。
    fn node_state(&self) -> VirtualMicNodeState;
    fn is_running(&self) -> bool {
        matches!(self.node_state(), VirtualMicNodeState::Running)
    }
    /// 幂等启动 pw-loopback + 单例 20ms 输出泵；失败返回可展示错误。
    fn ensure_started(&self) -> Result<(), MediaError>;
    /// 幂等停止输出泵与 pw-loopback 并回收子进程。
    fn stop(&self);
    /// 切换当前唯一允许写入的 owner_epoch；旧 epoch 的写入句柄立即被静音丢弃。
    fn set_active_epoch(&self, epoch: Option<u64>);
    /// 打开轻量级逻辑写入句柄（不再 spawn pw-cat）。
    fn open_writer(&self, format: AudioFormat, epoch: u64) -> Result<Box<dyn AudioSink>, MediaError>;
}
```

```rust
// crates/palmpad-server/src/state.rs（新增状态）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientMicPermission {
    #[default]
    Unknown,
    Prompt,
    Granted,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MicArbitrationMode {
    #[default]
    Takeover, // 显式点击即可接管（默认）
    Locked,   // 先占先得，需二次确认 force_takeover=true
}
```

### 5.2 控制协议扩展（完全向后兼容）

1. **客户端 → 服务端（新增可选控制消息）**：
```json
{ "type": "mic_permission", "state": "granted" }
```
取值：`"granted" | "prompt" | "denied" | "unknown"`。旧客户端不发该消息时，服务端默认视为 `"unknown"`；当旧客户端直接发起 `mic` RTC offer 或 `mic_start` ticket 且已具备 PC `mic` scope 时，视为一次隐式 `Granted` 意图触发 `ensure_started()`，从而**兼容旧客户端**。

2. **服务端 → 客户端（`config { key: "rtc" }` 增量字段）**：
```json
{
  "available": true,
  "video": true,
  "audio": true,
  "mic": true,
  "mic_node_state": "running",
  "mic_active": true,
  "mic_owner_id": "dev-pixel-9",
  "mic_owner_name": "Pixel 9",
  "mic_standby_count": 1,
  "mic_mode": "takeover",
  "ws_media": true,
  "sharing": false,
  "capturing": false,
  "active": true,
  "video_active": false,
  "viewers": 0,
  "mic_packets_received": 1420,
  "mic_bytes_received": 85200
}
```
> 保留所有原有字段语义：`mic` 表示**能力支持**（`mic_supported()`），`mic_active` 表示当前存在活跃 `MicOwner`（兼容已有前端及集成测试）。

3. **服务端 → 被抢占客户端（推送提示）**：
```json
{ "type": "mic_preempted", "by_device_id": "dev-ipad", "by_device_name": "iPad Air" }
```
客户端收到后立即调用 `track.stop()` 释放麦克风硬件，不自动重试抢麦，仅在 UI 呈现克制的浅色状态提示（“已切换至 iPad Air”）。

### 5.3 核心伪代码：单例输出泵（20ms 时钟 + 平滑斜坡）

```text
state: {
  active_epoch: Option<u64>,
  jitter_buf: VecDeque<Vec<i16>>, // 上限 8 帧 (160ms)，目标预缓冲 2 帧 (40ms)
  was_speaking: bool,
  fade_in_remaining: usize,       // 0..=480 (10ms)
  last_sample: i16,
}

next_tick = Instant::now()
loop while !stop:
  frame_out = [0i16; 960] // 默认舒适静音
  if active_epoch matches current writer:
    if let Some(pcm) = jitter_buf.pop_front():
      copy pcm -> frame_out
      if !was_speaking:
        apply_fade_in(frame_out, 5ms..10ms)
      was_speaking = true
    else if was_speaking:
      // 短暂欠载：从 last_sample 平滑归零，消除咔嗒爆音
      apply_decay_to_zero(frame_out, last_sample, 5ms)
      was_speaking = false
  else if was_speaking:
    // 切换或停麦：平滑淡出
    apply_decay_to_zero(frame_out, last_sample, 5ms)
    was_speaking = false

  last_sample = frame_out[959]
  pw_cat_stdin.write_all(to_le_bytes(frame_out))
  next_tick += 20ms
  sleep_until(next_tick) // 若严重滞后则重置 next_tick = Instant::now()，避免突发追赶写入
```

---

## 六、边界情况与故障矩阵

| 场景 | 潜在风险 | 方案处置 |
| --- | --- | --- |
| **Wi-Fi 半开断连 + 静态屏幕** | 收不到 TCP FIN，也不发视频包，服务端以为观看者一直在线 | 服务端 `/ws/control` 与 `/ws/media` 每 10s Ping、25s 无响应强踢 → 自动进入 2s/10s 视频宽限与 20s 麦克风宽限 |
| **手机在 ICE 连接建立前失联** | `New \| Checking` 永久挂住 `has_video: true` | 12s `connect_deadline` 超时回收会话 |
| **快速“关预览 → 开预览”或抢麦切换** | 竞态导致旧线程误杀新管线，或旧 `pw-cat` 残响叠加 | `video_lifecycle_lock` + 管线 `generation` + `owner_epoch` 丢弃旧写入 |
| **两台手机同时开麦（一端 RTC 一端 WS）** | 跨传输通道混音 | 共享同一 `AppState::mic_owner` 仲裁，所有写入必须经过同一单例 pumper |
| **正在开麦的手机突然掉线/撤权** | 另一台手机若被静默开启麦克风会侵犯隐私 | 回到 `MicOwner::Free` 输出静音，不静默开启其他设备录音；保留节点 20s 防抖不掉设备 |
| **iOS Safari 不支持 `permissions.query('microphone')`** | 永远上报 `unknown`，节点无法提前就绪 | 用户首次成功授权后本地持久化 + 上报 `granted`；后续若 `getUserMedia` 拒权则立即回写 `denied` |
| **OBS / Zoom / Discord 正在占用 `palmpad_mic`** | 重建或瞬杀 `pw-loopback` 导致对方掉麦切到笔记本自带麦 | 存在任一合格客户端时绝不销毁节点；最后客户端离开后保留 20s 宽限防抖 |
| **桌面端与 CLI 同时运行（均含 `audio`）** | 两个 `pw-loopback` 生成同名 `palmpad_mic` | `$XDG_RUNTIME_DIR/palmpad-mic.lock` 检测并加后缀/提示 |
| **Windows / macOS 平台** | 无 PipeWire `pw-loopback` | `mic_supported()` 返回 `false`，行为清晰降级；视频自动停采对三端均生效 |
| **旧版手机 PWA 连新版服务端** | 不发 `mic_permission`、不认识 `mic_preempted` | 旧字段全部保留；旧客户端发起 `mic` offer/ticket 时触发隐式 `ensure_started()`，并由服务端直接拒收旧 owner 包 + 关闭其媒体轨达到等效释放 |
| **手机切后台 / 锁屏** | 后台继续视频解码与 PC 编码，白耗电量 | `visibilitychange` 隐藏超过 3–5s 自动停视频解码与 `rAF`；若该手机是当前 `MicOwner` 则保持麦克风不中断（支持锁屏继续当无线麦！） |

> [!TIP]
> 注意最后一条产品细节：**切后台暂停视频解码，但不要自动断开正在拾音的麦克风**。对于语音听写、会议、OBS 用户，把手机揣兜里锁屏继续当无线领夹麦是最高频的核心场景之一。

---

## 七、分阶段实施路线图、测试与验收标准

### 7.1 分阶段落地计划

| 阶段 | 范围 | 主要改动文件 | 可独立验证里程碑 |
| --- | --- | --- | --- |
| **Phase 0：修复 P0 泄漏与竞态** | 视频止漏闭环 + 指标修正 | `video_idle.rs`, `state.rs`, `rtc.rs`, `ws.rs`, `media.rs` | 半开断连、ICE 超时、静态屏场景均能稳定自动停采；无 TOCTOU 误杀；`viewers` 准确 |
| **Phase 1：视频深层降耗** | 静态屏 IDR + 线程回收 + 手机后台停解码 | `rtc.rs`, `portal.rs`, `session.ts`, `wsVideo.ts` | 静止屏 CPU 大幅下降；停采后线程与内存干净回落；手机切后台自动停解码 |
| **Phase 2：麦克风按需节点 + `MicOwner` 仲裁** | 惰性节点、双层授权、跨传输独占、测试迁移 | `palmpad-media/src/lib.rs`, `linux/virtual_mic.rs`, `mic_lifecycle.rs`(新), `state.rs`, `ws.rs`, `rtc.rs`, `media.rs`, `desktop/runtime.rs`, `cli/main.rs`, `web/src/lib/*` | 0 客户端零节点；多端存活仅 1 端拾音；旧端收到 `mic_preempted` 熄灭红点 |
| **Phase 3：物理麦克风级平滑与体验打磨** | 单例 20ms 输出泵、静音填充、淡入淡出、多进程锁、UI 徽标 | `linux/virtual_mic.rs`, 桌面与手机 UI 组件（可与 UI 重设计方案协同） | OBS/Zoom/Discord 连续 30 分钟切麦/抖动测试无掉设备、无明显咔嗒爆音 |

### 7.2 现有测试迁移与新增测试清单

需同步适配的既有测试（[m8_mic.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/tests/m8_mic.rs)）：
- `mic_offer_requires_scope_and_available_virtual_mic`（[L507-L546](file:///home/bbc/apps/palmpad/crates/palmpad-server/tests/m8_mic.rs#L507-L546)）：断言 `rtc.mic == false` 与 `mic_unavailable` 保持不变。
- `mic_only_session_does_not_need_audio_or_video_backends`（[L550-L611](file:///home/bbc/apps/palmpad/crates/palmpad-server/tests/m8_mic.rs#L550-L611)）：`FakeVirtualMic` 适配新 trait，断言“初始 `is_running() == false`，在授权会话上报 `granted` 或发起 offer 后变为 `true`，并打开 1 个逻辑 writer”。
- `unrelated_scope_edit`（[L781-L795](file:///home/bbc/apps/palmpad/crates/palmpad-server/tests/m8_mic.rs#L781-L795)）：确认修改非 `mic` scope 不会释放 `MicOwner` 或停止节点。
- `mic_less_offer_replaces`（[L973-L1015](file:///home/bbc/apps/palmpad/crates/palmpad-server/tests/m8_mic.rs#L973-L1015)）：确认无麦 offer 替换时释放 `MicOwner` 但**节点继续保留**（因客户端仍存活且具备授权）。

建议新增核心测试用例：
1. **视频生命周期**：
   - `video_idle::toctou_concurrent_viewer_is_not_killed`：并发触发超时停机与 `ensure_video_sharing`，新观看者必须存活。
   - `video_idle::uses_short_grace_when_no_clients_alive`：验证 0 客户端（2s）与有存活客户端（10s）分级宽限与真实审计 `grace_secs`。
   - `rtc::ice_new_checking_times_out_and_releases_video`：模拟卡在 `Checking`，验证超期自动退出并停采。
   - `ws::half_open_static_screen_idle_stops`：不回 Pong 且不发帧，验证 25s 内踢线并停采。
   - Vitest `session.visibility.test.ts`：隐藏超时停解码及 `stopPlaybackCheck`，恢复可见自动重连；正在拾音的麦克风不被暂停。
2. **虚拟麦克风生命周期与独占**：
   - `mic_lifecycle::zero_clients_starts_no_node` 与 `scope_without_client_grant_starts_no_node`。
   - `mic_lifecycle::starts_on_first_qualified_client_and_stops_after_grace`。
   - `mic_lifecycle::two_clients_rtc_plus_ws_never_mix_audio`：A(RTC) 与 B(WS) 先后开麦，断言写入底层 sink 的采样流严格只来自当前 `MicOwner`，A 被抢占收到 `mic_preempted` 且旧 epoch 写入被丢弃。
   - `mic_lifecycle::owner_disconnect_returns_to_silence_without_opening_standby`。
   - `virtual_mic::pumper_outputs_silence_and_applies_ramp`：单测验证切换与欠载时首尾样本斜坡平滑、无阶跃跳变、恒定 20ms 字节流。

### 7.3 量化验收指标

| 指标 | 目标值 |
| --- | --- |
| 空闲（0 客户端）PC 端 PipeWire 节点 | `palmpad_mic` **0 个**；`pw-loopback` / `pw-cat` 子进程 **0 个** |
| 空闲（0 客户端）视频采集与编码线程 | 关停后 **0 个**残留线程（`palmpad-h264` 彻底退出） |
| 最后观看者断开 → 停止编码耗时 | 0 客户端存活 ≤ **2.5s**；仍有控制端存活 ≤ **10.5s** |
| 半开 Wi-Fi + 静态屏幕 → 自动释放耗时 | ≤ **30s**（25s 心跳 + 2s 宽限） |
| 静态屏幕有观看者时 `palmpad-h264` 唤醒频率 | 从 ~1 次/秒降至 **接近 0 次/秒**（仅首帧/PLI/画面变化时编码） |
| 双机存活同时请求麦克风时音频混音 | **0%**（任意时刻仅 1 个 `epoch` 进入单例 `pw-cat`） |
| 切换手机麦克风时的下游设备状态 | OBS / Zoom / Discord **不断流、不掉设备**；瞬态无显著咔嗒爆音（5–10ms 淡入淡出） |
| 手机切后台 > 5s 视频解码状态 | `VideoDecoder` / `<video>` 停止解码，`rAF` 检查循环停止；正在拾音的麦克风持续工作 |

---

## 八、待拍板的产品决策项

1. **虚拟麦克风节点退出宽限期**：推荐 **20s**（平衡“Wi-Fi 瞬断 OBS 不掉麦”与“断开后尽快回收节点”），也可改为 15s / 30s 或设为可配置项。
2. **多端开麦默认仲裁策略**：推荐 **显式接管（Takeover on Tap）**——点按即可抢麦，并把另一台手机静默关闭；若偏多人防误触，可设为默认 **Locked（二次确认接管）**。
3. **手机切后台暂停视频解码的等待时长**：推荐 **3–5s**（避免下拉通知栏或切输入法闪烁重连），还是希望 `visibilitychange === "hidden"` 立刻停解码。
