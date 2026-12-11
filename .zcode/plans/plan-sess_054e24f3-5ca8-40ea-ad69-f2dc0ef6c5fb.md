## Context

桌面端（被控端）现在点 × 直接 `exit(0)`，没有托盘、没有最小化驻留（`lib.rs:1192-1204`）。手机连接依赖该进程，一旦关窗服务就停。目标：主窗口最小化或关闭时隐藏到系统托盘，程序与 HTTP/输入服务继续常驻；托盘菜单可恢复窗口、开关桌面输入 HUD、退出。已确认的行为选择：最小化/关闭都进托盘；跨平台代码 + 本机 Linux 验证；允许安装并启用 GNOME 托盘扩展。

Tauri 的 `tray-icon` 特性是跨平台的（Windows 通知区、macOS 菜单栏、Linux AppIndicator），代码层一次实现即可覆盖三平台。Linux 侧 `libayatana-appindicator3.so.1` 已在本机存在且由 `libappindicator-sys` 运行时 dlopen，不需要 dev 包，因此文档里"缺 appindicator 所以无法做托盘"的旧结论已过时。

## 方案

### 1) 托盘（新模块 `apps/desktop/src-tauri/src/tray.rs`）
- `Cargo.toml`：`tauri = { version = "2", features = ["tray-icon"] }`（图标直接复用 `app.default_window_icon()`，无需 `image-png`）。
- 托盘 id `palmpad-tray`，tooltip `PalmPad`；菜单：
  - `显示主窗口`（show-main）
  - `桌面输入 HUD`（CheckMenuItem，初始值取 `settings.input_hud.enabled`）
  - 分隔线
  - `退出 PalmPad`（quit → `app.exit(0)`）
- 交互：
  - 菜单「显示主窗口」→ `show → unminimize → set_focus`（复用新 helper `show_main_window`）。
  - Windows/macOS 左键单击托盘切换主窗显示/隐藏（`show_menu_on_left_click(false)` + `TrayIconEvent::Click`）；Linux AppIndicator 只支持菜单，符合平台惯例。
  - HUD 菜单项切换时走与设置页相同的持久化路径（新增共用 helper `set_input_hud_enabled(app, state, enabled)`），同步 `CheckMenuItem` 勾选状态，并 emit `input-hud-changed` 让主窗口 UI 复选框同步（`ui/main.js` 用现有 `listen` 注册）。
- 托盘对象用 `app.manage(TrayMenu { _icon, hud })` 持有（`TrayIcon` 最后一个实例 drop 会移除图标）；创建失败只记 warning，不阻塞启动。`PALMPAD_TRAY=off` 时跳过托盘并保持旧的关窗即退出行为，便于无托盘/无头调试。

### 2) 窗口生命周期（`lib.rs`）
- `run()` 增加 `Arc<AtomicBool> tray_ready`，setup 中托盘成功创建后置 true。
- `on_window_event` 仅处理 `label == "main"`：
  - `CloseRequested { api, .. }`：tray_ready 时 `api.prevent_close()` + `window.hide()`；否则保持 `exit(0)` 兜底（托盘不可用时避免窗口消失后无法找回）。
  - `Resized`：tray_ready 且 `is_minimized()` 为 true 时 `hide()`（Tauri 没有独立的 Minimized 事件）。
- 配对请求：`DesktopApprover::approve` 发送 `pairing-request` 后调用 `show_main_window`，窗口藏在托盘时也能看到 6 位 SAS 弹窗，避免配对超时。
- 现有 HUD 的 mapping/焦点逻辑不变；主窗隐藏不影响 HUD 与文本上屏。关闭/隐藏不会结束进程，唯一退出路径是托盘「退出」（tray-ready 时）。

### 3) 打包与文档
- `tauri.conf.json` 的 `bundle.linux.deb` 显式声明：
  - `depends`: `libgtk-3-0`、`libwebkit2gtk-4.1-0`、`libayatana-appindicator3-1`（运行时 dlopen，bundler 不会自动探测）
  - `recommends`: `gnome-shell-extension-appindicator`（GNOME 无此扩展时托盘图标不可见）
- `scripts/verify-bundle.sh` 增加对 `libayatana-appindicator3-1` 依赖的断言。
- 文档：`apps/desktop/README.md`（关窗行为改为隐藏到托盘 + 托盘说明，移除 "Not yet done: System tray"）、`docs/platform-matrix.md`（新增托盘/最小化行：Linux 需 libayatana + GNOME 扩展；Windows/macOS 原生托盘，代码级支持但未在真机验证）、`docs/packaging.md`（Linux 运行时依赖与扩展安装）、`docs/plan-status.md`（托盘状态更新）。
- 平台范围：Windows/macOS 使用同一 Tauri 托盘 API，代码路径成立；本仓库仍只有 Linux 打包目标，Windows/macOS 安装包配置不在本次范围。

### 4) 本机 GNOME 准备（已验证允许）
- 通过 polkit 安装 `gnome-shell-extension-appindicator`，并 `gnome-extensions enable appindicatorsupport@rgcjonas.gmail.com`；若 GNOME Wayland 下启用不生效，提示注销重登。

## 验证

1. 静态检查：`cargo fmt --all --check`、`cargo build`（含 tray 特性）、`node --check apps/desktop/ui/main.js`；跑现有 `cargo test -p palmpad-server --lib`，确认设置/HUD 逻辑未回归。
2. 构建并安装：`cd apps/desktop && npm run bundle:deb` → polkit `dpkg -i` → 重启应用。
3. 手动验收（Linux/GNOME）：
   - 托盘出现 PalmPad 图标；最小化 → 窗口消失、进程仍在、手机列表在线；
   - 点 × → 窗口隐藏，手机仍可连接/上屏；
   - 托盘「显示主窗口」恢复（含从最小化恢复）；
   - 托盘 HUD 菜单开关 → `settings.json` 的 `input_hud.enabled` 变化、主窗口复选框同步、HUD 显示/隐藏；
   - 托盘「退出」→ 进程结束；
   - 主窗隐藏时手机发起配对 → 主窗自动弹出并显示 SAS；
   - 无托盘兜底：`PALMPAD_TRAY=off` 启动后关窗仍直接退出。
4. 打包校验：`npm run verify`（deb 依赖含 appindicator，原有 GTK/WebKit、udev、PWA 检查不回归）。
5. Windows/macOS：仅代码级支持，无法在本机构建运行；在文档中明确该验证缺口。

## 关键风险与处理
- GNOME 托盘图标依赖扩展：已选择安装并启用，deb 写 Recommends，文档说明。
- 最小化后隐藏、恢复时可能重复触发 `Resized`+`is_minimized`：恢复流程统一走 `show → unminimize → focus`，验收时反复最小化/恢复确认不会再次消失。
- 托盘创建失败（缺运行时库）：`tray_ready=false`，关窗回退到退出，绝不让程序变成不可找回的隐藏进程。
