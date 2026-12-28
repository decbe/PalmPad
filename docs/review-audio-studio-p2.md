# Audio Studio（P1 + P2）未提交代码深度审查

> 审查日期：2026-12-28
> 审查范围：`git status` 中全部未提交改动（Audio Studio P0/P1/P2 及主题修复）
> 审查方式：只读代码审查 + 已有测试/静态检查复核；审查阶段未修改代码；**随后按用户指示修复了 H1–H4（见 §1.1）、中优先级问题（见 §1.2）与低优先级可执行项（见 §1.3）；未提交**

## 0. 审查范围

已修改（24 个跟踪文件）：

- 根 `Cargo.toml` / `Cargo.lock`、`crates/palmpad-desktop/Cargo.toml`、`crates/palmpad-server/Cargo.toml`
- `crates/palmpad-server/src/{lib,state,ws,rtc,media,settings,migrate,diagnostics}.rs`
- `crates/palmpad-desktop/src/{app,runtime}.rs`
- `crates/palmpad-desktop/src/ui/{assets,theme}.rs`
- `crates/palmpad-desktop/src/ui/views/{mod,overview,shell}.rs`
- `web/src/{app.css,components/AppTopbar.svelte,lib/app/connect.ts,lib/app/state.svelte.ts}`
- `docs/plan-status.md`

新增（未跟踪）：

- `crates/palmpad-audio/`（新 crate，26 个文件，约 5300 行，含测试）
- `crates/palmpad-desktop/src/ui/views/audio.rs`（1990 行）
- `web/src/lib/audioFx.ts`、`web/tests/audio-fx.test.ts`
- `deny.toml`、`docs/plan-audio-studio.md`
- `temp/`（既有 PureVox 目录，**未触碰**）

审查原则（用户指定）：

1. 只做明确要求的最小改动；优先复用、修改、删除现有代码；
2. 禁止用新增文件/类/函数/依赖/抽象层/平行实现替代直接修改或删除；
3. 禁止顺手优化任务外代码；
4. 明确列出的删除项直接删除；未列出的不得动；
5. 禁止批量/递归删除；字段/接口/数据库删除默认先加新、再切换、后删旧；
6. 任务外重构、新增依赖、配置/CI/权限变更，先列计划和影响，等确认。

## 1. 结论摘要

功能与验收基本成形：`cargo test --workspace`、`cargo clippy`（默认 / `--features audio` / `--features dfn`）、`cargo fmt --check`、web 检查与构建均通过；新代码未出现 `PureVox` 引用；`PROTOCOL_VERSION` 仍为 6；默认 feature 仍为纯 Rust 无 C 库依赖；热路径零堆分配测试通过。

但按上述原则审查，仍有以下问题需要处理或确认：

| 级别 | 数量 | 说明 |
| --- | --- | --- |
| 高 | 4（已修复） | 热路径持锁、预设「自定义」清空 P2 参数、窗口可见性状态错误、DFN 本地模型回退缺口 |
| 中 | 12（已修复 7，部分修复 2，已记录不改 2，待确认 1） | 平行实现/重复代码、计划偏差、每帧调试快照、MSRV、测试缺口等 |
| 低 | §4 共 10 条（本轮修复 7，前序已修 2，已记录不改 1） | 死代码、未使用字段、reset 语义、DFN 干湿混合、窗口可见性、滑块列表分配等 |

### 1.1 修复记录（H1–H4，2026-12-28）

| 编号 | 状态 | 修改文件 | 修改内容 |
| --- | --- | --- | --- |
| H1 | 已修复 | `crates/palmpad-audio/src/lib.rs` | 删除 `StageAtomicStats.bypass_reason: Mutex<Option<StageError>>`；改为 `bypass_reason_code: AtomicU8`（0 无 / 1 NonFinite / 2 Failed / 3 BudgetExceeded）+ `bypass_reason_payload: AtomicU64`（BudgetExceeded 微秒）。`publish`/`reset`/`bypass_reason` 全部改为原子读写，热路径不再加锁。新增单测 `stage_atomic_stats_encode_bypass_reason_without_mutex`（`lib.rs` 测试模块）。说明：`StageError::Failed(&'static str)` 的消息文本不保留，读取时还原为通用 `"stage failed"`（生产代码目前没有产生 `Failed` 的路径；测试用 `HopGuard` 直接检查 `StageGuardState.bypass_reason`，不受影响）。 |
| H2 | 已修复 | `crates/palmpad-audio/src/params.rs` | `AudioSettings::apply_preset` 在设置 `self.preset` 后，若为 `AudioPreset::Custom` 立即返回，不再重置 `polarity/gate/expander/eq3/eq31/comp/upward`；扩展单测 `p2_stages_default_disabled_and_presets_reset_them` 断言 `Custom` 保留已配置的 P2 参数。 |
| H3 | 已修复 | `crates/palmpad-desktop/src/app.rs` | `UiEvent::ShowMain` 存活窗口 `show_and_focus` 成功后将 `main_window_visible` 置 `true`；`start_minimized && tray_ready` 分支 `window_ctl::hide` 成功后将 `main_window_visible` 置 `false`。 |
| H4 | 已修复 | `crates/palmpad-audio/src/dfn.rs` | `DfnEngine::load` 对本地模型先 `DfParams::new` 再 `Self::from_params`，任一步失败都继续落到内置模型回退（不再直接返回错误）。 |

验证（修复后）：`cargo fmt --check` 通过；`cargo test -p palmpad-audio` 59 lib + 5 acceptance 通过；`cargo test -p palmpad-audio --features dfn` 62 lib + 5 acceptance 通过；`cargo test -p palmpad-desktop` 61 通过；`cargo test --workspace` 全部通过；`cargo clippy --workspace --all-targets`、`-p palmpad-audio --features dfn --all-targets`、`-p palmpad-server --features audio --all-targets` 无警告；`cargo check -p palmpad-audio --target x86_64-pc-windows-gnu`（默认与 `--features dfn`）通过。

### 1.2 修复记录（M1–M12，2026-12-28）

