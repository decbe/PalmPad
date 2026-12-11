## Context

桌面端输入 HUD（手机草稿的桌面浮层预览）当前位置在 Rust 代码里硬编码：主屏底部居中、距底 72px（`apps/desktop/src-tauri/src/lib.rs:611-618`），没有任何开关。用户希望能自己把 HUD 拖到任意位置，或者干脆关掉。

约束：该窗口是透明、置顶、**点击穿透**的（`set_ignore_cursor_events(true)`），这是保证「在别的程序里打字时 HUD 不抢点击」的前提。点击穿透的窗口收不到鼠标事件，所以不能像普通窗口那样直接按住拖动。方案采用业界常见的「调整位置模式」：从设置页进入后临时取消穿透并显示拖动提示，拖完点「完成调整」恢复穿透；位置持久化到 `settings.json`。

## 方案概览

1. **设置模型**：新增 `input_hud` 设置（`enabled: bool` 默认 true；`position: Option<{x,y}>` 物理像素，None = 主屏底部居中默认位）。
2. **开关**：设置页新增「显示桌面输入 HUD」开关。关闭时隐藏浮层，但文本预览/上屏链路完全不受影响（`InputHud::set` 直接跳过）。
3. **拖动**：
   - 设置页新增「调整位置…」按钮 → Rust 端 `window.set_ignore_cursor_events(false)`，HUD 页面进入 `moving` 状态（卡片常显、显示「按住卡片拖动」占位与虚线框）。
   - HUD 页 `pointerdown` 调用自定义命令 → Rust 执行 `window.start_dragging()`（原生拖动）。
   - 再点「完成调整」→ 读取 `outer_position()` 持久化、恢复点击穿透。另有「恢复底部居中」按钮。
4. **启动恢复**：创建 HUD 时若已存位置且其底部中心点落在某个显示器内则应用，否则回退默认；`enabled=false` 时不映射窗口。
5. **文档更新**：`apps/desktop/README.md` 与 `docs/platform-matrix.md` 补充开关/调整模式说明（后者要说明调整模式期间临时取消点击穿透）。

## 具体改动

### 1) `crates/palmpad-server/src/settings.rs`
- 新增：
  ```rust
  pub struct HudPosition { pub x: i32, pub y: i32 }
  pub struct InputHudSettings { pub enabled: bool, pub position: Option<HudPosition> }
  ```
  均 `#[serde(default)]`，`Default` 为 `enabled: true, position: None`。
- `Settings` 增加 `pub input_hud: InputHudSettings`；`Default` 与 `sanitized()` 同步（位置直接接受，越界由桌面端按显示器校验）。
- 新增单元测试：默认值、`{"input_hud":{"enabled":false,"position":{"x":12,"y":34}}}` 的加载。
- `crates/palmpad-server/src/lib.rs:49` 的 re-export 补上 `HudPosition, InputHudSettings`。

### 2) `apps/desktop/src-tauri/src/lib.rs`
- `InputHud` 结构增加 `enabled: Arc<AtomicBool>`、`moving: Arc<AtomicBool>`；新增方法：
  - `window()` 取窗口；
  - `set_enabled(bool)`：关闭时退出移动态 → eval `__setHudMoving(false)` → `hide()`；开启时 `map_input_hud()`（复用现有的「show + 恢复穿透 + 焦点交还主窗」逻辑，避免 Wayland 焦点被抢）。
  - `begin_move()`：未开启时报错；eval 移动态；`set_ignore_cursor_events(false)`。
  - `end_move()`：eval 退出移动态；`set_ignore_cursor_events(true)`；失败则 `hide()` 并报错（避免留下阻挡点击的透明条）。
  - `set()` 在 `enabled=false` 时直接返回。
- `create_input_hud()`：
  - 读取 `Settings::load(&data_dir().join("settings.json"))`，据此初始化 `enabled`。
  - 位置逻辑抽为 `place_input_hud()`：有存储位置且窗口底部中心点落在 `available_monitors()` 任一屏幕内 → `set_position(PhysicalPosition)`；否则沿用现有主屏底部居中逻辑。
  - `on_page_load` 只在 `enabled=true` 时映射（现有 `mapped_on_load` 守卫保留）。
