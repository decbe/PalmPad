# 手机端屏幕画面底层化 + 触控板常驻交互（修订）

## Context

上一轮把 WebRTC 屏幕画面做成浮在触控板上方的玻璃面板：外层是 `background: var(--glass)` 的白色卡片，带 10px 内边距、边框、阴影、blur，内部还有「电脑屏幕」标题、分辨率/帧率/码率、手指/指针切换和右上角 X。面板覆盖屏幕上部，导致触控板顶部无法触摸；白色底板和固定 12px 留白也不符合 macOS 极简与响应式要求。

本次把画面变成**触控板底层的背景层**：
- 整块删除白色玻璃底板（背景、内边距、边框、阴影、blur）及标题/状态行/模式按钮/X/缩放重置/提示/grip，只留视频矩形本身。
- 左右留白不再写死 12px，改为安全区感知的响应式 token。
- 触控板铺满全屏并始终接收触摸；HUD 半透明覆盖在画面之上。
- 手指/指针切换移到输入卡上方的快捷按键行，与拖拽锁同一胶囊。
- 分辨率/帧率/码率并入现有 HUD。
- 视频不再接收触摸，因此本地双指缩放/拖动/双击移除，放大镜保留（由触控板手指或电脑指针驱动）。

本次只改 `web/` 前端，不涉及 Rust、协议或主机采集。

## 已确认

| 项 | 决定 |
|---|---|
| 白色底板 | 删除整个 `.video-panel`：`background: var(--glass)`、`padding: 10px`、`border`、`box-shadow`、`backdrop-filter`、`border-radius: 18px` 全部移除；只保留视频矩形（黑色、圆角） |
| 画面位置 | 顶栏下方；左右留白响应式（clamp + safe-area）；`width: min(100%, 720px)`；16:9；`max-height: 55dvh` |
| 层级 | 视频 z0 → HUD 半透明 → 触控板 z1；触控板始终可触摸 |
| 视频手势 | 纯显示；本地双指缩放/拖动/双击移除；放大镜保留 |
| 模式切换 | 输入卡上方快捷行，与拖拽锁同一左侧胶囊；右侧保持退格/回车；视频未打开时隐藏模式按钮 |
| 状态信息 | 分辨率/帧率/码率并入现有 HUD（watermark 面板/strip），HUD 关闭时不显示 |
| 关闭 | 右上角 X 删除；由顶栏相机图标负责开关（视频打开时始终可用） |

## 响应式设计 token

放在 `.app`（或 `:root`），视频层与触控板共用：

```css
--video-gutter: clamp(12px, 3vw, 24px);      /* 左右留白：手机 12px，平板最大 24px */
--video-top-gap: clamp(54px, 7vh, 64px);     /* 顶栏下方间距，随视口高度缩放 */
--video-radius: clamp(10px, 3vw, 18px);      /* 视频圆角 */
--video-fade: clamp(16px, 3vh, 32px);        /* 画面下缘淡入触控板背景的距离 */
```

- 左右留白再叠加安全区：`max(var(--video-gutter), env(safe-area-inset-left/right))`。
- 视频宽度 `min(100%, 720px)` 居中；手机上随屏宽收缩，平板上封顶 720px。
- 触控板透明带使用 `onFrameBottom` 实测的画面底部，天然响应旋转/窗口/视频宽高比变化；CSS 兜底值使用同一组 token。
- 如果希望手机完全贴边，只需把 `--video-gutter` 的最小值改为 0，其余规则不变。

## 实现

### 1. `web/src/components/VideoViewer.svelte`：改为背景画面

保留文件名，重写为纯显示组件。