| 编号 | 状态 | 修改文件 | 修改内容 |
| --- | --- | --- | --- |
| M1 | 大部分修复 | `stages/biquad.rs`、`stages/hpf.rs`、`stages/eq3.rs`、`stages/eq31.rs`、`stages/mod.rs`、`stages/{comp,expander,upward}.rs`、`params.rs`、`lib.rs`、`ui/views/{overview,audio}.rs` | ① `hpf.rs` 改为复用 `biquad::{highpass, BiquadCoeffs, BiquadState, smooth_toward}`，删除自有系数/状态/平滑实现；② `eq3`/`eq31`/`hpf` 共用 `biquad::smooth_toward`；③ `comp`/`expander`/`upward` 共用 `stages::DynamicsCore`（包络 + 增益平滑 + 曲线闭包），删除三份重复核心；④ `params.rs` 用 `finite_or` 收拢各 `sanitized()` 的重复回退逻辑；⑤ 新增 `AudioSettings::stage_enabled` / `HotParams::stage_enabled`，删除 `lib.rs`、桌面 `audio.rs` 与测试中的三份重复分发；⑥ `overview.rs` 的两个按钮改为调用 `ShellView::commit_audio_settings`，删除重复保存逻辑。**未做**：`AtomicHotParams` 字段表宏改造（已用全字段 roundtrip 测试兜底）、`AudioSliders` 38 字段四份平行列表的表驱动改造（大改动，留待确认）、测试辅助函数跨文件去重。 |
| M2 | 已修复 | `crates/palmpad-audio/src/plan.rs` | `AudioPlan::default().chains` 改为与 `AudioSettings::default().chain` 一致的 11 个 stage 顺序（`polarity, hpf, gate, expander, denoise, eq3, eq31, comp, upward, agc, limiter`）；明确采用「chain 始终包含全部 11 个 stage、由各自 enabled 开关控制」语义。 |
| M3 | 不修改（已记录） | — | 保持 `Vec<f32>`：`serde_core 1.0.230` 仅对长度 ≤32 的数组实现 `Serialize`/`Deserialize`，`[f32; 64]` 需自定义 serde，超出最小改动；通过 M7 缓存减少 30 fps 克隆。 |
| M4 | 部分修复 | `crates/palmpad-server/src/state.rs` | `configure_settings` 改为比较完整 `audio_fx_config_json()`（包含 `latency_ms`）后广播；**未在握手初始化区推送**：实测该推送会改变现有 m1–m9 集成测试固定的「auto_send + control 两条初始 Config」握手契约，导致 10+ 个既有测试失败；保留「telemetry 请求回复携带 audio_fx」方案并记录。 |
| M5 | 未修复（待确认） | — | 需要产品决策（模型下载来源/URL、是否保留内置 8.3 MB 回退、UI 入口），未擅自实现网络下载；保留本地目录提示与内置回退。 |
| M6 | 已记录 | `crates/palmpad-audio/Cargo.toml` | 添加注释说明 `dfn` feature 因 `deep-filter-rt 0.2.1` 需要 Rust ≥1.96，而默认构建保持 workspace MSRV 1.89；未改 workspace `rust-version`（配置变更需确认）。 |
| M7 | 已修复 | `ui/views/shell.rs`、`app.rs`、`ui/views/audio.rs` | `ShellView` 新增 `audio_debug` 缓存，`app.rs` 的 30 fps 定时器仅在 `Tab::Audio` 且每 ≥1 s 拉取一次 `debug_snapshot()`；`audio.rs::render` 改用 `&shell.audio_debug`，不再每帧调用 `audio_debug_snapshot()`；同时去掉 `settings` 克隆（只读借用）、`meter` 仅克隆轻量快照，并删除 `master_card`/`advanced_card`/`stage_params` 等未使用参数。 |
| M8 | 已修复 | `crates/palmpad-audio/src/lib.rs` | `process_hop_locked` 与 `apply_settings` 仅对 `enabled && !bypassed` 的 stage 发布 `latency_samples`（否则写 0），与 `compute_latency_samples()` 口径一致；`apply_settings` 同步发布全部 stage 状态。 |
| M9 | 已修复 | `stages/{hpf,agc,limiter,denoise,eq31,gate,polarity}.rs`、`params.rs`、`docs/plan-status.md` | 新增测试：hpf 通带 ±0.5 dB 频响与热改点击、agc/limiter/denoise 热改点击、polarity 关闭后重新启用淡入、eq31 50 Hz +24 dB / 12.5 kHz −24 dB、AtomicHotParams 全字段 roundtrip 断言；重命名 gate 测试；修正 `docs/plan-status.md` 的测试覆盖措辞。 |
| M10 | 已修复 | `stages/polarity.rs` | `update` 收到 `enabled == false` 时把 `gain` 复位为 `1.0`，重新启用时重新 10 ms 淡入；新增测试 `re_enabling_after_disable_fades_in_again`。 |
| M11 | 已修复 | `stages/{hpf,agc,limiter,denoise}.rs` | `HpfStage`/`AgcStage`/`LimiterStage`/`DenoiseStage` 在 `new/update` 内调用 `params.sanitized()`；`AgcStage::recompute` 不再立即 clamp 到 `max_gain`（仅保持 ≥0.1，由逐 hop 斜坡平滑）；`LimiterStage` 的 ceiling 改为逐采样在 hop 内斜坡过渡，修正 `ATTACK_COEFF` 为 `0.9592`（`exp(-1/24)`）；`DenoiseStage` 的 `strength`/`floor_preserve` 在 hop 内线性过渡，热改不跳变。 |
| M12 | 已修复 | `ui/views/shell.rs`、`ui/views/audio.rs` | `on_audio_slider` 在 `sanitized()` 改变值时置 `audio_sliders_dirty` 触发滑块回同步，保存失败也置 dirty；`reorder_audio_stage` 补充注释明确「拖拽项占据目标位置」语义（向上插前、向下插后）。 |

验证（M 修复后）：`cargo fmt --check` 通过；`cargo test -p palmpad-audio` 66 lib + 5 acceptance 通过；`--features dfn` 69 lib + 5 acceptance 通过；`cargo test -p palmpad-desktop` 61 通过；`cargo test -p palmpad-server --features audio` 207 lib + m1–m9 集成通过；`cargo test --workspace`、clippy 与 Windows 交叉检查见 §9。

### 1.3 修复记录（低优先级，2026-12-28）

