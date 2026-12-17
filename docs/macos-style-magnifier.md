# macOS 风格放大镜功能调研与落地方案

> 状态：设计文档（可直接拆分为实施任务）
> 日期：2026-12-17
> 范围：PalmPad 手机端屏幕查看器（`web/`）+ 主机配置（`palmpad-server` / `palmpad-desktop`）+ 可选的主机焦点遥测扩展
> 结论：先把现有「长方形画中画放大镜」补齐为 macOS Picture-in-Picture Zoom 行为，再实现 Split Screen / Full Screen 和可配置项；`Follow keyboard focus`、Hover Text/Hover Typing 依赖主机侧能力，作为后续可选阶段。

---

## 0. 摘要

macOS 的辅助功能「缩放（Zoom）」不是单一放大镜，而是一套完整的屏幕取景模型：

1. **三种缩放样式**：Full Screen（整屏）、Split Screen（停靠边缘）、Picture-in-Picture（指针周围的浮动矩形窗口）。
2. **尺寸与位置可调**：PiP 可拖动边/角缩放、整体拖动；Split 可拖动分隔条并移动停靠边。
3. **放大倍率与快速开关**：键盘快捷键、触控板手势、修饰键 + 滚轮、可配置快捷键与临时修饰键。
4. **谁驱动视野**：跟随鼠标指针或键盘焦点；`Zoomed image moves` 有三种移动方式；可临时脱离指针、固定 PiP 窗口。
5. **显示选项**：平滑图像、反色、恢复启动时倍率、通知闪烁、多显示器独立缩放等。
6. **独立的 Hover Text / Hover Typing**：悬停显示放大文字/颜色/输入内容，不等同于屏幕 Zoom。

PalmPad 当前已有良好的基础：手机端 1–4× 手动缩放/平移、手指/电脑指针两种模式的 16:9 矩形 PiP、画中画右下角拖拽调大小、主机光标遥测和桌面端尺寸配置。本方案建议：

- **保留并演进现有 PiP**，优先补齐 macOS PiP 的「显式倍率、移动/固定、拖动窗口、移动方式、反色/平滑、启动恢复」等能力；
- **新增 Split Screen 与 Full Screen 两种样式**，复用同一套取景与渲染管线；
- **配置分层**：桌面端设置作为主机侧默认值并实时广播；手机端提供设置面板和本地覆盖，手势/窗口几何保存在手机本地；
- **暂不伪造 `Follow keyboard focus`**：先实现指针/手指/固定目标；若要支持键盘焦点，新增主机侧可选焦点遥测协议与平台适配器；
- **不尝试劫持 macOS 系统级快捷键**（浏览器/系统会冲突），提供应用内快捷键与显式按钮。

---

## 1. macOS 功能调研

参考资料（2026-12 访问）：

- Apple Support《Zoom in on your Mac screen》：<https://support.apple.com/guide/mac-help/zoom-in-on-your-mac-screen-mchl779716b8/mac>
- Apple Support《Change Zoom settings for accessibility on Mac》：<https://support.apple.com/guide/mac-help/change-zoom-settings-for-accessibility-mh40579/mac>
- Apple Support《Change Zoom advanced options for accessibility on Mac》：<https://support.apple.com/guide/mac-help/change-zoom-advanced-options-accessibility-mh35715/mac>
- Apple Support《Hover to zoom in on text and colors on Mac》：<https://support.apple.com/guide/mac-help/hover-to-zoom-in-on-text-and-colors-mchlb203bc78/mac>
- Apple Accessibility – Vision：<https://www.apple.com/accessibility/mac/vision/>

> 命名差异：Apple 市场页有时称「Window Zoom」，系统设置/用户指南中对应的是 **Picture-in-Picture**；本文统一使用系统设置标签。

### 1.1 Zoom Style（缩放样式）

| 样式 | macOS 行为 |
|---|---|
| **Full Screen** | 缩放整个屏幕。多显示器时可分别缩放；`Choose Display` 可把某块屏幕的放大内容显示到第二块屏幕。 |
| **Split Screen** | 缩放窗口停靠在屏幕一条边。拖动分隔条调整大小，拖动窗口可换到另一条边。 |
| **Picture-in-Picture** | 在指针位置周围显示矩形缩放窗口。拖动边或角可改大小，拖动窗口可改位置。 |

`Size and Location` 仅对 Split Screen / Picture-in-Picture 生效。

### 1.2 开启与倍率控制

- **键盘**（开启 `Use keyboard shortcuts to zoom`）：
  - `Option-Command-Plus (+)` 放大
  - `Option-Command-Minus (–)` 缩小
  - `Option-Command-8` 在放大/未放大之间切换
- **触控板**（开启 `Use trackpad gesture to zoom`）：三指双击并拖动连续缩放；三指双击切换放大。
- **修饰键 + 滚动**（`Use scroll gesture with modifier keys to zoom`）：选择 `Control` / `Option` / `Command`，按住后滚动鼠标或触控板缩放。
- **触控显示屏 / Sidecar**：一指、两指或三指平移；双指捏合缩放；按住一指或两指临时与 App 交互。
- Touch Bar 机型另支持 Touch Bar zoom。
- 辅助功能快捷键（Accessibility Shortcuts）可快速打开/关闭 Zoom。

### 1.3 Advanced：外观与行为选项

在 `Advanced` 中按当前样式配置：

| 分组 | 选项 | 含义 |
|---|---|---|
| 外观 | **Zoomed image moves** | 放大画面如何随指针移动：`Continuously with Pointer`（连续跟随指针）、`When Pointer Reaches Edge`（指针到边缘才移动）、`To Keep Pointer Centered`（让指针保持在画面中心附近）。 |
| 外观 | **Restore zoom factor on startup** | 打开缩放或启动 Mac 时沿用当前缩放倍率。 |
| 外观 | **Invert colors in split screen and picture-in-picture style** | 反转 Split Screen / PiP 内的颜色（黑底白字 ↔ 白底黑字）。 |
| 外观 | **Smooth images** | 缩放图像平滑显示。 |
| 外观 | **Flash screen when notification banner appears outside zoom view** | 通知出现在缩放区域外时屏幕闪烁提示。 |
| 外观 | **Disable Universal Control while zoomed in** | 放大时暂时禁用 Universal Control，便于沿屏幕边缘缩放。 |
| 外观 | **Zoom each display independently** | 多显示器在 Full Screen 下各自独立缩放。 |
| 外观 | **Keep picture-in-picture window stationary** | PiP 窗口固定在屏幕某处，不随指针移动。 |
| 外观 | **Show zoomed image while screen sharing** | 共享屏幕时其他人也看到放大后的画面（macOS 15.1+）。 |

### 1.4 Advanced：控制、焦点、快捷键与临时修饰键

- **Controls**
  - 用键盘快捷键调整缩放窗口大小与位置。
  - 设置快速缩放的最小/最大倍率范围。
- **Follow Focus**
  - `Follow keyboard focus`：始终 / 仅输入时 / 从不放大当前键盘焦点区域。
  - `Move screen image when focus item is`：焦点项偏离中心或位于/靠近边缘时移动画面；可选择居中还是「刚好露出」。
  - `Movement speed`：焦点跟随移动速度。
- **Shortcuts**
  - 在全屏与画中画之间切换的快捷键；
  - 多显示器时把光标移到下一显示器的快捷键/触控板手势。
- **Modifiers for Temporary Actions**
  - `Toggle zoom`：按住修饰键临时放大/还原；
  - `Detach zoom view from pointer`：按住修饰键隐藏指针并移动缩放视野，而不改变指针位置；
  - `Disable panning`：多显示器 Full Screen 下按住修饰键，移指针到另一屏时保持缩放窗口不动；
  - `Restore shortcuts and modifiers`：恢复默认组合。

### 1.5 Hover Text / Hover Color / Hover Typing

这是与 Zoom 独立的功能，放在 System Settings → Accessibility → Hover Text：

- **Hover Text**：指针停在文字上时按 Command（默认激活键，可改）显示高分辨率放大文字窗口；触控屏/Sidecar 上可长按手指。
- **Hover Color**：指针停在颜色上时按 Control 显示颜色名称与样本。
- **Hover Typing**：输入时显示更大的可编辑文本窗口，位置可配置；按 Esc 临时隐藏。
- 可自定义文字大小、字体、颜色、窗口背景色，以及被悬停元素的描边高亮色；支持三按修饰键锁定激活状态。

### 1.6 与 PalmPad 的映射与可行性

