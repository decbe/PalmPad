# PalmPad UI/UX 全面审查与极简重构实施方案

> **文档性质**：纯方案设计文档（不改动业务代码），可直接作为后续分阶段开发与视觉验收的落地蓝本。  
> **审查范围**：桌面原生控制台 [crates/palmpad-desktop](file:///home/bbc/apps/palmpad/crates/palmpad-desktop)、手机端 Svelte 5 PWA [web](file:///home/bbc/apps/palmpad/web)（含 [apps/mobile](file:///home/bbc/apps/palmpad/apps/mobile) 壳与旧截图参考）、共享配置/状态层 [crates/palmpad-server](file:///home/bbc/apps/palmpad/crates/palmpad-server)、品牌资产 [brand/palmpad.svg](file:///home/bbc/apps/palmpad/brand/palmpad.svg) 及文案规范 [docs/copywriting-zh.md](file:///home/bbc/apps/palmpad/docs/copywriting-zh.md)。  
> **参考视觉证据**：[showcase.png](file:///home/bbc/apps/palmpad/docs/assets/showcase.png)、[android-emulator-connected.png](file:///home/bbc/apps/palmpad/docs/assets/android-emulator-connected.png)、[android-emulator-inserted.png](file:///home/bbc/apps/palmpad/docs/assets/android-emulator-inserted.png)。  
> **说明**：旧版 Tauri 桌面壳 `apps/desktop/` 已弃用，不纳入改造目标，仅做参照。

---

## 一、深入理解：PalmPad 的核心、功能与目标用户

### 1.1 一句话定位

**PalmPad 不是“又一个沉重的远程桌面”，而是「把手机变成电脑的随手无线外设与协同输入台」。**

它在局域网内通过一条 **Noise IK 端到端加密通道**，将手机无感变成电脑的精密触控板、语音/文本输入台、音频收发端点、实时屏幕副窗与快捷启动器。**零云端、零账号、零 API Key、隐私本地优先**是它区别于 TeamViewer / ToDesk / 微信文件传输助手的核心护城河。

### 1.2 核心功能全景（四大闭环）

| 功能域 | 桌面端承担（GPUI 控制台 + 内置 `axum`） | 手机端承担（Svelte 5 PWA / 原生壳） |
|---|---|---|
| **精密指针与键盘控制** | 输入注入（XTEST / uinput / SendInput / CGEvent）、控制权租约仲裁、桌面端收回控制权、触控手感（灵敏度/加速度/惯性/边缘手势）下发 | 全屏多点触控板、单指移动/轻点左键/长按右键、双指滚动/捏合缩放、三/四指手势切窗与导航、单手边缘滚动滑轨、拖拽锁、组合键抽屉与自定义快捷键 |
| **文本与语音上屏** | 三种注入策略（粘贴/逐键/直接注入）、自动/手动发送默认策略、桌面透明输入预览浮窗（Input HUD）、本地 ASR 端侧转写（SenseVoice）、附件落盘与路径插入、发送历史留存 | 底部输入卡片、实时草稿镜像预览、本地语音听写、图片/文件上传进度、发送历史半透明环境条（HistoryStrip）与历史详情页 |
| **音视频与远程协同** | 系统音频采集（Opus / WebRTC，WS 兜底）、屏幕共享采集（Linux portal + PipeWire / Windows DXGI，无人观看自动停采）、手机麦克风虚拟音源（PipeWire）、放大镜基准尺寸、应用快捷方式（≤12 个） | 顶部悬浮胶囊快速开启画面/放大镜/麦克风/电脑声音/全屏/应用图标墙；双模式屏幕放大镜（跟随手指 / 跟随 PC 光标）且支持角标拖拽调整大小 |
| **局域网发现、配对与安全** | 二维码与 2 分钟一次性令牌、HTTPS/CA 证书切换与下载指引、6 位 SAS 验证码审批弹窗、9 项设备细粒度权限开关、撤销设备与保留期、JSONL 审计日志轮转与导出 | 局域网扫描（原生壳）或同源直连（PWA）、SAS 安全码双向核对、断线自动重连、多电脑切换、本地偏好存储 |

### 1.3 目标用户画像与真实痛点

| 用户画像 | 典型使用场景 | 最在意什么 | 最容易被什么劝退 |
|---|---|---|---|
| **A. AI / 口述 / 重度写作与开发者** | 躺在椅背或站立踱步时，用手机输入法/语音往电脑光标处灌大段中文或 Prompt，顺便贴张手机截图 | **上屏稳、延迟低、界面干净不抢视线、发完顺手看一眼历史** | 界面花哨或橙色刺眼、输入栏占屏太高、找不到语音/附件/自动发送开关、断线报错全是术语 |
| **B. 沙发控 / 演示者 / 副屏轻控用户** | 远离书桌看视频、切歌、翻 PPT、在床上远控电脑窗口与声音 | **盲操手感极好、单手可达、一眼看清连没连上、快速切应用/屏幕** | 触控板被工具条挤小、顶栏按钮太密易误触、屏幕放大镜找不到入口、全屏/横屏适配敷衍 |
| **C. 隐私敏感的局域网极客（多设备）** | 多台手机/平板连同一台开发机，按需开合 `mic`/`video`/`files` 权限，排查 Wayland/uinput 问题 | **克制专业的工具美学（Apple / Google 质感）、权限边界清晰、诊断信息直白可控** | 满屏橙色像促销后台、所有状态都是橙色分不清“在线/警告/选中”、撤销按钮巨大无比让人手抖、日志不能直接预览 |

### 1.4 重构北极星：五条设计原则

1. **静谧工具感（Quiet Utility）**：借鉴 macOS System Settings 与 Google Material 3 的克制美学——**90%+ 面积交给中性表面与留白，强调色只占 ≤5% 面积**，服务于焦点与主操作，而不是大面积刷存在感。
2. **语义绝对诚实（Semantic Honesty）**：`强调色（Accent）`、`成功/在线（Success）`、`警告/重连（Warning）`、`危险/撤销（Danger）` 四者严格分离，永远不让一种颜色兼职多个语义。
3. **首屏零噪音（Zero Clutter）**：普通用户永远不该在首页看到开发者遥测串、调试引号或 Unix 时间戳；高级细节收进 `ⓘ` 渐进披露或二级详情页。
4. **触控优先与空间归还（Touch First）**：手机端是一块“无线触控板”，默认态必须把 **≥78% 的视口面积** 归还给触控手势与画面，输入工具随用随展。
5. **毫秒级可感反馈（Crisp Feedback）**：每一次轻点、开关、保存、切换配色、拖拽锁定都有克制而准确的视觉/触觉确认，无多余花哨动画。

---

## 二、现状全面审查（基于真实代码与截图证据）

> [!CAUTION]
> 以下每一条问题均对应当前仓库的真实代码位置或已提交截图，无任何臆测。

### 2.1 P0 级硬伤（必须最先修复）

| # | 位置（证据） | 现状问题 | 严重后果 |
|---|---|---|---|
| **P0-1** | [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L791) 与 [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L843) | **窄屏模式渲染双顶栏 Bug**：`compact`（视口 < 1008px）分支先渲染 `self.render_topbar(...)` 和 `render_compact_nav(...)`，再把**已包含 `self.render_topbar(...)` 的 `page_column`** 放进去。 | 只要窗口窄于 1008px，顶部出现两个完全相同的页面标题栏与“控制权/更多”按钮，既丑又浪费纵向空间。 |
| **P0-2** | [theme.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/theme.rs#L70-L104)、[app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L27-L120) | **橙色主色过重 + 严重 WCAG 对比度不达标 + 语义色混用**：实测对比度：浅色白字压 `#EA580C` 仅 **`3.56:1`**（不达 AA 4.5:1），深色白字压 `#FF9F0A` 仅 **`2.06:1`**（严重不可读！）；桌面端缺少 `accent_text` token，直接拿 `#EA580C` 当文字色（`3.56:1`）；桌面端 `ok` 也设为橙色，导致“服务运行中 / 在线 / 控制中 / 警告 / 选中”全部糊成一片橙黄。 | 既不符合极简克制审美，又在深色模式下直接伤害可读性，用户无法一眼分辨“正常在线”还是“异常警告”。 |
| **P0-3** | [devices.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L299-L317)（见 [showcase.png](file:///home/bbc/apps/palmpad/docs/assets/showcase.png)） | **全宽粉红“撤销此设备”横条**：`Button::danger().label("撤销此设备")` 直接塞在 `v_flex` 中被拉伸至卡片 100% 宽度，每台在线/离线设备底部都是一条刺眼红条。 | 视觉层级彻底失控：最危险、最低频的破坏性动作，竟然成为整个页面面积最大、最抢眼的元素，极易诱导误触与心理紧张。 |
| **P0-4** | [settings.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/settings.rs#L509-L528) | **手机 HUD 预览窗深色模式“白底白字隐形”**：`mini_phone` 背景色写成了 `.bg(p.ink)`（浅色为深灰 `#1d1d1f`，深色反转为近白 `#f5f5f7`！），内部水印文字却是 `gpui::white().opacity(...)`。 | 切换到深色模式后，手机预览模型变成刺眼纯白方块，水印与“预览”文字几乎完全看不见。 |
| **P0-5** | [AppSetup.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSetup.svelte#L27-L30) 与 [#L150-L153](file:///home/bbc/apps/palmpad/web/src/components/AppSetup.svelte#L150-L153)、[app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L186)（见 [showcase.png](file:///home/bbc/apps/palmpad/docs/assets/showcase.png) 右半） | **手机连接首屏两大硬伤**：① `.app` 背景用 `--surface`（纯白 `#ffffff`），`.server-list` 卡片背景也是 `--surface`（纯白 `#ffffff`）且无边框，浅色模式下卡片彻底“消失”融进背景；② 底部常驻渲染开发者遥测行（`未连接 · 上屏 自动 · 指针 0 · 按键 0 · 上屏 0`）。 | 用户第一眼打开产品就觉得像未完成的工程原型，层次扁平且充满内部调试术语。 |
| **P0-6** | [android-emulator-inserted.png](file:///home/bbc/apps/palmpad/docs/assets/android-emulator-inserted.png) 与 [android-emulator-connected.png](file:///home/bbc/apps/palmpad/docs/assets/android-emulator-connected.png) | **旧版安卓截屏暴露的原生壳风险**：标题仍显示旧名 `PhoneMic`、按钮为高饱和绿色，且插入文字后顶栏直接与 Android 系统状态栏时间/电量图标重叠（`safe-area-inset-top` 未生效或 WebView edge-to-edge 适配缺失）。 | 需要同步在文档/截图资产与原生壳 `StatusBar` / WindowInsets 检查中彻底清零，避免品牌混淆与顶栏不可点。 |

### 2.2 P1 级核心体验痛点（决定“好看 100 倍、好用 100 倍”的关键）

| # | 模块 / 文件 | 现状问题 | 影响 |
|---|---|---|---|
| **P1-1** | **品牌一致性**（[brand/palmpad.svg](file:///home/bbc/apps/palmpad/brand/palmpad.svg)、[shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L930-L945)、[AppSetup.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSetup.svelte#L36-L43)、[tray.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/tray.rs#L39-L49)） | 四处 Logo 完全各画各的：官方 SVG 是青蓝紫渐变暗底；桌面侧栏是橙方块塞了个**汉堡菜单图标** `IconName::Menu`；手机连接页是黑底单橙条；托盘回退是纯橙色方块。 | 没有统一品牌识别，侧栏图标甚至会让人误以为“点一下能收起侧栏”。 |
| **P1-2** | **桌面主题切换能力不足**（[shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L1156-L1162)、[shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L1324-L1355)、[AppSheet.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSheet.svelte#L43-L50)） | 只有明/暗/跟随系统 3 态切换，完全不支持用户挑选喜欢的配色方案；且桌面侧栏底部只有一个无文字小图标，发现性弱，设置页里也没有“外观与配色”入口。 | 用户不喜欢默认橙色时毫无退路。 |
| **P1-3** | **桌面概览页信息堆砌**（[overview.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/overview.rs#L86-L476)） | 左栏扫码卡片塞进 HTTPS 分段器、二维码、倒计时进度条、多网卡单选、令牌复制框、iPhone 证书长篇教程；右栏 4 个统计卡直接暴露 `mDNS+Beacon`、`注入帧 · linux-x11 · 错误 0` 等底层术语；“快速上手”常驻占位，即使已配对 10 台设备仍占大片面积。 | 首次配对与日常监控两种心智混在一起，信息噪音极高。 |
| **P1-4** | **桌面设备页权限与操作失衡**（[devices.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L211-L318)） | 9 个权限（文本/指针键盘/文件/音频/麦克风/语音识别/屏幕视频/应用/命令）平铺成一行橙色小胶囊，无分类、无勾选状态图标、无“关闭态”明确对比；没有“全开/只读控/仅输入”快捷预设；卡片里把完整 12 位 hex ID 常驻放大显示；离线与已撤销设备混排无折叠。 | 设备一多（如 `showcase.png` 已有 10 台），视觉密度爆炸，找在线设备、排查某项权限非常费劲。 |
| **P1-5** | **桌面设置页排版零散**（[settings.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/settings.rs#L24-L529)） | 5 张大卡片纵向堆叠，无分组导航；`边缘手势` 开关没使用 `setting_row`（无说明文案）；3 个手感滑块无数值等宽、无基准刻度/恢复默认；`input_hud_card` 把开关与坐标文字挤在同一行且缺乏即时预览；`phone_hud_card` 的 3 段控制与滑块缺乏说明（甚至没说清“顶部细条”适合排查调试、“水印”适合日常使用）。 | 长页面滚动疲劳，关键参数难以直观理解。 |
| **P1-6** | **桌面应用页双层嵌套滚动 + 缺排序**（[apps.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/apps.rs#L46-L52)、[#L302-L307](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/apps.rs#L302-L307)） | `apps-grid` 写了 `max_h(px(560.))` + `overflow_y_scroll()`，嵌套在 `page-scroll` 里形成双滚动条体验；无法拖拽调整手机快捷栏的显示顺序；达到 12/12 上限时未勾选卡片依然像可点一样，点了才报红字错。 | 滚轮经常卡死在内层或外层；用户无法把最常用的应用排在手机第一行。 |
| **P1-7** | **桌面快捷键页交互低效**（[shortcuts.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shortcuts.rs#L445-L795)） | 添加快捷键不支持“按下键盘直接录制组合键”，只能在一块 220px 高的小框里翻找 78 个按钮；无常见预设模板（如截图、锁屏、任务管理器、切换桌面）；点“删除”立即生效无确认无撤销；按钮文案内嵌全角 `＋ 添加`；列表行文字与“编辑/删除”两个实心按钮显得笨重。 | 配一个快捷键成本过高，且极易误删。 |
| **P1-8** | **桌面诊断与审计页泄漏调试细节**（[audit.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L134-L174)、[#L263](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L263)、[#L283](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L283)、[#L399](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L399)） | ① Toast 通知里直接用 `{target:?}`、`{path:?}` 输出带双引号的 Rust Debug 字符串；② `history_time` 在用户界面显示 `刚刚 (1766499123)` 原始 Unix 秒戳；③ 审计日志卡片只能导出/归档，**不能在页面里看最近日志或搜索筛选**；④ 发送历史固定 `.take(20)` 无加载更多、无单条复制。 | 面向普通用户的控制台却处处散发“调试工具”的气息，真正想查问题时又看不到日志内容。 |
| **P1-9** | **桌面 HUD 浮窗与托盘硬编码橙色**（[hud_overlay.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/hud_overlay.rs#L526-L626)、[tray.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/tray.rs#L43)） | `hud_overlay.rs` 中共有 5 处硬编码 `rgb(0xff9f0a)` / `rgb(0xffb340)`，`tray.rs` 回退图标硬编码 `[0xff, 0xea, 0x58, 0x0c]`。 | 即便主窗口换了主题配色，桌面悬浮窗仍顽固显示橙色，视觉割裂。 |
| **P1-10** | **手机端输入栏过度侵占触控板面积**（[AppComposer.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppComposer.svelte#L11-L270)、[state.svelte.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/state.svelte.ts#L170)） | 底部 `composer-shell` 常驻高度约 `198px`（含上方浮动工具条 `记录`/`拖拽`/`键盘` + 72px 高文本框 + 5 个圆形按钮行），在 780–844px 高的手机上永久吞噬 **~25–30%** 触控面积；此外 `app.autoSend` 状态在 [connect.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/connect.ts#L374) 已接入协议，但在手机端**没有任何 UI 状态提示或快速切换开关**。 | 当用户只想当纯触控板或看屏幕时，底部一大块白卡极其笨重且容易误触。 |
| **P1-11** | **手机端顶栏按钮拥挤**（[AppTopbar.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppTopbar.svelte#L35-L147)） | 右侧玻璃胶囊同时可挂载最多 **6 枚图标**（画面、放大镜、麦克风、声音、全屏、应用），在 360–390px 窄屏加上左侧 `serverName + 重连中… + ▾` 后宽度非常紧张，且放大镜图标无语义标签、麦克风和声音图标容易混淆（哪个是手机麦、哪个是听电脑？）。 | 窄屏挤压电脑名称、单手握持不易分辨且易误点。 |
| **P1-12** | **手机端键盘/快捷编辑/历史/抽屉体验割裂**（[KeyboardDrawer.svelte](file:///home/bbc/apps/palmpad/web/src/components/KeyboardDrawer.svelte)、[ShortcutsEditor.svelte](file:///home/bbc/apps/palmpad/web/src/components/ShortcutsEditor.svelte)、[HistorySheet.svelte](file:///home/bbc/apps/palmpad/web/src/components/HistorySheet.svelte)、[AppSheet.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSheet.svelte)） | ① 打开屏幕键盘时整张输入卡直接 `visibility: hidden` 覆盖，原“退格/回车”与抽屉重复；② `ShortcutsEditor` 只用原生 `<select>` 选键，没有常用模板、没有点击删除撤销；③ `HistorySheet` 无搜索框、无按应用筛选、无“重新填入草稿/重发”；④ `AppSheet` 有抓手条（`.grab`）却不支持下拉手势关闭，且未绑定 `Escape` 与背景焦点锁定。 | 交互细节停留在“能用”，远未达到 Apple 原生级“顺手”。 |
| **P1-13** | **横屏布局承诺未兑现**（[app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L2042-L2069)） | 注释明确写着“横屏：触控板继续铺满，键盘从右侧滑入”，实际 CSS 只缩减了文本框与键盘高度，底部输入卡依然横跨整屏压死大半画面。 | 手机横屏看电脑画面/当横屏触控板时可用面积极低。 |
| **P1-14** | **规范与代码脱节**（[docs/copywriting-zh.md](file:///home/bbc/apps/palmpad/docs/copywriting-zh.md)） | 文档要求“所有动画经 `ui/motion.rs`”，但该文件实际上已被移除；文档要求“超过 1 行的说明全部收进 `help_disclosure`”，但全站仅有 `audit.rs` 一处调用，而 `overview.rs` 和 `settings.rs` 仍保留多行长句。 | 缺少统一的动效与渐进披露基础设施，导致视觉质感参差不齐。 |

### 2.3 P2 级打磨细节（决定“精致度与高级感”）

- **浏览器主题色未联动**：[web/index.html](file:///home/bbc/apps/palmpad/web/index.html#L6-L7) 的 `<meta name="theme-color">` 写死 `#F5F5F7` / `#0B0B0C`，未随用户手动切换深浅色或配色主题动态更新。
- **数字抖动**：桌面端倒计时 `120s`、注入帧数、延迟、滑块数值未统一启用等宽数字（`tabular-nums` / `mono_font_family`），数值变化时界面轻微横向跳动。
- **桌面二维码静区与深色适配**：[assets.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/assets.rs#L83-L115) 渲染 QR 码的圆角点阵很细腻，但深色模式下裸露一大块纯白方块略刺眼，建议增加柔和低对比边框与合理静区留白（维持高识别率的同时更和谐）。
- **侧栏细节粗糙**：[shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L906) 硬编码 `.w(px(232.))` 未复用 `layout::SIDEBAR_WIDTH`；无导航分组；不支持 `Ctrl+1..6` / `⌘+1..6` 快捷切换标签页；底部 `服务运行中 0.0.0.0:12000` 裸露监听 IP，`0.0.0.0` 对非极客不友好。
- **桌面 `devices.rs` / `apps.rs` 空态与搜索态混为一谈**：在设备页搜索无结果时仍然显示“还没有配对的手机 + 去扫码配对”，语义错误（应区分“真无设备”与“无搜索匹配 + 清空筛选”）。
- **桌面 `components.rs` 细节**：`modal_overlay` 的 `id` 参数未实际使用、点击遮罩层直接吞掉而不能关闭非阻断确认框（如撤销确认）、缺少 `Escape` 关闭弹窗支持；`segmented` 在折行场景下圆角轨道视觉松散。
- **手机端 `AppComposer` 输入态细节**：`clearDraft` 按钮与长文本换行时重叠风险较高；`composer-card` 使用实色白底而 `topbar` 使用毛玻璃，视觉材质语言不一致；`drag-locked` 状态仅靠触控板边缘 3px 淡晕提示，用户容易忘记自己还锁着左键。
- **手机端 `VideoViewer` 状态表达**：画面断开/授权等待时只有一个居中小黑丸，缺少清晰骨架屏/轻操作提示（例如“请在电脑上允许屏幕共享”）。
- **桌面无系统通知与托盘快捷操作**：[tray.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/tray.rs#L53-L90) 只有显示窗口、HUD 开关、重启、退出；缺少“收回控制权”、“屏幕共享开关”和当前在线状态提示。
- **手机端无长按历史条交互与拖拽锁顶部横幅**：触控板区域没有轻巧的“正在拖拽中 · 点击释放”悬浮小胶囊；历史条在深色画面打开时对比度偏弱。

---

## 三、双端极简配色与主题切换系统（核心重点）

> 针对你明确提出的偏好：**告别当前刺眼橙色，采用 Apple / Google 风格的极简、克制配色，并允许用户自由挑选和切换主题色。**

### 3.1 设计架构：`外观模式 × 配色方案 × 中性底色` 解耦

不要把“深浅色”和“主题色”揉成一个扁平列表，而是拆成两个正交维度（外加一个可选的桌面质感微调）：

1. **外观模式（`appearance`）**：`跟随系统（auto）` / `浅色（light）` / `深色（dark）`
2. **配色方案（`accent`）**：6 套经 **WCAG AA 对比度数学验算** 的克制极简色板，默认设为 **`cupertino`（Apple 蓝）**
3. **语义色严格固定（不随主题色变化）**：
   - `ok`（在线 / 服务运行中 / 已连接 / 权限已开指示点）→ **克制翠绿**
   - `warn`（重连中 / Wayland 限制 / 延迟偏高）→ **柔和琥珀**
   - `danger`（错误 / 撤销设备 / 断开不可逆操作）→ **克制绯红**
   - `accent` → **仅用于主按钮、导航选中态、焦点环、当前激活切换器**

> [!IMPORTANT]
> **必须新增的 2 个 Token（修复旧版对比度硬伤）**：  
> - `accent_text`：专门用于白底/深底/淡底上的强调色文字（避免浅色直接拿主色当文字导致对比度不足）。  
> - `accent_ink`：专门用于主色实心按钮上的前景色（在深色高明度粉蓝/薄荷/白灰按钮上自动切换为深碳黑字，确保对比度远超 `4.5:1`）。

### 3.2 六套极简克制配色方案全量规范（全部通过 WCAG AA 实测）

#### 中性表面层阶（所有配色共用一套 Apple/Google 级克制灰阶；Google 主题微调冷蓝灰底）

| Token | Apple 系浅色（默认） | Apple 系深色 | Google 系浅色（微蓝灰） | Google 系深色 |
|---|---|---|---|---|
| `bg`（画布底） | `#F5F5F7` | `#0B0B0C` | `#F8F9FA` | `#111318` |
| `surface`（卡片/浮层） | `#FFFFFF` | `#1C1C1E` | `#FFFFFF` | `#1B1F26` |
| `fill`（次级控件/轨道） | `#F2F2F7` | `#2C2C2E` | `#F1F3F4` | `#252A33` |
| `surface_3`（悬停/按下） | `#E5E5EA` | `#3A3A3C` | `#E8EAED` | `#323844` |
| `ink`（主文字） | `#1D1D1F`（15.46:1） | `#F5F5F7` | `#202124`（15.27:1） | `#E8EAED` |
| `ink_2`（次文字） | `#48484A` | `#C7C7CC` | `#3C4043` | `#BDC1C6` |
| `muted`（提示/弱文字） | `#6E6E73`（4.66:1） | `#8E8E93` | `#5F6368`（5.74:1） | `#9AA0A6` |
| `line`（细分割线） | `rgba(60,60,67,0.10)` | `rgba(255,255,255,0.10)` | `rgba(60,64,67,0.12)` | `rgba(255,255,255,0.10)` |
| `line_2`（强化边框） | `rgba(60,60,67,0.20)` | `rgba(255,255,255,0.20)` | `rgba(60,64,67,0.22)` | `rgba(255,255,255,0.18)` |
| `pad`（触控板底） | `#ECEEF2` | `#121418` | `#EEF1F5` | `#131720` |
| `pad_dot`（触控点阵） | `#CFD5DF` | `#2A2F3A` | `#CCD3DD` | `#2A3240` |

#### 固定语义色（严格解耦，不随配色切换）

| 语义 | 浅色 主色 / 柔底 / 边框 / 前景对比度 | 深色 主色 / 柔底 / 边框 / 前景对比度 |
|---|---|---|
| **成功 `ok`** | `#16794B` / `rgba(22,121,75,0.10)` / `rgba(22,121,75,0.24)`（白字 **5.43:1**） | `#34C759` / `rgba(52,199,89,0.14)` / `rgba(52,199,89,0.30)`（深字 **8.32:1**） |
| **警告 `warn`** | `#A16207` / `rgba(161,98,7,0.10)` / `rgba(161,98,7,0.24)`（白字 **4.92:1**） | `#F5B82E` / `rgba(245,184,46,0.14)` / `rgba(245,184,46,0.30)`（深字 **10.36:1**） |
| **危险 `danger`** | `#C81E1E` / `rgba(200,30,30,0.08)` / `rgba(200,30,30,0.22)`（白字 **5.74:1**） | `#FF5C52` / `rgba(255,92,82,0.14)` / `rgba(255,92,82,0.30)`（深字 **6.41:1**） |

#### 六套可选主题色板（完整 Light + Dark 参数与 WCAG 实测对比度）

| ID | 名称与风格定位 | 浅色 `accent` / `hover` / `accent_text` / `accent_ink` / `soft` | 深色 `accent` / `hover` / `accent_text` / `accent_ink` / `soft` | 实测对比度（按钮字 / 文本） |
|---|---|---|---|---|
| **`cupertino`** | **Apple 蓝（默认推荐）**<br>macOS Sequoia / iOS 风格，清澈专业、最耐看 | `#0066CC` / `#0055B3` / `#0055B3` / `#FFFFFF` / `rgba(0,102,204,0.10)` | `#409CFF` / `#66B2FF` / `#66B2FF` / `#0A0A0C` / `rgba(64,156,255,0.16)`<br>*(若偏好深色主按钮保持白字，可选 `#0071E3`，白字 4.70:1)* | 浅 `5.57` / `7.12`<br>深 `6.99` / `7.60` |
| **`google`** | **Google 晴蓝**<br>Material You / Workspace 风格，温和明亮，搭配微冷蓝灰底 | `#1A73E8` / `#1557B0` / `#1557B0` / `#FFFFFF` / `rgba(26,115,232,0.10)` | `#8AB4F8` / `#A8C7FA` / `#A8C7FA` / `#0F141C` / `rgba(138,180,248,0.16)` | 浅 `4.51` / `6.95`<br>深 `8.76` / `9.61` |
| **`graphite`** | **石墨黑白**<br>Linear / Apple Pro / Vercel 风格，极致单色克制 | `#18181B` / `#27272A` / `#18181B` / `#FFFFFF` / `rgba(24,24,27,0.08)` | `#F4F4F5` / `#E4E4E7` / `#E4E4E7` / `#09090B` / `rgba(244,244,245,0.14)` | 浅 `17.72` / `17.72`<br>深 `18.10` / `13.96` |
| **`iris`** | **靛紫雾蓝**<br>呼应现有 `brand/palmpad.svg` 紫蓝基因，现代研发感 | `#4F46E5` / `#4338CA` / `#4338CA` / `#FFFFFF` / `rgba(79,70,229,0.10)` | `#818CF8` / `#A5B4FC` / `#A5B4FC` / `#0F1120` / `rgba(129,140,248,0.16)` | 浅 `6.29` / `7.90`<br>深 `6.28` / `8.69` |
| **`sage`** | **鼠尾草绿**<br>Pixel / Notion 柔和自然系，长时间阅读最护眼 | `#2D6A5A` / `#235347` / `#235347` / `#FFFFFF` / `rgba(45,106,90,0.10)` | `#6FBFA6` / `#8ED1BC` / `#8ED1BC` / `#0B1613` / `rgba(111,191,166,0.16)` | 浅 `6.32` / `8.75`<br>深 `8.50` / `9.95` |
| **`teal`** | **海雾青**<br>冷静工具感，干净通透、低攻击性 | `#0E7490` / `#0B5B72` / `#0B5B72` / `#FFFFFF` / `rgba(14,116,144,0.10)` | `#4CC9E0` / `#76D7EA` / `#76D7EA` / `#07161B` / `rgba(76,201,224,0.16)` | 浅 `5.36` / `7.63`<br>深 `9.42` / `10.61` |

> **对比参考**：旧版橙色浅色主按钮 `3.56:1`、深色主按钮 **`2.06:1`**，6 套新方案全部 **≥ 4.5:1（WCAG AA）**，绝大部分达 AAA 级别！  
> **关于旧橙色**：直接移除默认橙色；不再保留高饱和橙色按钮。如对旧用户有顾虑，可将 `cupertino` 设为新默认，不推荐回退橙色。

### 3.3 配色切换交互与双端同步机制

```mermaid
flowchart LR
    A["用户切换外观/配色"] --> B["桌面端：侧栏 Popover 或 设置页"]
    A --> C["手机端：连接与偏好抽屉 AppSheet"]
    B --> D["更新 DesktopApp 状态 & 写入 settings.json<br/>(extra.desktop_theme / extra.desktop_accent)"]
    D --> E["即时重算 Palette 并调用 apply_theme()<br/>同步刷新主窗口 + HudOverlayView + Tray"]
    D --> F{"若开启「同步配色至手机」"}
    F -- 是 --> G["broadcast Config { key: 'theme', value: { accent } }"]
    C --> H["写入 localStorage palmpad.prefs<br/>设置 documentElement data-theme / data-accent"]
    H --> I["动态更新 meta theme-color 与触控板点阵微调"]
    G --> J{"手机端本地是否设为「跟随电脑」？"}
    J -- 是 --> H
    J -- 否 --> K["保持手机端独立配色偏好"]
```

**交互细节设计**：
- **桌面端双入口**：
  1. **快捷入口**（侧栏底部「外观」Popover 升级为「外观与配色」面板）：顶部 3 段分段器（`跟随系统` / `浅色` / `深色`），下方 2×3 配色色板圆点网格（每项展示 20px 纯色圆点 + 2–4 字名称，当前项外圈 `2px` 环 + 右下角极小 `✓`）。点击立刻全局实时换色，不关闭面板方便连续试色！
  2. **完整入口**（「触控与显示」设置页新增**「外观与配色」**卡片，或升级侧栏独立/合并分组）：6 张迷你预览卡（模拟极简窗口顶部色条 + 主按钮 + 选中胶囊，一眼看懂风格差异）+「同步默认配色到手机」开关。
- **手机端入口**：
  - `AppSheet.svelte`（点顶部电脑名胶囊打开）的偏好组中，「主题外观（自动/深色/浅色）」紧接一行**「主题配色」**：横向 6 枚 32px 圆形色板按钮（带 `44×44` 点击热区），激活态带双重同心外环，底部可选「跟随电脑 / 自定义」。
  - 首次打开（未连接电脑前）也能通过连接页右上角轻量外观图标按钮提前切换深浅色与配色。
- **兼容性**：使用既有 `settings.extra` 字段（`desktop_theme`、`desktop_accent`、`sync_accent_to_phone`）与既有 `ControlMessage::Config { key: "theme" }` 广播机制，**无需破坏协议 v6 的线格式**（旧手机端忽略未知 `key`）。

### 3.4 配色系统落地改动清单

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [theme.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/theme.rs#L33-L175) | 新增 `AccentTheme` 枚举（6 个变体：`Cupertino` / `Google` / `Graphite` / `Iris` / `Sage` / `Teal`，默认 `Cupertino`）；`Palette` 增加 `accent_text`、`ok_soft`、`ok_line`、`pad` 等字段；`ok` 改为独立翠绿、`accent` 走当前主题；`apply_theme(mode, accent, cx)` 同步映射到 `gpui-component` 全局 `Theme`。 | 当前写死橙色、缺失 `accent_text`、`ok` 与 `accent` 混用、对比度严重不达标。 | 桌面所有原生控件（按钮、开关、输入框、焦点环、弹窗、滚动条）一行切换即全局优雅换肤，对比度 100% 达标。 |
| [hud_overlay.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/hud_overlay.rs#L526-L626) | 移除全部 5 处硬编码 `0xff9f0a` / `0xffb340`，改为从 `Palette::current(cx)` 读取 `ok`（在线绿点）与 `accent` / `accent_soft` / `accent_text`（拖动边框与锁定标签）。 | HUD 浮窗孤立硬编码橙色，切主题后穿帮。 | 桌面悬浮预览条与主控制台完全统一，且毛玻璃暗底视觉更显精致。 |
| [tray.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/tray.rs#L39-L49) | 回退托盘图标由橙色方块改为使用统一品牌单色模板（或中性深蓝灰底 + 简洁几何图标）。 | 缺失图标资源时出现突兀橙块。 | 托盘区与 macOS/GNOME/Windows 原生状态栏自然融合。 |
| [app.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/app.rs#L102-L120) & [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L138-L141) | `DesktopApp` 与 `ShellView` 增加 `accent_theme: AccentTheme`、`sync_accent: bool` 的加载/持久化逻辑（存于 `settings.extra`）；`ShellView::render` 读取 `(mode, accent)` 传入 `palette(mode, accent)`。 | 支撑配色偏好跨重启持久化。 | 下次启动瞬间恢复用户心仪配色，无闪橙帧。 |
| [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L12-L144) | 重构 CSS 变量分层：把中性层阶、`ok`/`warn`/`danger` 固定语义色与 `[data-accent="..."]` 6 套配色块完全拆开；补齐 `accent_ink` 在深色浅蓝/石墨下的深色前景；统一 `pad` 触控板微冷中性底色。 | 当前全部写死橙色，且部分背景层级混用。 | 手机端零 JS 闪烁、纯 CSS 变量毫秒级切换 6×2=12 种风格组合。 |
| [web/src/lib/storage.ts](file:///home/bbc/apps/palmpad/web/src/lib/storage.ts#L76-L118) & [shell.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/shell.ts#L4-L21) & [index.html](file:///home/bbc/apps/palmpad/web/index.html#L6-L7) | `LocalPrefs` 新增 `accent`（默认 `"cupertino"`）与 `followPcAccent: boolean`；`applyTheme(mode, accent)` 同时写入 `data-theme`、`data-accent` 并动态更新 `<meta name="theme-color">`；在 `index.html` `<head>` 内加一段极简防闪烁初始化脚本。 | 防止首屏闪白/闪橙，让手机浏览器地址栏/状态栏颜色与 App 完全融为一体。 | 原生 App 级的无缝沉浸感。 |
| [web/src/lib/app/connect.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/connect.ts#L357-L410) | 在 `onConfig` 中新增 `key === "theme"` 分支，当 `app.prefs.followPcAccent` 为真时平滑应用电脑下发的默认配色。 | 实现双端风格一体化，又不剥夺手机独立配色自由。 | 配对后手机自动穿上与电脑一致的极简外衣。 |

---

## 四、桌面端（GPUI 原生控制台）逐页改造方案

### 4.1 桌面端整体空间布局重构（改前 vs 改后）

```text
【改造前 showcase.png 痛点】                【改造后：Apple System Settings 极简质感】
┌───────────────────────────────────┐      ┌──────────────────────────────────────────┐
│ [≡] PalmPad      设备管理         │      │ [◈] PalmPad         设备管理    ● 空闲 ⋯│
│     桌面控制台   权限、在线...    │      │                                          │
│                                   │      │  连接                                    │
│ 概览与配对       [10] [1] [空闲]  │      │  ● 概览与配对                   1 在线   │
│ [设备管理 1]     ┌──────────────┐ │      │    设备管理                      (10)    │
│ 触控与显示       │ PWA Android  │ │      │                                          │
│ 应用快捷方式5/12 │ [文][指][文] │ │      │  体验与外设                              │
│ 快捷键映射  2/12 │ [ 撤销红条 ] │ │      │    触控与显示                            │
│ 诊断与审计       └──────────────┘ │      │    应用快捷方式                   5/12   │
│                  (巨型粉红横条!)  │      │    快捷键映射                     2/12   │
│                                   │      │                                          │
│ ● 服务运行中     (橙色Logo像菜单) │      │  系统                                    │
│ 0.0.0.0:12000    (橙色与在线混色) │      │    诊断与审计                            │
│ [☀]                               │      │                                          │
│                                   │      │  ┌────────────────────────────────────┐  │
└───────────────────────────────────┘      │  │ ● 绿点 服务就绪 · 12000   [外观▾]  │  │
                                           │  └────────────────────────────────────┘  │
                                           └──────────────────────────────────────────┘
```

### 4.2 全局外壳与共享组件（`shell.rs` / `components.rs` / `layout.rs` / `assets.rs` / `tray.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L791) & [#L833-L845](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L833-L845) | 修复 `compact` 分支双顶栏 Bug：把 `render_topbar` 从 `page_column` 移出，或只在 `compact == false` 时由 `page_column` 渲染，顶部统一仅保留一份顶栏 + 可横向滑动的紧凑分段导航条。 | 当前视口 < 1008px 会渲染两份完全相同的标题栏。 | 窄屏窗口与分屏模式下布局整洁无重影，立省 ~72px 纵向空间。 |
| [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L866-L995) | ① 侧栏宽度复用 `SIDEBAR_WIDTH`（220–232px）；② 导航项改为**3 组语义分区**（`连接`：概览、设备 / `外设`：触控与显示、应用、快捷键 / `系统`：诊断与审计），字号 11px 弱灰小标题；③ 品牌图标替换掉 `IconName::Menu`，使用 [brand/palmpad.svg](file:///home/bbc/apps/palmpad/brand/palmpad.svg) 衍生单色矢量 Mark（按当前主题 `accent` 着色）；④ 底部状态点改用 `p.ok` 翠绿，文案由 `服务运行中 0.0.0.0:12000` 精简为 `服务就绪 · 12000`（完整监听地址悬停 Tooltip 或点进诊断页查看）；⑤ 底部「外观」改为带文字的轻量按钮（如 `外观 · 浅色`），点击弹出「外观 + 6 配色」面板。 | 解决“汉堡图标冒充 Logo”、侧栏平铺无呼吸感、颜色混淆、`0.0.0.0` 技术词裸露及外观入口太隐蔽的问题。 | 第一眼呈现 macOS Sequoia 系统设置般的精致分层感与统一品牌身份。 |
| [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L1060-L1152) | 顶栏进一步减负：控制权胶囊根据状态换色（空闲=中性灰点、桌面端=翠绿点、手机控制中=`accent` 点 + 紧凑内联 `收回` 按钮，不再突兀弹出大号主按钮）；“在浏览器打开”改为低调次级图标文字按钮；添加键盘快捷键 `Ctrl/⌘ + 1..6` 快速切换 6 个页面。 | 减少顶栏噪音，增强桌面效率与应急收回控制权的可达性。 | 高频切页飞快，顶栏无论在哪个标签页都克制平衡。 |
| [shell.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shell.rs#L1166-L1225) | **SAS 配对审批弹窗升级**：6 位验证码拆为 `123  456` 两个 3 位分组，用独立浅底微圆角卡片承载（tabular 等宽数字，字重 semibold）；增加可见的**剩余倒计时进度细条**（替代静态“2 分钟内有效”文案）；展示请求设备来源图标（iOS / Android / 浏览器）；主按钮文案改为 `确认配对`、副按钮为 `拒绝`；绑定 `Enter` 确认 / `Esc` 拒绝。 | 核对 6 位数字时分组阅读错误率降低，实时倒计时消除“到底还剩多久”的焦虑。 | 安全配对过程极具仪式感与Apple AirDrop式的信任感。 |
| [components.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/components.rs#L40-L455) | ① `card()` 阴影/边框精细化：浅色模式下背景 `#F5F5F7` 配 `#FFFFFF` 卡片 +极细 `0.5px–1px` 柔线，深色模式下靠阶梯亮度与 `rgba(255,255,255,0.08)` 内边线区分，拒绝厚重描边；② `segmented()` 选中态改为苹果风格“轨道内浮动白卡（`surface` + 极轻投影）”，而非橙色底块；③ `modal_overlay()` 支持传入 `on_dismiss`（点击背景或按 `Esc` 关闭非强阻断确认框）；④ 新增统一 `empty_state(icon, title, hint, action)` 与 `badge_toggle(...)`、`section_label(...)`、`copy_button(...)` 组件。 | 现有 `segmented` 与 `nav_row` 全靠淡橙底，换色时显得扁平单调；缺少标准空态与可关闭弹窗能力。 | 全站控件视觉语言如同一套 Apple Human Interface 组件库出品。 |
| [assets.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/assets.rs#L83-L115) & [#L210-L227](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/assets.rs#L210-L227) | QR 码卡片固定保留 `16px` 干净白底静区（保证任何相机秒扫）并在外层增加 `1px` 细边框与柔和微投影，避免深色模式下一块生硬死白；`letter_badge()` 根据名称哈希分配 6 组极低饱和柔和莫兰迪灰彩色（浅底深字），不再全部灰底。 | 提升深色模式和谐度与设备/应用列表的可扫视性。 | 列表扫一眼就能通过柔和色标定位目标应用/设备。 |
| [tray.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/tray.rs#L53-L90) | 托盘菜单补充：`状态摘要（禁用展示：已连接 N 台）`、`收回控制权`（仅手机控制时可点）、`开启/停止屏幕共享`、`刷新配对码`，保留原有的 `显示主窗口`、`桌面输入 HUD`、`重启应用`、`退出`。 | 平时 PalmPad 常驻后台，用户不必每次打开主窗口才能执行高频操作。 | 真正实现“隐身常驻、随手掌控”的桌面工具体验。 |
| 新增 `ui/motion.rs`（对齐 [docs/copywriting-zh.md](file:///home/bbc/apps/palmpad/docs/copywriting-zh.md)） | 恢复并精简统一的轻量动效常量与辅助函数：仅对**出现态**（弹层/横幅/切换页内容/保存成功徽标）做 `160ms ease-out` 淡入 + 4px 微上滑；所有 `hover` 无延迟瞬变；严格遵守系统“减少动态效果”。 | 文档已定义规范但文件缺失，目前界面切换偏硬。 | 克制顺滑，绝无廉价弹跳或空闲 CPU 消耗。 |

### 4.3 概览与配对页（`overview.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [overview.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/overview.rs#L47-L405) | **重构「扫码配对」主卡层级**：① 顶部标题 + 仅在开启 HTTPS 时展示极小绿色锁图标状态（点击看说明）；② HTTPS/HTTP 切换升级为紧凑两段胶囊 `安全连接（推荐）` / `兼容模式`；③ 中心放大清晰二维码（220px）+ **外圈极细倒计时提示**（过期时覆盖柔和磨砂层与居中“已过期 · 点击刷新”按钮，一眼即点）；④ 多网卡地址选择器精简为**紧凑下拉或单行切换**（自动标出“推荐 · 同局域网 Wi-Fi”），不再占大片纵向空间；⑤ **iPhone 证书 3 步教程收进 `help_disclosure`（`ⓘ 首次使用 iPhone 语音？`）**，不再常驻挤占首屏；⑥ 配对链接行合并为单个清爽的 `复制配对链接` 按钮 + 成功绿色勾选态。 | 现在的扫码卡纵向过长（接近 650px），小窗口必须滚动才能看全二维码和按钮，且常驻大段 Safari 教程吓退非 iOS 用户。 | 打开桌面控制台第一眼，**3 秒内就能完成扫码**，卡片紧凑通透、零压迫感。 |
| [overview.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/overview.rs#L407-L476) | **重构右侧状态区**：① 将 4 格统计砖去术语化、重排权重：`在线设备`（大字 + `共 N 台已配对` 小字）、`当前控制`（空闲 / 桌面端 / 手机名，手机控制时内联小号`收回`入口）、`输入通道`（例如 `已就绪` 绿点，hover 或 `ⓘ` 展开 `linux-x11`、帧数与错误数）、`局域网发现`（`已开启` 绿点，`ⓘ` 展开 `mDNS + Beacon`）；② **“快速上手”改为条件显示**：当 `paired_count == 0` 时展示在显眼位置引导扫码；已配对 ≥1 台后自动收起为底部一行轻量链接 `查看连接指引 ⓘ`。 | 避免老用户天天面对“快速上手 1-2-3”和开发者术语 `mDNS+Beacon`、`注入帧`。 | 新手有温暖清晰的引导，老用户获得极致干净的实时仪表盘。 |
| [overview.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/overview.rs#L479-L625) | **屏幕共享卡升级**：状态胶囊用语义色（关闭=灰、准备中=琥珀、共享中/观看中=翠绿/强调色）；参数行用等宽字体精致展示 `1920×1080 · 30 fps · 4.2 Mbps`（仅采集时显示）；把长篇平台说明收进 `ⓘ`；主按钮在开启时使用柔和 `secondary`（停止共享），关闭时使用克制 `primary`（开始共享）。 | 视觉权重更准确，参数易读且不吵闹。 | 远程屏幕状态一眼明朗，一键启停毫不犹豫。 |

### 4.4 设备管理页（`devices.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [devices.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L110-L161) | ① 顶部 3 格摘要卡改为紧凑等高横向 KPI 条（`已配对`、`在线`、`控制权`），全部启用 `tabular-nums`；② 工具栏合并为单行：`搜索框` + `状态筛选分段（全部 / 在线 / 离线 / 已撤销）` + 右侧低调 `清理策略` 下拉（替换平铺的“已撤销记录保留 3天/7天/永久”）；③ 区分**空态（无任何设备→去扫码配对）**与**无匹配态（有设备但搜索为空→清空筛选）**。 | 顶部控件零散堆叠 4 层；搜索无结果文案误导用户。 | 工具栏一行收齐，筛查在线/问题设备效率翻倍。 |
| [devices.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L211-L318) | **设备卡片彻底重做（最关键的高颜值提升之一！）**：<br>① **去掉底部全宽粉红“撤销此设备”横条**，改为卡片右上角低调 `⋯` 菜单（内含 `仅允许输入`、`全部授权`、`复制设备 ID`、分割线、`撤销此设备…`（绯红文字））；<br>② **头部信息精简**：在线头像用 `ok_soft` 淡绿底 + 右下角翠绿圆点；名称右侧放 `控制中`（强调色小标签）与 `在线`（淡绿点字），`ID` 缩为 `· 3e0071` 尾缀（完整 ID 在 `⋯` 复制），右端对齐 `刚刚活跃`；<br>③ **9 项权限改为可交互的分组开关胶囊/矩阵**（分 3 小组：`输入`：文本/指针键盘/命令、`媒体`：音频/麦克风/语音识别/屏幕视频、`协同`：文件/应用），每项**带极小勾选图标或圆点**，明确区分“已开启（强调柔底 + ✓ + `accent_text`）”与“未开启（描边灰底 + 空心/减号 + `muted`）”；<br>④ **已撤销设备默认折叠**到列表最底部的 `已撤销设备（N）▸` 可展开区块，不污染主力视图。 | 解决 `showcase.png` 最触目惊心的“粉红横条屠屏”、9 个权限难以扫描与辨认开关态、离线/撤销记录淹没在线设备等问题。 | 设备页瞬间从“吵闹的表单墙”蜕变为像 **Apple iCloud 设备管理** 一样清澈、从容、一眼可控的高级列表。 |
| [devices.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/devices.rs#L472-L521) | 撤销确认弹窗展示被撤销设备名、是否当前在线、以及清晰后果说明；按钮排布为 `取消`（左）+ `撤销设备`（右，克制绯红）；支持 `Esc` 关闭；撤销成功后在页面右下角弹极简 Toast 并提供清晰的引导文案。 | 加强破坏性动作的安全感与操作闭环。 | 平时低调不吓人，真要撤销时安全清楚。 |

```text
【改造后设备卡片示意（单卡高度减少 ~35%，视觉噪音减少 80%）】
┌──────────────────────────────────────────────────────────────────────────┐
│  (P●)  PWA · Android   [在线]  [控制中]         最近活跃 刚刚     [⋯]   │
│        ID 3e0071…                                                        │
│  ──────────────────────────────────────────────────────────────────────  │
│  输入  [✓ 文本] [✓ 指针键盘] [✓ 命令]     协同  [✓ 文件] [✓ 应用]       │
│  媒体  [✓ 音频] [✓ 麦克风] [✓ 语音识别] [ 屏幕视频 ]                    │
└──────────────────────────────────────────────────────────────────────────┘
   ↑ 点 [⋯] 展开：设为只读输入 / 开放全部权限 / 复制完整 ID / ─ / 撤销此设备…
```

### 4.5 触控与显示页（`settings.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [settings.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/settings.rs#L24-L40) | **重排卡片结构为 Apple Settings 分组风格**，顶部增加一张 **`外观与配色`** 卡片（与侧栏 Popover 联动：浅/深/跟随系统 + 6 套迷你配色预览卡 + 同步到手机开关）；其余卡片按频率排序：`文本输入` → `触控手感` → `桌面输入浮窗` → `手机端状态与放大镜`；所有卡片改用统一的 `setting_row` + 细分割线，**“已同步至在线设备”** 改为顶部悬浮轻提示/统一右上角瞬态胶囊，避免在每张卡片里重复跳动。 | 把用户最想改的“配色外观”放在触控设置顶层，且统一全页行间距与对齐轴线。 | 整体韵律极其整齐，像打开 macOS“系统设置 → 触控板”一样舒服。 |
| [settings.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/settings.rs#L140-L280) | ① 3 个手感预设（`精准办公` / `均衡默认` / `大屏极速`）升级为一体化分段轨道控制器，并加一行“当前为自定义”状态（当拖动偏离预设时自动切到自定义态，并提供 `恢复默认` 小字按钮）；② 3 个滑块右侧数值启用等宽字体（`1.60` / `0.35` / `0.00`）且标注两端语义极值（如 `慢 ↔ 快`、`无 ↔ 强`）；③ 修复 **`边缘手势`** 行，改用标准 `setting_row("边缘手势", "三指切窗与四指前进后退", switch)`。 | 消除“调完参数不知道哪个预设生效、滑块数值 0.15 到 2.35 不知道意义、边缘手势缺说明”的困惑。 | 用户调手感就像调 Apple 鼠标速度一样直觉、可逆。 |
| [settings.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/settings.rs#L317-L529) | ① **修复 `mini_phone` 深色模式隐形 Bug**：预览框底色改为固定深色模拟屏幕 `#121418`（加外框 `#3A3A3C` 模拟手机边框，浅/深模式都清晰），并在里面画出真实比例的模拟元素（顶部状态胶囊 + 模拟点阵触控区 + 底部小输入卡），**实时渲染出 `顶部细条` 与 `右上角水印字段` 的真实效果与不透明度**；② `input_hud_card` 把开关、位置信息、`恢复默认位置` 收进两行干净 `setting_row`，并加一个 `预览效果` 小按钮（临时在桌面浮层显示一句样例文字 3 秒方便调位置！）；③ `magnifier_card` 并入手机显示分组，节省独立大卡片空洞感。 | 修复 P0 隐形 Bug；用户无需拿手机反复试错就能在电脑上看到手机 HUD 的真实样子与桌面浮层的位置。 | 所见即所得，配置效率提升数倍。 |

### 4.6 应用快捷方式页（`apps.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [apps.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/apps.rs#L46-L52) | **去掉 `apps-grid` 的 `max_h(px(560.))` 与内部 `overflow_y_scroll()`**，直接让整个页面由外层 `page-scroll` 单层顺滑滚动，并把搜索/筛选工具栏吸顶或保留在紧凑页头。 | 消除最恼人的双层滚动陷阱。 | 鼠标滚轮与触控板滑动丝滑到底。 |
| [apps.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/apps.rs#L91-L293) | ① 顶部新增**「已固定至手机（N/12）」紧凑横向预览托盘**（真实模拟手机端 4 列小圆角图标排布），支持左右调序（`←`/`→` 或拖拽排序）与一键点 `×` 移除；② 下方「全部已安装应用」网格采用更克制的 2–3 列自适应卡片，把内部 `.desktop` 长 ID 收弱为极简副文本或仅 hover 显示；③ 达到 12/12 上限时，未选中项视觉轻微淡化（opacity 0.55）并悬停提示“已满 12 个，请先移除一个”，不再先点再报错。 | 用户终于能直观看到“手机上打开应用面板会是什么顺序”，且不会误点报错。 | 所见即所得的快捷栏编排体验。 |

### 4.7 快捷键映射页（`shortcuts.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [shortcuts.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shortcuts.rs#L411-L539) | ① 列表行升级为**键帽视觉语言（Keycap）**：右侧用精致立体描边小键帽渲染 `Ctrl` `+` `E`（字体等宽），左侧显示自定义标签；行尾的实心“编辑/删除”按钮改为 hover 可见的低调图标按钮（`Pencil` / `Trash`），降低视觉噪音；② 列表支持**常见预设模板一键添加**（如：截屏 `PrtSc`、锁屏 `Meta+L`、切换窗口 `Alt+Tab`、保存 `Ctrl+S`、全屏 `F11`、静音）；③ 删除按钮改为二次确认或提供 4 秒内可点击的**「已删除 · 撤销」轻提示**；④ 按钮文案由 `＋ 添加` 改为图标 `Plus` + `添加快捷键`。 | 现有列表文字平淡、操作按钮笨重、空态门槛高、删除不可逆。 | 像 Raycast / macOS 键盘快捷指令一样酷炫、直观、高效。 |
| [shortcuts.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/shortcuts.rs#L541-L795) | 编辑器增加**「点击后直接按下键盘录制」**交互模式（按下 `Ctrl+Shift+P` 自动解析修饰键 + 目标键，保留现有的分组点选作为补充/微调），并将 78 键分组选择器用 `分类标签（字母/数字/功能/导航/媒体/标点）` 替代 220px 小滚动框；保存前检测与已有快捷键是否重复并温和提示。 | 把原本需要点 3–4 次翻滚动条的流程缩短为“按一下键盘 + 起名 + 回车”。 | 配置效率提升 5 倍以上。 |

### 4.8 诊断与审计页（`audit.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [audit.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L262-L296) | 去掉 Toast 中 `{target:?}`、`{path:?}` 的 Rust Debug 格式化，改用 `target.display()`；文案严格按“文件已保存至 …”输出；补充一个 `打开所在目录` 便捷按钮（复用系统文件管理器）。 | 彻底消灭带转义双引号的工程师式弹窗。 | 专业干净的桌面软件质感。 |
| [audit.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L133-L206) & [#L385-L400](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L385-L400) | ① **`history_time` 删除原始 Unix 时间戳 `({at})`**，改为人类可读格式（`刚刚` / `3 分钟前` / `今天 21:42` / `12-20 14:05`）；② 每条历史记录增加极小**`复制`图标按钮**与失败原因提示，支持搜索关键字与**`加载更多`**（突破硬编码 `.take(20)`）；③ 保留条数选择器加一个 `已关闭` 确认提醒（因为“关闭会清空已有记录”是不可逆破坏动作！）。 | 修复泄露时间戳的硬伤；补齐排查和复用的真实需求；防止误点“关闭”清空所有历史。 | 发送历史页从“只能看 20 条的静态框”变成真正好用的记录中心。 |
| [audit.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L209-L301) & [#L41-L86](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/audit.rs#L41-L86) | ① 审计日志卡片新增**可折叠的「最近日志预览（近 50 条）」**（带级别/事件类型筛选：`全部 / 配对 / 权限 / 媒体 / 异常`，可读中文事件摘要，如 `设备「Android」已授予 麦克风 权限`），展开后再看原始 JSONL；② 运行环境卡片增加**一键「复制诊断摘要（已脱敏）」**按钮，方便提 Issue 排查；每项环境行配极小状态灯（绿/琥珀/红）。 | 让用户真正看得懂日志、一秒复制脱敏报告，无需切去终端跑 CLI。 | 把专业诊断能力无门槛地交付给普通用户。 |

### 4.9 桌面输入预览浮窗（`hud_overlay.rs`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [hud_overlay.rs](file:///home/bbc/apps/palmpad/crates/palmpad-desktop/src/ui/views/hud_overlay.rs#L496-L693) | ① 全部颜色接管自主题 `Palette`（去除硬编码橙色）；② **收敛态小胶囊**精致化：从纯灰圆角条升级为带微妙边框的高斯暗底胶囊（`● PalmPad` 仅 6px 翡翠绿呼吸微点 + 11px 低调灰字）；③ **展开输入态**增加顶部细微状态栏（`手机输入中…` vs `已发送 ✓` 短暂绿闪 600ms），正文用更清晰舒适的字距与行高，支持显示长文尾部滚动/渐隐（确保总能看到最新打出的字！）；④ 悬停态按钮改为小图标+文字（`锁定`/`解锁`、`隐藏`），减少文字密度；⑤ **增加对齐吸附参考提示**：拖动靠近屏幕底部居中时提供柔和视觉吸附反馈。 | 现在 HUD 颜色写死橙色、长文本可能被裁掉尾部最新文字、用户发完不知道上没上屏。 | 宛如 macOS 原生 Spotlight / 浮动听写胶囊般精致优雅。 |

---

## 五、手机端（Svelte 5 PWA & 移动壳）逐屏改造方案

### 5.1 手机端触控主屏核心重构：释放 25% 屏幕面积的三态 Composer

> 这是手机端**“好用 100 倍”的头号杀手锏**。当前底部常驻 ~198px 实色卡片，未来改为**「极简胶囊态 ⇄ 输入展开态 ⇄ 键盘抽屉态」**平滑三态切换。

```text
【改造前：常驻 ~198px 吃掉近 30% 屏幕】          【改造后：三态智能输入栏】

  (● MacBook ▾)      [视][放][麦][音][全][应]     (● MacBook ▾)        [视] [音] [应] [⋯]
  ┌ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ┐    ┌ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ─ ┐
  │ · · · · · · · · · · · · · · · · · · · │    │ · · · · · · · · · · · · · · · · · · · │
  │ · · · · ·  触控区被压小 ~30%  · · · · │    │ · · · · · · · · · · · · · · · · · · · │
  │ · · · · · · · · · · · · · · · · · · · │    │ · · · · ·  ≥78% 净空触控板  · · · · · │
  │ · · · · · · · · · · · · · · · · · · · │    │ · · · · · · · · · · · · · · · · · · · │
  │ [记录]                    [拖拽][键盘]│    │ · · · · · · · · · · · · · · · · · · · │
  │ ┌───────────────────────────────────┐ │    │ · · · · · · · · · · · · · · · · · · · │
  │ │ 随心输入                          │ │    │        (淡出历史 2 条 + 记录图标)     │
  │ │                                   │ │    │ ┌───────────────────────────────────┐ │
  │ │ [+] [麦]              [⌫] [↵] [↑]│ │    │ │ [⌨]  点此输入或语音…   [🎤] [⊞] │ │  ← 极简胶囊态 (仅 ~58px!)
  │ └───────────────────────────────────┘ │    │ └───────────────────────────────────┘ │
  └───────────────────────────────────────┘    └───────────────────────────────────────┘
                                                ↑ 点击文本框自动展开完整多行输入 + 附件 + 自动/手动徽标 + 发送 ↑
                                                ↑ 点击 [⊞] 切换快捷键盘抽屉（同高度覆层，支持下滑收起）      ↑
```

```mermaid
stateDiagram-v2
    [*] --> 极简胶囊态: "默认进入 / 发送完成 / 点触控板空白处"
    极简胶囊态 --> 输入展开态: "点击输入框 / 添加附件 / 语音听写中"
    极简胶囊态 --> 键盘抽屉态: "点击 [⊞] 键盘键"
    输入展开态 --> 极简胶囊态: "清空且失焦 / 点击触控板 / 发送完成"
    输入展开态 --> 键盘抽屉态: "点击 [⊞] 键盘键（自动收起系统输入法）"
    键盘抽屉态 --> 输入展开态: "点击顶部返回输入 / 触发语音听写"
    键盘抽屉态 --> 极简胶囊态: "下滑抽屉 / 点收起 / 点触控板"
```

### 5.2 逐屏改造清单（`改哪里 / 怎么改 / 为什么改 / 预期效果`）

#### A. 连接与配对页（[AppSetup.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSetup.svelte) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L1514-L1790)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [AppSetup.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSetup.svelte#L12-L155) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L186) | ① `.setup` 背景改用 **`var(--bg)`**（浅色 `#F5F5F7` / 深色 `#0B0B0C`），让内部 `var(--surface)` 白卡拥有清晰的苹果分组层级与 `1px solid var(--line)` 细边线；② **彻底移除首屏底部的 `<div class="hud setup-hud">` 开发者遥测字符串**（如确实需要调试信息，藏到“连点 Logo 5 次”彩蛋或偏好页“诊断详情”里）；③ **Logo 统一**为 [brand/palmpad.svg](file:///home/bbc/apps/palmpad/brand/palmpad.svg) 衍生单色/主题色标；④ 标题栏右侧增加轻量外观切换小图标按钮（未连接时也能切深浅色与配色！）；⑤ **配对 SAS 页增强**：把 6 位验证码渲染为两个 3 位独立等宽大数字卡 + 清晰安全图标 + 主色轻微呼吸提示，下方提供清晰的“数字一致，请点电脑端「确认配对」”状态文案。 | 修复 `showcase.png` 右侧“白卡融进白底看不见”与“底部暴露 `指针 0 · 按键 0`”两大 P0 硬伤。 | 手机首屏打开的一瞬间，清爽、可信、高级感直接拉满，媲美 Apple HomePod / AirPods 配对页。 |

#### B. 悬浮顶栏（[AppTopbar.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppTopbar.svelte) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L201-L263)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [AppTopbar.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppTopbar.svelte#L9-L164) | ① 右侧玻璃胶囊做**严格减负**：默认常驻只留 **3–4 个高频核心键**——`查看屏幕`、`电脑声音`、`应用快捷栏`、`⋯ 更多`（开启屏幕时动态出现`放大镜`小图标，或把`放大镜`/`手机麦克风`/`全屏`收进轻盈的 `⋯` 悬浮菜单并显示带文字的图标行，**彻底消除“哪个图标是麦、哪个是听电脑”的困惑！**）；② 正在使用手机麦克风或画面时，左侧连接胶囊内紧跟极小彩色状态指示点（绿/主题色脉动），一眼感知“正在传输麦克风/屏幕”；③ **修复安卓原生壳状态栏安全区**：在 `apps/mobile` 侧核查 `Viewport` 与 `StatusBar` / edge-to-edge inset 映射，确保 `env(safe-area-inset-top)` 在 Android WebView 下始终 ≥ 系统状态栏高度。 | 当前右侧塞满 6 枚无字图标，窄屏挤压电脑名，图标语义难猜；旧安卓截图已暴露状态栏重叠风险。 | 顶栏像 iOS 灵动岛一样精致紧凑、零挤压、零误触。 |

#### C. 全屏触控板与反馈（[AppPad.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppPad.svelte) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L627-L695)、[#L1061-L1150](file:///home/bbc/apps/palmpad/web/src/app.css#L1061-L1150)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [AppPad.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppPad.svelte#L64-L101) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L1061-L1150) | ① **新增“拖拽锁定”悬浮状态胶囊**：`dragLocked === true` 时在顶栏下方正中弹出轻盈的强调色小胶囊 `已锁定左键拖拽 · 点此释放`，防止用户忘掉锁状态；② **手指跟踪点 & 点击涟漪升级**：改用柔和半透明 `accent_soft` 晕影 + 细腻缩放，右键用 `warn` 淡圈、中键用中性灰圈，不再像生硬圆环；③ **单手边缘滚动滑轨升级**：静止时几乎隐身（仅 `2px` 微淡细条），触摸后丝滑加宽至 `6px` 并着色 `accent` 伴随轻震动；④ **首次手势引导 `pad-coach`**：改为 4 行图示化极简磨砂卡片（1 指 / 2 指 / 3 指图标），停留 4 秒或首次滑动后优雅淡出，并在 `AppSheet` 提供“重新查看手势说明”入口。 | 提升盲操直觉性与反馈质感，消除“拖拽锁忘了释放”、“手势引导一闪而过以后再也找不到”的痛点。 | 摸起来像在摸一块有生命力的玻璃 MacBook 触控板。 |
| [AppPad.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppPad.svelte#L51-L62) | **优化右上角遥测水印 HUD**：日常模式默认仅保留极克制的 2 行（延迟 `12 ms` + 连接状态），其它技术指标（帧数/覆盖/速度）收纳为 `AppSheet` 内的可选项“详细遥测”，并提高视频打开时的底衬对比度。 | 默认满屏 `指针 245 / 速度 0 px/s` 太像测试面板，分散触控注意力。 | 默认纯净高级，极客需要时仍可一键开启完整遥测。 |

#### D. 智能三态输入栏（[AppComposer.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppComposer.svelte) & [composer.ts](file:///home/bbc/apps/palmpad/web/src/lib/app/composer.ts)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [AppComposer.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppComposer.svelte#L11-L270) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L699-L1060) | ① **材质统一**：与顶栏一样改为细腻**毛玻璃浮层（`var(--glass)` + `backdrop-filter: saturate(180%) blur(20px)` + `0.5px–1px var(--glass-line)`）**；② **实现上述三态切换**：默认**极简胶囊态（高 ~58px）**，仅含 `单行输入提示`、`语音`、`键盘抽屉 [⊞]`（无文本框展开时释放近 **140px** 触控高度！）；点击输入框或有草稿/附件时平滑过渡到**展开态**（显示多行文本框、`+ 附件`、`语音`、**`自动/手动` 小胶囊开关（绑定 `app.autoSend`，让手机端首次直观可见发送模式！）**、`发送` 实心按钮）；把低频的 `记录` 图标缩到胶囊左侧微按钮或历史条末端；③ **录音中视觉重构**：`dictationState === "recording"` 时呈现简洁动态声波条与录音秒数 + `取消` / `完成`，不再仅靠小圆点闪烁；④ **去除重复的退格/回车图标**在键盘抽屉开启时的遮挡重叠；⑤ 修复 `clear-btn` 与长文最后一行的安全右内边距，避免文字压住叉号。 | 彻底解决底部卡片吞噬 30% 触控区、`autoSend` 不可见、材质不统一、录音状态反馈单薄等问题。 | 触控区变大近 **1.3 倍**，输入时又有 iMessage / 微信语音级的精致体验。 |

#### E. 屏幕共享与放大镜（[VideoViewer.svelte](file:///home/bbc/apps/palmpad/web/src/components/VideoViewer.svelte) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L2285-L2398)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [VideoViewer.svelte](file:///home/bbc/apps/palmpad/web/src/components/VideoViewer.svelte#L764-L808) & [app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L2300-L2398) | ① `.video-frame` 增加细腻 `14px` 圆角、`1px solid rgba(255,255,255,0.12)` 极细内描边与柔和悬浮阴影（告别黑框直切边）；② 等待出画/授权期间，显示**极简暗色骨架微光 + 中文引导胶囊**（例如“等待电脑允许共享屏幕…” / “重连中…” + 重试按钮）；③ 放大镜边缘升级为 `1.5px solid rgba(255,255,255,0.85)` + 精致双层阴影，首次弹出放大镜时右下角拖拽柄轻微高亮 1.5s 提示“可拖大小 · 双击复位”。 | 提升画面沉浸感、等待可预期性与放大镜可发现性。 | 看电脑画面就像在 iPad / iPhone 上看原生 AirPlay 副屏。 |

#### F. 屏幕键盘抽屉 & 自定义快捷键编辑器（[KeyboardDrawer.svelte](file:///home/bbc/apps/palmpad/web/src/components/KeyboardDrawer.svelte) & [ShortcutsEditor.svelte](file:///home/bbc/apps/palmpad/web/src/components/ShortcutsEditor.svelte)）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [KeyboardDrawer.svelte](file:///home/bbc/apps/palmpad/web/src/components/KeyboardDrawer.svelte#L54-L198) | ① **清晰区分修饰键粘滞状态**：按下 `Ctrl`/`Alt`/`Shift` 后用实心 `accent`（而非淡底）显示激活，并提示当前粘滞组合；② **视觉区分「来自电脑」与「本机快捷键」**：来自电脑同步的键带极小电脑图标角标，避免用户以为自己能删它；③ **长按连发**：退格与方向键支持长按连续触发（`400ms` 延迟后 `60ms` 节流），手机操控文本光标和删字体验质变；④ **真正兑现横屏侧滑**（[app.css](file:///home/bbc/apps/palmpad/web/src/app.css#L2044)）：`@media (orientation: landscape)` 时将键盘抽屉停靠在屏幕右侧宽 `min(340px, 46vw)`，左侧保持整块触控板/画面通畅。 | 解决长按不能连发、修饰键状态不够醒目、横屏评论与实现不符等问题。 | 手机端横屏操控与快捷键体验达到“外接掌上小键盘”水准。 |
| [ShortcutsEditor.svelte](file:///home/bbc/apps/palmpad/web/src/components/ShortcutsEditor.svelte#L116-L273) | ① 头部增加**常见快捷模板横滑推荐**（`Ctrl+Shift+T`、`Alt+F4`、`Ctrl+W`、`Meta+D`、`Ctrl+F`），一点即填；② 目标键选择由简陋原生 `<select>` 升级为**分类标签 + 键帽网格面板**；③ 删除提供 3.5s 轻提示撤销；④ 所有保存/取消保持底部安全区留白与 `44px+` 触控高度。 | 手机上操作原生 `<select>` 翻 78 个键非常痛苦，没有撤销易误删。 | 手机上自建一条快捷键流畅不憋屈。 |

#### G. 历史记录、应用图标墙与偏好抽屉（`HistorySheet.svelte` / `AppsPanel.svelte` / `AppSheet.svelte`）

| 改哪里 | 怎么改 | 为什么改 | 预期效果 |
|---|---|---|---|
| [HistorySheet.svelte](file:///home/bbc/apps/palmpad/web/src/components/HistorySheet.svelte#L53-L143) | ① 列表顶部增加**极简搜索框**与按应用筛选小胶囊；② 单条记录详情页除了`复制全文`，增加**`填入草稿再次编辑`**（直接灌回 Composer）与**`一键重发`**按钮；③ 失败条目明确展示红字原因与重发入口；④ 列表项左侧沿用柔和哈希色圆角徽标。 | 现在历史记录只是死板的“只读档案”，而用户最常做的事恰恰是“把刚才发过的那句话改两字再发一次”。 | 形成高效闭环，省去重复口述/打字。 |
| [AppsPanel.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppsPanel.svelte#L15-L57) | ① 改为**4 列紧凑均衡网格**（平板自动扩至 5–6 列）配 56px 苹果式圆角矩形（`border-radius: 14px`）与极细微光描边，无图标应用使用柔和哈希色首字徽标；② 若应用超过 6 个则显示轻量过滤框；③ 启动点击时对应图标呈现柔和缩放脉冲与微文字`正在打开…`，而非锁死全部按钮变灰。 | 3 列大间距在 12 个应用时略显空旷且视觉单调；启动态整墙变灰略显卡顿。 | 宛如 iOS 主屏/Launchpad 般轻快悦目。 |
| [AppSheet.svelte](file:///home/bbc/apps/palmpad/web/src/components/AppSheet.svelte#L9-L105) | ① 顶部的 `.grab` 抓手条接上**真实下滑跟手关闭手势**（Pointer 拖拽位移 > 90px 关闭），并支持 `Escape` 关闭与焦点回退；② 在偏好组中紧接「主题外观（自动/浅色/深色）」新增**「主题配色」6 枚圆形色板行 + `跟随电脑` 开关**；③ 新增 **`显示详细遥测`** 与 **`重新查看手势引导`** 入口；④ 底部 `连接信息` 卡用更人性的文案展示延迟健康度（例如 `12 ms · 极佳` 绿点），不再直接拼出 `linux-x11` 等生硬字段。 | 补齐最重要的用户自定义配色入口，兑现移动端抽屉“有抓手就要能拖”的肌肉记忆。 | 原生 iOS Sheet 级手感，个性化触手可及。 |

### 5.3 全局微交互、触觉与无障碍规范

- **点击热区底线**：手机端所有可点击图标/色点/滑轨最小热区 **≥ `44×44px`**（视觉图标可为 18–22px，外层补足透明内边距）。
- **触觉反馈分级**（Android Chrome / 原生壳）：轻触/切开关 `5ms`、确认/发送/左键 `8ms`、右键/拖拽锁/错误 `14ms`（或双短震 `[10, 40, 10]`）、切换配色 `4ms`。
- **动效曲线统一**：所有抽屉、面板、展开态统一使用 Apple 风格减速曲线 `cubic-bezier(0.32, 0.72, 0, 1)`，时长 `180–260ms`；**禁用弹性过冲弹跳**；全局尊重 `prefers-reduced-motion: reduce`。
- **连接断线重连态**：避免整屏报错弹窗打断操作——保持触控板界面，仅在顶栏胶囊显示琥珀脉动点 + `重连中 (3s)`，并在顶部浮出轻量单行可点击条（`立即重试` / `切换电脑`）。

---

## 六、中文文案精简与渐进披露对照表

严格对齐并真正落地 [docs/copywriting-zh.md](file:///home/bbc/apps/palmpad/docs/copywriting-zh.md) 规范，消灭“工程术语泄漏”与“长句堆砌”。

| 位置 | 当前文案（问题） | 改造后文案（Apple/Google 极简） |
|---|---|---|
| 侧栏底状态 | `服务运行中 0.0.0.0:12000`（裸露通配地址） | `服务就绪 · 12000`（悬停查看详情） |
| 概览统计 3 | `注入帧 · linux-x11 · 错误 0`（术语直出） | 主值 `已就绪` / 副题 `输入通道正常`（`ⓘ` 展开引擎名与帧计数） |
| 概览统计 4 | `mDNS+Beacon`（底层协议名） | 主值 `已开启` / 副题 `局域网自动发现`（`ⓘ` 展开协议细节） |
| 概览配对副题 | `扫码打开控制页；语音输入推荐 HTTPS，首次需信任证书`（过长且用分号） | `手机扫码即可连接`（HTTPS 说明进 `ⓘ`） |
| 概览证书指引 | 整段 50 字平铺 `Safari 打开后：设置 → 已下载描述文件 → …` | 收进 `ⓘ iPhone 语音证书指引`，拆为 3 条短步骤 |
| 设备页空态（搜索无果） | `还没有配对的手机` + `去扫码配对`（语义错误） | `没有匹配的设备` + `清空筛选` |
| 快捷键添加按钮 | `＋ 添加`（混用全角符号） | 图标 `Plus` + `添加快捷键` |
| 审计导出通知 | `已导出到 "/home/.../audit-export.jsonl"`（Rust Debug 引号） | `日志已导出`（副题：`audit-export.jsonl · 12.4 KB`，附打开目录按钮） |
| 审计历史时间 | `刚刚 (1766499123)`（原始 Unix 秒戳） | `刚刚` / `今天 21:42`（悬停显示完整日期时间） |
| 手机连接首屏底部 | `未连接 · 上屏 自动 · 指针 0 · 按键 0 · 上屏 0`（开发者调试行） | **默认彻底移除**（移入偏好 → 诊断详情） |
| 手机连接页引导 | `首次使用请用手机相机扫描电脑端二维码；或展开下方手动填写地址。` | `用相机扫电脑端二维码即可连接`（手动输入折叠简洁） |
| 手机偏好延迟 | `12ms · linux-x11` | `12 ms · 流畅`（点击展开输入后端详情） |

---

## 七、分阶段落地路线图与验收标准

按「**先止血 → 再换肤 → 再重构交互 → 最后精修**」的节奏拆分为 4 个独立可合并阶段，每阶段都可单独验收交付、随时回滚。

### Phase 0：紧急止血与语义基建（预计 1–2 天）

- [ ] 修复桌面窄屏双顶栏重复渲染 Bug（`shell.rs:791, 843`）
- [ ] 修复 `settings.rs:514` 手机 HUD 预览窗深色模式白底白字隐形 Bug
- [ ] 消除 `devices.rs:300-316` 全宽粉红“撤销此设备”横条，迁入右上角 `⋯` 菜单
- [ ] 修复 `audit.rs` 中 `{target:?}` / `{path:?}` 引号泄漏与 `history_time` 原始 Unix 时间戳
- [ ] 修复手机端 `AppSetup.svelte`：背景改用 `var(--bg)` 恢复卡片层次 + 移除底部开发者调试串
- [ ] 修复 `devices.rs` 搜索无匹配 vs 无设备的空态区分
- [ ] 统一双端与托盘品牌 SVG Logo，替换桌面侧栏的 `IconName::Menu` 汉堡图标

### Phase 1：极简配色系统与主题切换引擎（预计 2–3 天）

- [ ] 桌面端 `theme.rs` 引入 `AccentTheme`（6 套色板，默认 `Cupertino`）+ `accent_text` / `accent_ink` + 语义色 `ok` 彻底解耦
- [ ] 消除 `hud_overlay.rs` 5 处硬编码橙色与 `tray.rs` 橙色回退方块
- [ ] 手机端 `app.css` 拆分 `[data-theme]` 与 `[data-accent]` 变量，补齐 `meta theme-color` 动态联动与防闪屏初始化
- [ ] 上线桌面侧栏「外观与配色」Popover + 设置页「外观与配色」预览卡 + 手机 `AppSheet` 色板行
- [ ] 接入 `settings.extra` 持久化与 `Config { key: "theme" }` 可选跨端同步
- [ ] 补齐自动化单元测试（对比度断言 + 主题 round-trip + 默认配色检查）

### Phase 2：双端核心交互重构（预计 4–6 天）

- [ ] 手机端实现 **三态智能输入栏（极简胶囊 / 展开输入 / 键盘抽屉）**，暴露 `autoSend` 快捷开关与录音波形
- [ ] 手机端顶栏减负（常用 3–4 键 + `⋯` 收纳）+ 修复 Android 状态栏 `safe-area-inset-top`
- [ ] 手机端触控板新增拖拽锁悬浮胶囊、精致涟漪、隐藏式滚动条、横屏右侧滑入键盘
- [ ] 手机端补齐 `AppSheet` 下滑关闭手势、`ShortcutsEditor` 键帽面板与模板、`HistorySheet` 搜索与重发
- [ ] 桌面端概览页重排（二维码居中+过期磨砂层+证书收进 `ⓘ`+老用户自动收起新手卡）
- [ ] 桌面端设备页 9 项权限分组开关胶囊 + 状态筛选 + 已撤销设备默认折叠
- [ ] 桌面端应用页消除双层滚动 + 顶部「手机快捷栏」排序托盘；快捷键页支持按键录制与预设模板
- [ ] 桌面端审计页新增中文日志预览、搜索/类型筛选、一键复制脱敏诊断摘要

### Phase 3：视觉精修、动效与体验打磨（预计 2–4 天）

- [ ] 恢复精简版 `ui/motion.rs`（仅出现态 160ms 微动效 + 尊重减少动态效果）
- [ ] 统一全站 `tabular-nums` 等宽数字、细边框与柔光层级、44px 热区检查、触觉分级
- [ ] 桌面托盘补齐快捷操作（收回控制权 / 屏幕共享开关 / 状态摘要）
- [ ] 更新 README 与 [docs/assets/showcase.png](file:///home/bbc/apps/palmpad/docs/assets/showcase.png) 为全新 Apple 蓝极简双端实拍图（深浅各一组），替换旧版 `PhoneMic` 绿主题截屏

---

### 验收清单与量化体验指标

| 维度 | 当前基线 | 重构后验收标准 |
|---|---|---|
| **色彩对比度（WCAG）** | 深色主按钮 `2.06:1`、浅色 `3.56:1`（严重不达标） | 6 套配色 × 明/暗（共 12 组）主按钮字、强调文字、正文、弱提示 **100% ≥ 4.5:1** |
| **硬编码旧橙色残留** | 桌面 11 处 + Web 6 处 | `grep -rn "ff9f0a\|ea580c\|c2410c\|ffb340" crates/palmpad-desktop/src web/src` **输出为 0** |
| **窄屏桌面稳定性** | < 1008px 出现双顶栏重影 | 560px / 800px / 1007px / 1008px / 1440px / 2560px **单顶栏、无裁切、无横向溢出** |
| **手机触控板净空占比** | ~70–74%（底部卡片占 ~198px） | 极简胶囊态下净空触控面积 **≥ 82%**（释放 ≥130px 垂直空间） |
| **手机顶栏拥挤度** | 最多 6 枚无字图标并排 | 360px 窄屏下电脑名完整可读（≥ 8 字符），默认常驻图标 **≤ 4 枚**，热区均 ≥ `44×44px` |
| **主题切换体验** | 仅明/暗/自动 3 态，无配色选择 | 双端支持 **3 外观 × 6 配色 = 18 种组合** 实时无闪烁切换，重启后持久化，可选桌面→手机同步 |
| **添加快捷键操作步数** | 打开→翻找列表→点修饰→翻 78 键→填名→保存（6+ 步） | 打开→直接按键盘录制（或点预设）→保存（**≤ 3 步**） |
| **调试信息泄漏** | 首屏底部遥测串、Debug 引号、Unix 秒戳 | 用户常规界面 **0 处** 裸露 `0.0.0.0`、Unix 时间戳、Rust Debug 引号、或 `mDNS+Beacon` 术语 |
| **代码与测试回归** | — | `cargo fmt --check`、`cargo clippy --workspace -- -D warnings`、`cd web && npm run check && npm test && npm run build` 全绿 |