| 编号（§4） | 状态 | 修改文件 | 修改内容 |
| --- | --- | --- | --- |
| 1. 死代码 | 已删除 | `params.rs`、`stages/denoise.rs` | 删除从未被读取的 `HotParams.enabled` 与 `AtomicHotParams.enabled`（含 `new/store/load` 与测试断言；引擎状态由 `AudioEngine.enabled` 独立持有）；删除无调用者的 `DenoiseStage::has_dfn`。 |
| 3. 未使用字段 | 已修复 | `stages/eq3.rs` | 删除只用于 `update` 内重算的 `Eq3Stage.params` 字段，`update` 改为直接对 `params.sanitized()` 求系数（`new` 路径不变）。 |
| 5. `AudioEngine::reset()` | 已修复 | `lib.rs` | `reset()` 在持有 `dsp` 锁时按当前 `enabled` + `params/guards` 重新计算 `denoise_active`，不再无条件写 `false`；新增测试 `reset_preserves_denoise_active_for_enabled_engine`。 |
| 6. `DfnEngine::reset()` | 已修复 | `dfn.rs`、`stages/denoise.rs` | `DfnEngine::reset()` 改为 `Result<(), String>`：先清空 `noisy`/`enhanced`，重建 tract 失败时返回错误；`DenoiseStage::reset` 据结果置 `dfn_failed` 并停用 DFN（降级到 nnnoiseless），同时清空 dry 延迟缓冲。 |
| 7. DFN 干湿混合梳状滤波 | 已修复 | `stages/denoise.rs` | DFN 路径新增与 wet 算法延迟等长的 dry 延迟线（`dry_delay`/`dry_delay_pos`），`mix_denoised` 改为显式传入对齐后的 dry 与 wet 混合；`install_dfn` 按 `engine.delay_samples()` 分配；新增测试 `dfn_path_aligns_dry_with_wet_delay`（前 3 hop 静音、第 4 hop 对齐输出 0.5）。 |
| 9. 最小化/遮挡仍刷新 | 已修复 | `app.rs` | 30 fps 任务在 `main_window_visible && engine.enabled` 之外，再通过 `main_window` 句柄读取 `window.is_visible()`（GPUI 的 presentation 可见性，覆盖最小化/全遮挡/休眠显示器），不可见时不拉取快照。 |
| 10. `AudioSliders::all()` | 已修复 | `ui/views/audio.rs` | 返回类型由 `Vec<Entity<SliderState>>` 改为 `[Entity<SliderState>; 38]`，初始化路径不再每次堆分配（调用方 `shell.rs` 的 `for` 循环无需改动）。 |
| 2/4 | 已在前序修复 | — | `ws.rs` 空行已在 M 阶段还原；limiter `ATTACK_COEFF` 已在 M11 修正为 `0.9592`。 |
| 8. `AudioMeterSnapshot::default()` | 不修改（已记录） | — | 与 M3 绑定：保留 `Vec<f32>`，`Default` 仅在 `ShellView::new` 构造一次，接受该分配。 |

验证（低优先级修复后）：`cargo fmt --check` 通过；`cargo test -p palmpad-audio` 67 lib + 5 acceptance 通过；`--features dfn` 71 lib + 5 acceptance 通过；`cargo test -p palmpad-desktop` 61 通过；`cargo test --workspace` 41 个 test result 全部 ok；clippy（默认 / `--features audio` / `--features dfn`）无警告；Windows 交叉 `cargo check`（默认与 `dfn`）通过。

## 2. 高优先级问题

### H1. 音频热路径每个 stage 每个 hop 都在加互斥锁

**状态：已修复（见 §1.1）**

- 位置：`crates/palmpad-audio/src/lib.rs:162`、`169-174`、`337-341`
- 证据：`StageAtomicStats::publish`（在 `process_hop_locked` 内、持有 `dsp` 锁时被调用）执行 `self.bypass_reason.lock()`；`bypass_reason()` 也从 UI/HTTP 线程加同一把锁（`lib.rs:194`）。
- 影响：直接违反计划 §2.3 第 2 条「音频热路径严禁 `Mutex::lock()` 阻塞」以及本次审查原则。若 UI 线程正在读 `bypass_reason`（例如当前 30 fps 渲染路径会走到 `debug_snapshot`），音频线程可能被阻塞；每 hop 最多 11 次锁操作。
- 最小修复建议（原地修改，不新增模块）：把 `bypass_reason` 改为无锁原子表示（例如 `AtomicU8` 存原因码 + `AtomicU64` 存超时微秒，或在 `StageGuardState` 中用 `AtomicBool`/`AtomicU8` 编码），`publish` 只做 `store`，`bypass_reason()` 只做 `load`。

### H2. 选择「自定义」预设会清空所有 P2 滤镜参数

**状态：已修复（见 §1.1）**

- 位置：`crates/palmpad-audio/src/params.rs:528-602`（UI 入口 `crates/palmpad-desktop/src/ui/views/audio.rs:574-598`）
- 证据：`apply_preset` 在 `match preset` **之前**无条件重置 `polarity/gate/expander/eq3/eq31/comp/upward` 为默认值；`AudioPreset::Custom => {}` 是空分支，因此点击「自定义」也会执行这些重置。
- 影响：用户在音频页调好噪声门/压缩/EQ 后点「自定义」标签，P2 参数会被静默清空（而 P1 的 HPF/降噪/AGC/Limiter 保持不变），属于用户可见的数据丢失。
- 最小修复建议：`apply_preset` 开头对 `AudioPreset::Custom` 只设置 `self.preset = preset; return;`（或把 P2 重置移入三个具名预设分支）。不改结构体/接口。

### H3. `main_window_visible` 在恢复窗口与启动最小化路径上状态错误

**状态：已修复（见 §1.1）**

- 位置：`crates/palmpad-desktop/src/app.rs:282-305`（`UiEvent::ShowMain`）、`623-642`（`start_minimized`）、`979-980`、`996`、`831`
- 证据：
  - `UiEvent::ShowMain` 对存活窗口调用 `window_ctl::show_and_focus(handle, cx)`，但没有把 `main_window_visible` 置回 `true`；
  - `start_minimized && tray_ready` 分支在 `install_main_window`（已置 `true`）之后直接调用 `window_ctl::hide(main_handle, cx)`，没有把标志置 `false`。
- 影响：关闭到后台再通过托盘/单实例唤醒后，30 fps 电平/频谱刷新任务（`app.rs:831` 判断 `main_window_visible`）永久停止；以 `--minimized` 启动时窗口已隐藏但标志仍为 `true`，后台仍持续 30 fps 拉取快照。
- 最小修复建议：在 `ShowMain` 的存活分支 `show_and_focus` 成功后置 `true`；在 `start_minimized` 分支调用隐藏后置 `false`（或统一走会同步标志的辅助路径）。

### H4. 本地 DeepFilterNet3 模型格式不兼容时不会回退到内置模型

**状态：已修复（见 §1.1）**

- 位置：`crates/palmpad-audio/src/dfn.rs:51-60`
- 证据：`DfnEngine::load` 中 `if let Ok(params) = DfParams::new(&dir) { return Self::from_params(params); }`；`from_params` 会校验 `sr/hop/ch` 并可能返回 `Err`，此时函数直接返回该 `Err`，不会执行后面的 `DfParams::default()` 回退。注释写的是「malformed local model must not disable high-quality denoise」。
- 影响：用户把不兼容（采样率/hop 不匹配）的本地模型放进 `<data_dir>/models/` 后，即使启用 `dfn` 构建，高品质降噪也无法启用，与注释/预期不符。
- 最小修复建议：改为 `if let Ok(params) = DfParams::new(&dir) { if let Ok(engine) = Self::from_params(params) { return Ok(engine); } }` 后再走内置模型回退；保留现有 `Err` 返回语义给调用方做最终失败处理。