| macOS 能力 | PalmPad 映射 | 可行性 | 阶段 |
|---|---|---|---|
| Full Screen / Split Screen / Picture-in-Picture | 手机端视频查看器的三种放大样式 | 高，纯前端几何 + 渲染 | Phase 2 |
| 手势/修饰键缩放、快捷键开关 | 手机双指捏合、按钮、应用内快捷键；不接管系统保留组合 | 高 | Phase 1/2 |
| Size and Location（拖动缩放/移动） | PiP 拖动条 + 右下角缩放角标；Split 分隔条/停靠边 | 高 | Phase 1/2 |
| Zoomed image moves 三种方式 | 居中 / 连续平滑 / 边缘安全区死区 | 高 | Phase 1 |
| Keep picture-in-picture window stationary | PiP 固定在用户选定位置，内容仍跟随目标 | 高 | Phase 1 |
| Restore zoom factor on startup | 本地持久化倍率（受 `restore_zoom` 控制） | 高 | Phase 1 |
| Invert colors in Split/PiP | canvas/CSS `filter: invert(1)` | 高 | Phase 1 |
| Smooth images | `imageSmoothingEnabled/Quality` 开关 | 高 | Phase 1 |
| Follow keyboard focus / movement speed | 主机上报焦点矩形，手机跟随该矩形中心 | 中高，依赖各 OS 辅助功能 API | Phase 3（可选） |
| 临时 `Detach zoom view from pointer` | 拖动 PiP 自动转为固定窗口；固定窗口内允许脱离指针观察 | 高 | Phase 1 |
| 多显示器独立缩放 | 需要主机每显示器独立视频流/选择 | 低/需新采集链路 | 不在本期 |
| Flash screen / Disable Universal Control / Show zoomed image while screen sharing | macOS 本机行为，不适用于 PalmPad 本地查看器 | 不适用 | — |
| Hover Text / Hover Color / Hover Typing | 需要主机 OCR/辅助功能文本与颜色读取 | 低/独立产品能力 | 不纳入 Zoom 方案 |

---

## 2. PalmPad 现状与差距

### 2.1 当前实现

| 文件 | 已有能力 |
|---|---|
| `web/src/lib/videoView.ts` | `fitContain`、`clampView`、`zoomView`、`pinchView`、`panView`、`toSourcePoint` / `fromSourcePoint`；`lensMagnification`；矩形 `lensSize` / `lensSourceRect`；`lensPlacement` / `lensCenteredPlacement`；`resizeMagnifierScale`；`VideoViewController`（1–4×、双击、按住、双指、单指平移）。 |
| `web/src/components/VideoViewer.svelte` | 视频舞台变换；16:9 canvas 放大画中画；DPR≤3；`requestVideoFrameCallback` + rAF 回退；140ms 按住显示；指针模式跟随 PC 鼠标；右下角缩放角标；`localStorage["palmpad.video.magnifierScale"]`；手指/指针模式切换；提示文案。 |
| `web/src/app.css` | `.video-loupe` 圆角矩形边框/阴影；`.video-loupe-grip` 角标；reduced-motion。 |
| `web/src/App.svelte` | `config {key:"magnifier"}` → `magnifierSize`；`config {key:"cursor"}` → `videoCursor`；传给 `VideoViewer`。 |
| `crates/palmpad-media/src/video/portal.rs` | PipeWire `SPA_META_Cursor` 订阅（必须在首次 buffer 分配前请求）、光标位图解析与合成。 |
| `crates/palmpad-server/src/rtc.rs` | RTC 会话向手机推送 `config {key:"cursor"}`，最多约 30fps，初始含 `available`。 |
| `crates/palmpad-server/src/settings.rs` | `MagnifierSettings { size: small|medium|large }`，默认 `medium`，持久化。 |
| `crates/palmpad-server/src/ws.rs` | 手机请求 `telemetry` 时返回 `config {key:"magnifier", value:{size}}` 等配置。 |
| `crates/palmpad-desktop/src/ui/views/settings.rs` / `shell.rs` | Settings「屏幕放大镜」卡片（小/中/大），保存并广播给所有在线手机。 |

### 2.2 差距清单

| 能力 | 当前 | 差距 |
|---|---|---|
| 三种样式 | 只有 PiP | 缺 Split Screen、Full Screen |
| 显式放大倍率 | `lensMagnification(mainScale)` 自动在 2.5–6× 间变化 | 缺独立、可调节的倍率设置（1.5–8×） |
| 拖动移动 PiP | 自动摆放在手指/指针旁 | 缺固定窗口（stationary）与手动拖动位置 |
| 移动方式 | 始终以目标为中心 | 缺连续平滑、边缘死区两种模式 |
| 反色 / 平滑图像 | 固定平滑 | 缺开关 |
| 启动恢复倍率 | 本地只保存尺寸倍率 | 缺完整本机偏好与启动策略 |
| 手机设置面板 | 只有头部模式按钮 + 拖角标 | 缺样式/倍率/移动方式/外观等入口 |
| 无障碍 | 角标有 aria-label | 缺设置面板焦点管理、aria-live 状态播报、分隔条 role/键盘操作 |
| 键盘操作 | 角标 Home/方向键 | 缺统一快捷键和 `aria-keyshortcuts` |
| 跟随键盘焦点 | 无 | 需主机侧焦点矩形遥测 |
| Hover Text/Typing | 无 | 需主机文本/OCR/辅助功能能力，独立评估 |

---

## 3. 目标产品规格

### 3.1 基本概念与默认值

- **主视图（base view）**：视频 `<video>` 现有的本地手动缩放/平移状态（1–4×），与放大镜可独立存在。
- **放大倍率（zoom）**：放大镜/分屏/全屏跟随使用的倍率，独立于主视图缩放；范围 `1.5–8.0`，默认 `2.5`。
- **跟随目标（mode）**：`finger`（手指，按住生效）、`pointer`（电脑鼠标指针）、Phase 3 的 `focus`（主机键盘焦点）。
- **显示样式（style）**：`pip`（画中画，默认）、`split`（停靠分屏）、`full`（全屏放大）。
- **窗口尺寸（size）**：`small` / `medium` / `large`，控制 PiP/Split 基准尺寸；手机端拖拽继续提供 0.6–1.8× 的本地尺寸倍率。
- **移动方式（move）**：
  - `centered`（默认）：放大内容以目标为中心，立即更新。
  - `continuous`：目标居中，但对中心应用约 60ms 指数平滑，适合指针连续移动。
  - `edge`：安全区死区；目标在安全区内移动时画面不动，接近边缘时最小幅度平移。
- **固定 PiP（stationary）**：PiP 窗口固定在用户选定位置，内容仍随目标移动（等价 macOS `Keep picture-in-picture window stationary`）。
- **外观**：`invert`（反色，默认关）、`smooth`（平滑图像，默认开）。
- **恢复倍率**：`restore_zoom`（默认关）；开启后重新打开查看器/刷新页面恢复上次倍率，否则回到主机默认倍率。
- **可见性/激活**：
  - `pointer` 模式：目标指针 `available && visible` 且视频 `phase === "playing"` 时持续显示。
  - `finger` 模式：单指按住达到 140ms（沿用 `LOUPE_HOLD_MS`）后显示，手指移动更新目标；双指捏合立即取消并隐藏，抬手隐藏。
  - `focus` 模式（Phase 3）：主机焦点矩形可见时显示，否则回退到 pointer（若无指针则 finger）。
  - 视频暂停/重连/关闭、目标落在黑边外时立即隐藏。

### 3.2 配置分层与优先级

**主机侧 `config {key:"magnifier"}`**（桌面端 Settings 修改并广播）：

```json
{
  "key": "magnifier",
  "value": {
    "size": "medium",
    "style": "pip",
    "zoom": 2.5,
    "move": "centered",
    "stationary": false,
    "invert": false,
    "smooth": true,
    "restore_zoom": false,
    "split_edge": "bottom"
  }
}
```

字段取值与默认值：

| 字段 | 类型 | 默认 | 约束 |
|---|---|---|---|
| `size` | `"small"\|"medium"\|"large"` | `"medium"` | 非法值回退 `"medium"` |
| `style` | `"pip"\|"split"\|"full"` | `"pip"` | 非法值回退 `"pip"` |
| `zoom` | number | `2.5` | `clamp(1.5, 8.0)`；非有限数回退 `2.5` |
| `move` | `"centered"\|"continuous"\|"edge"` | `"centered"` | 非法值回退 `"centered"` |
| `stationary` | boolean | `false` | 非 bool 回退默认 |
| `invert` | boolean | `false` | 非 bool 回退默认 |
| `smooth` | boolean | `true` | 非 bool 回退默认 |
| `restore_zoom` | boolean | `false` | 非 bool 回退默认 |
| `split_edge` | `"top"\|"right"\|"bottom"\|"left"` | `"bottom"` | 非法值回退 `"bottom"` |

**手机本地状态** `localStorage["palmpad.magnifier.v2"]`：

```json
{
  "version": 2,
  "mode": "finger",
  "overrides": {
    "style": "pip",
    "zoom": 3.0,
    "stationary": true,
    "move": "edge"
  },
  "pipScale": 1.15,
  "pipAnchor": { "x": 0.84, "y": 0.18 },
  "splitRatio": 0.42,
  "splitEdgeOverride": null
}
```

- `overrides`：只保存用户在手机设置面板改过的字段（`style` / `size` / `zoom` / `move` / `stationary` / `invert` / `smooth` / `restore_zoom` / `split_edge`）。
- `pipScale`：0.6–1.8，叠乘在主机 `size` 基准尺寸上（兼容现有 `palmpad.video.magnifierScale`）。
- `pipAnchor`：固定/拖动后的 PiP 中心归一化坐标（0–1），旋转/视口变化后重新夹紧。
- `splitRatio`：0.25–0.6，分隔条比例；`splitEdgeOverride` 可保存手机端选边（也可直接写入 `overrides.split_edge`，二选一即可，推荐统一放 `overrides`）。
- **合并规则**：`effective = sanitize({ ...hostConfig, ...local.overrides })`。
- **主机变更规则**：收到新的 `magnifier` 配置时，对比新旧 `hostConfig`；某个字段发生变化就从 `overrides` 删除同名字段，让主机新值立即生效；未变化字段保留手机本地覆盖。
- **启动倍率规则**：`restore_zoom === false` 时，重新打开查看器/刷新页面清除本次会话的 `zoom` 覆盖，使用主机默认；`restore_zoom === true` 才应用本地保存的 `overrides.zoom`。
- **旧数据迁移**：读取 `palmpad.video.magnifierScale` 的数字，转为 `pipScale = sanitizeMagnifierScale(value)` 写入 v2 后删除旧 key；若 v2 已存在则忽略旧 key。
- **降级**：隐私模式/存储不可用时只用内存状态，不报错。

