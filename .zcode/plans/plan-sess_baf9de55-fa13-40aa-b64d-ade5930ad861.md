# PhoneMic-RS 手机端收敛：应用切换 + 笔记本触摸板 + 常驻遥测 HUD

## Context

手机端现在是 8 个 tab 的 PWA（文本/遥控/文件/剪贴板/预览/音频/识别/面板），其中识别没有真实引擎、预览在 Wayland 抓不到、面板只能手改 JSON、音视频只做过合成验证；文件共享本轮暂时不用。产品真正要的是“手机输入法说话 → 电脑上屏”，加上“手机当遥控/触摸板”和“电脑声音实时听”。

本轮：把手机端收敛成**单屏 + 全屏触摸板**；解决**双击放大页面**；把触摸板做成**接近笔记本触摸板**的手感；用**应用绑定**替代窗口枚举（axonkey 已验证的路线，GNOME Wayland 兼容性最好）。现有的延迟、帧数、字节数等遥测**不删除**，改为**常驻、半透明、实时、只读、不抢交互**的 HUD，两种形态可配置（默认全屏淡字水印）。文件共享只隐藏入口、实现全部保留。

---

## A. 要做的功能

1. **语音/文字输入**：不变（手机输入法 → `text_commit` → 电脑上屏）。
2. **应用快捷切换（新）**
   - PC 自动发现应用（Linux `.desktop`、Windows 开始菜单 `.lnk`、macOS `/Applications`），在 PC 壳里勾选；手机只收到 `{id, name}`。
   - 手机主页输入框上方一排应用按钮；点击 = `app_activate{id}`，PC 执行“已有窗口提到前台，没有就启动”。文字照常去当前前台。
   - 手机只能传 PC 注册过的 id，不能传路径或命令。
   - 已知限制：应用级而非窗口级；Wayland 上 GApplication 类应用会激活已有窗口，Firefox/Chrome 这类会新开窗口。
3. **全屏笔记本触摸板（改造）**
   - 进遥控屏即全屏（`position: fixed` 覆盖层 + 顶部窄工具栏：键盘、退出）。
   - 手势：单指移动（速度加速度）、轻点左键、长按右键、双击后按住拖拽、双指滚动（纵+横）+ 惯性、双指轻点右键、捏合缩放、三指轻点中键、三/四指滑动映射 Alt+Tab / Alt+←→。
   - 手感：客户端亚像素余量、`getCoalescedEvents()` 保真采样、灵敏度/加速度/惯性由 PC `config` 下发；`event.width/height` 尽力做掌拒。
4. **键盘（精简）**：保留修饰键、F 键、方向键/导航页；删掉字母页。
5. **电脑系统音频**：保留现有 Linux（PipeWire/Pulse）采集，补抖动缓冲、欠载淡入淡出、覆盖率与欠载计数。Windows/macOS 采集不在本轮。
6. **常驻遥测 HUD（新，替代原“开发信息”）**
   - 半透明、常驻、实时（约 5–10 Hz）、只读、`pointer-events: none`，不占布局、不挡点按。
   - 两种形态，**PC 端可配置，默认“全屏淡字水印”**：`watermark`（全屏低透明度文字背景）/ `strip`（顶部细条，透明度更高）。
   - 主行用人话显示：连接状态、延迟 ms、音频已收帧/字节/欠载/覆盖率、上屏方式、输入注入后端、指针/按键/上屏事件计数；第二行小字保留仍存在的 `PHONEMIC_*` 变量名（如 `PHONEMIC_TEXT_MODE`、`PHONEMIC_AUDIO_DEVICE`）。
   - 断线时同一区域显示连接方法（扫码/地址/令牌），即原“已连接说明卡”的常驻版本，不再占一张卡片。
   - 被删功能（识别/预览/剪贴板）的 `PHONEMIC_*` 变量随功能一起不存在，HUD 不再展示它们。
   - 进全屏触摸板时 HUD 仍常驻。
7. **全局触摸默认行为**：禁用双击缩放、捏合缩放、长按菜单、文字选中（输入框除外）；保留正常点按与滚动。
8. **文件共享**：只隐藏手机入口，代码与协议全部保留（见 C）。

## B. 删除的功能