## 3. 中优先级问题

### M1. 平行实现与重复代码（违反「优先复用/修改现有代码」）— **大部分已修复（见 §1.2）**

| 重复对象 | 位置 | 说明 / 建议 |
| --- | --- | --- |
| HPF 系数、状态、平滑 | `stages/hpf.rs:11-121` vs `stages/biquad.rs:106-118, 69-95` | `hpf.rs` 重新实现了一套 biquad 系数（与 `biquad::highpass` 相同）、DF-I 状态与 25%/hop 平滑，没有复用 `BiquadCoeffs`/`BiquadState`/`biquad::highpass`。建议把 `HpfStage` 改为持有 `BiquadState` + `current/target: BiquadCoeffs`，删除重复系数/状态代码（原地修改，不新增模块）。 |
| 压缩/扩展/向上压缩核心 | `stages/comp.rs`、`stages/expander.rs`、`stages/upward.rs` | 三个文件几乎逐行复制：相同的字段（`params/env/gain_db/attack_coeff/release_coeff/smooth_coeff`）、相同的 `recompute`、相同的逐采样包络与增益平滑循环，仅静态曲线不同；`CompParams/ExpanderParams/UpwardParams` 字段与 `sanitized()` 也三份复制。建议抽出共用实现（可放在现有 `stages/mod.rs` 或 `biquad.rs` 附近，作为私有辅助），参数结构保留对外 API 不变。 |
| 多段 EQ 平滑 | `stages/eq3.rs:12-14,54-68`、`stages/eq31.rs:20-21,87-102` | `SMOOTH_ALPHA`/`SNAP_EPS`/`step_smoothing` 逻辑重复。建议复用同一平滑辅助（可放在 `biquad.rs`）。 |
| 参数 sanitize | `params.rs:48-477` | 每个 `XxxParams::sanitized` 都是逐字段「非有限值回退 + clamp」的复制粘贴；可用一个小型私有辅助/宏（在 `params.rs` 内）收拢，减少遗漏风险（例如 `HpfStage` 直接构造未 sanitize 的 NaN 问题）。 |
| 原子热参数槽 | `params.rs:683-1015` | `AtomicHotParams` 手工维护约 60 个字段 × `new`/`store`/`load` 三份列表，容易漏字段；建议用内部宏按字段表生成（不改变公开结构）。 |
| 桌面滑块映射 | `ui/views/audio.rs:54-329` | 38 个滑块字段同时维护 `new`、`all`、`apply`（38 分支 if/else）、`sync`（38 项数组）四份平行列表；新增/改名一个滑块需改四处，漏一处会静默失效。建议改为表驱动或宏（仍在 `audio.rs` 内）。 |
| Stage 分发 | `palmpad-audio/src/lib.rs:370-384`、`ui/views/audio.rs:469-484`、`params.rs:1097-1111`、`audio.rs:486-558`、`audio.rs:1679-1691` | 同一组 11 个 `StageKind` 的 `enabled`/标题/摘要/开关分发多次手写。可保留 UI 文案分发表，但 `stage_enabled` 这类纯逻辑应复用（例如在 `AudioSettings`/`StageKind` 上提供统一方法）。 |
| 概览卡片保存逻辑 | `ui/views/overview.rs:905-959` vs `ui/views/audio.rs:1652-1663` | `audio_card` 的两个按钮重新实现了 `store_audio_settings` + 错误处理 + 更新镜像，未复用 `ShellView::commit_audio_settings`（已是 `pub`）。建议直接调用后者。 |
| 测试辅助 | `stages/{gate,comp,expander,upward,polarity,eq3,eq31}.rs` 测试模块 | `sine`/`max_delta`/`measured_gain_db` 在多个测试模块重复定义；可复用（测试代码同样适用最小改动原则）。 |

### M2. `chain` 默认值与 sanitize 语义偏离计划 — **已修复（见 §1.2）**

- 位置：`crates/palmpad-audio/src/params.rs:506`、`606-635`；`plan.rs:63-71`
- 证据：计划 §2.5 规定 `AudioSettings.chain` 默认 `[Hpf, Denoise, Agc, Limiter]`；实现默认 `StageKind::ALL.to_vec()`（11 项），且 `sanitized()` 会把缺失的 stage 全部追加到链尾，导致链永远包含 11 项、无法表达「只启用/只排序子集」。`AudioPlan::default().chains` 仍写的是 4 项 `hpf/denoise/agc/limiter`，与 `AudioSettings` 默认不一致。
- 影响：与计划不符；旧配置（4 项链）加载后会被扩成 11 项（P2 阶段虽默认关闭，行为不变，但 `chain` 语义已改变）；`plan.rs` 与 `params.rs` 默认数据互相矛盾。
- 建议：先确认 `chain` 语义（「全部 11 阶段排序」还是「启用子集」），再统一 `AudioSettings::default()`、`sanitized()` 与 `AudioPlan::default()`；这属于接口/持久化语义变更，按原则先确认再改。

### M3. `AudioMeterSnapshot` 频谱字段用 `Vec<f32>` 而非计划规定的 `[f32; 64]` — **保留 Vec（已记录，见 §1.2）**

- 位置：`crates/palmpad-audio/src/meter.rs:24-25`、`lib.rs:621-622`
- 证据：计划 §2.5 定义为 `spectrum_pre: [f32; 64]` / `spectrum_post: [f32; 64]`；实现为 `Vec<f32>`，`meter_snapshot()` 每次 `.to_vec()` 分配，`AudioMeterSnapshot::default()` 也分配；桌面 30 fps 每帧再 `clone()` 一次（`audio.rs:395`）。
- 影响：非热路径，但 30 fps UI 路径持续堆分配；与计划类型不一致。建议改为固定数组（同步调整 `Default` 与调用方，或确认接受 Vec 作为设计决策）。

### M4. `audio_fx` 未在 WebSocket 握手初始化区推送；广播仅在状态变化时发生 — **部分修复（广播已含 latency；握手推送因固定测试契约回退，见 §1.2）**