- `DesktopState` 增加 `input_hud: InputHud` 字段（setup 里 `hud.clone()` 后传入）。
- 新命令并注册到 `generate_handler!`：
  - `set_input_hud(enabled)`：持久化 + 应用；
  - `begin_input_hud_move()` / `end_input_hud_move()`（后者把 `outer_position()` 写入 `settings.input_hud.position` 并返回坐标）；
  - `start_input_hud_drag()`：`window.start_dragging()`（桌面窗口调用自定义命令无需新增 capability）；
  - `reset_input_hud_position()`：清除存储位置并回到底部居中。
- `ui_settings` 返回增加 `input_hud: { enabled, position }`。

### 3) `apps/desktop/ui/hud.html`
- 新增 `__setHudMoving(bool)`，`body.moving` 状态：
  - 卡片常显（即使没有草稿文字），显示占位「按住卡片拖动」；
  - `#hud` 恢复 `pointer-events: auto`、`cursor: grab/grabbing`、青色虚线描边；
  - 移动态下取消 15s 自动隐藏；`__setHudText` 收到空串时保留占位卡片。
- `pointerdown`（移动态）→ `window.__TAURI__.core.invoke("start_input_hud_drag")`。

### 4) `apps/desktop/ui/index.html`
- 在「触控板手感」与「手机端遥测 HUD」之间新增 `settings-block`：
  - 标题「桌面输入 HUD」+ 右侧状态文案（默认位置 / 自定义位置坐标）；
  - `.setting-toggle` 开关 `input-hud-enabled`；
  - 按钮行 `input-hud-move`（进入/完成调整）、`input-hud-reset`（恢复底部居中）+ 提示文案。

### 5) `apps/desktop/ui/main.js`
- 设置段新增 `inputHudMoving` / `inputHudPosition` 状态与 `renderInputHudControls()`；
- `applySettings` 读取 `settings.input_hud`；
- 开关 change → `invoke("set_input_hud", { enabled })`；移动按钮在「调整位置…/完成调整」间切换；恢复按钮 → `reset_input_hud_position`；操作后刷新状态文案并复用 `settingsSaved()`。

### 6) `apps/desktop/ui/style.css`
- 新增 `.hud-move-actions`（按钮行 + 换行提示）样式，复用现有 `button.ghost`。

### 7) 文档
- `apps/desktop/README.md`：Settings 列表补充「桌面输入 HUD 开关与位置（调整模式）」，Input HUD 条目补充持久化位置与移动模式。
- `docs/platform-matrix.md`：HUD click-through 段落补充「调整位置模式期间临时取消穿透，完成后恢复」。

## 边界与注意

- 移动模式只由用户显式进入/退出；关闭 HUD 或恢复穿透失败会自动退出并隐藏（避免透明条挡点击）。
- 拖动不强行夹进屏幕，只校验启动时位置是否落在某显示器上；越界/换显示器后自动回退默认位置。
- 位置按物理像素存储，多显示器/改缩放后可能轻微偏移，可在设置里点「恢复底部居中」。
- 关闭 HUD 只影响浮层显示，预览、粘贴/输入、焦点保护逻辑不变。

## 验证

1. `cargo test -p palmpad-server settings`（设置默认值/加载/脱敏）。
2. `cd apps/desktop/src-tauri && cargo build`（编译通过）。
3. 有图形会话时：`cd web && npm run build`，再 `cd apps/desktop/src-tauri && PALMPAD_WEB_DIR=../../../web/dist cargo run`：
   - 设置页关闭 HUD → 浮层消失，手机输入仍能上屏；
   - 重新开启 → 浮层出现（不抢焦点）；
   - 点「调整位置」→ 拖动到新位置 → 点「完成调整」→ 点击穿透恢复，其他窗口可正常点击；
   - 重启应用 → 位置保持；点「恢复底部居中」→ 回到主屏底部居中；
   - `cat <data>/settings.json` 确认 `input_hud` 字段已写入。
4. 无图形会话则只做 1、2，并说明手动 GUI 验证未执行。