- **音频识别（ASR）**：`crates/phonemic-asr` 整个 crate、6 个消息、`web/src/lib/uplink.ts`、识别 tab、`tests/m3_asr.rs`、`asr` scope、文档。
- **预览**：`phonemic-media` 的 capture/synthetic preview、4 个消息、`web/src/lib/preview.ts`、预览 tab、`tests/m3_media.rs`、`preview` scope、`image` 依赖。
- **剪贴板控制面**：tab、3 个消息、变化推送、`clipboard_read/write` scope、桌面壳勾选项。**不删** `InputBackend` 的剪贴板原语——默认粘贴模式依赖它们。
- **面板**：tab、`panels.rs`、2 个消息、`m2_panels.rs`；`commands`/`dictionary` 保留。
- **摇杆**：UI、`joystick.ts` 与对应测试。
- **屏幕键盘字母页**。
- **8 个 tab 的底部导航**。
- **不删除**：延迟/帧数/字节数等遥测采集与显示——改为 HUD（见 A.6）。
- **协议版本**：`PROTOCOL_VERSION` 从 1 升到 2（旧缓存页会收到明确的 `unsupported`）。

## C. 隐藏但保留：文件共享/发送

- 手机端去掉“文件”tab 和输入框旁的“+”，不保留隐藏入口。
- 保留：`transfer.rs`、`share.rs`、`file_*` 全部消息、`files` scope、`m2_download.rs` 与相关测试、`client.ts` 的 `uploadFile/downloadFile/listSharedFiles`、`PHONEMIC_DOWNLOAD_DIR`/`PHONEMIC_SHARE_DIR`、桌面壳现有设置。
- 文档标注“已隐藏、实现保留”，防止以后被当死代码清掉。

## D. 实施计划（按依赖顺序）

### Phase 1：删除与协议收敛

1. `crates/phonemic-core/src/protocol.rs`：删除 ASR/预览/剪贴板/面板的结构与变体（`protocol.rs:414-590`、`608-657`），保留 `Config`；升 `PROTOCOL_VERSION`。
2. `crates/phonemic-server`：
   - `media.rs` 只留 `stream_audio`（`:164-306`），删 `stream_preview`、`stream_asr`、`ws_media` 的预览/ASR 分支；
   - `state.rs` 删 preview/asr 字段与 ticket 类型；
   - `ws.rs` 删 `PreviewStart/Stop`、`AsrStart/Stop`、剪贴板 arm（`:412-505`）、`PanelList` 与 `MacroRun`（`:264-289`、`:686-727`）；
   - `panels.rs` 删除，`lib.rs:14,44,68,153-161` 移除导出/路由/handler；
   - `devices.rs:5-21` scope 表删 `preview/asr/clipboard_read/clipboard_write`，保留 `text/pointer/files/audio/commands`；
   - `diagnostics.rs` 去掉 panels/audio_feature 字段。
3. 依赖：workspace 与 `phonemic-server`/`phonemic-cli`/`apps/desktop` 移除 `phonemic-asr`；`phonemic-media` 移除 `image` 与预览函数。
4. Web：删 `uplink.ts`、`preview.ts`、`clipboard.ts`、`joystick.ts`；`App.svelte` 删对应 tab 分支与导航；`client.ts` 删 preview/ASR/clipboard/panel 的请求与分发（保留音频与文件）；`cross-language.test.ts` 删对应段。**保留延迟、音频帧/字节等回调与计数**，供 HUD 使用。
5. 桌面壳：删剪贴板设置卡与 `clipboard_*` 命令；`main.js:4-14` SCOPES 标签同步。
6. 测试：删 `m3_asr.rs`、`m3_media.rs`、`m2_panels.rs`；`m3_audio.rs` 保留音频部分；`m2_session.rs` 去掉剪贴板段、保留文件段。
7. 文档：删 `docs/asr.md`；同步 `docs/protocol.md`、`docs/security.md`、`README.md`、`docs/plan-status.md`、`docs/m2-status.md`、`docs/m3-status.md`。

### Phase 2：页面默认手势 + 单屏布局 + 常驻 HUD