- Props：`stream`、`phase`、`detail`、`magnifierSize`、`cursor`、`cursorAvailable`、`mode`（`"finger" | "pointer"`）、`finger`（`{x,y,show,two}`）、`onFrameBottom: (bottom: number) => void`。移除 `stats`、`onclose`。
- DOM：
  - `.video-backdrop`：
    ```css
    position: fixed;
    z-index: 0;
    top: calc(env(safe-area-inset-top, 0px) + var(--video-top-gap));
    inset-inline: 0;
    padding-inline:
      max(var(--video-gutter), env(safe-area-inset-left, 0px))
      max(var(--video-gutter), env(safe-area-inset-right, 0px));
    pointer-events: none;
    background: none;
    border: 0;
    box-shadow: none;
    backdrop-filter: none;
    ```
    这里没有卡片、没有内边距盒子、没有白色底板；`padding-inline` 只负责响应式留白。
  - `.video-frame`：`width: min(100%, 720px); margin-inline: auto; aspect-ratio`（内联）、`max-height: 55dvh`、`border-radius: var(--video-radius)`、`overflow: hidden`、黑色底；里面是 `<video>`（`object-fit: contain`、muted、playsinline、autoplay）、放大镜 `<canvas>`、连接中/失败的小胶囊 `.video-status`。
  - 不再有标题、状态行、模式按钮、关闭按钮、缩放重置、提示、grip。
- 放大镜：
  - 复用 `web/src/lib/videoView.ts` 的 `fitContain`、`toSourcePoint`、`fromSourcePoint`、`lensSize`、`lensSourceRect`、`lensPlacement`、`lensCenteredPlacement`、`lensMagnification`。
  - 手指模式：`finger.show && !finger.two && mode === "finger" && phase === "playing"` 时，按住 140ms 后显示；手指移动实时更新；抬手、第二指、离开画面/黑边、模式切换、暂停/关流时隐藏。手指坐标是 pad 局部坐标（pad `inset:0`，等于视口坐标），减去 `frameRect` 得到 frame 局部坐标。
  - 指针模式：`cursorAvailable && cursor?.visible && phase === "playing"` 时，用 `fromSourcePoint` 把归一化光标映射到 frame 局部坐标并持续跟随；光标不可用/不可见/离开画面时隐藏。
  - 绘制循环沿用 `requestVideoFrameCallback` + rAF 回退、DPR≤3、`document.visibilitychange` 停/启；隐藏时停循环。
  - 不再读 `localStorage["palmpad.video.magnifierScale"]`；尺寸只由 PC 的 `magnifierSize`（小/中/大）决定，grip 调大小逻辑删除。
- 布局测量：
  - `measure()` 读 `frame.getBoundingClientRect()`，更新 `frameRect`/`contentRect`，重新准备并定位放大镜，并通过 `onFrameBottom(rect.bottom)` 把画面底部传给 App（用于触控板透明带）。
  - `ResizeObserver` 监听 frame；`loadedmetadata`/`resize` 更新宽高比后再 measure；视频流/宽高比变化时重置放大镜。
- 状态：`phase !== "playing"` 时显示居中小胶囊（failed 用 `detail`，否则「正在连接屏幕…」）；播放时不显示任何文字。
- 清理：定时器、rAF/rVFC、`visibilitychange`、放大镜。

### 2. `web/src/App.svelte`：状态、层级与快捷行

- 新增 `let magnifierMode = $state<"finger" | "pointer">("finger")`、`let videoBottom = $state(0)`、`const cursorAvailable = $derived(rtcStatus?.cursor === true || videoCursor?.available === true)`。
- `resetVideoView()` 同时重置 `magnifierMode = "finger"`、`videoBottom = 0`；`toggleVideo()` 打开时 `videoBottom = 0`。
- 当 `magnifierMode === "pointer"` 且 `!cursorAvailable` 时自动回退到 `"finger"`。
- `<main>` style 增加 `--video-bottom:${videoBottom}px`（为 0 时可省略，让 CSS 用兜底值）。
- `<VideoViewer>` 传新 props：`stream/phase/detail/magnifierSize/cursor/cursorAvailable/mode={magnifierMode} finger={finger} onFrameBottom={(bottom) => (videoBottom = bottom)}`；删除 `stats/onclose`。
- `.pad` 增加 `class:video-open={videoOpen}`；pad 内最前面加 `<div class="pad-grid" aria-hidden="true"></div>`（点阵移到这个子层，便于在画面区域遮罩）。
- 快捷行（`pad-actions`）：
  - 左胶囊：拖拽锁 +（视频打开时）分隔线 + 手指按钮 + 指针按钮；`role="group"` 标签视频打开时为「拖拽与放大镜」，否则「拖拽锁」。
  - 模式按钮 40px，复用 `.pad-action`；选中态 `.pad-action.mode.on`（`--accent-soft` + `--accent-text`）；`aria-pressed`；指针按钮 `disabled={!cursorAvailable}` 并给出不可用标题；点击 `haptic(5)` 后设置 `magnifierMode`。
  - 右胶囊保持退格/回车；两胶囊同高、同内边距、同玻璃底，形成对称快捷行；`.pad-actions` 加 `min-width: 0`，320px 窄屏不溢出。
  - 视频未打开时模式按钮和分隔线不渲染，左胶囊回到只有拖拽锁。