- 位置：`crates/palmpad-server/src/ws.rs:298-360`（无 `audio_fx` 推送）、`ws.rs:1029-1043`、`state.rs:1206-1220`
- 证据：计划 P1 要求 `ws.rs` 第 298–360 行初始化推送区推送 `Config { key: "audio_fx", ... }`；实现改为：手机连接后发送 `config telemetry`（`web/src/lib/client.ts:482`），服务端在 telemetry 回复中附带 `audio_fx`（`ws.rs:1032-1035`），并新增 `config key == "audio_fx"` 查询回复。`configure_settings` 仅在 `(enabled, denoise_active)` 变化时广播（`state.rs:1215-1220`），而非计划要求的每次同步都广播。
- 影响：现有手机端在连接后会收到（依赖 telemetry 请求）；但任何不发送 telemetry 的客户端收不到初始状态；`latency_ms` 变化（如 DFN 开关）不会触发广播。测试 `telemetry_and_audio_fx_config_requests_include_audio_fx` 只覆盖 telemetry/audio_fx 请求，不覆盖握手推送。
- 建议：确认是否按计划在握手区补一次 `audio_fx` 推送；若保持现状，至少在测试/文档中明确依赖 telemetry 请求，并决定广播条件是否包含 `latency_ms`。

### M5. DFN 模型导入/下载流程缺失，且默认回退内置模型 — **未修复（待产品确认）**

- 位置：`crates/palmpad-audio/src/dfn.rs:51-60`、`crates/palmpad-desktop/src/ui/views/audio.rs:1013-1070`、`runtime.rs:462-465`
- 证据：计划 P2 写「模型放 `<data_dir>/models/`，本地导入或用户显式点击下载，超预算自动降级回 nnnoiseless」；实现只提供本地目录提示（把 4 个文件放入 `<data_dir>/models/DeepFilterNet3`）与内置模型回退（`deep-filter-rt` 内嵌 8.3 MB 模型），没有「导入」按钮或显式下载按钮/流程。
- 影响：功能可用但未完成计划中的显式导入/下载交互；内置模型使「必须本地放模型」的约束失效（无网络行为，符合「不静默联网」，但属于设计偏差）。需确认是否接受内置回退 + 仅手动放文件，或补 UI 导入/下载。

### M6. `dfn` feature 的 MSRV 与 workspace 声明冲突 — **已记录（见 §1.2）**

- 位置：根 `Cargo.toml:22`（`rust-version = "1.89"`）、`Cargo.lock:2005-2009`
- 证据：`deep-filter-rt 0.2.1` 的 `Cargo.toml` 声明 `rust-version = "1.96"`（本机 rustc 1.101 可构建；CI 使用 `dtolnay/rust-toolchain@stable`）。
- 影响：启用 `--features dfn` 时实际最低 Rust 版本被抬高到 1.96，与 workspace 的 1.89 声明不一致；在 1.89–1.95 工具链上 `dfn` 构建会失败（默认构建不受影响，因为可选依赖不参与编译）。建议：要么在 `palmpad-audio/Cargo.toml`/文档注明 `dfn` 需要 1.96，要么在确认后调整 workspace MSRV/固定工具链；属于依赖/配置决策，先确认。

### M7. 30 fps 渲染路径每帧拉取完整调试快照并克隆大对象 — **已修复（见 §1.2）**

- 位置：`crates/palmpad-desktop/src/ui/views/audio.rs:394-400`
- 证据：`render()` 每次（30 fps 定时器 `cx.notify()` 触发）调用 `audio_debug_snapshot()`：内部 `try_lock` 一次 `dsp`，并对 11 个 stage 各构造 `String`（`lib.rs:626-668`），还读取 `bypass_reason` 互斥锁（与 H1 同一把锁）；同时每帧 `settings.clone()`（含 `plan` 与 `extra` map）和 `meter.clone()`（两个 `Vec`）。
- 影响：UI 线程每帧分配 + 与音频线程争用 `bypass_reason` 锁；与 H1 叠加会放大风险。建议：调试快照只在进入音频页/手动刷新/低频（如 1 s）时拉取，或缓存上一次快照；渲染路径复用引用/轻量字段。

### M8. 每 stage 延迟无条件发布，与总延迟口径不一致 — **已修复（见 §1.2）**

- 位置：`crates/palmpad-audio/src/lib.rs:337-341` vs `360-367`
- 证据：`process_hop_locked` 对全部 11 个 stage 无条件写入 `latency_samples`；而 `compute_latency_samples()` 只累加 `enabled && !bypassed` 的 stage。
- 影响：`/debug/audio` 中禁用/旁路 stage 仍显示自身固有延迟，可能与 `latency_samples` 总计不一致（例如 Denoise 关闭时仍显示 480）。建议：仅在 stage 实际运行时发布延迟（或把语义明确为「固有延迟」并在文档/UI 标注）。

### M9. 测试覆盖与验收声明缺口 — **已修复（见 §1.2）**

- 证据（对照计划 P2 验收「每个 stage 具备阈值/时间常数/频响（±0.5 dB）合成信号单测；热改参数无爆音」）：
  - `stages/hpf.rs` 只有 1 个 RMS 衰减/通过测试，没有 ±0.5 dB 频响测试，也没有热改参数无爆音测试；且它测的是 `hpf.rs` 自有实现（与 `biquad::highpass` 重复）。
  - `stages/agc.rs`、`stages/limiter.rs`、`stages/denoise.rs` 没有热改参数/相邻采样跳变测试；`denoise.rs` 无频响/阈值测试（模型类阶段可接受，但应在文档中说明）。
  - `stages/polarity.rs` 有首次启用淡入测试，但没有覆盖「关闭后重新启用」路径（见 M10）。
  - `stages/eq31.rs` 只测 1 kHz/100 Hz/10 kHz 单点与 1 kHz 热改，未覆盖最低/最高频段 ±24 dB 与多段叠加；`eq3.rs` 未测热改后稳态收敛精度。
  - `stages/gate.rs:185` 测试名 `attack_time_constant_is_25ms_default` 与实际 30 ms 参数不一致（仅命名问题）。
  - `docs/plan-status.md` 追加段写「Each stage has synthetic-signal unit tests for thresholds, time constants and frequency response (±0.5 dB) plus adjacent-sample click detection」，与上述实际覆盖不符，属于文档过度声明。
- 建议：按需补齐缺失测试，或修正文档措辞；不改变生产代码结构。

### M10. 极性反转关闭后重新启用没有淡入 — **已修复（见 §1.2）**

- 位置：`crates/palmpad-audio/src/stages/polarity.rs:32-50`
- 证据：`process` 首次从 `gain=1.0` 渐变到 `-1.0` 后固定为 `-1.0`；关闭时 stage 不再被调用（`gain` 保持 `-1.0`），再次启用时 `prev = -1.0`、`target = -1.0`，直接整段反相，可能产生点击。`update`/`new` 忽略 `PolarityParams`。
- 建议：在 `update` 收到 `enabled == false` 时（或 `reset`/启用状态切换时）把 `gain` 复位为 `1.0`，重新启用时重新淡入。