1. `web/index.html:5`：viewport 增加 `user-scalable=no, maximum-scale=1`（保留 `viewport-fit=cover, interactive-widget=resizes-content`）。
2. `web/src/app.css`：`html, body { touch-action: manipulation; -webkit-text-size-adjust: 100%; }`；全局 `-webkit-touch-callout: none; user-select: none;`，`textarea, input` 恢复 `user-select: text`；触摸板/全屏层 `touch-action: none`。
3. `web/src/main.ts`：iOS `gesturestart` + `preventDefault` 兜底捏合；可选 `dblclick` 兜底。
4. `web/src/App.svelte`：`Tab` 改为 `screen: "home" | "remote"`；删除底部导航；主页 = 状态点 + 应用按钮行 + 提示 + 输入框；遥控 = 全屏覆盖层；进出覆盖层时 `pad.cancel()`、清长按定时器。
5. **HUD**：
   - 新增 `web/src/lib/telemetry.ts`（纯模型）：`TelemetrySnapshot` + 按 `mode` 生成主行/变量名行的格式化；Vitest 覆盖。
   - `App.svelte` 用普通可变对象累计延迟、音频帧/字节/欠载/覆盖率、上屏方式、输入后端、指针/按键/上屏事件数，每 200–250 ms 快照到 `$state`，避免逐事件重渲染。
   - `app.css`：`.hud` 固定层 `pointer-events:none; user-select:none; font-family: monospace`；`.hud.watermark` 全屏低透明度（默认约 0.22）；`.hud.strip` 顶部细条（约 0.55）。两种形态都避开控件热区。
   - 配置：`settings.rs` 增 `hud: { mode: "watermark" | "strip", opacity: f32 }`（默认 watermark 0.22，`sanitized` 夹到 0.1–0.6）；`ws.rs:238-262` 附近随 `Config{key:"hud"}` 下发；桌面壳设置卡加一个“遥测显示：全屏淡字 / 顶部细条”下拉，保存走新增的 settings 写回命令（同时引入 `DesktopState.settings_path` 与 `set_hud` 命令）。
   - 断线时 HUD 第二行显示连接方法（扫码/地址/令牌）。

### Phase 3：笔记本触摸板

1. `web/src/lib/touchpad.ts`：扩展 `TouchpadTracker`：单指加速度、双击后按住拖拽、双指横纵滚动、捏合、三/四指滑动分类、掌拒；保持 DOM-free，新增用例到 `web/tests/input.test.ts`。
2. 新增 `web/src/lib/pointer.ts`（纯函数）：速度→增益曲线、惯性衰减、亚像素余量（`carry`）；复用 `encodePointer`（`web/src/lib/fast.ts`）。
3. `App.svelte`：全屏层复用 `padDown/Move/Up/Cancel`（`currentTarget` 捕获已支持）；用 `getCoalescedEvents()`；顶部工具栏 + 键盘抽屉（F/导航页、修饰键）。
4. 横滚：`MouseEvent` 增 `hdelta: i16`（`#[serde(default)]`）；`ws.rs` `handle_mouse`（`:917-950`）分发；`InputBackend` 增 `scroll_horizontal`（默认 `Unsupported`）；实现 X11 buttons 6/7、uinput `REL_HWHEEL`、Windows `MOUSEEVENTF_HWHEEL`、macOS `wheel2`。
5. 指针设置：`settings.rs` 增 `pointer: { sensitivity, accel, inertia, gesture_keys }`，随 `Config{key:"pointer"}` 下发；手机无设置页。
6. 手势映射默认 Alt+Tab / Alt+Shift+Tab / Alt+Left / Alt+Right（现有 `key` 消息即可，不引入 Super）；捏合发 Ctrl+滚轮。

### Phase 4：应用快捷切换

1. `crates/phonemic-input/src/apps.rs`（新，平台 cfg 子模块）：`AppEntry{id,name}`、`trait AppControl{discover, activate}`、`platform_app_control()`。
   - Linux：扫描 `.desktop`，激活用 `gtk-launch <desktop-id>`，失败时解析 `Exec=` 启动（去掉字段码）。
   - Windows：扫描开始菜单 `.lnk`，`ShellExecuteW` 启动；Cargo 加 `Win32_UI_Shell`、`Win32_System_Threading`；可解析出 exe 时用 `EnumWindows` 按 pid 提前台（增强项）。
   - macOS：先保留 `Unsupported` 接口，后续实现。