### 3.3 各样式交互规格

#### 3.3.1 Picture-in-Picture（PiP）

- **尺寸**：默认 16:9；沿用 `lensSize(viewport, size, pipScale)` 计算宽高；拖动右下角角标修改 `pipScale`（0.6–1.8）；双击角标或 `Home` 恢复 `pipScale = 1`。
- **自动摆放（`stationary=false`）**：
  - 手指模式：`lensPlacement(target, lens, viewport)`，优先放在手指上方/下方，其次左右，始终在视口内且避开手指。
  - 指针模式：`lensCenteredPlacement(target, lens, viewport)`，窗口以指针为中心并夹紧在视口内。
- **固定窗口（`stationary=true`）**：
  - 窗口位置由 `pipAnchor` 决定：`center = {x: anchor.x * viewport.width, y: anchor.y * viewport.height}`，再用 `clampCenter` 保证整个矩形在 `margin=8` 内。
  - 首次切换到固定时，优先用当前窗口中心归一化得到 anchor；若当前没有可用窗口位置（例如启动时配置即要求固定），默认位置为视口右上（`{x: 0.82, y: 0.2}`）并避让缩放重置按钮。
  - 内容中心仍按 `move` 模式跟随目标；目标不可见时隐藏（不显示过期的缩放内容）。
- **拖动移动**：
  - PiP 顶部增加细拖动条（高 28px，视觉可更薄，触控热区 ≥44px）。
  - 拖动条在 `stationary=true` 时直接移动窗口，松手保存 `pipAnchor`。
  - 在 `stationary=false` 时拖动等价于 macOS `Detach zoom view from pointer`：进入固定状态并把窗口放到手指落点，保存 `stationary=true` 的本地覆盖。
  - 拖动/缩放期间 `setPointerCapture`，事件不传给 `VideoViewController`；使用第二根手指拖动时不影响第一根手指的按住放大。
  - 在 `pointer` 模式且固定窗口时，用户可单指/拖动窗口而不移动 PC 指针；内容继续显示指针所在区域。
- **双击**：
  - 双击缩放角标：重置 `pipScale=1`。
  - 双击拖动条：重置 `pipAnchor` 到默认右上位置。
- **旋转/窗口变化**：`ResizeObserver` 重新计算尺寸并夹紧位置，不丢 anchor。

#### 3.3.2 Split Screen（分屏）

- 停靠边 `split_edge`：`top|right|bottom|left`，默认 `bottom`。
- **尺寸公式**：

```ts
function splitThickness(span: number, ratio: number): number {
  const min = Math.min(96, span * 0.35);
  const max = Math.max(min, span * 0.6);
  return clamp(span * clamp(ratio, 0.25, 0.6), min, max);
}
```

  - `top/bottom`：`span = viewport.height`，矩形横跨整个宽度，高为 `splitThickness(...)`。
  - `left/right`：`span = viewport.width`，矩形纵跨整个高度，宽为 `splitThickness(...)`。
  - 停靠边贴齐视频框边缘，内侧圆角 10px，边框/阴影与 PiP 一致。
- **分隔条**：位于分屏矩形与主画面交界处，12px 视觉条 + 44px 触控/键盘热区；拖动实时修改 `splitRatio`；方向键按 2% 步进，`Home` 恢复 0.42；`role="separator"`、`aria-orientation`、`aria-valuenow/min/max`。双击重置比例。
- **内容**：canvas 尺寸等于分屏矩形尺寸；源区域保持与矩形相同宽高比；倍率使用 `zoom`；源中心按 `move` 方式跟随目标。
- **小屏回退**：若 `viewport.width < 240 || viewport.height < 140`，本次渲染自动退回 PiP（配置仍保留 `split`；恢复尺寸后还原），并显示一次非阻塞提示。
- **选中边切换**：设置面板可改 `split_edge`；可选增强：把分隔条拖到另一条屏幕边时吸附切换（Phase 2 可选项，不阻塞交付）。

#### 3.3.3 Full Screen（全屏）

- 不创建第二份 canvas；直接把 `VideoViewer` 的 `.video-stage` 按放大倍率 `zoom` 变换渲染，复用 GPU 合成，避免重复采样视频帧。
- **激活规则**：
  - `pointer` 模式：光标可用且可见时激活；当手指/鼠标在视频框上开始手势时，本次手势期间暂停自动跟随，按 §3.3.3 的手势规则处理（捏合调倍率、单指临时脱离），手势结束后恢复跟随。
  - `finger` 模式：按住 140ms 后激活；手指移动驱动跟随中心；双指捏合立即取消 Full 并结束本次放大；抬手恢复进入前的 `baseView`。
- **视图计算**：见 §4.2 的 `followView`。主视图手动状态 `baseView` 保存在 `VideoViewController`；激活时计算 `effectiveView`，隐藏/失活时恢复 `baseView`（若 `restore_zoom` 开启，仅影响 `zoom` 初始值，不把临时跟随变换写回 `baseView`）。
- **缩放范围**：Full 样式允许 `1.5–8.0×`（`MAGNIFIER_MAX_ZOOM`），不影响原有手动 1–4× 限制；复用 `clampView` 时传入范围参数。
- **手势**：Full 激活期间不修改 `baseView`。
  - 双指捏合修改放大镜倍率 `zoom`（本地覆盖，按 `restore_zoom` 持久化）。
  - 单指拖动进入临时脱离（detach offset），抬手恢复自动跟随；offset 只在本次手势内有效。
  - 双击重置 `zoom = 2.5` 并清除临时偏移（不触发主视图 1×/2× 双击切换）。
  - 手指模式未按住时，主视图双指缩放/平移/双击行为保持原样；按住进入 Full 跟随期间若发生双指捏合，直接取消 Full 并结束本次放大，不修改主视图。
- **指针模式的可交互性**：当 style=Full 且 pointer 模式跟随 PC 指针时，触摸视频框会暂时暂停自动跟随并应用上述手势；所有触摸结束后，只要指针仍可见就恢复跟随。若需要长时间手动查看，切到「手指」模式或切回 PiP/Split。

### 3.4 手机设置面板（`MagnifierSheet.svelte`）

在视频面板头部增加「放大镜设置」图标按钮（`aria-label="放大镜设置"`），点击打开底部 sheet/非模态面板：

| 控件 | 类型 | 可见条件 | 说明 |
|---|---|---|---|
| 样式 | 分段按钮：画中画 / 分屏 / 全屏 | 始终 | 修改本地覆盖并实时预览 |
| 跟随目标 | 分段按钮：手指 / 指针 / 焦点 | 始终；指针不可用禁用，焦点不可用禁用 | 同步头部快捷按钮 |
| 放大倍率 | 滑块 + `−/+`：1.5–8.0×，步进 0.5（长按/Shift 0.1） | 始终 | 显示当前值，如 `2.5×` |
| 尺寸 | 分段：小 / 中 / 大（+ 当前本地倍率显示） | PiP / Split | 主机 `size` 的本地覆盖 |
| 移动方式 | 分段：居中 / 连续 / 边缘才移动 | 始终 | 见 §3.1；非固定 PiP 时可显示提示「窗口跟随目标时此设置影响较小」 |
| 固定画中画窗口 | 开关 | `style === "pip"` | 对应 `stationary` |
| 分屏停靠边 | 分段：上 / 右 / 下 / 左 | `style === "split"` | 对应 `split_edge` |
| 反色 | 开关 | 始终 | `invert` |
| 平滑图像 | 开关 | 始终 | `smooth` |
| 恢复放大倍率 | 开关 | 始终 | `restore_zoom` |
| 恢复默认 | 按钮 | 始终 | 清除 `overrides` 与本地几何（保留 mode？恢复默认全清） |

交互与无障碍要求：

- `role="dialog"`、`aria-labelledby`，打开时焦点移入面板第一个控件，`Escape` 关闭并把焦点还给触发按钮；点击遮罩关闭。
- 使用原生 `<button>` / `<input type="range">` / checkbox/switch 语义；所有触控目标 ≥44×44 CSS px。
- 每个控件有可读标签与 `aria-valuetext`（例如「2.5 倍」）；切换样式/倍率时通过 `aria-live="polite"` 节流播报，避免刷屏（≤2 次/秒）。
- 面板打开时视频仍可见并实时预览；不阻塞视频播放与光标更新。
- 样式切换时若分屏空间不足，先按 Split 规则回退 PiP 并提示。

### 3.5 头部快捷控制与提示