### M11. 参数 sanitize 边界不一致；AGC 热改可能跳变 — **已修复（见 §1.2）**

- 位置：`stages/hpf.rs:29-55`、`stages/agc.rs:16-39`、`stages/limiter.rs:14-29`、`stages/denoise.rs:38-60` vs `stages/{gate,comp,expander,upward}.rs`
- 证据：`Gate/Comp/Expander/Upward` 在 `new/update` 内调用 `params.sanitized()`；`Hpf/Limiter/Agc/Denoise` 不调用，依赖上游 `AtomicHotParams::store` 先 sanitize。`HpfStage::new`/`LimiterStage::update` 对 NaN 无防护（`clamp` 对 NaN 返回 NaN，会产出 NaN 系数/天花板，触发 `HopGuard` 旁路）。另外 `AgcStage::recompute`（`agc.rs:38`）在 `update` 时直接 `self.gain = self.gain.clamp(0.1, self.max_gain)`，随后 `process` 的 `prev_gain` 已等于新值，降低 `max_gain` 时增益瞬间跳变而非按 hop 平滑。
- 建议：统一在 `new/update` 内 sanitize（复用 `XxxParams::sanitized`，不新增抽象）；AGC 在 `update` 时保留当前 `gain` 由 `process` 的 hop 斜坡平滑到新上限。

### M12. 滑块/保存失败与拖拽排序的细节不一致 — **已修复（见 §1.2）**

- 位置：`crates/palmpad-desktop/src/ui/views/shell.rs:532-565`、`ui/views/audio.rs:1652-1663`、`1696-1712`
- 证据：
  - `on_audio_slider` 在 `Change` 时 `audio.sanitized()` 后写回镜像，但滑块实体本身保持用户拖到的值；若 sanitize 改变值（如噪声门 `open < close` 被提升到 `close`），滑块位置与标签/持久化值不一致，且不会触发 `audio_sliders_dirty` 重新同步。
  - `commit_audio_settings` 保存失败时只更新 `self.error`，不回滚已移动的滑块实体。
  - `reorder_audio_stage` 先 `remove` 再按原 `to_index` `insert`：向上拖放到目标行是「插到目标前」，向下拖放是「插到目标后」，语义方向依赖；与「上下移动」按钮的 `swap` 语义也不同。
- 建议：确认期望交互后统一；最小改动可在 sanitize 值变化时置 `audio_sliders_dirty = true`，失败时同步滑块实体；排序统一为「插入到目标位置」的明确语义。

## 4. 低优先级 / 清理项

1. **死代码**：`HotParams.enabled`（`params.rs:641`、`940` 赋值）从未被读取，引擎使用独立的 `AudioEngine.enabled`；`DenoiseStage::has_dfn`（`denoise.rs:73-76`）无调用者。建议确认后删除（见删除候选清单）。**（已按用户指示删除 `HotParams.enabled`/`AtomicHotParams.enabled` 与 `has_dfn`，见 §1.3）**
2. **无关格式改动**：`crates/palmpad-server/src/ws.rs:355-357` 删除了 `finish_session` 中一个空行，与音频功能无关，建议还原以保持最小 diff。**（已还原，见 §1.2 验证）**
3. **未使用参数/字段**：`ui/views/audio.rs:560` `master_card(_shell, ...)`、`1850-1905` `advanced_card(shell, window, ...)` 中 `let _ = window;`、`1303` `eq31_editor(_window, ...)`；`Eq3Stage.params` 仅用于 `update` 内重算，可局部化（非必须）。**（`master_card`/`advanced_card` 等未使用参数已随 M7 清理；`Eq3Stage.params` 字段已删除，见 §1.3）**
4. **数值小问题**：`stages/limiter.rs:32` `ATTACK_COEFF: f32 = 0.9585` 注释为 `exp(-1/(0.0005*48000))`，实际 `exp(-1/24) ≈ 0.95919`（约 0.07% 偏差，仅影响起音时间常数的精确性）。**（已随 M11 修正为 `0.9592`）**
5. **`AudioEngine::reset()`**（`lib.rs:695`）无条件把 `denoise_active` 置 `false`，即使引擎仍启用且降噪开启；下一次 `process_hop` 才恢复，短窗口内 `audio_fx` 可能误报。**（已修复，见 §1.3）**
6. **`DfnEngine::reset()`**（`dfn.rs:111-117`）重建失败时静默忽略，状态未清空；可返回/记录错误或至少保留 `noisy`/`enhanced` 清零。**（已修复：返回 `Result` 并由 `DenoiseStage::reset` 降级，见 §1.3）**
7. **`DfnEngine` 降级路径的混合**：DFN 有效时 `mix_denoised` 在 `floor_preserve > 0` 时把未延迟的 dry 与延迟 30 ms 的 wet 混合，可能产生梳状滤波；建议确认 DFN 模式下是否应将 `floor_preserve` 作用于延迟后的 dry 或忽略。**（已修复：dry 按算法延迟对齐，见 §1.3 与 §8 #13）**
8. **`AudioMeterSnapshot` 默认值**（`meter.rs:28-43`）每次 `Default` 分配两个 `Vec`；改为固定数组后可消除（与 M3 一并处理）。**（不修改：与 M3 绑定保留 `Vec`；`Default` 仅在 `ShellView::new` 构造一次，接受该分配，见 §1.3）**
9. **`main_window_visible` 只跟踪隐藏/恢复**：窗口最小化（非隐藏）时仍视为可见，30 fps 任务继续运行；如需要严格按「窗口可见」可再细化（非必须）。**（已修复：30 fps 任务补充 `window.is_visible()` 判断，见 §1.3）**
10. **`AudioSliders::all()`**（`audio.rs:147-188`）每次调用构造 `Vec` 并 clone 38 个 `Entity`，仅初始化时调用一次，可接受但可改返回迭代器/数组。**（已修复：返回 `[Entity<SliderState>; 38]`，见 §1.3）**

## 5. 与审查原则的对照

符合项：

- 主题修复是在原 `theme.rs` 内重构（把映射提取为 `apply_palette`），未新增平行主题模块；已有 `palette_maps_component_tokens_for_both_modes` 测试。
- `overview.rs`、`shell.rs`、`app.rs`、`assets.rs`、`server` 均为原文件内修改，新增 UI 页 `audio.rs` 与 `audioFx.ts` 是计划 P1/P2 明确要求的文件。
- 默认 feature 仍为纯 Rust、零系统 C 库依赖；`deny.toml` 允许列表与计划一致。
- 热路径零堆分配测试通过；`PROTOCOL_VERSION` 保持 6；新代码未引用 `PureVox`。
- 除 H1–H4 与中优先级修复外未改动其他代码/字段/接口；H1 在 `StageAtomicStats` 内用原子字段替换了 `Mutex` 字段（见 §1.1）；M1 删除/合并了 `hpf.rs` 自有 biquad、三个动态处理器重复核心、重复 `stage_enabled`/`sanitized` 逻辑（见 §1.2）。

