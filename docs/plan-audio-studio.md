# PalmPad 音频工作台详细实施计划（P0–P7）

> **文档性质**：权威可执行总蓝本（经代码库实测审核修订），面向分阶段开发与验收。  
> **目标项目**：PalmPad（Apache-2.0），原生 Rust 控制台（GPUI + `gpui-kit`）+ 内置 `axum` 服务 + Svelte 5 PWA。  
> **参考边界**：仅参考 `temp/PureVox/` 的**公开功能清单与概念思路**，与其源码、资源、模型**零代码关联**，全部从零独立设计实现。

---

## 第 0 章 红线与许可合规

| # | 硬约束 | 落地方式 |
| --- | --- | --- |
| 1 | **与 PureVox 零代码关联** | 开发、评审、修 bug 期间**严禁打开或参照** `temp/PureVox/src/`、`temp/PureVox/ui/`、`temp/PureVox/android/`、`temp/PureVox/models/`。提交信息与 PR 描述写“参考功能：xxx”，不写“移植自 PureVox”。 |
| 2 | **禁用 PureVox 全部模型** | 其 AEC/TSE 模型保留所有权利且禁止用于其它产品；降噪模型虽为 BSD-3，但为保持零关联同样禁用。所有 AI 能力均使用独立开源方案。 |
| 3 | **OBS 滤镜不照抄 OBS 源码** | OBS 为 GPL-2.0。仅对齐用户熟悉的公开**参数名、取值范围与默认值**，算法依据公开教科书与标准公式（RBJ Audio EQ Cookbook、对数域包络检测）独立编写。 |
| 4 | **依赖许可兼容 Apache-2.0** | 仅允许 `MIT` / `Apache-2.0` / `BSD-2-Clause` / `BSD-3-Clause` / `ISC` / `Zlib` / `Unicode-3.0` / `MPL-2.0`；禁止 `GPL` / `LGPL` / `AGPL`。在仓库根目录落地 `deny.toml` 并在 CI 中注明许可门禁。 |
| 5 | **贴合 PalmPad 定位** | 手机作为电脑无线外设，“手机麦克风 → 虚拟麦克风”为主链；本机麦克风、系统回环、混音路由、音效板均为增强能力，**默认关闭**，开启前零副作用、零行为变化。 |
| 6 | **视觉与交互一致** | 桌面端新增侧栏页**「音频处理」**容纳全部参数；**首页（概览与配对）仅新增一张可视化卡片**（电平 + 处理前后 64 段频谱 + 一键开关）。复用 [components.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/components.rs) 原语（`card` / `card_title` / `pill` / `segmented` / `help_disclosure`）及 [theme.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/theme.rs) 语义色 token，遵循“静谧工具感”。 |

---

## 第 1 章 代码审核修正清单与架构裁决

以下 8 项修正均已在 PalmPad 当前源码中逐行查证，**取代**初稿 `audio-studio-plan.md` 中与代码库不符的表述，作为所有阶段开发的硬规范：

### 1.1 八项审核修正