2. `phonemic-core`：`AppInfo`、`AppList`、`AppActivate` + `codec.rs` round-trip。
3. `phonemic-server/src/apps.rs`（新）：`AppRegistry{discovered, selected}`，仿 `panels.rs:118-159`；`state.rs` 增 `apps` 字段与 `configure_apps()`/`apps()`。
4. `settings.rs`：增 `apps: Vec<String>`（`Default`/`sanitized` 去重、上限 12、丢弃空 id）；`diagnostics.rs` 同步。
5. `ws.rs`：`PanelList` 原位置（`:264-289`）之后推 `AppList`；`handle_frame` 增 `AppActivate`：`apps` scope → `spawn_blocking` → 审计 `app_activate{app,status}` → 回复 `Config{key:"app", value:{id,status}}`。`devices.rs` 的 `ALLOWED_SCOPES`/`DEFAULT_SCOPES` 增 `apps`。
6. 桌面壳：`DesktopState` 增 `settings_path`；命令 `list_apps`、`set_app_shortcuts`（保存后 `configure_settings` 热更新），注册进 `generate_handler!`（`:430-444`）；`index.html` 在设置卡与审计卡之间插入“应用快捷方式”卡，复用 `.search`/`.devices`/`.scope` 样式；`main.js` 加 `refreshApps/renderApps/勾选保存`，更新 SCOPES 标签。
7. CLI/桌面启动：在加载 panels 的位置加载应用注册表（`crates/phonemic-cli/src/main.rs:226-240`、桌面 `lib.rs:377-379` 附近）。
8. 手机端：`client.ts` 增 `activateApp(id)`（仿 `runMacro` `:413-419`）；`App.svelte` 主页应用按钮行 + 结果提示；`Hello.capabilities`（`client.ts:260-267`）改为 `["text"]`。

### Phase 5：电脑音频

1. `web/src/lib/audio.ts`：预缓冲（约 3 帧）、欠载处淡入淡出、计数器（收到帧/字节、期望帧、欠载、覆盖率），并把读数交给 HUD。
2. `phonemic-server` 音频路径不动；`m3_audio.rs` 在删掉预览/ASR 后仍通过。
3. Windows/macOS 采集留到下一轮（需要真机）。

### Phase 6：验证与文档

- 更新 README 测试计数、协议/安全文档的 scope 与审计表；`docs/plan-status.md` 记录文件共享“已隐藏、保留”、HUD 两种形态与默认值。
- 手工清单见下。

## E. 验证

Rust：
```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo clippy --target x86_64-pc-windows-gnu -p phonemic-input --all-targets -- -D warnings
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
```
Web：
```bash
cd web && npm run check && npm test && npm run build
```
手工（这台 GNOME Wayland 机器）：
1. 双击输入框/页面不再放大；双指捏合不再缩放；输入框内仍能选中文字。
2. HUD：默认全屏淡字、半透明、可见、数字实时变化、不挡任何点按；切到“顶部细条”后同样常驻；断线时显示连接方法；进全屏触摸板仍可见。
3. 进遥控屏即全屏，无页面滚动/下拉刷新/长按菜单；双指横纵滚动、惯性、捏合、三指轻点、拖拽生效；键盘抽屉只含 F/导航页。
4. 触摸板慢速移动无跳格；快速移动能横穿屏幕。
5. PC 壳勾选两个应用 → 手机出现按钮；点 Nautilus（GApplication）应激活已有窗口；点 Firefox 记录实际行为（可能新开窗口）。
6. 音频开关能听；HUD 的帧/字节/欠载/覆盖率读数随播放变化。
7. 文件：手机无入口；`cargo test -p phonemic-server` 里文件相关测试仍通过。
8. Windows：交叉 clippy 通过；实机按清单验 ShellExecute 启动与“已有窗口提前台”（标记“已实现、未在本机验证”）。

## 非目标

Windows/macOS 系统音频采集、原生手机壳、窗口级精确切换、Super 键手势、应用图标、Wayland 合成器私有协议、文件共享 UI。