违反/需确认项：

- 新增依赖 `deep-filter-rt`、`ndarray`（计划 P2 授权了 DeepFilterNet3，但按你的规则「新增依赖先列计划和影响，等确认」，需明确确认；且 `deep-filter-rt` 抬高 MSRV 到 1.96，见 M6；已在 `palmpad-audio/Cargo.toml` 注明）。
- 平行实现/复制粘贴：M1 已修复大部分；**仍未做**：`AtomicHotParams` 字段表宏、38 滑块四份列表表驱动、测试辅助跨文件去重（见 §1.2）。
- 热路径锁：H1（已修复，见 §1.1）。
- 计划偏差：M2（已统一为 11 项并同步 `plan.rs`）、M3（保留 `Vec` 并记录，受 `serde_core` ≤32 数组限制）、M4（广播已含 `latency_ms`；握手推送因固定测试契约未加，仍依赖 telemetry/`audio_fx` 请求）、M5（DFN 导入/下载缺失与内置回退，**待确认**）、M6（MSRV 已注明）、M9（测试已补，文档措辞已修正）。
- 顺手/无关改动：`ws.rs` 空行已还原；`docs/plan-status.md` 为审查前追加的状态文档（属于额外交付物，非代码，已修正测试覆盖措辞）。
- 已按用户指示删除 `HotParams.enabled`/`AtomicHotParams.enabled` 与 `DenoiseStage::has_dfn`（私有内部项、无外部调用，见 §1.3）；H1 的 `Mutex` 字段已随高优先级修复替换；M1 的重复实现已在改造后删除。

## 6. 建议的最小修复顺序（H1–H4 与中优先级可执行项已执行）

1. ~~H1：`StageAtomicStats.bypass_reason` 改无锁原子（原地修改 `lib.rs`/`stage.rs`）。~~（已修复，见 §1.1）
2. ~~H2：`apply_preset(Custom)` 改为不重置 P2 参数（`params.rs` 一处）。~~（已修复，见 §1.1）
3. ~~H3：`ShowMain`/`start_minimized` 同步 `main_window_visible`（`app.rs` 两处）。~~（已修复，见 §1.1）
4. ~~H4：`DfnEngine::load` 本地模型校验失败也回退内置模型（`dfn.rs` 一处）。~~（已修复，见 §1.1）
5. ~~M1：`hpf.rs` 复用 `biquad.rs`；comp/expander/upward 共用 `DynamicsCore`；`stage_enabled`/`sanitized` 去重；`overview.rs` 复用 `commit_audio_settings`。~~（已执行；`AudioSliders` 表驱动与 `AtomicHotParams` 宏改造未做，见 §1.2）
6. ~~M2/M4/M6/M7/M8/M10/M11/M12：已按最小改动执行（M4 握手推送回退、M3 保留 Vec、M5 待确认，见 §1.2）。~~
7. ~~M9：已补测试并修正 `docs/plan-status.md` 表述。~~
8. ~~低优先级可执行项：死代码删除、`Eq3Stage.params`、`AudioEngine::reset`、`DfnEngine::reset`、DFN 干湿对齐、窗口可见性、`AudioSliders::all`。~~（已修复，见 §1.3）
9. 剩余待确认：M3（固定数组或接受 Vec）、M5（DFN 导入/下载 UI 与内置回退）、M1 剩余表驱动、§4 第 8 项（与 M3 绑定）。

## 7. 删除候选清单（部分已随中优先级改造执行）

| 候选 | 位置 | 理由 | 状态 |
| --- | --- | --- | --- |
| `HotParams.enabled` | `crates/palmpad-audio/src/params.rs:641`（赋值 `940`） | 从未被读取，与 `AudioEngine.enabled` 重复 | 已删除（含 `AtomicHotParams.enabled`，见 §1.3） |
| `DenoiseStage::has_dfn` | `crates/palmpad-audio/src/stages/denoise.rs:73-76` | 无调用者的 `pub fn` | 已删除（见 §1.3） |
| `ws.rs` 空行删除 | `crates/palmpad-server/src/ws.rs:355-357` | 与音频无关的格式改动 | 已还原 |
| `hpf.rs` 重复系数/状态/平滑实现 | `crates/palmpad-audio/src/stages/hpf.rs:11-121` | 与 `biquad.rs` 平行实现 | 已改为复用 `biquad` 并删除旧实现 |
| `overview.rs` 重复保存逻辑 | `crates/palmpad-desktop/src/ui/views/overview.rs:905-959` | 与 `commit_audio_settings` 重复 | 已改为调用现有方法并删除重复分支 |
| `comp/expander/upward` 重复核心 | `stages/{comp,expander,upward}.rs` | 三份复制 | 已合并为 `stages::DynamicsCore` |
| 重复 `stage_enabled` 分发 | `lib.rs`、`audio.rs`、测试辅助 | 三份重复 | 已统一为 `AudioSettings::stage_enabled` / `HotParams::stage_enabled` |

> 说明：`HotParams.enabled`/`AtomicHotParams.enabled`/`has_dfn` 已在用户指示修复低优先级问题时删除（均为私有内部项、无外部调用）；其余改造类重复实现已先改造调用方再删除旧代码。
>
> 已执行的相关内部删除：修复 H1 时删除了 `StageAtomicStats.bypass_reason: Mutex<Option<StageError>>` 字段（同一结构体内替换为原子编码字段，属于高优先级修复的原地修改，非独立删除项）。

## 8. 未授权设计决策清单（需确认）