- 保留现有「手指 / 指针」分段按钮（Phase 3 增加「焦点」）；`pointer` 不可用时禁用并显示原因。
- 增加「放大镜设置」图标按钮；窄屏（<360px）可隐藏 `video-state` 文本并保留图标。
- 底部提示文案更新：
  - `双指缩放 · 按住放大 · 拖角标/顶栏调大小和位置`（12px 中文可能过长，可缩短为 `双指缩放 · 按住放大 · 拖动角标调大小`，设置面板可发现更多）。
- 现有 `video-zoom-reset` 按钮：
  - 主视图手动缩放 >1× 时仍显示，行为不变。
  - Full 样式激活时显示当前 `zoom`（如 `2.5× 放大镜`）及「还原」；点击退出当前跟随并恢复 `baseView` / `zoom` 默认（按上下文）。

### 3.6 应用内快捷键（可选硬件键盘/桌面调试）

浏览器无法可靠接管 macOS 系统级 `Option-Command-8/+/-`（会与浏览器缩放/系统冲突），因此提供仅在视频面板聚焦且焦点不在输入控件时生效的应用内快捷键；按钮设置 `aria-keyshortcuts`：

| 键 | 行为 |
|---|---|
| `Z` | 切换放大镜快速暂停/恢复（隐藏/显示跟随表面；`restore` 不改变配置） |
| `+` / `-` | 倍率 ±0.5× |
| `P` | 循环样式 PiP → Split → Full → PiP |
| `M` | 切换模式 finger ↔ pointer（pointer 不可用时跳过） |
| `0` | 恢复当前样式的倍率/尺寸/位置默认值（相当于设置面板「恢复默认」） |
| `Escape` | 关闭设置面板 / 取消固定拖拽 |
| 方向键 | 焦点在缩放角标/分隔条/拖动条上时微调对应参数 |

实现时在 `keydown` 中 `preventDefault()` 仅针对已映射且非浏览器保留的组合；不要监听 `Ctrl/Meta` 组合。

### 3.7 视觉规范

- 沿用现有玻璃暗色风格：
  - 表面背景 `#000`，1px `rgba(255,255,255,0.72)` 边框，圆角 10px，阴影 `0 10px 24px rgba(0,0,0,0.55)` + `inset 0 0 0 1px rgba(0,0,0,0.35)`。
  - PiP 拖动条/角标：半透明黑 `rgba(0,0,0,0.42)`，悬停/聚焦 `rgba(0,0,0,0.7)`；图标 12–14px；视觉 28px，热区 ≥44px。
  - Split 分隔条：12px 可见条 + 44px 热区，中间 3 个点/短横线手柄；边框与阴影同 PiP。
  - 高对比度/强制颜色模式：使用 CSS `@media (forced-colors: active)` 保证边框和手柄可见。
  - `prefers-reduced-motion: reduce`：关闭缩放/位移过渡动画；连续平滑模式直接更新（不做 60ms 平滑也要能工作，或缩短为 0ms）。
  - `invert`：对放大表面 canvas 或 Full 的 `.video-stage` 应用 `filter: invert(1)`；不要把边框/控件一起反色（把 filter 加在 canvas/video 子层）。
  - `smooth`：canvas 设置 `imageSmoothingEnabled = smooth`、`imageSmoothingQuality = smooth ? "high" : "low"`。

---

## 4. 技术实现方案

### 4.1 模块与文件改动

| 文件 | 改动 |
|---|---|
| **新增** `web/src/lib/magnifier.ts` | 纯逻辑：`MagnifierConfig` / `MagnifierLocalState` 类型；`sanitizeMagnifierConfig` / `sanitizeLocalState`；`effectiveMagnifierConfig`；`pipSize` / `splitThickness` / `splitRect` / `pipRect`；`followSourceCenter` / `followSourceRect` / `followFullView`；`normalizeAnchor` / `clampPipAnchor`；`migrateMagnifierPrefs` 纯函数。 |
| `web/src/lib/videoView.ts` | 保留 `fitContain`/`clampView`/`zoomView`/`pinchView`/`panView`/`toSourcePoint`/`fromSourcePoint`/`VideoViewController`；为 `clampView`/`zoomView`/`pinchView` 增加可选 `minScale/maxScale` 或用 `ViewRange` 参数（默认仍 1–4）；把现有 `lens*`/`resizeMagnifierScale` 迁到 `magnifier.ts` 或 re-export 兼容旧导入；`lensMagnification` 标记 deprecated，改用显式 `zoom`。 |
| **新增** `web/src/lib/magnifierPrefs.ts`（或并入 `magnifier.ts`） | `loadMagnifierLocalState()` / `saveMagnifierLocalState()` / `migrateLegacyMagnifierScale()`；所有 `localStorage` 访问 try/catch，SSR/隐私模式安全。 |
| **新增** `web/src/components/MagnifierSheet.svelte` | 手机设置面板；props：`config`、`mode`、`cursorAvailable`、`focusAvailable`、`onChange`、`onClose`、`onReset`。 |
| **新增** `web/src/components/MagnifierSurface.svelte`（可选但推荐） | 统一渲染 PiP/Split 的 canvas、PiP 拖动条/缩放角标、Split 分隔条；props：`videoEl`、`frameRect`、`surface`、`sourceRect`、`zoom`、`invert`、`smooth`、`stationary`、`onPipMove`、`onPipResize`、`onSplitResize`；内部负责 rVFC/rAF 启停与 DPR canvas。 |
| `web/src/components/VideoViewer.svelte` | 接收 `magnifierConfig`（已 merge 后的 effective config）+ 本地状态回调；保留视频/手势控制器；接入 MagnifierSurface、MagnifierSheet、顶部设置按钮、快捷键；Full 样式做 `baseView`/`effectiveView` 切换。 |
| `web/src/App.svelte` | `magnifierSize` 替换为 `magnifierConfig`（默认 `DEFAULT_MAGNIFIER_CONFIG`）；`onConfig` 对 `"magnifier"` 调用 `sanitizeMagnifierConfig(value, previous)` 并将变化字段从本地 overrides 移除；传给 `VideoViewer`。 |
| `web/src/app.css` | `.video-loupe` 演进为 `.magnifier-surface` / 保留旧类兼容；增加 PiP 拖动条、Split 分隔条、设置面板、强制颜色/减少动效样式。 |
| `crates/palmpad-server/src/settings.rs` | 扩展 `MagnifierSettings` 与新增枚举 `MagnifierStyle`、`MagnifierMove`、`SplitEdge`；默认值、serde default、load 校验/clamp；单元测试。 |
| `crates/palmpad-server/src/ws.rs` | 提取 `magnifier_config_json(&MagnifierSettings)` 生成完整配置；`telemetry` 回复使用它。 |
| `crates/palmpad-desktop/src/ui/views/settings.rs` / `shell.rs` | 扩展「屏幕放大镜」卡片控件；通用保存函数 `store_magnifier_settings` 持久化并广播完整 `magnifier` config；`ShellView.magnifier` 保存完整设置。 |
| `docs/protocol.md` | 记录扩展后的 `magnifier` config 字段、默认值、范围和兼容性；Phase 3 记录 `focus`。 |
| `web/tests/magnifier.test.ts`（新增） / `web/tests/video-view.test.ts` | 新增纯逻辑测试；更新旧 `lens*` 导入和断言。 |
| `crates/palmpad-server/tests` / 相应 `#[cfg(test)]` | telemetry payload、settings round-trip/默认/非法值测试。 |

### 4.2 关键数据结构

```ts
// web/src/lib/magnifier.ts
export type MagnifierSize = "small" | "medium" | "large";
export type MagnifierStyle = "pip" | "split" | "full";
export type MagnifierMove = "centered" | "continuous" | "edge";
export type SplitEdge = "top" | "right" | "bottom" | "left";
export type MagnifierFollow = "finger" | "pointer" | "focus";

export interface MagnifierConfig {
  size: MagnifierSize;        // host: medium
  style: MagnifierStyle;      // host: pip
  zoom: number;               // host: 2.5, clamp 1.5..8
  move: MagnifierMove;        // host: centered
  stationary: boolean;        // host: false
  invert: boolean;            // host: false
  smooth: boolean;            // host: true
  restoreZoom: boolean;       // host: false
  splitEdge: SplitEdge;       // host: bottom
}

export interface MagnifierLocalState {
  version: 2;
  mode: MagnifierFollow;                       // default "finger"
  overrides: Partial<MagnifierConfig>;         // 手机本地覆盖
  pipScale: number;                            // 0.6..1.8, default 1
  pipAnchor: { x: number; y: number };         // 0..1, default {x:0.82,y:0.2}
  splitRatio: number;                          // 0.25..0.6, default 0.42
}

export interface MagnifierSurfaceState {
  rect: Rect;                 // viewport CSS px
  scale: number;              // zoom factor
  sourceCenter: Point;        // video source px, maintained for edge/continuous
  visible: boolean;
  canvasRect?: Rect;          // backing store in device px
}
```

`MagnifierFollow` 的 `focus` 在 Phase 1/2 只作为保留类型，UI 禁用；Phase 3 接入后启用。