| # | 原初稿问题 | 代码库实测证据 | 最终修正规范 |
| --- | --- | --- | --- |
| 1 | 计划将协议版本升至 **v7**（存在断连风险） | [ws.rs:98](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/ws.rs#L98) 与 [client.ts:381](file:///home/bbc/apps/palmpad/web/src/lib/client.ts#L381) 对 `PROTOCOL_VERSION`（当前 `6`）做**严格相等校验**（`!=` 直接拒连）；[palmpad-core/src/lib.rs:16](file:///home/bbc/apps/palmpad/crates/palmpad-core/src/lib.rs#L16) 约定仅破坏性变更才递增版本。 | **保持 `PROTOCOL_VERSION = 6`**。P1 通过既有 `ControlMessage::Config(Config { key: "audio_fx", value })` 下发降噪状态（客户端首次发送 `config{key:"telemetry"}` 时随 telemetry 回复一并下发，或客户端主动请求 `config{key:"audio_fx"}` 时回复；变更时由 `state.broadcast_audio_fx_config()` 广播），旧客户端自动忽略未知 `key`。P5 音效板新增增量变体 `SoundpadList` / `SoundpadTrigger`，通过 `Hello.capabilities` 协商 `"soundpad"`。 |
| 2 | 误写 WebSocket 麦克风兜底路径为 Opus | [rtc.rs:978-998](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/rtc.rs#L978-L998)（`handle_mic_packet`）经 `OpusDecoder::decode` 输出 `&[i16]`；[media.rs:744-775](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/media.rs#L744-L775)（`stream_mic`）接收裸 `KIND_MIC_PCM16`（48 kHz mono `s16le`），且每帧 `collect::<Vec<i16>>()` 产生堆分配。 | 两条路径在 `sink.write()` 之前统一汇聚到 `&mut [i16]`（48 kHz mono）。`media.rs::stream_mic` 改为预分配复用的 `pcm_buf: Vec<i16>`，统一调用 `AudioEngine::process_phone_mic_i16(&mut buf[..n])`。 |
| 3 | 遗漏虚拟麦克风 `active_epoch` / `MicOwner` 租约冲突 | [state.rs:1765-1900](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/state.rs#L1765-L1900)、[linux/virtual_mic.rs:314](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/linux/virtual_mic.rs#L314)、[windows/virtual_mic.rs:606](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/windows/virtual_mic.rs#L606) 强制校验 `active_epoch`：抢占麦时写入 `Some(epoch)`，释放时置 `None` 并丢弃不匹配 epoch 的写入。 | **分阶段解耦**：**P1/P2** 保持 `MicOwner` 与 `open_writer(AudioFormat::VOICE, owner_epoch)` 完全不变，引擎作为无锁处理器插在写入前，关闭态零拷贝直通保证 `m8_mic` / `m5_rtc` / `m9_ws_fallback` 零回归；**P3** 将“手机麦抢占租约（`MicOwner`）”与“虚拟麦硬件泵写入权（`VirtualMic` epoch）”拆层，由引擎虚拟麦输出总线持有唯一持久 `AudioSink` 与专用单调 epoch，并扩展 `should_run_virtual_mic_node()` 增加 `|| self.audio_engine().needs_virtual_mic()` + `notify_mic_demand()`。 |
| 4 | 提出在实时音频线程复用 `palmpad-media/src/resample.rs` | [resample.rs](file:///home/bbc/apps/palmpad/crates/palmpad-media/src/resample.rs) 仅支持 `i16 -> Vec<i16>`（每次调用分配堆内存），且 `step: f64` 不可变。 | 禁止在实时线程复用 `resample.rs`。在 `crates/palmpad-audio/src/clock.rs` 内自研零分配 `f32` 流式重采样器（4 点 Hermite 插值，支持 `set_ratio(f64)` 动态微调 ±0.5% 做时钟伺服）；P3 若需大倍率高保真转换（如 44.1→48 kHz）再引入 `rubato`（MIT，预分配缓冲）。 |
| 5 | 未处理 Linux 缺失 `libasound2-dev` 与未预装 `cargo-deny` | 本机及 `.github/workflows/ci.yml`、`package.yml` 均未安装 `libasound2-dev`（已有 `libpipewire-0.3-dev`）；`palmpad-desktop` 默认启用 `palmpad-server/audio`；本机未装 `cargo-deny`。 | **P0/P1/P2** 的 `palmpad-audio` 默认 feature 保持 **100% 纯 Rust、零系统 C 库依赖**（无需 `libasound2-dev`），直接通过 Linux 与 `x86_64-pc-windows-gnu` 检查。`cpal` 放入可选 feature `devices = ["dep:cpal"]`（P3 开启并同步在 `ci.yml` / `package.yml` Linux job 安装 `libasound2-dev`）。根目录立即落地 `deny.toml`，CI 中添加可选/独立 `cargo-deny` 说明。 |
| 6 | 新增 `soundpad` 权限 scope 的锁步断言 | [devices.rs:280](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/devices.rs#L280) 断言 `DEFAULT_SCOPES.len() == ALLOWED_SCOPES.len()`；[ui/views/devices.rs:23,961](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L23) 硬编码 `SCOPES` / `SCOPE_LABELS` / `SCOPE_GROUPS` 并有单元测试校验。 | **P5** 引入默认关闭的 `"soundpad"` 时，将权限拆为 `DEFAULT_SCOPES` 与 `OPT_IN_SCOPES = &["soundpad"]`，`ALLOWED_SCOPES` 包含两者，并同步更新 `devices.rs:280` 断言与桌面 `ui/views/devices.rs` 的列表、标签、分组及单测。 |
| 7 | 将 `DiagnosticReport` 与实时 `/debug/audio` 混为一谈 | [diagnostics.rs](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/diagnostics.rs) 中 `DiagnosticReport::collect` 由 CLI 离线调用，不持有 `AppState`；[palmpad-server/src/lib.rs:189](file:///home/bbc/apps/palmpad/crates/palmpad-server/src/lib.rs#L189) 已有 `loopback_only(address: SocketAddr)` 辅助函数。 | **P1** 直接在 `palmpad-server/src/lib.rs` 注册 `GET /debug/audio`（复用 `loopback_only`，非 loopback 返回 `403 Forbidden`），返回 `AppState::audio_debug_snapshot()`。`DiagnosticReport` 仅在 `SettingsSection` 中增加脱敏持久化摘要（如 `audio_enabled`、`audio_preset`，不泄露设备名/路径）；后续需要运行态附加时使用 `#[serde(skip_serializing_if = "Option::is_none")] pub audio_runtime: Option<...>`。 |
| 8 | GPUI 控制台四项隐蔽工程约束 | ① [ui/assets.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/assets.rs) 使用 `icon_assets!(UiIcons, [...])` 显式打包图标并有单测 `console_icons_are_served_by_the_app_asset_source`；② `Tab::ALL` 当前 6 项（`Ctrl/Cmd+1..6`）；③ [app.rs:801](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/app.rs#L801) 的 `refresh_live` 为 1500 ms 定时轮询（含窗口几何保存、托盘同步、设备清理）；④ [app.rs:406](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/app.rs#L406) 注明 `ShellView` 事件处理器内禁止再调 `view.update(cx, ...)`（重入 panic）。 | ① 新增 `IconName` 变体（已查证 `AudioLines`、`SlidersHorizontal`、`Mic`、`MicOff`、`Headphones`、`Speaker`、`Music`、`Pause`、`Play`、`Square`、`Volume2`、`VolumeX`、`Activity`、`Disc` 均存在）必须同步写入 `UiIcons` 与其单测；② `Tab::ALL` 扩至 7 项，`"体验与外设"` 组内把 `Tab::Audio` 放 `Tab::Settings` 前，并绑定 `Ctrl/Cmd+1..7`（`OpenTabAudio`）；③ 30 fps 频谱刷新必须新建独立 33 ms 轻量任务，**严禁**修改 1500 ms 的 `refresh_live` 周期，且仅在 `engine.enabled && window_visible && matches!(tab, Tab::Overview \| Tab::Audio)` 时拉取快照并 `cx.notify()`；④ 严格沿用 `shell.rs::store_pointer` 的“修改当前 `shell` 字段 + `shell.store_settings(...)` + `cx.notify()`”模式。 |

### 1.2 四项决策拍板

1. **路由界面**：P3 先实现**路由矩阵**（与现有卡片式控制台风格一致），底层 `AudioPlan` 保持完整 DAG 图数据模型；节点画布仅作为未来可选视图扩展，不改动引擎。
2. **模型分发**：默认降噪选用 `nnnoiseless`（纯 Rust 内置权重，零模型下载、完全离线）；P2/P7 可选重型模型（DeepFilterNet3、说话人嵌入 ONNX）采用**本地导入或用户显式点击下载至 `<data_dir>/models/`**，绝不静默联网。
3. **手机端参与度**：手机端保持轻量——P1 仅在顶栏麦克风菜单/状态处显示 `"降噪中"` 徽标（消费 `Config { key: "audio_fx" }`），P5 仅在快捷栏增加音效触发按钮（需 `soundpad` 权限）；全部参数调整均留在桌面端「音频处理」页。
4. **分阶段节奏**：本文件为 P0–P7 总蓝本，按里程碑依次派发与验收；**立即实施阶段一（P0 + P1）**，验收通过后再推进 P2–P7。

---

## 第 2 章 总体架构与 `crates/palmpad-audio` 设计

### 2.1 Workspace 依赖方向

```text
palmpad-desktop  ──►  palmpad-server  ──►  palmpad-audio  ──►  palmpad-media（仅 P3+ 复用设备/虚拟麦契约，P0/P1/P2 可不依赖）
```

- `palmpad-audio` 默认 feature **不依赖** `cpal`、`ort`、`audiopus`、`gpui`、`axum`、`tokio`，保持纯 Rust、零系统 C 库依赖、无 UI、无网络。
- 阶段一（P0 + P1）在根目录 `Cargo.toml` 新增成员 `"crates/palmpad-audio"` 及依赖声明：
  - `rtrb = "0.3"`（MIT/Apache-2.0，SPSC 无锁环）
  - `realfft = "3"`（MIT/Apache-2.0，频谱 FFT）
  - `nnnoiseless = "0.5"`（BSD-3-Clause，48 kHz / 480 样本原生 RNNoise）

### 2.2 内部音频契约

- **采样率**：`pub const SAMPLE_RATE: u32 = 48_000;`
- **处理步长**：`pub const HOP_SAMPLES: usize = 480;`（10 ms）
- **采样格式**：单声道 `f32`，标称范围 `[-1.0, 1.0]`
- **边界适配（`FrameAdapter`）**：
  - 现有 `AudioFormat::VOICE` 为 48 kHz mono `i16`、20 ms（960 样本/帧）。
  - 输入侧：`i16 -> f32`（`/ 32768.0`），攒满 480 样本即推送 1 hop，无堆分配。
  - 输出侧：`f32 -> i16`（`clamp(-1.0, 1.0) * 32767.0`，round 截断防溢出），支持就地等长写回（如 `process_phone_mic_i16(&mut [i16])` 内部按 480 样本整块或内部固定缓冲处理，保证 `m8_mic` 等 960 样本帧输入时延迟可控且首帧/尾帧行为确定）。
  - **特殊约定（P1 `process_phone_mic_i16`）**：当输入长度是 `HOP_SAMPLES` 的整数倍（如标准 20 ms = 960 样本 = 2 hops）时，直接分 2 个 hop 顺序处理并就地写回，**额外帧缓冲延迟 = 0**；遇到非 480 倍数分块时，使用预分配 480 样本内部 FIFO 衔接，同样零堆分配。

### 2.3 实时线程 5 条硬约束

1. **零堆分配**：热路径（`process_hop`、`FrameAdapter`、`process_phone_mic_i16`）严禁 `Vec` 扩容、`Box`、`String`、`format!`（以自定义计数全局分配器测试断言）。
2. **无阻塞锁**：音频热路径严禁 `Mutex::lock()` 阻塞；参数变更通过原子量 / 无锁槽位传递；快照由 `MeterTap` / `DebugMetrics` 原子或 `try_lock` 写入，UI 与 HTTP 端只读拉取。
3. **无日志与文件 I/O**：热路径内不调用 `tracing::*`、不读写磁盘。
4. **异常自动旁路，绝不静音**：每次 stage 执行由 `HopGuard` 包裹；若返回 `Err`、耗时超预算（单 hop 默认预算 `8_000 µs`），或输出出现任何 `!sample.is_finite()`（NaN / Inf），立即将原始输入拷贝回缓冲区、置该 stage 为 `bypassed = true` 并记录 `bypass_reason`，绝不静音、绝不阻塞上行。
5. **不修改系统音量或静音状态**。

### 2.4 模块布局（`crates/palmpad-audio`）

```text
crates/palmpad-audio/
├── Cargo.toml
└── src/
    ├── lib.rs          // AudioEngine 对外 API、常量重导出
    ├── frame.rs        // SAMPLE_RATE=48_000, HOP_SAMPLES=480, FrameAdapter
    ├── stage.rs        // Stage trait, StageKind, StageError, HopGuard
    ├── params.rs       // AudioSettings, AudioPreset, 各 stage 参数结构体 + sanitize() + 原子热参数槽
    ├── plan.rs         // AudioPlan (nodes, edges, buses, chains) 可序列化数据模型
    ├── graph.rs        // DAG 校验、环检测、拓扑排序、弱连通分量分组
    ├── ring.rs         // 基于 rtrb 的固定容量 SPSC 封装（音频线程 ⇄ 分析/设备线程）
    ├── clock.rs        // 零分配 4 点 Hermite f32 流式重采样器（支持动态 set_ratio）
    ├── meter.rs        // RMS/Peak/VU 与 64 段对数频谱（realfft 4800 点 Hann 窗，20Hz-20kHz）
    ├── debug.rs        // AudioDebugSnapshot / StageDebugInfo / StreamStats
    ├── stages/         // [P1+] hpf.rs, denoise.rs, agc.rs, limiter.rs; [P2+] gate/comp/expander/upward/eq3/polarity/eq31
    ├── device/         // [P3, feature="devices"] cpal 输入/输出、设备池、拔插恢复
    ├── media/          // [P5, feature="media"] symphonia 解码、soundpad、player、hound recorder
    └── calib.rs        // [P4, feature="aec"] 扫频/MLS 互相关延迟与电平比校准
```

### 2.5 核心类型契约

- **`AudioPreset`**：`Meeting`（会议：HPF 80 Hz + Denoise 0.85 + AGC -18 dBFS + Limiter -1 dBFS）、`Stream`（直播：HPF 60 Hz + Denoise 0.65 + AGC -16 dBFS + Limiter -0.5 dBFS）、`Quiet`（安静环境：HPF 60 Hz + Denoise 0.35 + AGC 关 + Limiter -1 dBFS）、`Custom`（自定义）。
- **`AudioSettings`**（序列化进 `settings.json` 的 `#[serde(default)] pub audio: AudioSettings`）：
  - `enabled: bool`（默认 `false`）
  - `preset: AudioPreset`（默认 `Meeting`）
  - `chain: Vec<StageKind>`（默认 `[Hpf, Denoise, Agc, Limiter]`）
  - `hpf: HpfParams`（`enabled: true`, `cutoff_hz: 80.0`，范围 `20.0..=300.0`）
  - `denoise: DenoiseParams`（`enabled: true`, `strength: 0.85`, `floor_preserve: 0.05`，范围均为 `0.0..=1.0`）
  - `agc: AgcParams`（`enabled: true`, `target_dbfs: -18.0` `[-36..-6]`, `max_gain_db: 18.0` `[0..30]`, `attack_ms: 20.0` `[1..200]`, `release_ms: 300.0` `[20..2000]`, `silence_gate_dbfs: -50.0` `[-80..-20]`）
  - `limiter: LimiterParams`（`enabled: true`, `ceiling_dbfs: -1.0` `[-12..0]`, `release_ms: 50.0` `[5..500]`）
  - `plan: AudioPlan`（默认预置“手机麦克风 → 虚拟麦克风总线”的基础图，P3 起激活多总线编辑）
  - `[serde(flatten)] extra`（保证后续阶段新增字段向前/向后无损读写）
- **`Stage` trait**：
  ```rust
  pub trait Stage: Send {
      fn kind(&self) -> StageKind;
      fn name(&self) -> &'static str;
      fn latency_samples(&self) -> usize;
      fn reset(&mut self);
      fn process(
          &mut self,
          buf: &mut [f32; HOP_SAMPLES],
          aux: Option<&[f32; HOP_SAMPLES]>,
      ) -> Result<(), StageError>;
  }
  ```
- **`AudioMeterSnapshot`**：
  ```rust
  #[derive(Debug, Clone, Default, Serialize, Deserialize)]
  pub struct AudioMeterSnapshot {
      pub enabled: bool,
      pub denoise_active: bool,
      pub latency_ms: f32,
      pub input_rms: f32,       // 0.0..=1.0
      pub input_peak: f32,      // 0.0..=1.0
      pub output_rms: f32,      // 0.0..=1.0
      pub output_peak: f32,     // 0.0..=1.0
      pub cpu_load_pct: f32,    // 单 hop 平均耗时 / 10000us * 100
      pub spectrum_pre: [f32; 64],  // 归一化 dBFS -> 0.0..=1.0 (-90..0 dBFS)
      pub spectrum_post: [f32; 64], // 归一化 dBFS -> 0.0..=1.0
  }
  ```
  频谱计算：`realfft` 执行 4800 点（100 ms）Hann 窗 FFT，映射 20 Hz–20 kHz 对数 64 频段，**在分析线程/非信号路径中读取 SPSC 环计算**（严禁在 `process_hop` 实时线程执行 4800 点 FFT）。
- **`AudioDebugSnapshot`**：
  - `enabled: bool`, `sample_rate: u32`, `hop_samples: usize`, `latency_samples: usize`, `latency_ms: f32`
  - `frames_in: u64`, `frames_out: u64`, `underruns: u64`, `overruns: u64`, `dropped_frames: u64`, `non_finite_resets: u64`
  - `last_hop_us: u64`, `avg_hop_us: f32`, `max_hop_us: u64`
  - `stages: Vec<StageDebugInfo>`（`kind`, `name`, `enabled`, `bypassed`, `bypass_reason`, `latency_samples`, `avg_us`, `max_us`）

---

## 第 3 章 全量分阶段实施方案（P0–P7）

```mermaid
flowchart LR
  P0["P0 引擎骨架与许可门禁"] --> P1["P1 手机麦降噪 MVP + UI + 调试"]
  P1 --> P2["P2 OBS 风格滤镜 + 31 段 EQ + 排序"]
  P1 --> P3["P3 设备层 + 时钟伺服 + 混音矩阵"]
  P3 --> P4["P4 AEC 回声消除 + 延迟校准"]
  P3 --> P5["P5 音效板 + 播放器 + WAV 录音"]
  P2 & P3 --> P6["P6 三平台热键 + 提示音 + 诊断完善"]
  P4 --> P7["P7 目标说话人 TSE"]
```

### P0 — 引擎骨架、许可门禁与配置持久化

**范围**
- 根目录新建 [deny.toml](file:///home/bbc/apps/palmpad/deny.toml)：允许 `MIT`、`Apache-2.0`、`BSD-2-Clause`、`BSD-3-Clause`、`ISC`、`Zlib`、`Unicode-3.0`、`MPL-2.0`，拒绝 copyleft（`GPL-*`/`LGPL-*`/`AGPL-*`）。
- 根目录 `Cargo.toml` 添加 workspace member `crates/palmpad-audio` 与 `rtrb` / `realfft` / `nnnoiseless`。
- 新建 `crates/palmpad-audio/src/{lib,frame,stage,params,plan,graph,ring,clock,meter,debug}.rs`。
- `palmpad-server/src/settings.rs` 新增 `#[serde(default)] pub audio: palmpad_audio::AudioSettings`，并在 `Settings::sanitized()` 中调用 `self.audio = self.audio.sanitized();`。
- `palmpad-server/src/migrate.rs` 增加旧版 `settings.json`（不含 `audio` 字段）反序列化无损保留默认值的单元测试。

**关键验收**
- 计数分配器测试断言 `FrameAdapter` 与 `process_hop` 零堆分配。
- `i16` 20 ms ⇄ `f32` 10 ms 往返误差 ≤ 1 LSB。
- `AudioPlan` DAG 环检测、重复边去重、拓扑排序与弱连通分量分组单测通过。
- `clock.rs` Hermite 重采样器动态 `set_ratio`（±0.5%）连续性单测通过且零堆分配。

---

### P1 — 手机麦克风降噪 MVP、首页可视化、音频页骨架与 `/debug/audio`

**DSP 处理链（`crates/palmpad-audio/src/stages/`）**
1. `hpf.rs`：2 阶 Butterworth 高通（RBJ cookbook，20–300 Hz，默认 80 Hz），系数更新时做平滑过渡避免爆音。
2. `denoise.rs`：`nnnoiseless::DenoiseState`（48 kHz / 480 样本原生帧）。
   - **高危坑点提醒**：`nnnoiseless` 的输入/输出刻度为 **`[-32768.0, 32767.0]`**（i16 量纲），而引擎内部为 `[-1.0, 1.0]`。调用 `process_frame` 前**必须**逐样本 `* 32768.0`，调用后**必须** `/ 32768.0`，否则模型将把正常语音判定为静音底噪并完全吞音！
   - `strength`（0.0–1.0）控制降噪输出与原始输入的干湿混合；`floor_preserve`（0.0–1.0）控制最小语音/环境底噪保留比例，防止真空断续感。
   - **零分配注意**：`DenoiseState::new()` 仅在创建阶段调用；`process_frame` 使用预分配的 `[f32; 480]` 工作缓冲。
3. `agc.rs`：简易语音 AGC——短时 RMS 追踪，目标电平默认 `-18 dBFS`，最大增益 `18 dB`，起音 `20 ms` / 释放 `300 ms`，低于静音门限 `-50 dBFS` 时冻结增益防止抬高背景噪声。
4. `limiter.rs`：峰值限制器——天花板默认 `-1.0 dBFS`，快起音 `0.5 ms`、可调释放 `50 ms`，末端硬限幅 `[-1.0, 1.0]` 并剔除异常非有限值。

**`palmpad-server` 接入**
- `Cargo.toml` 添加依赖 `palmpad-audio = { path = "../palmpad-audio" }`（默认 feature 无系统依赖）。
- `state.rs`：`AppState` 持有 `audio_engine: Arc<palmpad_audio::AudioEngine>`，于 `with_identity`（第 463 行）初始化，`configure_settings`（第 1201 行）同步 `audio_engine.apply_settings(&settings.audio)` 并调用 `broadcast_audio_fx_config()`；提供 `audio_engine()`, `audio_fx_config_json()`, `broadcast_audio_fx_config()`, `audio_debug_snapshot()`。
  - `audio_fx` JSON 载荷：`{ "enabled": bool, "denoise": bool, "latency_ms": f32 }`。
- `rtc.rs`（`handle_mic_packet` 第 978–998 行）：`OpusDecoder::decode` 之后、`sink.write()` 之前调用 `feed.state.audio_engine().process_phone_mic_i16(&mut feed.pcm[..decoded])`。引擎关闭时走原子 `bool` 判断直接返回，零拷贝、零 DSP。
- `media.rs`（`stream_mic` 第 744–775 行）：将循环外预分配 `let mut pcm_buf = vec![0i16; 960];`，替换每帧 `collect::<Vec<i16>>()`，写入 `sink` 前调用 `state.audio_engine().process_phone_mic_i16(&mut pcm_buf[..n])`。
- `ws.rs`（第 298–360 行初始化推送区）：推送 `ControlMessage::Config(Config { key: "audio_fx", value: state.audio_fx_config_json() })`。
- `lib.rs`：注册 `GET /debug/audio`，复用 `loopback_only(address)`（第 189 行），非 loopback 返回 `403 Forbidden`，返回 `Json(state.audio_debug_snapshot())`。
- `diagnostics.rs`：`SettingsSection` 增加脱敏字段 `audio_enabled: bool` 与 `audio_preset: String`（同步更新相关测试）。

**`palmpad-desktop` 接入**
- `ui/assets.rs`：在 `UiIcons` 白名单和 `console_icons_are_served_by_the_app_asset_source` 测试中注册 `IconName::AudioLines`、`IconName::Mic`。
- `ui/views/shell.rs`：`Tab` 新增 `Tab::Audio`（置于 `Tab::Settings` 前，标题 `"音频处理"`，副标题 `"AI 降噪、滤镜链、路由与混音"`，图标 `IconName::AudioLines`），侧栏 `"体验与外设"` 组改为 `&[Tab::Audio, Tab::Settings, Tab::Apps, Tab::Shortcuts]`。`ShellView` 持有 `audio_meter: palmpad_audio::AudioMeterSnapshot` 与音频滑块状态；新增 `store_audio_settings()`（严禁重入 `view.update`）。
- `app.rs`：新增 `OpenTabAudio`，绑定 `Ctrl/Cmd+1..7`（Overview=1, Devices=2, Audio=3, Settings=4, Apps=5, Shortcuts=6, Audit=7）。**保留** 1500 ms 的 `refresh_live` 不动，另起一个独立 33 ms 轻量级定时器：仅当 `window_visible && engine_enabled && matches!(shell.tab, Tab::Overview | Tab::Audio)` 时拉取 `audio_engine.meter_snapshot()` 并 `cx.notify()`。
- 新建 `ui/views/audio.rs`：单列滚动卡片布局（与 `settings.rs` 同风格）——
  1. **总开关卡**：启用/停用 `Switch`、延迟 `xx ms`、CPU `%`、预设 `segmented`（会议/直播/安静/自定义）。
  2. **手机麦克风处理链卡**：高通、AI 降噪（`nnnoiseless`）、简易 AGC、限制器 4 个子卡片/折叠行，含开关与参数滑块（实时写 `settings.json` 并热同步）。
  3. **高级（`help_disclosure` 折叠）**：`/debug/audio` 调试地址 + “复制调试快照”按钮；不可用/旁路原因以 `p.warn` 显示。
- `ui/views/overview.rs`：在 `screen_share_card` 下方新增 `audio_card`：
  - 关闭态：单行紧凑卡片（`音频处理未开启` + `开启`按钮）。
  - 开启态：顶部 `pill` 快捷开关（`降噪` 一键切换、`延迟 xx ms`）与右上角 `详细设置 →`（跳 `Tab::Audio`）；左侧输入/输出 VU 电平条；右侧 64 段频谱柱状图（处理前 `p.muted.opacity(0.35)` 半透明叠底、处理后 `p.accent` 实色前景）。

**`web/` 接入（保持 `PROTOCOL_VERSION = 6`）**
- `web/src/lib/app/state.svelte.ts`：新增 `audioFx = $state({ enabled: false, denoise: false, latencyMs: 0 })`。
- `web/src/lib/app/connect.ts`：在 `onConfig` 中处理 `key === "audio_fx"`（安全类型校验/sanitize）。
- `web/src/components/AppTopbar.svelte`：当 `micActive && app.audioFx.enabled && app.audioFx.denoise` 时展示轻量 `"降噪中"` 徽标。
- `web/tests/audio-fx.test.ts`：覆盖 `audio_fx` 状态解析与边界异常值兜底单测。

**关键验收**
- 链路全关时 `m8_mic.rs`、`m5_rtc.rs`、`m9_ws_fallback.rs` 全部通过且无行为回归。
- 合成“多频语音谐波 + 白噪声”经 `nnnoiseless` 降噪后 SNR 提升可测并打印具体 dB。
- NaN 注入与故障 `Stage` 自动旁路且不静音。
- 单 hop 耗时（Debug 记录、Release 实测 < 1 ms）。
- `GET /debug/audio` loopback 返回 200 JSON，非 loopback 返回 403。
- `cargo check -p palmpad-audio --target x86_64-pc-windows-gnu` 通过。

---

### P2 — OBS 风格滤镜套件、31 段 EQ、完整 AGC、拖动排序与可选高质量降噪

- **新增 stages（全自研，参数名/范围/默认值对齐 OBS）**：
  - `gate.rs`（噪声门：关/开阈值、起音/保持/释放时间）
  - `comp.rs`（压缩器：比例、阈值、起音、释放、输出增益）
  - `expander.rs`（扩展器）与 `upward.rs`（向上压缩器）
  - `eq3.rs`（低/中/高三段搁架/峰值 EQ）
  - `polarity.rs`（极性反转）
  - `eq31.rs`（ISO 1/3 倍频程 20 Hz–20 kHz 共 31 段 RBJ peaking biquad，±24 dB，低切/高切，系数非实时计算、平滑切换）
- **可选高质量降噪（`feature = "dfn"`）**：DeepFilterNet3（MIT/Apache-2.0），模型放 `<data_dir>/models/`，本地导入或用户显式点击下载，超预算自动降级回 `nnnoiseless`。
- **UI**：处理链支持展开参数、上下移动/拖动重排；31 段 EQ 横向交互频段条（拖动圆点 ±24 dB、双击数值输入、预设）。
- **验收**：每个 stage 具备阈值/时间常数/频响（±0.5 dB）合成信号单测；热改参数无爆音（检测相邻样本跳变阈值）。

---

### P3 — 设备层、设备池、时钟伺服与多总线混音路由

- **依赖与 CI**：`palmpad-audio` 新增可选 feature `devices = ["dep:cpal"]`；同步在 `.github/workflows/ci.yml` 和 `package.yml` 的 Linux job 安装 `libasound2-dev`（Windows WASAPI / macOS CoreAudio 无需额外系统包）。
- **核心模块**：
  - `device/{pool.rs, input.rs, output.rs}`：同一物理设备被多条路由共用仅打开一次；拔插错误不崩溃，标记设备离线并定期重试自动恢复。
  - `clock.rs`：启用已于 P0 就绪的 4 点 Hermite 流式重采样伺服（按输出缓冲水位 PID/PI 微调 ±0.5% 比率消除时钟漂移）；跨采样率大倍率（如 44.1→48 kHz）可选引入 `rubato`。
  - `graph.rs`：弱连通分量独立实时线程执行，混音四条总线（虚拟麦克风 / 监听 / 手机扬声器 / 录音）。
- **租约解耦（关键架构升级）**：
  - 将 `MicOwner`（手机间 `MicPreempted` 逻辑）与 `VirtualMic` 硬件泵 `active_epoch` 拆层。混音路由激活时，由引擎虚拟麦输出总线持有唯一持久 `AudioSink` 与专用单调 epoch。
  - `AppState::should_run_virtual_mic_node()` 增加 `|| self.audio_engine().needs_virtual_mic()`，计划变动时调用 `state.notify_mic_demand()`。
  - 系统音频 → 手机下行增加数据源切换：“系统声音（原样，默认）”或“手机扬声器总线（混音后）”。
- **UI**：「音频处理」页新增**路由矩阵卡**（行 = 输入源，列 = 四条总线，单元格为开关 + 增益，行尾选设备，列头选输出设备）。
- **验收**：同设备双路由仅开一次；热拔插无 panic 且恢复后自动重连；两台不同硬件时钟设备连续运行 1 小时无持续欠载/溢出。

---

### P4 — 回声消除（AEC）与延迟/电平校准

- **构建探针优先**：P4 首日即验证 `webrtc-audio-processing`（BSD-3，AEC3）在 `x86_64-pc-windows-gnu`（MinGW + meson/ninja）的交叉编译可行性；若受阻，切换纯 C 的 `speexdsp`（BSD-3，`cc` 编译），并置于独立 `feature = "aec"` 下。
- **校准模块（`calib.rs`）**：播放短扫频/MLS 激励至监听总线，采集麦克风求互相关延迟（samples/ms）与电平比，写回 `AudioSettings` 持久化。
- **远端参考**：从监听总线或手机扬声器总线抽取 `aux` 参考帧送入 AEC `Stage::process(near, Some(far))`。
- **验收**：合成回声测试 ERLE ≥ 20 dB；真机外放 + 说话场景对端无明显回声。

---

### P5 — 音效板、音乐播放器、WAV 录音与手机触发

- **依赖**：`palmpad-audio` 新增 `feature = "media"`（`symphonia` MPL-2.0 解码 mp3/flac/ogg/wav/aac + `hound` MIT/Apache 写 WAV）。
- **模块**：`media/{soundpad.rs, player.rs, recorder.rs}`（音效叠加播放与单个停止、播放列表与循环、按总线录制 WAV）。
- **权限锁步更新**：`devices.rs` 引入 `OPT_IN_SCOPES = &["soundpad"]`（默认关闭），更新 `ALLOWED_SCOPES` 与 `devices.rs:280` 断言，同步更新 `palmpad-desktop/src/ui/views/devices.rs` 的 `SCOPES` / `SCOPE_LABELS` / `SCOPE_GROUPS` 及单测。
- **协议 v6 增量扩展**：保持 `PROTOCOL_VERSION = 6`，在 `ControlMessage` 增加 `SoundpadList` / `SoundpadTrigger`，通过 `Hello.capabilities` 包含 `"soundpad"` 协商启用；手机快捷栏复用现有 shortcuts 行样式渲染音效按钮。
- **验收**：旧客户端（无 `"soundpad"` capability）照常连接；手机触发音效至虚拟麦端到端延迟 < 150 ms；录音时长误差 < 1 hop。

---

### P6 — 三平台全局热键、提示音合成与调试/诊断完善

- **零新增热键依赖**：Linux Wayland 复用 `ashpd`（GlobalShortcuts portal，拒绝时在 UI 用 `p.warn` 给出明确原因）、X11 复用 `x11rb`（`XGrabKey`）、Windows 复用 `windows-sys`（`RegisterHotKey`）。
- **提示音合成**：引擎内合成 2–3 套柔和音调预设，直接混入监听总线，不依赖外部 `paplay`。
- **调试与诊断完善**：`/debug/audio` 增加每总线缓冲水位、时钟伺服比率、各热键注册状态；`diagnostics.rs` 支持运行态脱敏附加快照（隐去设备序列号与绝对路径）。
- **验收**：主窗隐藏至托盘后热键仍生效；`/debug/audio` 非 loopback 拒绝；诊断导出不含设备序列号/用户路径。

---

### P7 — 目标说话人提取（TSE：门控版 → 评估分离版）

- **第一版（门控版，feature = `"tse"`）**：录 10 s 目标人参考音 → 开源 Apache-2.0 说话人嵌入 ONNX（WeSpeaker / 3D-Speaker ECAPA/ResNet，放 `<data_dir>/models/` 按需下载或本地导入，推理用 `ort` 或 `tract`）→ 每 100–200 ms 计算余弦相似度 → 平滑增益门控（非目标说话人时衰减）。
- **第二版（研究评估）**：评估可商用开源 48 kHz（或 16 kHz 上采样）端到端语音分离模型与 CPU 预算，达标后再替换门控版；未达标则保留门控版并在 UI 明示“说话人门控模式”。
- **验收**：多人测试集非目标说话人衰减 ≥ 15 dB 且报告目标语音误切率。

---

## 第 4 章 平台支持矩阵与风险控制

### 4.1 平台矩阵

| 能力 | Linux | Windows | macOS |
| --- | --- | --- | --- |
| 手机麦克风处理链（P1–P2） | ✅ 纯 Rust | ✅ 纯 Rust | ✅ 纯 Rust |
| 虚拟麦克风输出 | ✅ PipeWire（现有） | ✅ Steam 虚拟麦（现有） | ❌（仅监听/录音） |
| 本机输入/输出设备（P3） | ✅ cpal（需 `libasound2-dev`） | ✅ cpal（WASAPI） | ✅ cpal |
| 系统回环输入（P3） | ✅ 现有 `pw-record`/`parec` | ✅ 现有 WASAPI loopback | ⚠ 沿用现状 |
| AEC 回声消除（P4） | ✅ | ⚠ 首日验证交叉编译 | ⚠ |
| 全局热键（P6） | ✅ portal / X11 | ✅ RegisterHotKey | ⏳ 后续（责任人：decbe；触发条件：P6 进入实施且具备 macOS 真机验收环境后再实现） |

### 4.2 主要风险与门禁

| 风险 | 缓解措施 |
| --- | --- |
| `nnnoiseless` 刻度误用导致吞音 | 单元测试强制验证“正常语音输入 + 低噪输出 RMS > 0 且 SNR 提升”；代码注释标红 `±32768.0` 缩放。 |
| 处理链异常拖垮手机麦克风 | 默认关闭 + 原子 bool 直通快路径 + `HopGuard` 自动旁路绝不静音 + `m8_mic`/`m5_rtc`/`m9_ws_fallback` 回归门禁。 |
| `x86_64-pc-windows-gnu` 构建中断 | 默认 feature 零 C 依赖；每次提交跑 `cargo check -p palmpad-audio --target x86_64-pc-windows-gnu`；P4 AEC 单独探针。 |
| 30 fps 刷新拖慢主控制台 | 独立轻量定时器，且仅在窗口可见 + 引擎开启 + 位于概览/音频页时触发重绘，不动 1500 ms 的 `refresh_live`。 |
| 意外引入 GPL 依赖或代码 | 严禁读取 `temp/PureVox` 源码；根目录 `deny.toml` 门禁 + 评审核查。 |