| # | 决策 | 位置 | 影响 | 选项 |
| --- | --- | --- | --- | --- |
| 1 | `AudioSettings.chain` 默认改为全部 11 个 stage，且 `sanitized()` 强制补齐全部 stage | `params.rs:506,606-635`；`plan.rs:63-71` | 与计划默认 `[Hpf,Denoise,Agc,Limiter]` 不符；旧配置链被扩展；`plan.rs` 默认仍是 4 项 | **已按「chain 始终 11 项排序」统一 `plan.rs`（见 §1.2 M2）**；如要恢复 4 项子集语义需另行确认 |
| 2 | `AudioMeterSnapshot.spectrum_*` 用 `Vec<f32>` 而非计划 `[f32; 64]` | `meter.rs:24-25`、`lib.rs:621-622` | 30 fps UI 路径分配；类型偏离计划 | **保留 Vec 并记录偏差**（`serde_core` 仅支持 ≤32 数组，见 §1.2 M3） |
| 3 | `dfn` 使用 crate 内嵌模型作为缺省回退，本地模型仅手动放文件，无导入/下载 UI | `dfn.rs:51-60`、`audio.rs:1013-1070` | 计划要求「模型放 `<data_dir>/models/`，本地导入或用户显式点击下载」；内置 8.3 MB 模型增大 dfn 构建产物 | **待确认**：A. 补本地导入/显式下载流程并确认是否保留内置回退；B. 明确接受当前方案并更新计划/文档 |
| 4 | 新增 `deep-filter-rt 0.2.1` + `ndarray 0.17` 依赖，`deep-filter-rt` MSRV 1.96 vs workspace 1.89 | 根 `Cargo.toml:58-63`、`Cargo.lock:2005+`、`Cargo.toml:22` | 默认构建不编译，但启用 `dfn` 需 Rust ≥1.96；Cargo.lock +836 行 | 依赖确认仍未变更；**已在 `palmpad-audio/Cargo.toml` 注释说明 MSRV（见 §1.2 M6）**；是否更新 workspace `rust-version`/CI 待确认 |
| 5 | `audio_fx` 通过 `telemetry`/`audio_fx` 请求回复下发，不在 WS 握手初始化区推送；`configure_settings` 仅状态变化时广播 | `ws.rs:298-360,1029-1043`、`state.rs:1215-1220` | 偏离计划 P1 明确要求；依赖手机发送 telemetry；`latency_ms` 变化不广播 | **部分已修**：广播已含 `latency_ms`；握手推送尝试后因 m1–m9 固定初始 Config 数量回退（见 §1.2 M4）；是否调整测试契约/计划待确认 |
| 6 | 主题修复扩展为映射全部 `ThemeColor` token（约 170 行） | `theme.rs:254-355` | 超出「仅修滚动条」的最小范围，但解决同类控件不跟随主题问题 | 确认保留全量映射（推荐）或收敛到仅滚动条相关 token |
| 7 | `StageAtomicStats.bypass_reason` 使用 `Mutex` 并在热路径每 hop 加锁 | `lib.rs:162,169-174` | 违反计划 §2.3 无阻塞锁约束 | **已按用户指示修复（H1，见 §1.1）** |
| 8 | `deny.toml` 已落地但未在 CI 中注明/接入许可门禁 | `deny.toml`；`.github/workflows/` 未改 | 计划 P0 要求「在 CI 中注明许可门禁」；按规则 CI 变更需先确认 | 确认是否补 CI 说明/检查（配置变更） |
| 9 | `docs/plan-status.md` 追加 P1/P2 状态段，并声明「每个 stage 均有阈值/时间常数/频响 ±0.5 dB 与热改无爆音测试」 | `docs/plan-status.md` 末尾 | 与实际测试覆盖不完全一致（见 M9） | **已修正措辞并补齐测试（见 §1.2 M9）** |
| 10 | `app.rs` 新增 `main_window_visible` 标志与 30 fps 定时任务（计划要求 30 fps 任务，但标志语义由实现自行决定） | `app.rs:94,817-856,979-996` | 当前在 ShowMain/start_minimized 路径状态错误（H3） | **已按用户指示修复（H3，见 §1.1）** |
| 11 | `ws.rs` 删除 `finish_session` 空行 | `ws.rs:355-357` | 与任务无关的 diff | **已还原** |
| 12 | 桌面 `AudioSliders` 在 `ShellView::new` 预创建 38 个滑块实体并常驻 | `audio.rs:54-329`、`shell.rs:368-379` | 内存/初始化成本固定；计划未规定创建时机 | 确认接受（简单直接）或改为按需创建；`all()` 已改为返回固定数组（见 §1.3） |
| 13 | DFN 路径新增与算法延迟等长的 dry 延迟线（1440 samples / 30 ms），`floor_preserve` 改为与对齐后的 dry 混合 | `stages/denoise.rs`（`dry_delay`/`delayed_dry`/`mix_denoised`） | 消除 dry 与延迟 wet 混合的梳状滤波；代价是 DFN 模式下 `strength < 1` 的干声也被延迟 30 ms（与该 stage 已上报的 `latency_samples` 一致） | 接受对齐（推荐）或改为 DFN 模式下忽略 `floor_preserve`/保持原混合 |
| 14 | 30 fps 刷新条件在 `main_window_visible` 之外补充 `window.is_visible()`（GPUI presentation 可见性） | `app.rs`（30 fps 任务） | 最小化/全遮挡/休眠显示器时停止拉取快照；Wayland 合成器不支持 `suspended` 时不会报告 `Hidden`，行为退化为原状 | 接受（推荐）或仅以 `main_window_visible` 判断 |

## 9. 本次审查执行的验证

审查阶段（修复前）、H1–H4 修复后、M1–M12 修复后与低优先级修复后均已复核；以下为**低优先级修复后**结果：

- `cargo fmt --check`：通过
- `cargo clippy --workspace --all-targets`、`cargo clippy -p palmpad-server --features audio --all-targets`、`cargo clippy -p palmpad-audio --features dfn --all-targets`：通过（无警告）
- `cargo test --workspace`：全部通过（41 个 test result ok，含 1 个 ignored 既有测试）
- `cargo test -p palmpad-audio`：67 lib + 5 acceptance 通过（H 修复新增 `stage_atomic_stats_encode_bypass_reason_without_mutex`；M 修复新增 hpf 频响/点击、agc/limiter/denoise 点击、polarity 重新启用淡入、eq31 极端频段、AtomicHotParams 全字段 roundtrip 等；低优先级修复新增 `reset_preserves_denoise_active_for_enabled_engine`）
- `cargo test -p palmpad-audio --features dfn`：71 lib + 5 acceptance 通过（含 DFN 延迟/有限值冒烟测试与 `dfn_path_aligns_dry_with_wet_delay`）
- `cargo test -p palmpad-desktop`：61 通过
- `cargo test -p palmpad-server --features audio`：207 lib + m1–m9 集成通过（验证了 `audio_fx` 握手推送回退后的契约稳定）
- `cd web && npm run check && npm test && npm run build`：0 errors / 380 tests 通过 / 构建通过（修复未触及 web，结果沿用）
- `cargo check -p palmpad-audio --target x86_64-pc-windows-gnu`（默认与 `--features dfn`）：通过
- `grep -ri purevox`（新代码范围）：无引用；`temp/PureVox/` 未读取/未改动
- `PROTOCOL_VERSION` 未修改（仍为 6）
- `ws.rs` 的 `finish_session` 空行已还原（diff 中不再包含该无关改动）