Rust 侧：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MagnifierStyle {
    #[default]
    Pip,
    Split,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MagnifierMove {
    #[default]
    Centered,
    Continuous,
    Edge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SplitEdge {
    Top,
    Right,
    #[default]
    Bottom,
    Left,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MagnifierSettings {
    pub size: MagnifierSize,
    pub style: MagnifierStyle,
    pub zoom: f32,
    #[serde(rename = "move")]
    pub move_mode: MagnifierMove,
    pub stationary: bool,
    pub invert: bool,
    pub smooth: bool,
    pub restore_zoom: bool,
    pub split_edge: SplitEdge,
}
```

`Default`：`size=Medium, style=Pip, zoom=2.5, move_mode=Centered, stationary=false, invert=false, smooth=true, restore_zoom=false, split_edge=Bottom`。
在 `Settings::sanitized` / `MagnifierSettings::sanitized` 中做 `zoom.is_finite()` 回退与 clamp；非法枚举沿用现有 serde 反序列化失败整份回退默认值的语义（见 §4.5 说明），并加测试保证不会 panic 或写出非法值。

### 4.3 几何与算法

以下函数全部放进 `web/src/lib/magnifier.ts`，不依赖 DOM。

#### 4.3.1 PiP 尺寸与位置

沿用当前 `lensSize` 公式（确定行为，测试继续覆盖）：

```ts
const LOUPE_ASPECT = 16 / 9;
const LOUPE_MARGIN = 8;
const MAGNIFIER_FACTORS = { small: 0.72, medium: 1, large: 1.3 };

function pipSize(viewport: Size, size: MagnifierSize, pipScale: number): Size {
  const minDim = Math.min(viewport.width, viewport.height);
  if (minDim <= 0) return { width: 0, height: 0 };
  const factor = MAGNIFIER_FACTORS[size];
  const scale = clamp(pipScale, 0.6, 1.8);
  const maxWidth = Math.min(
    viewport.width - LOUPE_MARGIN * 2,
    (viewport.height - LOUPE_MARGIN * 2) * LOUPE_ASPECT,
    minDim * 1.55,
  );
  if (maxWidth <= 0) return { width: 0, height: 0 };
  const preferred = Math.max(48 * scale, minDim * 0.66 * factor * scale);
  const width = clamp(preferred, Math.min(64 * scale, maxWidth), maxWidth);
  return { width, height: width / LOUPE_ASPECT };
}
```

固定 PiP 中心：

```ts
function pipCenter(
  target: Point,
  lens: Size,
  viewport: Size,
  mode: MagnifierFollow,
  anchor: { x: number; y: number },
  stationary: boolean,
): Point {
  if (stationary) {
    const desired = {
      x: anchor.x * viewport.width,
      y: anchor.y * viewport.height,
    };
    return clampRectCenter(desired, lens, viewport, LOUPE_MARGIN);
  }
  return mode === "pointer"
    ? lensCenteredPlacement(target, lens, viewport)
    : lensPlacement(target, lens, viewport);
}
```

`clampRectCenter` 即现有 `clampCenter` 按半宽/半高夹紧（`margin=8`）。

#### 4.3.2 Split 矩形

```ts
function splitRect(viewport: Size, edge: SplitEdge, ratio: number): Rect {
  const r = clamp(ratio, 0.25, 0.6);
  if (edge === "top" || edge === "bottom") {
    const thickness = splitThickness(viewport.height, r);
    return {
      x: 0,
      y: edge === "top" ? 0 : viewport.height - thickness,
      width: viewport.width,
      height: thickness,
    };
  }
  const thickness = splitThickness(viewport.width, r);
  return {
    x: edge === "left" ? 0 : viewport.width - thickness,
    y: 0,
    width: thickness,
    height: viewport.height,
  };
}
```

#### 4.3.3 源区域采样

统一用显式倍率 `zoom`（不再使用 `lensMagnification(mainScale)`）：

```ts
// center 是视频源像素；surface 是表面积 CSS px；baseScale = content.width / video.width
// （Full 样式直接使用 content 坐标时，baseScale=1 且单位是 content CSS px）
function sourceRectForCenter(
  center: Point,
  surface: Size,
  zoom: number,
  baseScale: number,
  video: Size,
): Rect {
  const requestedWidth = surface.width / (zoom * baseScale);
  const requestedHeight = surface.height / (zoom * baseScale);
  const fit = Math.min(
    1,
    video.width / requestedWidth,
    video.height / requestedHeight,
  );
  const width = requestedWidth * fit;
  const height = requestedHeight * fit;
  return {
    x: clamp(center.x - width / 2, 0, Math.max(0, video.width - width)),
    y: clamp(center.y - height / 2, 0, Math.max(0, video.height - height)),
    width,
    height,
  };
}
```

- 当 `surface` 为 16:9（PiP）时，`width/height = 16/9`；Split 矩形按自身比例采样，不拉伸。
- 目标靠近视频边缘时源矩形平移而不是缩小；目标本身仍可能在表面内偏离中心，这是预期行为（不会露出黑边）。
- 倍率 `zoom` 独立于主视图 `view.scale`；主视图当前缩放/平移通过 `toSourcePoint(baseView, targetViewportPoint, content, video)` 反映到目标源坐标。

#### 4.3.4 跟随模式（centered / continuous / edge）

把目标的源坐标（或 Full 的 content 坐标）转换为「中心状态」：

```ts
interface FollowState {
  center: Point | null;  // 当前源中心（源像素或 content CSS px）
  updatedAt: number;
}

function updateFollowCenter(
  state: FollowState,
  target: Point,
  surface: Size,
  unitsPerPixel: number, // zoom * baseScale（源像素→表面 CSS px）
  bounds: Size,          // 可移动范围（源像素尺寸或 content 尺寸）
  mode: MagnifierMove,
  now: number,
): Point {
  const sourceRectSize = {
    width: surface.width / unitsPerPixel,
    height: surface.height / unitsPerPixel,
  };
  const clampSourceCenter = (p: Point) => ({
    x: clamp(p.x, sourceRectSize.width / 2, Math.max(sourceRectSize.width / 2, bounds.width - sourceRectSize.width / 2)),
    y: clamp(p.y, sourceRectSize.height / 2, Math.max(sourceRectSize.height / 2, bounds.height - sourceRectSize.height / 2)),
  });

  if (!state.center || mode !== "edge") {
    // centered / continuous：初始对齐目标
    const next = mode === "continuous" && state.center
      ? smooth(state.center, target, now - state.updatedAt)
      : target;
    state.center = clampSourceCenter(next);
  } else {
    // edge：目标在表面安全区内移动时不动；越界时最小平移
    const safe = 0.22; // 每侧 22% 安全边距；Split 可按短边自适应 0.18–0.25
    const projected = {
      x: surface.width / 2 + (target.x - state.center.x) * unitsPerPixel,
      y: surface.height / 2 + (target.y - state.center.y) * unitsPerPixel,
    };
    const left = surface.width * safe;
    const right = surface.width * (1 - safe);
    const top = surface.height * safe;
    const bottom = surface.height * (1 - safe);
    let next = { ...state.center };
    if (projected.x < left) next.x -= (left - projected.x) / unitsPerPixel;
    else if (projected.x > right) next.x += (projected.x - right) / unitsPerPixel;
    if (projected.y < top) next.y -= (top - projected.y) / unitsPerPixel;
    else if (projected.y > bottom) next.y += (projected.y - bottom) / unitsPerPixel;
    state.center = clampSourceCenter(next);
  }
  state.updatedAt = now;
  return state.center;
}

// 连续模式：指数平滑 τ=60ms；dt 上限 50ms，距离 <0.05 视为到达
function smooth(prev: Point, target: Point, dtMs: number): Point {
  if (Math.hypot(target.x - prev.x, target.y - prev.y) < 0.05) {
    return { ...target };
  }
  const dt = Math.min(50, Math.max(0, dtMs));
  const alpha = 1 - Math.exp(-dt / 60);
  return {
    x: prev.x + (target.x - prev.x) * alpha,
    y: prev.y + (target.y - prev.y) * alpha,
  };
}
```

- **重置规则**：隐藏、样式/尺寸/倍率/模式/视频流变化、目标从黑边/不可见重新出现时把 `FollowState.center = null`；下一次显示从目标居中开始。
- **非固定 PiP**：窗口自动跟随目标（手指使用 `lensPlacement`，指针使用 `lensCenteredPlacement`），`move` 主要影响源区域；对固定 PiP / Split / Full 才显著生效。
- **Split 安全边距**：按短边自适应 `safe = clamp(shortSide * 0.22 / surface.width, 0.16, 0.25)`，测试固定为 0.22 也可。
- **`smooth` 渲染选项与 `continuous` 移动模式无关**：前者是采样缩放算法（canvas smoothing），后者是跟随中心的低通平滑，两者命名不要混淆。

#### 4.3.5 Full 样式视图计算

把目标转成 **content 坐标**（`C` 为 1× 的 `content` 矩形）：

```ts
// 指针模式：cursor 归一化 {x,y} → content 坐标
function cursorToContent(cursor: {x:number;y:number}, content: Rect): Point {
  return {
    x: content.x + cursor.x * content.width,
    y: content.y + cursor.y * content.height,
  };
}
// 手指模式：先通过 baseView 把 viewport 手指点映射到源像素，再映射回 content
function fingerToContent(point: Point, baseView: ViewTransform, content: Rect, video: Size): Point | null {
  const source = toSourcePoint(baseView, point, content, video);
  if (!source) return null;
  return {
    x: content.x + (source.x / video.width) * content.width,
    y: content.y + (source.y / video.height) * content.height,
  };
}

function followFullView(
  centerContent: Point,
  content: Rect,
  viewport: Size,
  zoom: number,
  range = { min: 1.5, max: 8 },
): ViewTransform {
  // 把 centerContent 放在视口中心，再夹紧
  const scale = clamp(zoom, range.min, range.max);
  return clampView(
    {
      scale,
      tx: viewport.width / 2 - centerContent.x * scale,
      ty: viewport.height / 2 - centerContent.y * scale,
    },
    content,
    viewport,
    range,
  );
}
```

- `updateFollowCenter` 同样可用于 Full，只是单位和 `surface` 换成 `viewport`、`unitsPerPixel = zoom`、`bounds = {width: content.width, height: content.height}`；`edge` 的安全区作用在视口内，确保目标靠近屏幕边缘时才平移。
- 把 `baseView` 保存进 `VideoViewController`（或 Viewer 内变量）；显示变换 `effectiveView`：
  - 非 Full 或未激活：`effectiveView = baseView`，`applyView` 照旧。
  - Full 激活：`effectiveView = followFullView(followCenter, ...)`，`zoomed` 徽标/重置按钮按 Full 状态更新。
- 手动手势：
  - `finger` 模式未按住：正常操作 `baseView`；按住激活 Full 后：手指抬起恢复 `baseView`，双指捏合直接取消 Full 并结束本次放大（不改写 `baseView`）。
  - `pointer` 模式：视频框上出现触摸指针时暂停自动跟随；`pinch` 修改 `zoom`（本地覆盖，按 `restore_zoom` 持久化），单指拖动只维护临时 `detachOffset`（不改 `baseView`），双击重置 `zoom=2.5` 并清除 offset；所有触摸结束后，指针仍可见则恢复 Full 跟随。
  - 非 Full 或未激活时，双击仍走现有主视图 1×/2× 切换逻辑。

#### 4.3.6 PiP 拖动/缩放与 Split 分隔条

- **PiP 拖动条**：
  - `pointerdown` 记录起始指针位置和当前窗口中心；`pointermove` 计算 `newCenter = startCenter + delta`，经 `clampCenter` 后更新 `pipAnchor = newCenter / viewport`，实时重绘；`pointerup/cancel` 结束并保存本地状态。
  - 若起始 `stationary === false`：先设置 `stationary = true` 并冻结当前位置为 anchor（作为本地覆盖），再进入拖动；松手保持固定。
  - 不把指针事件传给 `VideoViewController`；`stopPropagation()` + `setPointerCapture`。
- **PiP 缩放角标**：
  - 继续用 `resizeMagnifierScale`（以起拖时尺寸为基准的两轴对角比例）；更新 `pipScale`，保存本地状态；`min/max` 0.6/1.8 由 sanitizer 保证。
  - 固定模式下更新缩放后位置仍按 anchor 居中并重新夹紧。
- **Split 分隔条**：
  - 起始记录 `splitRatio` 和该轴 `span`；`pointermove` 按方向计算 `delta / span`，夹紧 0.25–0.6 更新；实时重算表面尺寸和源矩形。
  - 键盘 `ArrowLeft/Right/Up/Down` 根据停靠边增减 0.02；`Home` 0.42。
- **双指冲突**：拖动条/角标/分隔条使用独立 pointer capture 并阻止冒泡；视频区手势控制器不可见这些指针。手指按住放大期间可用第二指操作角标/分隔条（对应用户调整尺寸）。

### 4.4 渲染与性能

- **单一表面 canvas**：PiP 和 Split 互斥，复用同一个 `<canvas class="magnifier-surface">`，按 `effectiveConfig.style` 动态设置 CSS 宽高/位置和 backing store（`dpr = min(3, devicePixelRatio || 1)`）；Full 不用 canvas，直接变换 `.video-stage`。
- **绘制循环**：
  - 只在 `visible && phase === "playing" && document.visibilityState === "visible"` 时启动循环。
  - 有 `video.requestVideoFrameCallback` 时按视频帧回调绘制；不支持时回退 rAF 并限制 ≤30fps（沿用现有 `lastFallbackDraw` 逻辑）。
  - 仅在 `requestDraw` 挂起一帧；隐藏/暂停/切换流/卸载时取消 rAF 和 video frame callback 并清空引用，避免泄漏。
- **绘制**：

```ts
ctx.clearRect(0, 0, canvas.width, canvas.height);
ctx.imageSmoothingEnabled = config.smooth;
ctx.imageSmoothingQuality = config.smooth ? "high" : "low";
ctx.drawImage(video, src.x, src.y, src.width, src.height, 0, 0, canvas.width, canvas.height);
```

  - 无圆形裁剪；圆角/边框由 CSS 负责；反色通过 CSS `filter: invert(1)` 仅作用于 canvas 或 `.video-stage` 内部层。
- **布局刷新**：`ResizeObserver` 监听 `.video-frame`；`orientationchange` 时下一帧重新 `measure`；避免在 rAF 绘制路径调用 `getBoundingClientRect()`（缓存 `frameRect`，在 pointerdown/wheel/scroll/resize 时刷新）。
- **性能目标**：中端手机 60fps 绘制、单 canvas 帧绘制 <5ms；隐藏时无 rAF/回调；不产生额外网络流量（光标遥测已有）。
- **画面清晰度**：源采样区域基于视频像素尺寸计算，避免直接放大低清截图；`zoom` 上限 8× 且当采样源宽高 < 1px 时按 1px 下限处理（数学上 `fit` 已保证源区域至少不完全为 0，但高倍率时建议 clamp 在实现中明确）。
- **主视图与放大镜**：PiP/Split 浮层叠加在 `.video-stage` 之上，使用当前主视图变换映射目标；主视图可独立 1–4× 缩放/平移，不改变放大镜倍率。

### 4.5 协议、服务端与桌面端

1. **`MagnifierSettings` 扩展**（`crates/palmpad-server/src/settings.rs`）：
   - 增加枚举与字段（§4.2）；`#[serde(default)]` 保证旧 `settings.json` 只含 `{"magnifier":{"size":"large"}}` 时其他字段用默认值。
   - 在 `Settings::sanitized` 中调用 `self.magnifier = self.magnifier.sanitized()`：`zoom` 非有限回退 2.5，否则 clamp 1.5..8.0。注意：当前 `Settings::load` 遇到非法 JSON 枚举（如 `size:"bogus"`）会让整份 settings 解析失败并回退 `Settings::default()`（现有测试锁定该行为）；如需单字段回退需自定义 `Deserialize`/`parse`，推荐保持现有整份回退语义，在桌面写配置前保证枚举合法。
2. **配置 payload 单点生成**：在 `palmpad-server` 提供函数：
   ```rust
   pub fn magnifier_config_json(settings: &MagnifierSettings) -> serde_json::Value {
       serde_json::json!({
           "size": settings.size,
           "style": settings.style,
           "zoom": settings.zoom,
           "move": settings.move_mode,
           "stationary": settings.stationary,
           "invert": settings.invert,
           "smooth": settings.smooth,
           "restore_zoom": settings.restore_zoom,
           "split_edge": settings.split_edge,
       })
   }
   ```
   `ws.rs` 的 `telemetry` 回复和 `shell.rs` 的广播都调用它，避免字段遗漏。
3. **桌面 Settings**：
   - `ShellView` 持有 `magnifier: MagnifierSettings`（替换/补充现有 `magnifier_size`；保留 `magnifier_size` 或迁成 `magnifier.size` 访问）。
   - `settings.rs` 卡片按 §3 扩展：样式、尺寸、倍率、移动方式、固定 PiP、反色、平滑、恢复倍率、分屏边；控件按现有 GPUI 分段按钮/滑块/开关风格实现，窄窗口可换行。
   - 任一控件变化：更新 `ShellView` → 调用 `store_magnifier_settings(&desktop.shell, settings)` 持久化并 `app_state.broadcast(Config{key:"magnifier", value: magnifier_config_json(...)})`；沿用 `saved_until` 提示。
4. **协议兼容性**：
   - `ControlMessage::Config` 的 `value` 是 JSON，旧手机端 `sanitizeMagnifierSize` 只读 `size`，会忽略新字段；新手机端对缺失字段取默认值，兼容旧服务端。
   - 不需要提升 `PROTOCOL_VERSION`（仍为 v6）；`docs/protocol.md` 记录扩展字段与默认值。
   - 新手机端初次连接在 `telemetry` 回复中拿到完整配置；之后主机修改即时 `broadcast`。
5. **手机端 `App.svelte`**：
   - 把 `magnifierSize` 替换为 `magnifierConfig`；`onConfig("magnifier", value)` 先 `sanitizeMagnifierConfig(value, prev)`，对比变化字段并通知/清理本地 overrides，再更新 state 传给 `VideoViewer`。
   - `VideoViewer` 持有手机本地状态（`mode`、`overrides`、`pipScale`、`pipAnchor`、`splitRatio`），通过 props/callback 与 `App` 或内部 `magnifierPrefs` 交互；组件销毁再打开时从 localStorage 恢复。
   - `cursorAvailable` 保持现有 `rtcStatus?.cursor === true || videoCursor?.available === true`；新增 `focusAvailable = rtcStatus?.focus === true`（Phase 3）。
6. **docs**：`docs/protocol.md`、`docs/plan-status.md` 更新扩展配置说明和状态。

### 4.6 Phase 3：主机焦点遥测（可选扩展）

macOS `Follow keyboard focus` 无法在纯前端实现；需要主机知道当前键盘焦点/文本插入点的位置。定义可选协议：

- **能力标志**：`rtc` 状态对象增加 `"focus": true|false`（旧客户端忽略该字段）。
- **焦点消息**（仅在能力可用且会话有视频时发送；初始发送 `available` 状态）：
  ```json
  { "key": "focus",
    "value": { "available": true, "x": 0.42, "y": 0.31, "width": 0.08, "height": 0.04, "visible": true }
  }
  ```
  - `x,y,width,height` 归一化到采集视频（`0..1`）；`x,y` 固定为焦点矩形左上角，`width,height` 为矩形宽高（与 DOM 语义一致）；手机取 `(x + width/2, y + height/2)` 作为跟随目标，矩形尺寸可用于后续可选高亮。
  - 发送策略：初始化一次 `available`；之后仅在焦点矩形/可见性变化时发送，限流 ≤10Hz；会话停止/视频停止时发送 `{available:false}` 或交由连接生命周期清理。
- **主机侧接口**：在 `palmpad-media` 视频后端增加可选 `FocusSource`（类似现有 `cursor()`），或在 `palmpad-server` 单独采集；平台实现：
  - Linux：AT-SPI2 / D-Bus 读取 focused accessible object extents；X11/Wayland 能力受桌面环境/权限限制，必须 feature flag/默认关闭并上报 `available=false`。
  - Windows：UI Automation `GetFocusedElement` + BoundingRectangle。
  - macOS：AXUIElement focused element + AXFrame/Caret bounds（需要辅助功能权限）。
  - 隐私：焦点矩形仅在本机会话内传输，不持久化、不进入日志；新权限需明确向用户说明。
- **手机端**：`MagnifierFollow` 增加 `"focus"`；`focusAvailable` 为 true 时头部/设置面板可切换；焦点不可用/消失时按规则回退到 `pointer`（若指针可用）或 `finger`。`move` / `stationary` / `style` 同样作用于焦点目标。
- **不纳入**：Hover Text / Hover Typing / Hover Color。它们需要文本/颜色语义，不是几何缩放；不要用 OCR 蒙混实现，作为独立功能另行评估（若做，优先主机侧辅助功能文本而非手机 OCR）。

### 4.7 不适用或明确延后的 macOS 特性

| macOS 特性 | 处理 |
|---|---|
| Show zoomed image while screen sharing（15.1+） | PalmPad 的放大是手机本地行为，不改变 RTC 上行画面；不适用。若未来需要主机端共享放大，应单独设计主机捕获层缩放，不在本方案。 |
| Flash screen when notification… | 需要主机通知/通知窗口边界遥测，收益低；延后。 |
| Disable Universal Control while zoomed | macOS 专属；不适用。 |
| Zoom each display independently / Choose Display | 当前 RTC 是单一屏幕流；多显示器独立缩放需要主机多流/显示器选择与媒体层改造；不在本期。 |
| Follow keyboard focus / movement speed | 见 §4.6，Phase 3 可选。 |
| Hover Text / Hover Color / Hover Typing | 独立能力，非 Zoom；不在本期。 |

---

## 5. 分阶段实施计划与验收标准

### Phase 1：PiP 对齐 macOS（最小可交付）

**实现任务**

1. 新增 `web/src/lib/magnifier.ts` 与测试：配置 sanitize/默认值/本地状态、PiP 尺寸/位置、显式倍率源矩形、`centered/continuous/edge` 跟随算法、`resizeMagnifierScale`、锚点夹紧/迁移。
2. `videoView.ts` 泛化视图缩放范围（保持默认 1–4×，为 Full 提供 1.5–8× 入口）；移除对 `lensMagnification` 的 PiP 依赖。
3. 扩展 `MagnifierSettings`（Rust）+ `ws.rs` 配置 payload + 文档；保持旧 settings 文件兼容；桌面 Settings 增加 Phase 1 相关字段（至少倍率、移动方式、固定窗口、反色、平滑、恢复倍率）。
4. 改造 `VideoViewer.svelte` / 抽出 `MagnifierSurface.svelte`：
   - 使用 effective config 的显式 `zoom`、`invert`、`smooth`；
   - PiP 拖动条与固定窗口（`pipAnchor`、拖动切换 stationary、双击重置）；
   - 右下角角标继续调 `pipScale`（热区 ≥44px）；
   - `centered / continuous / edge`；
   - 持久化 v2 状态，迁移旧 `palmpad.video.magnifierScale`；
   - 保留手指按住 140ms / 指针模式、画中画不遮挡/边缘夹紧、rVFC/rAF 性能逻辑。
5. 新增 `MagnifierSheet.svelte` 手机设置面板（Phase 1 可先隐藏 Split/Full 选项，或显示但对 Split/Full 禁用；推荐 Phase 2 一起开放，避免半成品 UI）。头部加设置按钮；基础 aria-live/焦点管理/减少动效/强制颜色。
6. 更新提示、无障碍标签、`docs/protocol.md`、`docs/plan-status.md`。

**验收标准**

- 旧服务端只发 `{size}` 时，手机按默认值工作；旧手机收到扩展 payload 不崩、行为不变。
- `zoom` 在 1.5–8.0 有效，非法/缺失回退 2.5；PiP 采样保持 16:9、不拉伸、边缘不露白。
- `stationary=true` 时拖动条移动窗口并持久化；`stationary=false` 时拖动条拖动后转为固定；双击重置正常。
- `edge` 模式目标在安全区移动时源矩形不动，越界时只移动最小距离；`continuous` 平滑无跳变；`reduced-motion` 下仍可用。
- 反色只影响放大内容，不影响边框/控件；平滑开关改变 `imageSmoothingEnabled/Quality`。
- 刷新/重连后：`restore_zoom=false` 倍率回到主机默认，`restore_zoom=true` 恢复本地倍率；几何/模式按规则恢复。
- 单元测试覆盖上述纯逻辑；`npm test -- --run`、`npm run check`、`npm run build` 通过；Rust settings/config 测试通过。

### Phase 2：Split Screen + Full Screen

**实现任务**

1. `magnifier.ts` 增加 `splitThickness` / `splitRect` / Split fallback 判断；`followFullView` 与 Full 目标映射。
2. `MagnifierSurface.svelte` 支持 Split 矩形/分隔条；`VideoViewer.svelte` 支持 Full 样式：保存 `baseView`、计算 effective view、激活/失活、手势暂停/恢复、Full 重置逻辑；复用 `clampView` 范围参数。
3. `MagnifierSheet.svelte` 全量开放：样式（PiP/Split/Full）、分屏边、尺寸/倍率/移动方式/外观等；按样式禁用无关控件；实时预览。
4. 桌面 Settings 补齐全部 Phase 1/2 控件，广播完整配置。
5. 无障碍：Split 分隔条 `role="separator"` + 键盘调节 + `aria-valuenow`；PiP 拖动条/角标键盘操作；快捷键表与 `aria-keyshortcuts`；`aria-live` 样式切换播报。
6. `app.css` Split/Full 样式、强制颜色、窄屏 header 适配；更新文档。

**验收标准**

- Split 四种停靠边、分隔条拖动/键盘/Home/双击重置、小屏自动回退 PiP 均正确；源画面保持矩形比例。
- Full 样式在 pointer/finger 两种模式下跟随正确、缩放 1.5–8× 生效；触摸手势能临时暂停跟随并恢复；失活/流切换后 `baseView` 正确恢复且不残留变换。
- 样式/模式/尺寸/倍率修改实时生效，刷新后按本地/主机优先级恢复；主机 Settings 修改即时广播给在线手机。
- 手机设置面板键盘可完整操作、Escape/遮罩关闭、焦点归还、读屏有状态播报。
- 手动 1–4× 主视图缩放/平移、双击、指针/手指放大镜原有测试不回归；新增 Split/Full 单元测试与手工矩阵通过。

### Phase 3：主机焦点跟随（可选）

**实现任务**

1. 协议扩展：`rtc.focus` 能力位 + `config {key:"focus"}` 遥测；文档与兼容性测试（初始 `available:false`、停止清理、限流）。
2. 主机平台 `FocusSource` 适配：至少实现一个平台（按目标平台优先级），其他平台上报 `available:false`；默认 feature flag 关闭。
3. 手机端 `mode="focus"` 选项与可用性降级；焦点矩形中心复用 `updateFollowCenter` / `followFullView`；可选用焦点矩形检出边缘（不强制绘制高亮）。
4. 焦点隐私说明与权限提示。

**验收标准**

- 主机不支持时 `rtc.focus=false`，手机不显示可选焦点模式，旧有行为不变。
- 支持平台上焦点变化后手机平滑跟随，切窗口/无焦点/视频停止时正确隐藏或回退。
- 焦点数据不写日志/磁盘；测试覆盖增量、限流、断开清理。

---

## 6. 测试计划

### 6.1 Web 单元测试（Vitest，DOM-free）

新增 `web/tests/magnifier.test.ts`，并保留/更新 `web/tests/video-view.test.ts`：

1. **配置 sanitize**
   - 空对象/缺失字段返回全部默认值；`{size:"bogus"}` → `medium`；
   - `zoom: NaN/Infinity/"3.5"` 等处理；`zoom: 0.2 → 1.5`，`99 → 8.0`；
   - 非法 style/move/split_edge 回退默认；
   - 旧 `{size:"large"}` 只产生 size 变化，其余默认。
2. **合并与迁移**
   - host config + overrides 合并；主机字段变化清理对应 override、未变化保留；
   - `restore_zoom=false` 丢弃保存的 zoom；`true` 保留；
   - 旧 `palmpad.video.magnifierScale`（`"1.4"`、非法值）迁移到 v2 `pipScale`；存储抛异常不崩溃。
3. **PiP**
   - 尺寸与 16:9：350×197 medium → ~130.02×73.14；small/large/pipScale 1.5；40×40 夹紧 24×13.5；
   - `pipCenter` 自动摆放（手指避让、指针居中、边缘夹紧）；`pipAnchor` 归一化/旋转夹紧；固定窗口拖动不改内容中心。
4. **Split**
   - 四边 `splitRect` 尺寸/位置；比例 0.25/0.42/0.6 上下限；350×197 bottom → thickness≈82.74；小视口 fallback 条件。
   - 分隔条拖动/键盘步进（纯函数 delta→ratio）。
5. **源矩形与显式倍率**
   - 1× 主视图 + `zoom=2.5` 时采样尺寸与现有 190.2×106.9（1280×720, content 350×197）一致；
   - `zoom=4` 源区域减半；边缘中心 clamp 到 0；不同 surface 宽高比不拉伸；倍率不再随 `view.scale` 自动变化。
6. **跟随模式**
   - `centered`：中心恒等于目标；`continuous`：指数平滑单调逼近（dt=0 不变、dt 大近目标）；
   - `edge`：安全区内移动不变；向右/向下越界产生精确最小位移；边缘 clamp；重置后从目标居中；完整/零 dt/NaN 保护。
7. **Full**
   - `followFullView` 居中目标、`zoom=8` / `1.5` 夹紧、content 边缘 clamp；手势暂停恢复 `baseView` 不改写；双击重置倍率行为。
8. **尺寸调整**
   - `resizeMagnifierScale` 对角两轴、上下限 0.6/1.8、非有限 delta 保护。

### 6.2 Rust 测试

- `palmpad-server`：
  - `MagnifierSettings` 默认值（全字段）；旧 JSON 只含 size 的兼容；新字段 round-trip；`zoom` clamp/NaN 防护；非法枚举按约定回退（沿用整份默认或自定义单字段回退，测试锁定实际实现）。
  - `magnifier_config_json` 输出所有字段且与 serde 命名一致（`move`、`restore_zoom`、`split_edge`）。
  - `ws.rs` telemetry 配置回复包含扩展字段（现有测试扩展断言）。
- `palmpad-desktop`：设置保存/广播 helper 测试（若 GPUI UI 不易单测，至少测试 `store_magnifier_settings` 通过 mock/状态层写入 settings 并广播 payload）。
- `cargo test -p palmpad-server -p palmpad-desktop`、Web 测试/检查/构建全部通过。

### 6.3 手工验证矩阵

| 维度 | 用例 |
|---|---|
| 设备/浏览器 | iOS Safari（PWA 添加到桌面 + Safari）、Android Chrome、桌面 Chromium 调试 |
| 视频 | 16:9 屏幕、带黑边比例、横竖屏旋转、流重连/断线重连 |
| 样式 | PiP、Split 四边、Full；小屏 Split 回退 |
| 模式 | 手指按住/移动/第二指缩放角标；指针可见/隐藏/离开共享屏；两个模式切换 |
| 操作 | 拖动 PiP 条、固定/取消固定、角标缩放、双击重置、分隔条拖动/键盘、旋转后位置夹紧 |
| 外观 | 反色、平滑开/关、reduced-motion、强制颜色/高对比度、深色页面 |
| 无障碍 | VoiceOver/TalkBack 读出设置面板控件与状态；Tab 顺序；Escape；触控目标尺寸 |
| 性能 | 隐藏时无 rAF；页面切后台停止；连续观看 5 分钟无明显发热异常；断流无控制台错误/泄漏 |
| 兼容 | 旧服务端只发 size；旧字段缺失；手机旧本地 localStorage 迁移 |

---

## 7. 风险与应对

| 风险 | 影响 | 应对 |
|---|---|---|
| 光标控制消息与 RTC 视频帧存在时延差 | 指针在 PiP 内略滞后/漂移 | 保持 30fps 光标限流；`edge`/`continuous` 平滑降低抖动；不要过度预测；必要时后续在 RTC 帧加时间戳对齐 |
| 高倍率（8×）源像素不足/视频压缩模糊 | 文字放大后发虚 | 限制 8×；保留平滑开关；边界 clamp；明确这是放大现有流分辨率而非重新采集 |
| 多指操作冲突（按住放大 + 调尺寸/拖动/主视图捏合） | 手势误触发/跳动 | 拖动条/角标/分隔条独立 pointer capture 且 stopPropagation；控制器不接收这些 pointerId；自动化测试覆盖 |
| 固定 PiP/拖动与主视图手势重叠 | 用户想平移主视图却被 PiP 拦截 | 只有拖动条/角标/分隔条接收事件，PiP 内容区域仍可穿透操作主视图（除明确按在拖动条/角标上） |
| 旋转/尺寸变化后窗口出界 | 看不到把手 | 所有 anchor/rect 经 `clampCenter`/`clampRect` 重新计算；ResizeObserver 触发 measure |
| 设置来源冲突（主机 vs 手机） | 桌面改设置不生效或本地调整被重置 | 明确 `effective = host + overrides`；主机变化字段清理 override；文档/测试覆盖 |
| 浏览器/系统快捷键冲突 | 无法接管 macOS 组合键、误触浏览器缩放 | 不监听 Ctrl/Meta 组合；应用内单键快捷键仅在面板聚焦且非输入控件时生效 |
| Safari canvas filter/性能差异 | 反色/平滑表现不一致 | 使用 CSS filter 于 canvas；DPR≤3；低端设备可通过减少 canvas 尺寸/降低更新频率验证 |
| 主机焦点 API 不稳定/权限高 | Follow focus 无法跨平台落地或引发隐私问题 | Phase 3 可选、能力位显式上报、默认关闭、隐私说明、无权限时 `available:false` |

---

## 8. 现有接口映射与实施注意事项

### 8.1 现有函数到新模块的建议映射

| 现位置/函数 | 新归属/处理 |
|---|---|
| `videoView.ts: fitContain/clampView/zoomView/pinchView/panView/toSourcePoint/fromSourcePoint` | 保留；`clampView/zoomView/pinchView` 增加可选倍率范围参数（默认 1–4），供 Full 1.5–8 使用 |
| `videoView.ts: VideoViewController` | 保留手势控制器与主视图；增加方法或由 Viewer 管理 `baseView`/`effectiveView`（建议保留控制器内部 `transform` 为 baseView，Viewer 计算显示变换） |
| `videoView.ts: lensMagnification` | 新 PiP/Split/Full 不再使用；可暂时保留导出避免旧测试/引用编译失败，标注 deprecated 并迁移测试 |
| `videoView.ts: lensSize/lensSourceRect/lensPlacement/lensCenteredPlacement/resizeMagnifierScale` | 迁移到 `magnifier.ts`（或 re-export）；签名中 `lens: Size` 已接受矩形，可直接复用逻辑 |
| `VideoViewer.svelte: prepareLoupe/drawLoupe/updateLoupePosition/applyLensScale/onGrip*` | 拆分为 `MagnifierSurface.svelte` 渲染/手柄事件 + `magnifier.ts` 几何；Viewer 保留视频与手势 |
| `VideoViewer.svelte: mode` | 保留 `finger/pointer`，扩展 `focus`（Phase 3）；本地状态从 `magnifierPrefs` 恢复 |
| `VideoViewer.svelte: magnifierSize` prop | 改为 `magnifierConfig: MagnifierConfig`（或分开 hostConfig/localState）；旧 prop 可暂时兼容包装 |

### 8.2 关键实现顺序（避免大爆炸）

1. 先抽 `magnifier.ts` + 测试，保持现有 PiP 行为等价（除了倍率改为显式 `zoom` 默认 2.5，可在 1× 下完全等价）。
2. 再接 Rust config 扩展与手机 sanitize/merge，用旧服务端/新服务端两台环境验证兼容。
3. 再把 `VideoViewer` 的 canvas 逻辑抽到 `MagnifierSurface`，接拖动/固定/外观/设置面板。
4. 最后加 Split、Full 与快捷键；Phase 3 单独开关推进。

### 8.3 默认行为迁移提示

- 现有 PiP 自动抬升倍率 `lensMagnification(view.scale)` 将被显式 `zoom` 取代：1× 主视图下默认 2.5× 不变；若用户在 2×/4× 主视图下依赖 PiP 自动 3×/6×，升级后可在设置面板手动提高倍率或后续增加可选 `autoBoost`（不建议 MVP 增加复杂度）。
- 现有 `pipScale` 旧 key 迁移后保持视觉尺寸；`size` 主机预设变化仍作为基准尺寸并叠乘 `pipScale`（与当前行为一致）。
- 旧版头部「手指/指针」按钮位置与语义不变，新增设置按钮与 sheet；不破坏现有操作路径。