- 顶栏视频开关：
  - 条件改为 `rtcStatus?.video === true || videoOpen`，保证视频打开时即使能力位/连接状态变化也能关闭。
  - `disabled={linkDown && !videoOpen}`，等待重连时仍可关闭。
  - 可见文案/aria 统一为「查看屏幕画面 / 关闭屏幕画面」；配对页里指物理电脑屏幕的文案不动。
- `telemetry` 派生增加 `video` 字段：`videoOpen && videoPhase === "playing" && videoStats ? {width,height,fps,bitrateKbps} : null`。

### 3. `web/src/lib/telemetry.ts`：画面参数并入 HUD

- `TelemetrySnapshot` 增加可选 `video?: { width; height; fps; bitrateKbps } | null`。
- `formatMain`：有 video 时加 `画面 1280×720 30fps 1200kbps`（数值取整）。
- `formatVars`：加 `PALMPAD_VIDEO=1280x720@30fps/1200kbps`。
- `formatFields`：在「延迟」后加 `{ label: "画面", value: "1280×720 · 30fps · 1200kbps" }`。
- 没有 video 时不产生任何字段/片段；HUD 关闭时这些内容不渲染。

### 4. `web/src/app.css`：极简视觉与响应式触控板透明带

- 删除旧视频面板样式：`.video-panel` 整块（含 `background: var(--glass)`、`padding: 10px`、`border`、`box-shadow`、`backdrop-filter`、`border-radius: 18px`），以及 `.video-head/.video-title/.video-state/.video-mode/.video-close/.video-overlay/.video-zoom-reset/.video-hint/.video-loupe-grip/.video-stage.animating` 和 `video-hint-in` 动画；保留并简化 `.video-frame`、`.video-stage`、`.video-loupe`。
- 新增：
  - `.video-backdrop`：固定定位、z-index 0、pointer-events none、无背景/边框/阴影/blur，只用响应式 `padding-inline` 控制左右留白。
  - `.video-frame`：`width: min(100%, 720px); margin-inline: auto`、`max-height: 55dvh`、`border-radius: var(--video-radius)`、黑色底、overflow hidden、无手势相关属性。
  - `.video-status`：居中小胶囊、半透明黑底、白字、backdrop-filter、max-width 80%、可换行。
  - 放大镜样式沿用，去掉 grip。
- 触控板背景重构：
  - `.pad` 背景改为「radial glow + var(--pad)」；点阵移到 `.pad-grid`（absolute inset 0、z-index 0、pointer-events none、18px 点阵）。
  - `.pad.video-open` 背景改为：
    ```css
    --video-band: var(--video-bottom, calc(env(safe-area-inset-top, 0px) + var(--video-top-gap) + 55dvh));
    background: linear-gradient(
      to bottom,
      transparent 0,
      transparent var(--video-band),
      var(--pad) calc(var(--video-band) + var(--video-fade))
    );
    ```
  - `.pad.video-open .pad-grid` 用同位置的 `-webkit-mask-image`/`mask-image` 渐变遮罩，让点阵在画面区域消失、下方 `--video-fade` 渐入。
  - `.pad.video-open .hud-panel` 加 `text-shadow: 0 1px 3px var(--surface)`（strip 已有），保证 HUD 压在视频上可读。
- 快捷行：
  - 保持 `.pad-action-group` 的 44px 胶囊、2px 内边距、玻璃底；新增 `.pad-action-sep`（1px × 20px、`--line`、左右 4px）。
  - `.pad-action.mode.on { background: var(--accent-soft); color: var(--accent-text); }`，与拖拽锁的实心 accent 区分。
  - 快捷行使用 flex + 40px 触控目标，不写死宽度；320px 窄屏下左胶囊约 137px、右胶囊约 86px，仍能放下。

