# DeepFilterNet3 AI 降噪完善计划实施文档

> **文档性质**：专项实施规划（基于仓库实测现状与上游 [Rikorose/DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) 技术规范整理）。  
> **关联文档**：[plan-audio-studio.md](file:///home/bbc/apps/palmpad/docs/plan-audio-studio.md)（P2 可选高质量降噪）、[review-audio-studio-p2.md](file:///home/bbc/apps/palmpad/docs/review-audio-studio-p2.md)（§M5 模型分发 / §M6 MSRV）。  
> **许可合规**：DeepFilterNet 与 `deep-filter-rt` 均为 `MIT OR Apache-2.0`，完全兼容 PalmPad 的 `Apache-2.0`。

---

## 1. 背景与目标

PalmPad 当前默认的手机麦克风降噪后端为 `nnnoiseless`（RNNoise 权重，48 kHz / 480 样本 / 10 ms 延迟），优点是纯 Rust、体积小、零下载、CPU 开销极低；局限是在复杂非平稳环境噪声（键盘敲击、风扇变频、远场人声混响、街道背景声）下，易出现残余底噪、高频发闷或人声尾音吞字。

**DeepFilterNet3**（`Rikorose/DeepFilterNet`）是面向 48 kHz 全频带实时语音增强的两阶段神经模型（ERB 感知谱增益掩蔽 + 低频复数深度滤波 Deep Filtering），相比 RNNoise 在复杂噪音与语音自然度上优势明显。

本计划的目标是在保持**热路径零堆分配、无阻塞锁、异常自动降级不静音、默认零静默联网**硬约束的前提下，把仓库中已有的 `dfn` 最小骨架打磨为**发行版可用、后台异步加载、参数可控、状态可观测、支持标准/低延迟双模型**的完整功能。

---

## 2. 代码库现状与 8 项核心缺口盘点

### 2.1 已有骨架

- [crates/palmpad-audio/Cargo.toml](file:///home/bbc/apps/palmpad/crates/palmpad-audio/Cargo.toml#L20-L25)：定义可选 feature `dfn = ["dep:deep-filter-rt", "dep:ndarray"]`（依赖根 [Cargo.toml](file:///home/bbc/apps/palmpad/Cargo.toml#L62-L64) 的 `deep-filter-rt = "0.2.1"`、`ndarray = "0.17"`）。
- [crates/palmpad-audio/src/dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs)：封装 `DfnEngine`，基于 `deep-filter-rt`（`tract-core` / `tract-onnx` / `tract-pulse` 0.23.9）在 48 kHz / 480 样本步长下推理；内嵌 `DeepFilterNet3` 模型（共约 8.2 MB：`config.ini` 2.1 KB、`enc.onnx` 1.9 MB、`erb_dec.onnx` 3.2 MB、`df_dec.onnx` 3.2 MB）；本地目录 `<models_dir>/DeepFilterNet3/` 优先并已具备加载失败回退内嵌模型逻辑。
- [crates/palmpad-audio/src/stages/denoise.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stages/denoise.rs)：已实现 `DenoiseStage::install_dfn`、30 ms（1440 样本）干湿延迟对齐环形缓冲 `dry_delay`（消除混干声时的梳状滤波），以及超预算/推理异常回退 `nnnoiseless` 的骨架。
- [crates/palmpad-desktop/src/runtime.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/runtime.rs#L462-L464)：启动时已注入 `<data_dir>/models`。
- [crates/palmpad-desktop/src/ui/views/audio.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audio.rs#L1782-L1838)：已预留「高质量降噪（DeepFilterNet3）」开关与本地模型路径提示。
- [.github/workflows/ci.yml](file:///home/bbc/apps/palmpad/.github/workflows/ci.yml#L41)：已运行 `cargo test -p palmpad-audio --features dfn`。

### 2.2 实测 8 项核心缺口

| # | 缺口 | 位置 | 影响 |
| --- | --- | --- | --- |
| 1 | **发行版未透传/未启用 `dfn` feature** | [palmpad-server/Cargo.toml](file:///home/bbc/apps/palmpad/crates/palmpad-server/Cargo.toml#L42-L46)、[palmpad-desktop/Cargo.toml](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/Cargo.toml#L14)、[build-bundle.sh](file:///home/bbc/apps/palmpad/scripts/build-bundle.sh#L74) | 桌面安装包中 `DFN_AVAILABLE == false`，UI 开关处于禁用态，用户无法实际启用 DeepFilterNet3。 |
| 2 | **`apply_settings` 在调用线程同步加载模型** | [palmpad-audio/src/lib.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/lib.rs#L615-L645) | 切换 HQ 开关或导入本地模型时，`DfTract::new` 需要解析 3 个 ONNX 并做 tract 图优化/脉冲化（冷启动通常 150–600 ms+），直接阻塞 UI 主线程造成卡顿。 |
| 3 | **`DfnEngine::reset()` 重跑完整模型编译且持有 `dsp` 锁** | [dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs#L113-L119) | 在 `self.dsp.lock()` 内重新执行 `DfTract::new`，不仅阻塞音频线程数百毫秒，还会触发无谓的内存分配与卡顿；实际上 `DfTract` 已实现 `Clone`，可缓存初始模板做廉价状态重置。 |
| 4 | **`DfTract::process()` 返回的 `lsnr` 被丢弃** | [dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs#L100-L102)、[stages/denoise.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stages/denoise.rs#L243) | DFN 模式下 `last_vad_prob` 恒为 `None`，导致下游 `AgcStage` 失去神经语音活动概率门控，退化为能量估计。 |
| 5 | **硬编码推理参数，未开放原生无分配控制项** | [dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs#L21)、[dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs#L37-L39) | 硬编码 `ATTEN_LIM_DB = 100.0`、`post_filter = false`，未接入 `DfTract::set_atten_lim`、`set_pf_beta` 与 `min_db_thresh` / `max_db_erb_thresh` / `max_db_df_thresh`；且外部混干声与原生 `atten_lim` 并用容易出现语义重叠。 |
| 6 | **单 hop 超时即永久降级且完全不可观测** | [stages/denoise.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stages/denoise.rs#L21)、[stages/denoise.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stages/denoise.rs#L236-L254) | 任意一次 OS 调度抖动超过 `6_000 µs` 就永久置 `dfn_failed = true` 退回 `nnnoiseless`；`/debug/audio` 与桌面 UI 均无法得知当前实际运行的是 `nnnoiseless` 还是 `DFN3`、为何降级、也无法手动重试。 |
| 7 | **模型分发与变体管理不完整** | [dfn.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/dfn.rs#L20-L35)、[audio.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audio.rs#L1826-L1836) | 仅支持手工摆放解压后的 4 个文件；不支持直接导入上游 `.tar.gz` 归档、无 SHA-256 完整性校验、无显式下载按钮、无标准版（30 ms）与低延迟版 `DeepFilterNet3_ll`（10 ms）切换。 |
| 8 | **缺乏次正规数防护与真实手机录音基准** | `dfn.rs`、测试集 | 实测 `deep-filter-rt` 仅在 `dev-dependencies` 引入了 `no_denormals`；安静/衰减段可能产生 denormal 浮点导致 CPU 骤升。同时缺少基于真实手机 WAV 录音的 SNR/耗时/听感回归对比。 |

---

## 3. 技术路线对比与架构决策

### 3.1 推理引擎路线选型

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| **`deep-filter-rt`（纯 Rust `tract 0.23.9`）** | 零 C/C++ 原生动态库、Linux 与 `x86_64-pc-windows-gnu` 均可纯 Rust 编译；代码已在 crates.io 维护并更新至 `tract 0.23`；`DfTract` 原生暴露 `set_atten_lim`、`set_pf_beta`、`lsnr`、`Clone` | `deep-filter-rt 0.2.1` 声明 MSRV `1.96`（当前本机 `rustc 1.101.0`，CI `stable` 满足）；Debug 下慢约 10 倍，必须以 Release 评估 | **采用（延续现状并完善）** |
| 上游 git `Rikorose/DeepFilterNet` 的 `libDF` | 直接跟随上游 | crates.io 停留在 2022 年，必须依赖 git 源与较旧的 `tract` 版本，与现代 Cargo 锁冲突成本高 | 放弃 |
| `ort`（ONNX Runtime C++） | 部分 CPU 上 SIMD 峰值略高 | 引入重型原生库与跨平台分发负担（`.so` / `.dll`），违反纯 Rust 轻量交付原则；且需自研 STFT/ERB/DeepFilter 前后处理 | 放弃（仅作未来极端性能备选） |

### 3.2 上游模型变体对比

参考上游 `Rikorose/DeepFilterNet`（v0.5.6 releases 发布的 ONNX 导出包）：

| 变体 | 关键参数 | 算法延迟（`fft_size - hop_size + lookahead * hop_size`） | 体积（未压缩） | 适用场景 |
| --- | --- | --- | --- | --- |
| **`DeepFilterNet3`**（`DeepFilterNet3_onnx.tar.gz`） | `sr=48000`, `fft=960`, `hop=480`, `nb_erb=32`, `nb_df=96`, `df_order=5`, `conv_lookahead=2`, `df_lookahead=2` | **1440 samples / 30 ms** | ~8.2 MB | **默认高质量**：直播、录音、噪声较重的会议，抑制深度与语音自然度最优 |
| **`DeepFilterNet3_ll`**（`DeepFilterNet3_ll_onnx.tar.gz`） | 同上框架，但 `conv_lookahead=0`, `df_lookahead=0` | **480 samples / 10 ms** | ~8 MB（具体以实际包为准） | **低延迟模式**：对口型/实时通话敏感、希望延迟与 RNNoise 持平的场景 |

> 注：需在 M3 实测 `DeepFilterNet3_ll` 的 `config.ini` 与 ONNX 张量名/shape 是否可直接被 `deep-filter-rt 0.2.1` 脉冲化加载（如 `df_lookahead = 0` 下 `noisy_index()` 是否存在边界下溢，代码位于 `tract.rs:583`：`self.lookahead.max(self.df_order) - self.lookahead - 1`，当 `df_order=5, lookahead=0` 时为 `4`，理论合法，但需实测单测确认）。

### 3.3 对遗留决策（`review-audio-studio-p2.md` §M5 / §M6）的处理方案

1. **发行版 feature 与模型策略（§M5）**：
   - 在 `palmpad-server` 与 `palmpad-desktop` 中增加透传 feature `dfn = ["palmpad-audio/dfn"]`。
   - **推荐默认开启**：桌面发行构建脚本（`scripts/build-bundle.sh`）默认带 `--features dfn` 并保留内嵌标准 `DeepFilterNet3` 模型（增加约 8.2 MB 安装包未压缩体积），实现**离线零配置开箱即用**；同时支持在 UI 导入/显式下载 `DeepFilterNet3_ll` 或自定义本地模型目录覆盖。
   - 若未来需要极致精简包体，保留 `--no-dfn` 构建选项（或维持 `palmpad-audio` 默认 feature 关闭 `dfn`），仅桌面发行构建显式打开。
2. **MSRV（§M6）**：
   - `palmpad-audio` 默认构建（无 `dfn`）维持 workspace `rust-version = "1.89"`；启用 `dfn` 需 Rust `>= 1.96`（当前开发环境 `1.101.0` 与 CI `stable` 均已满足）。在 `Cargo.toml` 注释及打包文档中明确说明，不强行破坏未开启 `dfn` 的下游 MSRV 约定。

---

## 4. 详细工程设计

### 4.1 参数模型扩展（向前兼容）

在 [crates/palmpad-audio/src/params.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/params.rs#L62-L89) 的 `DenoiseParams` 上使用 `#[serde(default)]` 增量扩展（不破坏旧 `settings.json`）：

```rust
pub enum DfnVariant {
    Standard,   // 30 ms，优先本地 DeepFilterNet3/，缺失回退内嵌
    LowLatency, // 10 ms，读取本地 DeepFilterNet3_ll/，缺失提示导入/下载或回退 Standard
}

pub struct DenoiseParams {
    pub enabled: bool,
    pub strength: f32,           // 0.0..=1.0（保留兼容；见下方与 atten_lim_db 分工）
    pub floor_preserve: f32,     // 0.0..=1.0（nnnoiseless 干声保留；DFN 模式下避免双重混干）
    pub high_quality: bool,      // 启用 DeepFilterNet3
    pub dfn_variant: DfnVariant, // 默认 Standard
    pub dfn_atten_lim_db: f32,   // 0.0..=100.0，默认 100.0（不限制）；建议常用 12~30 dB
    pub dfn_post_filter_beta: f32, // 0.0..=0.10，默认 0.0（关）；常用 0.02 压残余音乐噪声
}
```

**干湿控制职责拆分（避免双重混干声）**：
- **`nnnoiseless` 模式**：沿用 `strength` + `floor_preserve` 对齐干声混合（10 ms 延迟对齐已修复）。
- **`DeepFilterNet3` 模式**：优先把衰减上限交给 `DfTract::set_atten_lim(atten_lim_db)`（在复频域直接混合增强谱与原始噪声谱，相位一致性更好且无额外外部缓冲）；仅当 `strength < 1.0` 时才通过已对齐的 `dry_delay` 做整段干湿混合，并固定避免 `floor_preserve` 与 `atten_lim_db` 叠加导致“听起来没降噪”。

`AtomicHotParams` 新增对应的原子槽（`dfn_variant: AtomicU8`、`dfn_atten_lim_db_bits: AtomicU32`、`dfn_post_filter_beta_bits: AtomicU32`），热路径零锁读取并通过 `DfTract::set_atten_lim` / `set_pf_beta` 原地更新（无堆分配、不重建 tract）。

### 4.2 `lsnr` → VAD 概率联动下游 `AgcStage`

`DfTract::process()` 每 10 ms 返回当前帧局部信噪比估计 `lsnr`（dB，模型配置范围 `[-15.0, 35.0]`；数字静音跳过帧固定返回 `-15.0`，`atten_lim < 0.01 dB` 旁路时返回 `35.0`）。

- 在 `DfnEngine::process_hop` 中将其改为返回 `Result<f32, &'static str>`（或通过输出参数带出 `lsnr_db`）。
- 映射为平滑的 `vad_prob: f32`（`0.0..=1.0`）供 [stages/agc.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stages/agc.rs) 复用现有 `set_vad_prob(Option<f32>)` 门控：
  - 初始分段线性映射：`((lsnr_db - (-5.0)) / (10.0 - (-5.0))).clamp(0.0, 1.0)`（`lsnr <= -5 dB` 视为纯噪声 `0.0`，`>= 10 dB` 视为清晰人声 `1.0`）；后续根据真实手机录音回放结果微调拐点。
  - 当 `!tract.attenuates()`（0 dB 衰减上限不运行模型）时，返回 `None`，避免误把静音当成 35 dB 人声。
- 顺带评估上游 `RuntimeParams` 三段跳过阈值（默认 `min_db_thresh = -10.0`、`max_db_erb_thresh = 30.0`、`max_db_df_thresh = 20.0`）：可在高级参数中预留调试接口，确保低信噪比停顿段压得干净、高信噪比清晰段省算力。

### 4.3 异步加载、快速重置、平滑切换与容错恢复

1. **后台线程异步加载 + 冷启动预热 + 代际防乱序**：
   - 新增 `DfnLoadState`：`Unloaded` / `Loading` / `Ready` / `Failed(String)`。
   - 用户切换 `high_quality`、切换 `dfn_variant` 或完成模型导入时，`apply_settings` 仅递增 `dfn_generation: AtomicU64` 并投递任务给专用后台加载线程；UI 立即响应并显示「正在加载模型…」。
   - 后台线程完成 `DfTract::new` 后，先以 3 hop 静音预热（完成内部首次规划与缓冲分配，避免切入音频线程首帧耗时尖峰），再核对 `generation` 未过期，通过原子/短锁槽位（`pending_dfn`）投递给引擎；在 `sync_params` 或下次安全切换点消费。
2. **模板克隆廉价重置**：
   - `DfnEngine` 启动时保存一份干净的初始 `template: DfTract`（或仅在 `reset()` 场景验证 `DfTract::clone()` 后的独立状态：注意 `tract::TypedSimpleState` 克隆行为需补单测验证互不串扰）。
   - 如果 `clone()` 独立且耗时显著低于 `DfTract::new`（目标 < 2 ms），`reset()` 改为重置缓冲 + 克隆模板；同时为防最坏情况，音频热路径绝不执行模型重建。
3. **后端切换交叉淡化防爆音**：
   - `nnnoiseless`（10 ms 延迟）⇄ `DeepFilterNet3`（30 ms 延迟）或 `Standard` ⇄ `LowLatency` 切换时，利用已有 10 ms（480 样本）线性淡出/淡入包络平滑过渡，并在延迟变更时同步刷新 `StageAtomicStats.latency_samples` 与总延迟。
   - 注意：`DfnEngine::process_hop` 检测到静音跳过（`skip_counter > 5`）时不会推进 `dry_delay` 与模型内部状态的差异，需测试静音后开口首字的对齐与无爆音。
4. **连续超时滞回与可恢复降级**：
   - 对齐 [stage.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/stage.rs) 的 `BUDGET_OVERRUN_LIMIT = 5` 策略：不再因单次 OS 调度抖动超 `6_000 µs` 永久退回 `nnnoiseless`。
   - 改为连续 `N = 5` 个 hop 耗时超过 `6_000 µs`（或返回推理/NaN 错误）才触发自动降级，并记录结构化原因（`BudgetExceeded(avg_us)` / `InferenceError` / `NonFinite`）。
   - 支持 UI 点击「重试 DeepFilterNet3」清除 `dfn_failed` 并重新切回；同时限制自动重入避免 CPU 过载机型反复抖动。
5. **次正规数（Denormal）防护**：
   - 在 `process_hop` 入口/出口将极小浮点（如 `x.abs() < 1e-20`）钳制归零，或在音频工作线程启动时评估启用 FTZ/DAZ（避免直接把 `no_denormals` 作为非可选依赖影响跨平台，先用轻量测试验证）。

### 4.4 遥测与可观测性扩展

在 [debug.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/debug.rs) / [meter.rs](file:///home/bbc/apps/palmpad/crates/palmpad-audio/src/meter.rs) 上以 `#[serde(default)]` 增量扩展：

- `AudioDebugSnapshot` 新增 `denoise: DenoiseTelemetry`（`Option` 或带默认）：
  - `backend`: `"nnnoiseless" | "dfn3_standard" | "dfn3_ll"`
  - `dfn_status`: `"disabled" | "loading" | "active" | "fallback" | "error"`
  - `dfn_model_source`: `"embedded" | "local" | "none"`
  - `dfn_fallback_reason`: `Option<String>`
  - `dfn_last_lsnr_db`: `Option<f32>`
  - `dfn_consecutive_overruns`: `u32`
  - `dfn_avg_us` / `dfn_max_us`: `f32` / `u64`
- `AudioMeterSnapshot` 新增轻量字段 `dfn_lsnr_db: Option<f32>` 与 `denoise_backend: u8`（供音频页实时徽标展示，零额外锁）。

### 4.5 模型包管理与安全边界

- **目录约定**（兼容现有 `resolve_model_dir`）：
  - `<data_dir>/models/DeepFilterNet3/{config.ini, enc.onnx, erb_dec.onnx, df_dec.onnx}`
  - `<data_dir>/models/DeepFilterNet3_ll/{config.ini, enc.onnx, erb_dec.onnx, df_dec.onnx}`
- **本地导入（支持目录或 `.tar.gz`）**：
  - 校验仅解压目标 4 个白名单文件，**拒绝 `..` / 绝对路径 / 符号链接（防 Zip-Slip）**，限制单文件与总解压体积上限（如 64 MB）。
  - 校验 `config.ini` 满足 `model = deepfilternet3`、`sr = 48000`、`hop_size = 480` 及 `DfTract::new` 预演通过后，先写入临时目录再**原子重命名替换**。
- **显式在线下载（可选、绝不静默联网）**：
  - 仅在用户主动点击「下载低延迟模型 / 下载官方模型」时发起（复用 `palmpad-server` 已有 `ureq`）。
  - 固定上游 release URL 与硬编码 **SHA-256 校验值**；下载进度与失败错误清晰展示在 UI，允许随时取消并清理临时文件。

### 4.6 与「链路录音」及「实时频谱对比」联动

- **链路录音（`record.rs`）**：切换 `nnnoiseless` ⇄ `DFN3` 或 `Standard` ⇄ `LowLatency` 会改变 `DenoiseStage::latency_samples()`（`480` ⇄ `1440`），需确保自动触发新分段并在 `manifest.json` 正确记录该段实际 `backend` 与 `latency_samples`，避免离线回放对齐错误。
- **实时频谱对比（`audio.rs`）**：无需额外改动即可直接对比「原音」vs「AI 降噪」节点曲线（开启频谱卡片时自动生效），帮助用户直观验证不同 `atten_lim_db`、`post_filter_beta` 与模型变体的频域效果。

---

## 5. 桌面端 UI / 交互设计（`audio.rs` · `AI 降噪` 折叠卡片）

保持 PalmPad 静谧工具感与现有 `setting_row` / `slider_row` / `segmented` 原语：

```text
AI 降噪   [100% · DFN3 标准 · LSNR +14 dB]        [↑][↓] [开]
─────────────────────────────────────────────────────────────
降噪强度           [========●] 100%     (仅 nnnoiseless 或需要混干时)
底噪保留           [●========]   0%     (仅 nnnoiseless 显示；DFN 由下方上限控制)

启用高质量降噪（DeepFilterNet3）                  [开]
  状态徽标：[运行中 · 内置模型 · 延迟 30 ms]  (或 正在加载… / 已回退 nnnoiseless + [重试])

模型变体           [ 标准 30 ms | 低延迟 10 ms ]
衰减上限 (atten)   [====●====] 24 dB   (0–100 dB，右侧 100 标为“不限制”)
后滤波 (post-flt)  [●========] 0.00    (0.00–0.10，轻度抑制残余音乐噪声)

本地模型管理（折叠 / 高级）
  标准模型：内置就绪（或 本地已导入 · 8.2 MB）   [导入模型…] [恢复内置]
  低延迟模型：未安装                              [导入 .tar.gz…] [下载官方模型]
```

说明：
- 当构建未启用 `dfn` 时，仍展示简洁提示说明原因，不显示无效滑块。
- 当发生自动降级时，用 `p.warn` 展示具体原因（如「连续超时自动回退至 nnnoiseless，可尝试切换低延迟模型」），并提供一键「重试」。

---

## 6. 分阶段实施里程碑（M1–M5）

| 阶段 | 目标与主要改动 | 涉及文件 | 新增依赖 |
| --- | --- | --- | --- |
| **M1：打通发行构建与可观测性** | 透传 `dfn` feature、发行脚本支持 `--features dfn`；在 `AudioDebugSnapshot` / `AudioMeterSnapshot` 增加后端与状态/回退原因/LSNR；修复单 hop 误降级（改为连续 5 hop 滞回 + 手动重试）；补充 `denormal` 钳制。 | `crates/palmpad-audio/src/{dfn,lib,debug,meter}.rs`、`stages/denoise.rs`、`crates/palmpad-server/Cargo.toml`、`crates/palmpad-desktop/Cargo.toml`、`scripts/build-bundle.sh` | 无 |
| **M2：异步加载、快速重置与 `lsnr` 联动** | 后台加载线程 + 3 hop 预热 + `generation` 防乱序；验证并接入 `DfTract::clone()` 快速重置；打通 `lsnr` → `vad_prob` → `AgcStage`；实现后端切换 10 ms 交叉淡化与录音自动切分段。 | `crates/palmpad-audio/src/{dfn,lib,record}.rs`、`stages/{denoise,agc}.rs` | 无 |
| **M3：原生参数暴露与双模型变体** | 扩展 `DenoiseParams` / `AtomicHotParams`（`dfn_variant`、`dfn_atten_lim_db`、`dfn_post_filter_beta`）；热更新 `set_atten_lim` / `set_pf_beta`；验证 `DeepFilterNet3_ll` 兼容性与干湿职责拆分。 | `crates/palmpad-audio/src/{dfn,params,lib}.rs`、`stages/denoise.rs` | 无 |
| **M4：模型包导入 / 显式下载与完整 UI** | 安全 `.tar.gz` 解析与 SHA-256 校验、原子替换；桌面端「AI 降噪」卡片升级（变体选择、衰减上限、后滤波、状态/回退徽标、导入/下载/恢复内置/重试）。 | `crates/palmpad-audio/src/dfn.rs`、`crates/palmpad-server/src/state.rs`、`crates/palmpad-desktop/src/ui/views/{audio,shell}.rs` | 如支持 `.tar.gz` 导入/下载：需先确认引入 `flate2` + `tar`（`MIT/Apache-2.0`）；复用现有 `sha2` 与 `ureq` |
| **M5：真机录音基准与打包验收** | 使用已有及新录的真实手机 WAV 对比 `nnnoiseless` vs `DFN3` vs `DFN3_ll`（多档 `atten_lim_db` / `post_filter_beta`）；输出延迟/CPU/SNR/听感报告；更新 `plan-status.md` 与 `review-audio-studio-p2.md`。 | 测试与文档 | 无 |

> 依赖确认提醒：M1–M3 **零新增依赖**；M4 引入 `flate2` / `tar` 前需先列明版本与影响并获确认。

---

## 7. 量化验收门禁与风险控制

### 7.1 验收门禁

1. **性能与实时性（Release 构建）**：
   - 单 hop（10 ms）推理耗时：p95 `< 2.5 ms`，p99 `< 4.5 ms`（单核 CPU 占比目标 ≤ 10%）；静音跳过生效后空闲 CPU `< 0.5%`。
   - `process_hop_and_frame_adapter_are_zero_allocation` 在开启 `--features dfn` 下同样通过（零堆分配）。
   - `DfnEngine::reset()` 耗时显著低于冷加载，且不引起音频输出爆音或死锁。
2. **音质与对比基准**：
   - 合成谐波语音 + 白噪/有色噪声测试集：DFN3 的 SNR 提升与语音保真度不劣于 `nnnoiseless`。
   - 真实手机录音离线回放（会议/街道/键盘声）：人声无明显吞字与金属音，环境噪抑制稳定；`atten_lim_db` 设为 `12 dB` / `24 dB` / `100 dB` 行为单调可预期。
   - `DFN3` 模式下下游 `AgcStage` 在纯环境噪声间隙不拉升底噪。
3. **稳定性与交互**：
   - 连续 20 次快速切换 `nnnoiseless` ⇄ `DFN3`、`Standard` ⇄ `LowLatency` 及调节参数：UI 无卡顿、音频无 NaN/爆音（相邻样本跳变 `< 0.08`）。
   - 故意注入单次超预算（`> 6 ms`）不误降级；连续 5 次超预算能准确回退至 `nnnoiseless` 并在 UI 显示原因，点击「重试」可恢复。
   - 坏 `.tar.gz`、含 `..` 路径归档、错采样率 `config.ini` 导入均安全拒绝且不影响当前运行模型。
   - 零静默联网：用户未点击下载前，抓包/审计无任何外网请求。
4. **跨平台与合规**：
   - `cargo test -p palmpad-audio`（默认与 `--features dfn`）、`cargo test -p palmpad-desktop`、`cargo test -p palmpad-server --features audio` 全部通过。
   - `cargo check -p palmpad-audio --target x86_64-pc-windows-gnu`（默认与 `--features dfn`）通过。
   - `cargo clippy`（默认、`--features audio`、`--features dfn`）无新增警告。
   - 确认 `NOTICE` / 开源许可声明包含 DeepFilterNet（MIT/Apache-2.0）与 `deep-filter-rt`（MIT/Apache-2.0）。

### 7.2 风险与应对

| 风险 | 应对措施 |
| --- | --- |
| 老旧/低功耗 CPU 上 `tract` 推理接近 6 ms 预算 | 默认保留 `nnnoiseless` 或提供 `DFN3_ll` 选项；连续 5 hop 超时自动降级并提示；M1 实测记录真实机型 p95/p99。 |
| `DFN3_ll` 的 `lookahead=0` 或导出版本与 `deep-filter-rt 0.2.1` 不兼容 | M3 首日即写集成单测验证官方 `DeepFilterNet3_ll_onnx.tar.gz` 加载、延迟（10 ms）与输出有限性；若不兼容，记录差异并暂隐变体切换或评估上游补丁。 |
| `DfTract::clone()` 共享内部可变缓冲导致 reset 后串音 | M2 必须写双实例独立输出对比单测（克隆后喂入不同信号验证互不干扰）；若共享状态则改为后台预建备用实例池。 |
| 安装包体积增大（内嵌模型 +8.2 MB） | 仅桌面发行版开启 `dfn`，`.deb` 压缩后增幅更小；如需精简包体，可在 M4 支持「无内嵌模型 + 首次点击下载」构建开关。 |
| `rust-version = "1.96"` 高于 workspace `1.89` | 保持默认 `palmpad-audio` feature 不依赖 `deep-filter-rt`，仅在文档与 CI 明确 `dfn` 构建最低版本要求。 |
