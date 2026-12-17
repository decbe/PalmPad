# PalmPad 桌面端 Rust + GPUI 重写方案与实施路线

## 目标概述与范围界定

PalmPad 的底层核心（协议、Noise 加密、输入注入、音频采集、局域网发现、HTTP/WebSocket 服务端、SQLite 持久化）已全部由纯 Rust 实现并沉淀在 `crates/*` 中；当前唯一依赖 Web 技术栈与 Node/Tauri 包装层的桌面组件是 [apps/desktop](file:///home/bbc/apps/palmpad/apps/desktop)（基于 Tauri v2 + GTK3 + WebKitGTK + HTML/CSS/JS）。

本次重写的目标是用 **纯 Rust + GPUI** 替代 `apps/desktop` 的 Tauri 外壳与前端页面，带来以下收益：
- **彻底去除 WebView 依赖**：摆脱 Linux 下 `libwebkit2gtk-4.1`、DMABUF 渲染黑屏/兼容问题以及 AppImage ~96 MB 的庞大体积，显著降低内存占用与冷启动延迟。
- **消除前后端序列化边界**：UI 直接访问内存中的 `Arc<AppState>` 与事件通道，无需经过 Tauri `invoke` JSON 序列化与 JS 定时轮询。
- **统一纯 Rust 工程链**：桌面端编译与打包脱离 Node/npm（仅需构建被服务端的手机 PWA 产物 `web/dist`）。

### 明确边界（保持不变的部分）
1. **全部核心 Crates（完全复用）**：`palmpad-core`、`palmpad-crypto`、`palmpad-protocol`、`palmpad-input`、`palmpad-media`、`palmpad-discovery`、`palmpad-server`、`palmpad-host`、`palmpad-cli` 保持对外契约与逻辑不变，仅在需要向 UI 推送状态变更时补充轻量通知钩子。
2. **手机端 PWA（[web/](file:///home/bbc/apps/palmpad/web)）与移动端壳（[apps/mobile](file:///home/bbc/apps/palmpad/apps/mobile)）**：GPUI 是桌面端 GPU 渲染框架（Linux Vulkan/Blade、macOS Metal、Windows DX11），不支持移动端与浏览器；因此手机端 Svelte 5 PWA 仍作为静态资源随包分发并由 `palmpad-server` 对手机提供服务，移动端壳维持现状。

---

## 已确认的五项架构决策（2026-12-15 定稿）

> 原「User Review Required」5 个关键决策已全部确认，实施阶段不再回退讨论。

1. **重写范围（已确认）**：仅重写桌面端（`apps/desktop` 的 Tauri 壳与 HTML 前端 → 新 crate：桌面控制台 + 桌面输入 HUD）；`web/`（手机 PWA）与 `apps/mobile`（移动端壳）保持不变。
2. **UI 组件策略（选定方案 B）**：引入 `gpui-component`。当前其 workspace 对 `gpui` 采用 registry 精确锁定（`gpui = "=0.3.0"` 一族，含 `gpui_platform` 等）并再导出 gpui，不追 Zed git 主线，版本可控；本工作区的 `gpui` 依赖必须与其锁定版本严格一致、统一经由库的再导出使用，避免双版本编译漂移。主题通过其 Theme/Token 体系覆盖为现有橙灰 Apple-minimal 风格；所需控件（Button/Switch/Slider/Select/Modal/Badge/Input 等）覆盖度在 Phase 0 盘点。
3. **Linux 系统托盘（选定方案 A）**：Linux 使用纯 D-Bus 的 `ksni`（StatusNotifierItem 协议），Windows/macOS 使用 `tray-icon`/`muda`；Linux 端彻底零 GTK3 依赖。
4. **桌面输入 HUD 在 Wayland 下的技术路线（选定：XWayland 优先）**：
   - 存在 `DISPLAY`（XWayland）时默认走 X11 后端：置顶、点击穿透（X11 `Shape` 空 Input region）、无焦点、拖动定位全部可用，且 GNOME/KDE 行为一致——这是唯一能完整实现 HUD 全部交互的路径，并与原 Tauri 方案已验证的行为一致。
   - 纯 Wayland（无 XWayland）环境回退原生 Wayland：功能降级（无 `zwlr-layer-shell-v1` 时放弃点击穿透与强制置顶，仅做自动显隐 + 普通 topmost 请求），并在设置页明示该限制；`zwlr-layer-shell-v1` 作为后续增强，不阻塞首期。
   - 提供 `PALMPAD_BACKEND=x11|wayland|auto` 环境变量覆盖（`auto` = 有 `DISPLAY` 用 X11，否则 Wayland）；实现方式为在 GPUI 平台初始化前调整 `WAYLAND_DISPLAY`/`DISPLAY` 探测环境。
5. **目标平台优先级（选定：Linux 优先）**：首期以 **Linux（.deb + AppImage）** 为主要验证与打包目标——开发机与现有打包资产（deb 脚本、udev 规则、desktop 文件）均在 Linux，且托盘选型 `ksni` 本身面向 Linux；Windows/macOS 保持源码级兼容，以 `cargo clippy --target x86_64-pc-windows-gnu` 等交叉检查守护编译可用性，真机验证（HWND/NSWindow 的 HUD 扩展）延后至独立里程碑。

---

## 总体架构与模块映射

### 架构演进对比

```mermaid
flowchart LR
    subgraph Before["现有架构 (apps/desktop)"]
        TauriMain["Tauri v2 主进程\n(GTK3 + tao + tray)"]
        WebViewMain["主窗口 WebKitGTK\n(HTML/CSS/JS + 轮询)"]
        WebViewHUD["HUD 窗口 WebKitGTK\n(hud.html + eval JS)"]
        Server1["palmpad-server\n(Tokio + Axum)"]
        TauriMain <-->|"IPC invoke / emit"| WebViewMain
        TauriMain -->|"window.eval"| WebViewHUD
        TauriMain <--> Server1
    end

    subgraph After["目标架构 (Rust + GPUI)"]
        GPUIApp["GPUI 主线程与渲染引擎\n(主控制台视图 + HUD 浮层视图)"]
        Bridge["状态与事件桥\n(tokio::sync + async_channel)"]
        Platform["桌面集成层\n(单实例 IPC + 托盘 + 窗口穿透扩展)"]
        Server2["palmpad-server & discovery\n(独立 Tokio 多线程 Runtime)"]
        GPUIApp <-->|"零拷贝模型 / 异步通知"| Bridge
        Bridge <--> Server2
        GPUIApp <--> Platform
    end
```

### 关键技术栈与 Crate 映射

| 能力域 | 原 Tauri 实现 | Rust + GPUI 替代方案 | 关键说明 |
|---|---|---|---|
| 窗口与 GPU UI 渲染 | `tauri` + WebKitGTK + HTML/CSS/JS | `gpui`（版本与 `gpui-component` 锁定版本严格一致，统一经由其再导出使用） | 基于 `gpui::Entity` / `Render` 声明式视图与 `canvas` 自绘；禁止工作区出现第二个 `gpui` 版本 |
| 异步运行时桥接 | `tauri::async_runtime` | 独立 `tokio` Runtime + `async-channel` / `tokio::sync::watch` | GPUI 内部基于 `smol`/自建 executor，不能直接 `tokio::spawn`；必须在后台线程维护 Tokio Runtime，通过 `cx.spawn` 消费跨线程事件 |
| 单实例与二次唤醒 | `tauri-plugin-single-instance` | `interprocess`（Unix Socket / Named Pipe）或文件锁 + 本地 Socket | 必须在创建 Server、HUD、托盘**之前**执行；向已运行实例发送 `ShowMain` 命令后退出 |
| 系统托盘 | `tauri::tray`（底层 `tray-icon` + `muda`） | Linux `ksni`（纯 D-Bus SNI）；Windows/macOS `tray-icon`/`muda` | 托盘事件通过 channel 投递至 GPUI 主循环；保持 `PALMPAD_TRAY=off` 降级能力 |
| 二维码生成与显示 | `qrcode` 生成 SVG 字符串插入 DOM | `qrcode` 生成位矩阵 + GPUI `canvas` (`paint_quad`) 直接绘制 | 无需 SVG 解析，天然矢量高清、零缓存失效，支持任意缩放与圆角白底卡片 |
| 应用图标解析（Data URI） | 浏览器 `<img src="data:image/...">` | `base64` 解码 + `image`（PNG/JPEG/WebP）+ `resvg`（SVG 光栅化）-> `gpui::RenderImage` | 限制单图标不超过 512 KiB，按 `app.id` 缓存 `Arc<RenderImage>`，解码失败回退首字母徽章 |
| 剪贴板 / 外部浏览器 | `std::process::Command` (`xdg-open`/`open`/`cmd`) | 保留原有 `open_browser` 逻辑（仅放行 `http://`/`https://`） | 也可补充剪贴板复制配对链接的快捷操作 |
| 透明点击穿透 HUD | Tauri `WebviewWindow` + `set_ignore_cursor_events` | GPUI 独立透明无边框窗口 + `raw-window-handle` 平台扩展 | 详见第 4.3 节与风险矩阵，是本项目最核心的底层适配工作 |
| 资源嵌入与验证 | `tauri::generate_context!` (Brotli) + `--dump-assets` | `rust-embed` / `include_bytes!`（图标字体等静态资产） | UI 已编译为原生 Rust 代码，打包验证不再需要 `--dump-assets` 提取 HTML/JS |

### 工作区工程布局建议

建议在根目录 [Cargo.toml](file:///home/bbc/apps/palmpad/Cargo.toml) 的 `members` 中直接纳入新桌面 crate（消除原 `apps/desktop/src-tauri` 单独 `[workspace]` 带来的依赖版本分裂）：
- **迁移期**：新建 `crates/palmpad-desktop`（命名就此定死，验证计划中的 `-p palmpad-desktop` 均按此名），与现有 `apps/desktop` 并行对照验收，共享 `crates/*` 与根目录 `Cargo.lock`。
- **切换期**：验收通过后下线 `apps/desktop` 中的 Tauri/HTML 代码，保留打包脚本、udev 规则与品牌图标资源并迁入新结构。

内部模块划分建议：
- `app.rs`：GPUI `Application` 初始化、全局状态注册、主题管理、单实例与托盘事件分派。
- `runtime.rs`：后台 Tokio Runtime 启动、`AppState` 装配、mDNS/Beacon 启动、Axum Server 运行、日志初始化（`SharedLog`）。
- `bridge.rs`：`DesktopApprover`、`HudTextSink`、`ShellFocus`、`AppState` 状态订阅与 GPUI `Entity` 刷新驱动。
- `tray.rs` & `single_instance.rs`：跨平台托盘菜单同步、单实例唤醒通信。
- `platform/hud_window.rs`：按 OS（Linux X11/Wayland、Windows、macOS）封装无焦点、置顶、点击穿透与多屏锚点校验。
- `ui/theme.rs`：基于 `gpui-component` 的 Theme/Token 体系定制橙灰 Apple-minimal 设计令牌（含暗/浅色与跟随系统）；`ui/components/`：业务级组合组件（状态胶囊、指标卡、权限胶囊、SAS 弹窗、迷你手机预览等），基础控件直接复用 `gpui-component`。
- `ui/views/`：五个主页面（`overview`、`devices`、`settings`、`apps`、`audit`）及 `hud_overlay` 浮层窗口视图。
- `ui/assets.rs`：二维码矩阵绘制器、应用 `data:` URI 图标解码缓存、内嵌 SVG 图标资源。

---

## 全量功能与交互细节规范

### 1. 启动流程、环境配置与持久化契约

重写后的桌面端必须 **100% 兼容** 现有配置路径、环境变量、CLI 参数及持久化文件格式，做到平滑升级零迁移成本：

1. **目录解析规范**：
   - 数据目录：优先 `PALMPAD_DATA_DIR`；Windows 为 `%LOCALAPPDATA%\PalmPad`（回退 `%APPDATA%`）；Linux/macOS 为 `$XDG_DATA_HOME/palmpad`（回退 `~/.local/share/palmpad`）。
   - 下载目录：优先 `PALMPAD_DOWNLOAD_DIR`；默认 `~/Downloads/PalmPad`（Windows `%USERPROFILE%\Downloads\PalmPad`），共享目录为 `<downloads>/share`。
   - 手机 PWA 目录（`resolve_web_dir`）：优先 `PALMPAD_WEB_DIR` -> 安装包的资源目录（`<exe 相对/系统资源>/web/index.html`）-> 开发期相对路径 `web/dist`。
2. **启动初始化顺序（不可颠倒）**：
   - 初始化日志（双路输出至 `stderr` 与 `<data>/logs/palmpad.log`，单文件超 `4 MiB` 自动轮转至 `palmpad.log.1`）。
   - 执行单实例检查：若已有实例存活，发送唤醒信号并立即退出；否则绑定实例监听。
   - 绑定 TCP 监听端口：读取 `PALMPAD_PORT`（严格模式），未设置时调用 `palmpad_server::net::bind_with_fallback(0.0.0.0, None)`（12000–12099 顺延后回退临时端口），确保后续所有广告携带有实际 OS 分配的端口。
   - 加载核心状态：`devices.db`（失败降级 `MemoryDeviceStore`）、`history.db`（失败仅关闭历史不阻断服务）、`identity.key`（`Identity::load_or_create`，损坏报错阻断启动以防静默重置配对关系）、`settings.json`、`dictionary.json` & `commands.json`、`audit.jsonl`（默认 8 MiB × 5 份）。
   - 装配 `TextSink` 装饰链：`BackendTextSink`（支持热切换模式） -> `CommandTextSink`（词典与指令管线） -> `HudTextSink`（焦点拦截 + 桌面 HUD 预览驱动）。
   - 启动 `palmpad_discovery::start`（受 `PALMPAD_MDNS`、`PALMPAD_BEACON`、`PALMPAD_DISCOVER_PORT`、`PALMPAD_NAME` 控制）与 `configure_audio`（受 `PALMPAD_AUDIO=off|0|synthetic` 控制）。
   - 启动 Axum HTTP/WS 服务（启用 `TCP_NODELAY`），注册 `DesktopState` 至 GPUI 全局上下文。
   - 创建主窗口与桌面 HUD 浮层窗口，最后初始化系统托盘（`PALMPAD_TRAY=off|0|false` 可关闭托盘）。
3. **预设命令行参数**：
   - `--minimized` / `--background`（为后续开机自启预留：若托盘就绪则启动后隐藏主窗口）。

### 2. 系统托盘与窗口生命周期

- **托盘菜单结构**：
  1. `显示主窗口`：执行 `show -> unminimize -> activate/focus`。
  2. `桌面输入 HUD`（可勾选 CheckMenuItem）：与设置页中的开关状态**实时双向同步**，切换即写入 `settings.json`。
  3. 分割线。
  4. `退出 PalmPad`：唯一显式退出进程入口（清理托盘图标与单实例 Socket 后退出）。
- **左键点击行为**：在 Windows/macOS 支持左键切换主窗口显隐；Linux AppIndicator/SNI 根据桌面环境习惯弹出菜单或激活。
- **关闭与最小化拦截**：
  - 仅当托盘成功就绪时，主窗口点击关闭（×）或检测到最小化时隐藏窗口而非退出进程；
  - 若托盘不可用（环境变量关闭或运行时缺少托盘宿主），关闭窗口必须直接退出进程，避免「无界面无托盘的僵尸后台」。
- **配对强提醒**：当收到手机配对请求时，无论主窗口是否隐藏在托盘中或最小化，都必须强制拉起主窗口并聚焦弹出 SAS 审批框，防止 120 秒超时未察觉。

### 3. 桌面输入 HUD 浮层与焦点保护（关键细节）

- **窗口几何与视觉规范**：
  - 尺寸：`760 × 170` 逻辑像素，无边框、透明背景、无任务栏图标、默认置顶。
  - 卡片容器位于窗口底部居中（`margin-bottom: 18px`），圆角 `18px`，半透明深色玻璃质感底色 `rgba(20, 20, 22, 0.85)`（或近似半透明磨砂视觉），细描边 `rgba(255, 255, 255, 0.12)`，顶部小橙点 `#ff9f0a` + 标签「PalmPad 实时输入预览」，下方自适应居中文本（最多约 5–6 行，自动换行）。
- **交互与自动隐藏状态机**：
  - 平时处于**点击穿透（Click-through）**且**不可聚焦（Non-focusable）**状态；`text` 为空时卡片整体透明不可见（`opacity = 0`）。
  - 收到手机 `preview` 事件：更新文本并显示卡片（带约 150ms 淡入/上浮缓动），重置 **15 秒自动隐藏定时器**（防止断网或废弃草稿长期滞留桌面）。
  - 收到成功 `commit`（非 `Failed`）：立即清空文本并隐藏；若 `commit` 失败则保持状态不清空。
  - **移动调整模式（`moving = true`）**：
    - 卡片强制保持可见，若当前无文本则显示占位提示「按住卡片拖动到想要的位置」，标签切换为「拖动调整位置 · 完成后回设置点「完成调整」」，外框显示橙色虚线提示与抓取光标。
    - **暂停 15 秒自动隐藏定时器**，避免用户拖动到一半卡片消失。
    - **关闭点击穿透**，允许鼠标按下卡片触发窗口拖动（`start_window_move`）。
    - 点击设置页「完成调整」后：恢复点击穿透 -> 读取 HUD 窗口物理坐标 `(x, y)` -> 使用底部中心锚点 `(x + width/2, y + height - 60)` 校验是否落在任一已连接显示器的物理矩形范围内 -> 合法则持久化到 `settings.json` 的 `input_hud.position`，若拖出屏幕外则回退 `None` 并归位主屏底部居中（距底边 72 逻辑像素）。
- **防误输入焦点保护（`ShellFocus`）**：
  - 实时追踪主窗口与 HUD 窗口的激活（Focused）状态。
  - 当手机触发 `commit` 时，若任一 PalmPad 自身窗口拥有键盘焦点，直接拦截并返回 `TextOutcome::Failed("电脑焦点在 PalmPad 窗口上，请先在电脑上点一下要输入的位置")`，使手机保留草稿供重试。
- **防 Wayland 夺焦原则**：
  - 启动时完成一次 HUD 映射与穿透设置后，日常显示/隐藏仅控制内容透明度和动画，**禁止反复调用系统级 `hide()`/`show()`**（在设置页显式关闭开关时才真正隐藏，重新开启时立刻将焦点归还主窗口）。

### 4. 视觉设计系统与主题规范

- **风格定位**：延续 Apple-minimal（中性分层表面 + 极细分隔线 + 单一暖橙强调色），支持 **自动（跟随系统） / 深色 / 浅色** 三态切换并持久化。
- **色彩令牌（精准延续现有色值）**：
  - **Light**：背景 `#f5f5f7`、卡片 `#ffffff`、控件填充 `#f2f2f7`、三阶悬停 `#e5e5ea`、主文本 `#1d1d1f`、次文本 `#48484a`、弱文本 `#6e6e73`、强调 `#ea580c` / `#c2410c`、警告 `#b45309`、危险 `#d70015`。
  - **Dark**：背景 `#0b0b0c`、卡片 `#1c1c1e`、控件填充 `#2c2c2e`、三阶悬停 `#3a3a3c`、主文本 `#f5f5f7`、次文本 `#c7c7cc`、弱文本 `#8e8e93`、强调 `#ff9f0a` / `#ffb340`、警告 `#ffd60a`、危险 `#ff453a`。
- **工作台框架**：
  - 左侧固定侧边栏（232px）：品牌 Logo + 「PalmPad / 桌面控制台」、5 个导航 Tab（含设备在线数角标与已选应用 `0/12` 角标）、底部状态胶囊（绿/橙运行圆点 + 监听地址）与主题切换按钮。
  - 窄窗口自适应（宽度 `< 820px`）：侧边栏可切换为紧凑顶部横向导航，右侧多列网格（概览、设置两列、HUD 工作室）折叠为单列，保证最小窗口 `720 × 540` 下无截断与溢出。
  - 右侧工作区：固定顶栏（当前 Tab 标题/副标题 + 「控制中：xxx」状态胶囊 + 「在浏览器打开」按钮）+ 条件性警告/错误横幅（`input_warning` 与运行时错误）+ 独立滚动内容区。

### 5. 五大功能视图完整规范

| 视图 | 核心模块 | 数据源与实时同步 | 关键交互与边界规则 |
|---|---|---|---|
| **1. 概览与配对**<br>(`overview`) | • 左侧配对卡（二维码、120s TTL 进度条、多网卡地址选择器、刷新按钮）<br>• 右侧 2×2 指标卡（在线设备、控制权归属、输入注入后端+指针计数、局域网发现状态）<br>• 快速上手 3 步指引 | • `rotate_pairing_token()` + `if_addrs` 枚举非回环 IPv4（路由优先 IP 排首）<br>• `Presence::info()`<br>• `pointer_frames()` / `pointer_errors()` | • 多地址切换共用同一个 `token`，不销毁旧令牌<br>• 120s 每秒递减至 0 显示「已过期」并变红<br>• 「在浏览器打开」校验协议仅限 `http(s)` |
| **2. 设备管理**<br>(`devices`) | • 统计栏（已配对 / 在线 / 控制权）<br>• 搜索过滤框（名称或 ID）<br>• 设备卡片列表 | • `AppState::devices.all()` + `device_summary`<br>• 事件驱动 + 定期兜底刷新 | • 排序：在线优先，同组按 `last_seen` 降序<br>• 6 项权限胶囊（文本/指针键盘/文件/音频/应用/命令）即时勾选保存，无需重连<br>• 「撤销」按钮弹出确认模态框，确认后调用 `revoke_device` 并立刻断开会话 |
| **3. 触控与显示**<br>(`settings`) | • 文本上屏方式 & 手机默认发送模式<br>• 触控板手感（3 预设 + 3 滑块 + 手势开关）<br>• 桌面输入 HUD（开关/拖动/复位/坐标）<br>• 手机遥测 HUD（形态/透明度 + **实时迷你手机预览图**） | • 读写 `settings.json` (`Settings::sanitized`)<br>• 立即广播 `ControlMessage::Config` (`auto_send` / `pointer` / `hud`)<br>• 热更新 `BackendTextSink::set_mode` | • 预设（精准办公 `1.15/0.15/0`、均衡默认 `1.6/0.35/0`、大屏极速 `2.35/0.75/0.25`）与滑块双向高亮同步<br>• 滑块拖动实时刷新预览与数值文本，松手保存并显示「✓ 已同步至在线设备」（1.8s 淡出）<br>• 迷你手机预览用 GPUI 原生布局实时模拟顶部细条与右上角半透明水印 |
| **4. 应用快捷方式**<br>(`apps`) | • 配额进度条（`N / 12 个已选`）<br>• 「全部 / 仅看已选」分段切换 + 搜索框<br>• 「刷新列表」按钮<br>• 应用多列网格 | • `AppRegistry::new(platform_app_control(), &settings.apps)`<br>• 写入 `settings.json` 并广播 `ControlMessage::AppList` | • 最多选中 12 个，超限点击拦截并弹出错误横幅<br>• 支持解析 `data:image/(png\|svg+xml\|webp\|jpeg);base64,...`（限 512 KiB），异步解码并缓存，失败回退首字母圆角徽章 |
| **5. 诊断与审计**<br>(`audit`) | • 系统运行环境表（注入引擎及 detail、指针统计、下载/共享/审计路径）<br>• 发送历史卡片（保留条数 0–1000、清空确认、刷新、滚动条目列表）<br>• 审计日志卡片（文件数/总大小/轮转策略、导出、立即轮转、刷新） | • `SqliteHistoryStore`<br>• `AppState::audit_*` | • 保留条数设为 `0` 时关闭并清空历史<br>• 「清空全部」弹出应用内确认框（替代原生 `window.confirm`）<br>• 「导出」生成 `<data>/audit-export.jsonl` 并汇报导出行数/字节/文件数 |

### 6. 全局模态框与事件推动模型

- **配对审批弹窗（SAS Verification）**：
  - `DesktopApprover::approve(sas, device_name)` 通过 `async_channel` 发送请求到 GPUI 主线程，自己阻塞等待 `mpsc` 回复（120 秒超时，有新请求时自动拒绝前一个未决请求）。
  - 主线程收到后：唤醒并聚焦主窗口 -> 打开全屏半透明遮罩弹窗，显示设备名称 + 超大等宽 6 位验证码 -> 点击「确认并允许」或「拒绝」后立即回传结果并刷新设备页。
- **撤销/清空确认弹窗**：支持 `Esc` 快捷键取消，危险操作按钮使用危险红色。
- **事件推送升级**：在 `AppState` 或包装层补充轻量状态变更通知（如设备上下线、控制权切换、文本预览/提交、配对请求），消除原 WebView 每 3–4 秒轮询的无效功耗与 UI 延迟（同时保留指针计数器等高频原子指标的 1–2 秒低开销定时采样）。

---

## 技术难点与风险评估

| 风险项 | 详细描述 | 应对策略 |
|---|---|---|
| **1. GPUI 输入 HUD 的穿透与无焦点** | GPUI 原生 `WindowOptions` 未必直接提供 `set_ignore_cursor_events`、`always_on_top`、`skip_taskbar` 与 `focusable(false)`；且 Wayland 协议不允许普通客户端自行置顶与声明全局绝对坐标。 | • **Windows**：通过 `raw-window-handle` 取 `HWND`，调用 Win32 `SetWindowLongPtrW(GWL_EXSTYLE)` 切换 `WS_EX_TRANSPARENT \| WS_EX_NOACTIVATE \| WS_EX_TOOLWINDOW` 与 `SetWindowPos(HWND_TOPMOST)`。<br>• **macOS**：取 `NSWindow`，设置 `ignoresMouseEvents`、`level = NSFloatingWindowLevel`、`collectionBehavior` 与无 key 窗口拦截。<br>• **Linux**：通过 `raw-window-handle` 识别 X11 (`Window`) 或 Wayland (`wl_surface`)。X11 下可用 `x11rb` 的 `Shape::Mask`（空 `Input` region 实现精准穿透）与 `_NET_WM_STATE_ABOVE` / `SKIP_TASKBAR`；Wayland 下已决策「存在 `DISPLAY` 时默认走 X11/XWayland，纯 Wayland 仅降级回退」（见已确认决策 4）。**仍需在 Phase 0 优先在本机实测穿透/置顶/无焦点闭环！** |
| **2. 中文输入法与输入框控件** | 本应用包含设备搜索、应用搜索两处文本输入框；GPUI 自绘视图需要正确处理系统 IME 组合输入（`InputHandler` / `EntityInputHandler`）和选区/复制粘贴。 | 已选定 `gpui-component`：其 Input 组件自带 IME 组合输入支持，风险显著降低；Phase 0 实测中文输入法（fcitx5/ibus）在搜索框中的组合输入、退格、全选与粘贴，必要时以自建单行输入组件作为回退预案。 |
| **3. Linux 托盘去 GTK3 耦合** | 若直接沿用 `tray-icon`，Linux 仍需 `libayatana-appindicator3`（引入 GTK3 动态库及构建期头文件）。 | 评估在 Linux 条件下使用纯 Rust D-Bus 实现的 `ksni` crate，直接与桌面 `StatusNotifierWatcher` 通信；配合 GPUI，可让 Linux 二进制彻底脱离 GTK3 与 WebKitGTK。 |
| **4. GPU 驱动与无头环境启动** | GPUI 依赖 Vulkan（Linux）/ Metal / DX11；在极少数无 Vulkan 驱动或虚拟机 llvmpipe 环境下需验证稳定性。 | 在 Phase 0 于当前开发机与常见软渲染（Mesa `llvmpipe` / `lavapipe`）环境下验证启动与透明窗口合成效果，确认打包后是否需要提示 Vulkan 依赖。 |
| **5. 现有打包验证脚本兼容** | 原 [verify-bundle.sh](file:///home/bbc/apps/palmpad/scripts/verify-bundle.sh) 强依赖 Tauri 的包名、GTK/WebKit 依赖声明以及 `--dump-assets` 导出 HTML/JS 字符串。 | 保留 `99-palmpad-uinput.rules`、`postinst.sh`、`postrm.sh`、`PalmPad.desktop`、图标及 `usr/lib/PalmPad/web/` PWA 校验；移除过时的 GTK/WebKit 与 HTML/JS 检查项，替换为新桌面二进制符号/资源检查与基础启动冒烟测试。 |

---

## 具体开发实施路线（Roadmap）

### Phase 0：高风险技术验证 Spike（M0，预计 2–3 天）
**核心目标**：在写业务代码前，把 GPUI 最大的两个不确定性（桌面透明穿透 HUD、单实例+无 GTK 托盘）在本机 Linux 跑通。
1. 在临时/实验分支验证选定的 `gpui` 版本在本机 Rust 工具链（stable）下的编译速度、字体渲染（中文 + 等宽数字）及透明背景窗口能力。
2. 编写最小 HUD 原型：验证通过 `raw-window-handle` 对独立 GPUI 窗口动态开启/关闭点击穿透、置顶、无焦点及拖拽定位，实测在当前桌面环境（Wayland/X11）下不抢占目标输入框焦点。
3. 验证 Linux 托盘 `ksni`（SNI）与单实例 Socket 唤醒 GPUI 主窗口的闭环。
4. 接入 `gpui-component`（`gpui` 版本与其锁定严格一致）：验证编译时间与工具链兼容、主题覆盖为橙灰 Apple-minimal 的可行性、Input 中文 IME 行为，并盘点五个页面所需控件（Button/Switch/Slider/Select/Modal/Badge/Input）覆盖度。

### Phase 1：工程骨架、服务端与异步桥接（M1，预计 3–4 天）
**核心目标**：建立工作区新 crate，完成 headless 能力与 GPUI 主循环打通。
1. 在根目录 `Cargo.toml` 注册桌面 crate，搭建目录骨架。
2. 迁移并适配原启动初始化管线：`data_dir`、`downloads_dir`、`resolve_web_dir`、`SharedLog`、端口回退绑定、`AppState` 装配、mDNS/Beacon 发现启动、Axum 服务启动、音频配置。
3. 实现 `tokio` 后台 Runtime 与 GPUI 主线程的双向通信桥（命令下发 channel + 状态广播/事件唤醒机制）。
4. 实现单实例守卫与应用启动入口；搭建 GPUI 主窗口框架（侧边栏 + 顶栏 + 滚动容器 + 主题三态切换 + 最小尺寸约束 `720×540` + 窄窗口响应式布局）。

### Phase 2：核心主流程视图（M2，预计 4–5 天）
**核心目标**：跑通手机扫码配对、SAS 审批与设备管理全流程。
1. 接入 `gpui-component` 并完成橙灰 Apple-minimal 主题令牌定制；在其基础上封装业务级组件（Card、Badge、Pill 状态胶囊、SearchInput 组合、SAS/确认 Modal）。
2. 实现**概览与配对页**：`advertised_hosts()` 多网卡切换、`qrcode` GPUI `canvas` 矢量渲染、120s TTL 倒计时进度条、「在浏览器打开」按钮、2×2 状态统计卡、新手 3 步指引、全局错误/输入警告横幅。
3. 实现**配对 SAS 审批流**：`DesktopApprover` 跨线程阻塞通道 + 主窗口自动唤醒置顶 + 6 位大字 SAS 弹窗 + 超时处理。
4. 实现**设备管理页**：在线/离线排序、搜索过滤、6 项权限胶囊即时保存、撤销确认弹窗及侧边栏在线数角标。

### Phase 3：设置工作室、应用快捷方式与诊断审计（M3，预计 4–5 天）
**核心目标**：补齐全部控制台业务页面与图标渲染管线。
1. 实现**触控与显示页**：
   - `insert_mode` 热切换（`BackendTextSink::set_mode`）、`send_mode` 广播。
   - 触控板 3 预设 + 3 连续滑块（含鼠标拖拽标尺交互）+ 手势开关 + 1.8s 保存反馈。
   - 手机端遥测 HUD 工作室：**纯 GPUI 绘制实时迷你手机预览图**（同步 `off` / `watermark` / `strip` 与透明度滑块）。
   - 桌面输入 HUD 控制区（开关、调整位置状态机、恢复默认、物理坐标显示）。
2. 实现**应用快捷方式页**：
   - 12 个上限配额条与提示拦截、全部/已选分段切换、名称/ID 搜索过滤。
   - 异步线程解码并缓存应用 `data:` URI 图标（支持 PNG/JPEG/WebP 与 SVG），失败安全回退首字母徽章。
3. 实现**诊断与审计页**：系统运行环境展示、发送历史保留条数调整/列表/清空确认弹窗、审计日志摘要/导出至 `audit-export.jsonl`/立即轮转。

### Phase 4：桌面输入 HUD 浮层、焦点守护与系统托盘（M4，预计 3–4 天）
**核心目标**：完成完整桌面常驻体验。
1. 落地跨平台 `hud_window` 平台封装（Linux X11/Wayland 优先实测，Windows/macOS 编译期补全接口），上线独立 `760×170` HUD 窗口。
2. 接入 `HudTextSink` 与 `ShellFocus`：实现 `preview` 实时上屏预览、15 秒自动隐藏、有效 `commit` 清空、PalmPad 自身聚焦时拦截提交并返回中文提示。
3. 打通 HUD「调整位置」拖拽状态机、松手后的多屏可视锚点校验与持久化恢复。
4. 接入系统托盘全量菜单、与设置页 HUD 开关双向同步、关闭/最小化隐藏至托盘、无托盘降级直接退出。

### Phase 5：打包交付、旧壳退场与全量回归（M5，预计 2–3 天）
**核心目标**：建立脱离 Tauri/GTK 的构建与验证流水线。
1. 配置 Linux `.deb` 打包（如 `cargo-deb` 元数据）与 AppImage 打包脚本，确保同步内置：
   - `web/dist` 至资源路径（`usr/lib/PalmPad/web`）；
   - `99-palmpad-uinput.rules`、`postinst.sh`、`postrm.sh`、`PalmPad.desktop` 与多尺寸应用图标。
2. 调整根目录与打包校验脚本 [verify-bundle.sh](file:///home/bbc/apps/palmpad/scripts/verify-bundle.sh)，更新文档（[packaging.md](file:///home/bbc/apps/palmpad/docs/packaging.md)、[README.md](file:///home/bbc/apps/palmpad/README.md)）。
3. 将原有单元测试迁移至新 crate，并在确保全功能验收通过后，移除旧 `apps/desktop`（Tauri 前端与配置）。

---

## 验证计划（Verification Plan）

### 自动化测试
1. **核心与桌面逻辑单测**：
   - 保留并扩展原桌面壳单测覆盖：`resolve_web_dir`（环境变量/安装资源目录/空目录）、`sort_devices_for_ui`、`pairing_addresses`（多网卡同 Token 不同二维码）、HUD 锚点多屏可见性算法 `hud_position_visible`、设置边界与主题状态往返、数据 URI 图标安全校验（大小与 MIME 限制）。
   - 执行全工作区检查：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --all-features`。
2. **交叉编译检查**：
   - 确保 Windows 后端/托盘/HUD 适配代码无编译告警：`cargo clippy --target x86_64-pc-windows-gnu -p palmpad-desktop -p palmpad-input --all-targets -- -D warnings`。
3. **打包产物校验**：
   - 运行更新后的 `scripts/verify-bundle.sh`，检查 `.deb` 依赖列表（不再强制 `libgtk-3-0` / `libwebkit2gtk-4.1-0`）、udev 规则与 `postinst`、PWA 资源完整性及 AppImage 可执行提取。

### 手工与联调验证清单
1. **单实例与托盘**：连续启动两次二进制，确认第二次退出并唤醒第一次窗口；点击关闭（×）与最小化确认隐藏到托盘且手机端保持不断连；托盘切换 HUD 与设置页保持同步；「退出 PalmPad」彻底清理端口与进程。
2. **桌面输入 HUD 与焦点保护**：
   - 正常状态下，HUD 区域可毫无阻碍地点击下方的终端/浏览器窗口。
   - 手机输入预览时 HUD 正常浮现且**不抢夺目标应用焦点**，提交后文本正确上屏并清空 HUD；无动作 15 秒后自动淡隐。
   - 当用户刻意点击 PalmPad 主窗口使其聚焦时，手机提交必须被拦截并提示切回目标窗口。
   - 进入「调整位置」模式拖拽至副屏或边缘后点击「完成调整」，重启应用后位置准确还原；模拟拔掉副屏场景验证自动回退主屏底部居中。
3. **手机真实联调（PWA / Mobile）**：
   - 扫码配对触发桌面端唤醒与 6 位 SAS 弹窗核对；
   - 在线修改设备权限（如关闭 `audio` 或 `apps`）、撤销在线设备验证即时断连；
   - 在设置页实时调整触控参数、手机 HUD 形态及应用快捷方式列表，观察手机端无需重连即刻同步。

---

## Phase 0 验证记录（2026-12-15 实测，GNOME Wayland + XWayland，stable 1.100.1）

**结论：全部高风险项通过，进入 Phase 1。**

1. **编译与渲染**：`gpui-kit 1.0`（锁定 `gpui =0.3.0` + `gpui_platform 0.3.0` wgpu 渲染）在 stable 下编译、链接、运行成功；中文（Noto Sans CJK）与等宽字体正常；gpui-component Button/Input/Switch/Slider/Badge 正常渲染；`canvas + paint_quad` 矢量绘制二维码正常。dev 链接需要 `libxkbcommon-x11.so`（本机只装了 runtime 包，用户态 symlink `~/.local/lib-dev` + `RUSTFLAGS="-L …"` 解决；打包依赖声明 `libxkbcommon-x11-0`）。
2. **HUD X11 手术**：GPUI 窗口经 `raw_window_handle`（XcbWindowHandle）+ x11rb 完成三件套：空 `XShape` 输入区域（实测 probe 返回 `input rectangles: 0 []`，点击穿透生效）、`_NET_WM_STATE_ABOVE` + `SKIP_TASKBAR`（xprop 确认 WM 接受）、透明背景渲染正常。
3. **托盘 ksni**：spawn 正常；本机 GNOME 无 StatusNotifierWatcher（无 AppIndicator 扩展）→ 走预期降级路径「托盘不可用 → 关窗即退出」，与旧壳行为一致；打包仍需 recommend `gnome-shell-extension-appindicator`。
4. **单实例**：interprocess namespaced socket，第二实例发送 `show` 后 exit(0)，首实例 `woken by second instance` 并调用 `window.activate_window()` 成功。

**集成注意（实测发现）**：
- HUD 窗口映射时会抢焦点（`_NET_WM_STATE_FOCUSED`）→ 映射后必须立刻把焦点还给主窗口（与旧壳 map_input_hud 行为一致）。
- Mutter 不尊重 `WindowBounds::Windowed` 的初始 origin → 持久化位置必须在窗口映射后用 X11 `ConfigureWindow` 重新落位。
- `select_backend` 默认 Wayland 优先，因此 `PALMPAD_BACKEND` 未设且 `DISPLAY` 存在时应直接用 `gpui_platform::linux(WindowingModes::X11)` 构建平台（不能用默认 `application()`）。
- gpui-component 1.0 的 `ThemeMode` 只有 `Light/Dark`（无 System 变体），系统跟随用 `Theme::sync_system_appearance` 实现。
- gpui-kit 无 `wayland` feature：需要显式加 `gpui = { features = ["wayland"] }` 与 `gpui_platform = { features = ["wayland","x11"] }`（特性在依赖图中并集生效）。

---

## Phase 5 实施记录（2026-12-15 实测）

**结论：打包流水线、校验脚本、文档与全量回归完成；旧 `apps/desktop` 按计划在真实手机全功能验收后移除。**

1. **打包**：
   - `crates/palmpad-desktop/Cargo.toml` 配置 `[package.metadata.deb]`（`cargo-deb 3.8.0`，`cargo install cargo-deb --locked` 安装）；维护脚本命名为 `linux/postinst`、`linux/postrm`（cargo-deb 不识 `.sh` 后缀）。仓库根无 LICENSE 文件，移除 `license-file` 字段，仅保留 `copyright`。
   - `depends = "$auto, libfontconfig1, libfreetype6, libwayland-client0"`：二进制动态链接 libopus/libxcb/libxkbcommon/libxkbcommon-x11（`$auto` 生成），fontconfig/freetype/wayland-client 由 GPUI 运行时 dlopen，因此显式声明；不含任何 GTK/WebKitGTK/AppIndicator 依赖且无重复项。
   - `scripts/build-bundle.sh`：构建 PWA → release 二进制（自动检测 `~/.local/lib-dev/libxkbcommon-x11.so` 并追加 `RUSTFLAGS -L`）→ `cargo deb --no-build` → 组装 AppDir（binary + `usr/lib/PalmPad/web` + desktop + 图标 + `AppRun`）→ `appimagetool`（按需下载到 `target/tools/`，`APPIMAGE_EXTRACT_AND_RUN=1` 无需 FUSE）。
   - 产物：`target/debian/palm-pad_0.1.0-1_amd64.deb`（15 MB）、`target/appimage/PalmPad_0.1.0_amd64.AppImage`（23 MB；旧 Tauri 版 96 MB，无 GTK/WebKit）。
   - 修复打包运行时资源查找：`runtime.rs` 新增 `installed_resource_dir()`（`<exe>/../lib/PalmPad`），`start_server` 以此调用 `web_dir`，使 deb 的 `/usr/bin/palmpad-desktop` 与 AppImage 的 `<AppDir>/usr/bin/palmpad-desktop` 都能找到 `usr/lib/PalmPad/web`。AppRun 另设 `PALMPAD_WEB_DIR` 兜底。
   - `scripts/setup-uinput.sh` 的规则源路径改到 `crates/palmpad-desktop/linux/99-palmpad-uinput.rules`。
2. **校验与文档**：重写 `scripts/verify-bundle.sh`（deb 字段/依赖/无 GTK-WebKit-AppIndicator/无重复依赖/安装清单/ELF 与 readelf NEEDED/udev 规则+postinst+postrm/conffiles/PWA markers/AppImage 运行时与解包 payload/SHA-256），全部通过。重写 `docs/packaging.md`，更新 `README.md`（新 crate、布局、验证命令、测试计数）与 `docs/plan-status.md` 的打包/验证条目。
3. **全量回归**：
   - `cargo fmt --all --check` 通过；`cargo clippy --workspace --all-targets -- -D warnings` 通过（含新增 crate 的 33 条告警清理）。
   - `cargo test --workspace --all-features`：283 passed、4 ignored（live audio 需 pw-record/parec）。
   - `cargo clippy --target x86_64-pc-windows-gnu -p palmpad-input --all-targets -- -D warnings` 通过。`palmpad-desktop` 的 Windows 交叉检查在本机被外部依赖阻塞：gpui 0.3 的 build.rs 需要 `x86_64-w64-mingw32-windres`（可用 llvm-windres 替代绕过），palmpad-server 经 rusqlite bundled 需要 `x86_64-w64-mingw32-gcc`（本机无 mingw-w64 C 工具链/sysroot），未安装系统工具链故未伪造构建结果。
4. **遗留（需人工/真实设备）**：真实手机扫码配对、SAS 确认、权限修改/撤销、HUD 预览/提交/焦点保护/拖拽多屏还原、托盘与单实例的现场验收；验收通过后删除旧 `apps/desktop`。未执行任何部署/安装操作。