### 5. 测试

- `web/tests/telemetry.test.ts` 新增 video 断言：
  - `formatMain` 含 `画面 1280×720 30fps 1200kbps`；
  - `formatVars` 含 `PALMPAD_VIDEO=1280x720@30fps/1200kbps`；
  - `formatFields` 含 `{label:"画面", value:"1280×720 · 30fps · 1200kbps"}`；
  - 无 video 时不含「画面」。
- `web/tests/video-view.test.ts` 保持不变：纯几何库和测试继续保留，组件不再使用手势控制器/缩放导出（可后续再清理，避免本次大范围改测试）。
- 运行 `cd web && npm test`、`npm run check`、`npm run build`。

## 验证

1. 单元/静态检查：上述三条命令全部通过。
2. 真机/模拟器 + 本地主机（需要实际 RTC 会话）：
   - 视觉：白色玻璃底板、标题、状态行、模式按钮、X、缩放重置、提示、grip 全部消失；只剩黑色圆角视频矩形，视频直接坐在页面/触控板背景上，没有卡片内边距、边框或阴影。
   - 响应式：在 320 / 390 / 430 / 768px 宽和横屏下检查左右留白、顶部间距、圆角、下缘淡入随视口缩放；刘海/圆角屏检查 `env(safe-area-inset-*)`；无横向溢出；快捷行不挤爆。
   - 视频关闭：触控板外观与现在一致（点阵、背景、快捷行只有拖拽锁/退格/回车）。
   - 打开视频：画面在顶栏下方、无外壳；画面四周无点阵；画面下方按 `--video-fade` 渐变回触控板背景。
   - 在画面区域触摸：拖拽、轻点、双指滚动/缩放都作用在电脑上，触控板始终有响应；不会触发视频自身的缩放/拖动。
   - 快捷行：视频打开后左胶囊出现手指/指针；切换后选中态正确；指针不可用时按钮禁用；视频关闭后模式按钮消失。
   - 放大镜：手指模式按住约 140ms 出现、跟手、抬手/第二指/黑边隐藏；指针模式跟随电脑光标、光标不可见/不可用时隐藏；画面暂停/重连/关闭时隐藏。
   - HUD：电脑端开启 HUD（面板/strip）时出现「画面 1280×720 · 30fps · 1200kbps」；关闭 HUD 后不显示；HUD 文字压在视频上仍可读。
   - 关闭：顶栏相机图标可关闭；X 不存在；重连中也能关闭。
   - 旋转/窗口变化：画面位置、透明带、放大镜位置同步更新；不出现残留透明带或点阵残留。
   - 浅色/深色主题：视频区域、淡入边、HUD 对比度正常。
   - iOS Safari/Android Chrome：页面不缩放/不滚动；画面层不拦截触摸；放大镜清晰、DPR 正常。

## 注意

- 本次是纯前端改动，不涉及 `palmpad-server`/`palmpad-media`/协议；视频统计来自现有 `RtcVideoStats`。
- 白色底板已整块删除；视频四周露出的是页面/触控板背景（浅色主题下仍是浅色），不是卡片。如果希望视频四周统一为深色，需要另加一层主题化深色底，不在本次默认范围内。
- 左右留白是响应式 token，不是固定 12px；默认最小 12px 是触控呼吸感，若要手机完全贴边把 `--video-gutter` 最小值改为 0 即可。
- 移除视频本地缩放后，放大镜是唯一的局部放大手段；这是已确认的取舍。
- `videoView.ts` 中 `VideoViewController`/`zoomView`/`panView`/`pinchView`/`resizeMagnifierScale` 等导出本次保留（测试继续覆盖），只是组件不再使用；如要彻底清理，建议单独一次提交。
- `localStorage["palmpad.video.magnifierScale"]` 不再使用，旧键留在用户设备上无害；PC 的 `magnifierSize` 仍是唯一尺寸来源。
- 顶栏相机图标是唯一关闭入口，因此它必须在 `videoOpen` 时始终可用（见 §2）。