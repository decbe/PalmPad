# PalmPad Windows 安装包（Inno Setup）实施方案

> 文档版本：2026-12-27（v1.1，新增 §5.8 release 体积优化：`strip = "symbols"` + `lto = "thin"`）
> 适用仓库：`Z:\palmpad`，分支 `develop`，基线提交 `99c65b5`（或更新；工作区应为干净）
> 读者：负责落地代码的 AI 执行者（按本文档逐条实现即可，不需要再做架构决策）

---

## 0. 给执行 AI 的说明（先读这一段）

你要做的事：给 PalmPad 的 Windows 分发增加一个 **Inno Setup 6 安装包**，让最终用户得到 `PalmPad_<版本>_setup.exe`，双击进入中文安装向导，安装后在「开始菜单」「设置 → 应用 → 已安装的应用（控制面板 → 卸载程序）」里都有入口，卸载能清理干净。

**你只负责写文件 + 跑命令验证。** 本文档第 5 节给出了每一份新增/修改文件的**完整内容**，直接照抄写入即可，不要自行改设计、不要引入新的第三方依赖、不要动 Rust 源码。

**关键约束（红线，见第 9 节）**：

- 不要修改 `crates/` 下任何 Rust 源码，不要改 `Cargo.lock`；根 `Cargo.toml` **只允许**在文件末尾追加 §5.8 给出的 `[profile.release]`（共三行），其余一个字都不要动。
- 不要执行 `git push`、不要打 tag、不要动 `.github/workflows/package.yml`（第 5.7 节只作为二阶段可选补丁，本次不做）。
- 不要动 `C:\PalmPadNew\PalmPad`（那是当前已部署运行中的程序目录，只读它做对照）。
- 不要动 Steam 驱动本身（`scripts/steam-audio/x64/*`、`install.ps1`、`configure.ps1`）。
- 提交时用 `git -c core.filemode=false -c core.autocrlf=false`，只 `git add` 你新增/修改的文件；仓库里其他文件若因 Windows 文件系统出现 mode/CRLF 噪声，不要提交。
- 所有 `.iss` / `.ps1` 文件含中文时必须保存为 **UTF-8 with BOM**（Inno 的 ISCC 与 Windows PowerShell 5.1 都依赖 BOM 识别 UTF-8，否则中文乱码）。`.cmd` 文件必须保持**纯 ASCII**（不要写中文）。
- 文档里的 PowerShell 脚本内容使用英文注释/提示，避免编码问题；用户可见的中文文案只出现在 `.iss` 里。

---

## 1. 背景与现状（为什么要做）

- 目前仓库没有任何安装器脚本（无 NSIS / Inno / MSI）。`scripts/build-windows-bundle.ps1`（MSVC 宿主）和 `scripts/build-windows-bundle.sh`（Linux 交叉）只产出**绿色压缩包** `PalmPad_0.1.0_win64.zip`。
- 绿色包用法：解压 → 双击 `PalmPad.cmd`；不写注册表、不建快捷方式、**没有卸载入口**（用户不知道去哪卸）。
- 本机（Windows 10 x64，`DESKTOP-VEDBI7T`）情况：
  - 没有 MSVC / Windows SDK / `fxc.exe`，本机的 release 是用 **MSYS2 mingw-w64（`x86_64-pc-windows-gnu`）** 编出来的（rustc 1.101.0 在 `%USERPROFILE%\.rustup`，gcc 16.2.0 与静态 `libopus.a` 在 `C:\msys64\mingw64`，cargo 源配置在 `%USERPROFILE%\.cargo\config.toml` 指向阿里云镜像）。
  - 本机没有 winget / choco；有外网但 GitHub 下载慢，`mirrors.tuna.tsinghua.edu.cn`、`mirrors.aliyun.com` 快。
  - 已构建的 release 在 `C:\ppbuild\target\release\palmpad-desktop.exe`（107,372,777 字节 = 102.4 MiB，2026-12-27 01:11）。里面**不含任何调试信息**（无 PDB、无 DWARF 段）；体积大是因为全部依赖静态链接进一个 exe，且默认未 strip——尾部有 32 MiB 的 COFF 符号表（实测 `strip --strip-all` 后 70.4 MiB，gzip 后 29.8 MiB）。§5.8 用 `[profile.release]` 做体积优化。
  - GPUI 着色器（16 个 `.cso`）在 `Z:\palmpad\target\x86_64-pc-windows-gnu\release\build\gpui_renderer_d3d11\380320ddb2dbb1e6\out`——**别删**，重建 exe 需要它。
- 运行时的约定（Rust 代码里已实现，你不需要改）：
  - exe 启动后在**自己所在目录**找 `web\index.html`（`installed_resource_dir()` → `resource_dir_for()`：`<exe目录>\web\index.html` 存在即用该目录），也可被环境变量 `PALMPAD_WEB_DIR` 覆盖。
  - 用户数据固定写在 `%LOCALAPPDATA%\PalmPad\`（`settings.json`、`devices.db`、`identity.key`、`tls\`、`logs\palmpad.log`、`audit.jsonl`、`asr.json`、`history.db`），可用 `PALMPAD_DATA_DIR` 覆盖。
  - release 版 exe 是 Windows GUI 子系统（`#![windows_subsystem = "windows"]`），**双击 exe 不会闪黑框**，可以直接建指向 `palmpad.exe` 的快捷方式（不需要经由 `PalmPad.cmd`）。
  - 单实例：第二次启动会唤醒已有窗口并退出（`single_instance.rs`，基于命名管道 `palmpad.sock`）。
  - 虚拟麦克风：`SteamVirtualMic::probe()` 只认 Valve 的 **Steam Streaming Microphone** 端点；驱动没装时虚拟麦克风不可用（其余功能正常）。驱动已 vendored 在 `scripts/steam-audio/`（`x64/SteamStreamingMicrophone.{inf,sys,cat}` + `SteamStreamingSpeakers.*` + `install.ps1` + `configure.ps1` + `LICENSE-SteamAudio.txt` + `README.md`）。它是 Valve 2017 年 WHQL 签名的内核驱动（ECL-2.0），**不能默认/静默安装**，只能作为可选勾选项。
- 现有图标：`crates/palmpad-desktop\assets\icons\icon.ico`（13959 字节，还包含 `32x32.png`、`128x128.png`、`128x128@2x.png`、`icon.icns`）。
- 前端产物 `web\dist` 已在本地构建好（`web\node_modules` 也存在）；`web\dist` 被 `.gitignore` 忽略。
- 仓库远程：`https://github.com/decbe/PalmPad`（`origin` 为 `git@github.com:decbe/PalmPad.git`）。

---

## 2. 目标 / 非目标（验收标准）

### 2.1 目标（做完必须全部满足）

1. 在本机运行一条命令即可生成 `target\windows\PalmPad_<版本>_setup.exe`（如 `C:\ppbuild\target\windows\PalmPad_0.1.0_setup.exe`）。
2. 双击 setup.exe：中文向导；**不需要管理员权限**（不弹 UAC）；默认安装到 `%LOCALAPPDATA%\Programs\PalmPad`（用户可改目录）；进度条装完后可直接勾选「运行 PalmPad」。
3. 安装完成后：
   - `<安装目录>\palmpad.exe`、`web\index.html`、`libstdc++-6.dll`、`libgcc_s_seh-1.dll`、`libwinpthread-1.dll`、`PalmPad.cmd`、`PalmPad-Admin.cmd`、`icon.ico`、`unins000.exe` 存在；若打包时带了驱动，还有 `steam-audio\` 与 `Install-Steam-Microphone.cmd`。
   - 「开始菜单 → PalmPad」快捷方式可启动（无黑框、托盘/窗口正常，日志写入 `%LOCALAPPDATA%\PalmPad\logs\palmpad.log`）；桌面图标为可选任务（默认不勾）。
   - 「设置 → 应用 → 已安装的应用」和「控制面板 → 程序和功能」出现 `PalmPad`，显示版本 `0.1.0`、发布者 `PalmPad`、图标、占用大小；点「卸载」执行的是安装包自带的 `unins000.exe`（注册表项在 `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}_is1`，`DisplayName=PalmPad`、`UninstallString` 指向 `unins000.exe`）。
4. 卸载：先结束正在运行的 `palmpad.exe`，再删安装目录、快捷方式、卸载注册表项；结束时弹窗询问「是否同时删除用户数据（`%LOCALAPPDATA%\PalmPad`）」，默认「否」（选否数据保留，重装后配对设备仍在）；静默卸载不弹窗、不删数据。
5. 可选「Steam Streaming Microphone 虚拟麦克风驱动」任务（**仅在 stage 目录里带了 `steam-audio\` 时出现，默认不勾选**）：勾选后安装末尾弹 UAC 并运行 `scripts/steam-audio/install.ps1`（`pnputil` 装两个 INF + `configure.ps1` 配 2ch/48kHz/32-bit、0 dB、禁独占）；不勾选则系统无任何驱动改动。
6. 升级：把 `crates/palmpad-desktop/Cargo.toml` 的 version 改成更高版本重新打包安装，Inno 能自动识别同 AppId 的旧版并覆盖升级，用户数据保留。
7. 静默安装 / 卸载可用：
   - `PalmPad_0.1.0_setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`
   - `<安装目录>\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`
8. 现有绿色包流程不被破坏：`scripts/build-windows-bundle.ps1` / `.sh` 保持原样能跑；新增脚本独立存在。
9. 体积：按 §5.8 在根 `Cargo.toml` 加 `[profile.release]`（`strip = "symbols"` + `lto = "thin"`）后，stage 里的 `palmpad.exe` **小于 75 MB**（当前未优化 102.4 MiB；只加 strip 实测 70.4 MiB，thin LTO 应更小），最终 `setup.exe` 约 **20–32 MB**。不能为了小体积改 `opt-level` / `panic` / 删功能。

### 2.2 非目标（本次不做）

- 不做代码签名（无证书；setup.exe 首次运行会触发 SmartScreen「未知发布者」，文档说明即可）。
- 不做自动更新器、不做 MSI、不做 NSIS、不做 32 位、不做多用户机器级安装（`HKLM` / Program Files）。
- 不改 CI workflow（`.github/workflows/package.yml`，第 5.7 节只留作二阶段参考）。
- 不改 Rust 侧任何行为（exe 内嵌图标等也不做，图标只用于安装器/快捷方式/卸载项显示）；唯一的构建配置改动是 §5.8 的 `[profile.release]` 体积优化。
- 不打包、不发布 GitHub Release、不 push。

---

## 3. 方案设计（决策已定，不需要你重新选）

| 项目 | 决定 | 理由 |
|---|---|---|
| 打包器 | **Inno Setup 6**（`ISCC.exe` 编译 `.iss`） | 声明式脚本；自动生成 `unins000.exe` 并自动写卸载注册表（`HKCU\...\Uninstall\{AppId}_is1`：DisplayName/Publisher/DisplayVersion/DisplayIcon/EstimatedSize/InstallLocation/UninstallString）；自带向导 UI 与多语言 |
| 安装形态 | **按用户安装（per-user）**：`PrivilegesRequired=lowest`，默认目录 `{autopf}\PalmPad`（= `%LOCALAPPDATA%\Programs\PalmPad`），写 `HKCU` | 不弹 UAC，门槛最低，和现有“绿色包免管理员”的体验一致；卸载入口对当前用户可见（设置→应用） |
| AppId | 固定 GUID `{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}`（`.iss` 里写成 `AppId={{6F1C2E4A-...}`） | 升级识别旧版用；以后永远不要改 |
| 安装内容 | `palmpad.exe`、`*.dll`（stage 里所有 DLL：mingw 的 3 个，或 MSVC 构建的 vcruntime 等）、`web\**`、`PalmPad.cmd`、`PalmPad-Admin.cmd`、`icon.ico`（从仓库补）、stage 有 `steam-audio\` 时加 `steam-audio\**`、`Install-Steam-Microphone.cmd`、`install-elevated.ps1`、`uninstall.ps1` | 与现有 stage 布局一致，安装后目录 = 原绿色包目录，`web` 能被 exe 自动找到 |
| 快捷方式 | 开始菜单：`{autoprograms}\PalmPad` → `{app}\palmpad.exe`；桌面：任务 `desktopicon`（默认不勾）；有驱动时开始菜单再放一项「卸载 Steam 虚拟麦克风驱动」 | exe 是 GUI 子系统，直接指向 exe 即可；单实例机制保证二次点击只是唤醒 |
| 安装前清理旧进程 | `[Code] CurStepChanged(ssInstall)` 里 `taskkill.exe /IM palmpad.exe /F /T` | palmpad 常驻托盘，不杀会文件占用导致覆盖失败 |
| 卸载清理 | `[UninstallRun]`：`taskkill /IM palmpad.exe /F /T`；Inno 自动删文件/快捷方式/注册表；`CurUninstallStepChanged(usPostUninstall)` 弹窗问是否删 `%LOCALAPPDATA%\PalmPad`（默认否，静默模式跳过） | 用户数据默认保留；「规范软件」的常见做法 |
| Steam 驱动 | 仅当 stage 里有 `steam-audio\x64\SteamStreamingMicrophone.inf` 时由 `#ifexist` 打开 `HaveSteamDriver` 宏；任务 `steamdriver` 默认不勾；`[Run]` 调 `install-elevated.ps1`（自身 `Start-Process -Verb RunAs -Wait` 弹 UAC）；卸载**不自动卸驱动**，开始菜单放独立入口 `uninstall.ps1`（它也自提权，并提示 Steam 客户端可能会重装驱动） | Valve 驱动 ECL-2.0、2017 年内核驱动、Win11 内存完整性风险 → 必须显式选择；卸载误删会影响 Steam 自己的音频 |
| 构建链解耦 | 新增 `scripts/build-windows-bundle-mingw.ps1`：在 Windows 上用 mingw 工具链 `cargo build --release -p palmpad-desktop` → 组装 stage（`<CARGO_TARGET_DIR>\windows\PalmPad`）→ 打 zip；新增 `scripts/build-windows-installer.ps1`：读取 stage → 调 `ISCC.exe` 编译 `installer\palmpad.iss` → 产出 `PalmPad_<ver>_setup.exe` + SHA256 | 现有 `build-windows-bundle.ps1` 是 MSVC 宿主的（不设 `GPUI_SHADERS_DIR`/`OPUS_*`、拷 VC++ DLL 而不是 mingw DLL），本机不能直接用；拆开后安装器脚本对工具链无感（stage 也来自现存 `.sh`/`.ps1` 时同样可用） |
| 输出物 | `target\windows\PalmPad_<ver>_win64.zip`（绿色包，保留）与 `target\windows\PalmPad_<ver>_setup.exe`（安装包，新增），均在 `.gitignore` 的 `/target` 覆盖范围内；若用 `CARGO_TARGET_DIR=C:\ppbuild\target` 则在 `C:\ppbuild\target\windows\` | 不污染 git |
| 体积优化 | 根 `Cargo.toml` 末尾追加 `[profile.release]`：`strip = "symbols"`（去掉 32 MiB COFF 符号表，本机实测 102.4 → 70.4 MiB）+ `lto = "thin"`（跨 crate 内联，通常再小 10–20%，构建变慢）；`build-windows-bundle-mingw.ps1` 另对 stage 里的 exe 再跑一次 `strip.exe` 兜底 | 影响下载体积（setup 20–32 MB）与安装后磁盘占用；不动 `opt-level`（怕拖慢音视频热路径）、不动 `panic = "abort"`（怕影响错误处理/回溯）；两项已在本机工具链用最小工程验证可编译可运行 |

---

## 4. 交付文件清单

| # | 路径（相对仓库根） | 动作 | 说明 |
|---|---|---|---|
| 1 | `installer/palmpad.iss` | 新增 | Inno Setup 脚本（完整内容见 §5.1，必须 UTF-8 with BOM） |
| 2 | `scripts/steam-audio/install-elevated.ps1` | 新增 | 以管理员身份跑同目录 `install.ps1` 并等待（§5.2） |
| 3 | `scripts/steam-audio/uninstall.ps1` | 新增 | 手动卸载 Steam Streaming 驱动（自提权，§5.3） |
| 4 | `scripts/build-windows-bundle-mingw.ps1` | 新增 | 本机 mingw 工具链的 stage + zip 构建脚本（§5.4） |
| 5 | `scripts/build-windows-installer.ps1` | 新增 | 调 ISCC 生成 setup.exe 的脚本（§5.5） |
| 6 | `docs/packaging.md` | 修改 | 在 Windows 小节补一段「安装包」说明（§5.6） |
| 7 | `docs/handoff-windows-virtual-mic.md`（可选） | 修改 | 在第 7 节末尾加两行指向本安装包方案，可不做 |
| 8 | `Cargo.toml`（仓库根） | 修改 | 末尾追加 `[profile.release]` 体积优化（§5.8）；只加这三行，别的不动 |

`installer/` 是新目录，直接创建即可。`.gitignore` 不需要改（`/target` 已忽略所有产物；若把产物放到 `C:\ppbuild` 更不在仓库内）。

---

## 5. 文件内容（直接照抄）

> 写入提示（PowerShell，保留中文 BOM）：
>
> ```powershell
> $utf8Bom = New-Object System.Text.UTF8Encoding($true)
> [System.IO.File]::WriteAllText('Z:\palmpad\installer\palmpad.iss', $text, $utf8Bom)
> ```
>
> 若用 Write 工具写入后没有 BOM，用上面两行重写一次即可（`$text` 用 `Get-Content -Raw` 读回原文件）。

### 5.1 `installer/palmpad.iss`（UTF-8 with BOM）

```iss
; PalmPad Windows installer (Inno Setup 6).
; Normally compiled by scripts\build-windows-installer.ps1, which passes the
; /D macros below. Manual compile:
;   ISCC.exe /DMyAppVersion=0.1.0 /DStageDir=<stage dir> /DRepoRoot=<repo root> /DOutputDir=<out dir> installer\palmpad.iss
; IMPORTANT: keep this file saved as UTF-8 with BOM (Chinese text would be garbled otherwise).

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#ifndef StageDir
  #define StageDir "..\target\windows\PalmPad"
#endif
#ifndef RepoRoot
  #define RepoRoot ".."
#endif
#ifndef OutputDir
  #define OutputDir "..\target\windows"
#endif

; Only offer the optional virtual-microphone driver when the stage actually
; contains Valve's Steam Streaming Microphone package.
#ifexist "{#StageDir}\steam-audio\x64\SteamStreamingMicrophone.inf"
  #define HaveSteamDriver
#endif

#define MyAppName "PalmPad"
#define MyAppPublisher "PalmPad"
#define MyAppURL "https://github.com/decbe/PalmPad"
#define MyAppExeName "palmpad.exe"

[Setup]
; Fixed AppId: used for upgrade detection (old version is uninstalled first)
; and as the HKCU\...\Uninstall\<AppId>_is1 registry key. Never change it.
AppId={{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppVerName={#MyAppName} {#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
AppUpdatesURL={#MyAppURL}
VersionInfoVersion={#MyAppVersion}
VersionInfoCompany={#MyAppPublisher}
VersionInfoDescription={#MyAppName} Setup
VersionInfoProductName={#MyAppName}
VersionInfoProductVersion={#MyAppVersion}

; Per-user install: no UAC prompt, HKCU only. {autopf} resolves to
; %LOCALAPPDATA%\Programs under the "lowest" privilege mode.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=
DefaultDirName={autopf}\PalmPad
DefaultGroupName={#MyAppName}
AllowNoIcons=yes
DisableProgramGroupPage=yes
UsePreviousAppDir=yes
UsePreviousTasks=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0

OutputDir={#OutputDir}
OutputBaseFilename=PalmPad_{#MyAppVersion}_setup
SetupIconFile={#RepoRoot}\crates\palmpad-desktop\assets\icons\icon.ico
Compression=lzma2/max
SolidCompression=yes
LZMAUseSeparateProcess=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
RestartIfNeededByRun=no
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\icon.ico
SetupLogging=yes

[Languages]
Name: "chinesesimp"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
#ifdef HaveSteamDriver
Name: "steamdriver"; Description: "安装 Steam Streaming Microphone 虚拟麦克风驱动（可选，需要管理员同意 UAC，通常需要重启）"; GroupDescription: "手机当电脑麦克风（可选）"; Flags: unchecked
#endif

[Files]
Source: "{#StageDir}\palmpad.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\*.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\web\*"; DestDir: "{app}\web"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StageDir}\PalmPad.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#StageDir}\PalmPad-Admin.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\crates\palmpad-desktop\assets\icons\icon.ico"; DestDir: "{app}"; Flags: ignoreversion
#ifdef HaveSteamDriver
Source: "{#StageDir}\steam-audio\*"; DestDir: "{app}\steam-audio"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#StageDir}\Install-Steam-Microphone.cmd"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RepoRoot}\scripts\steam-audio\install-elevated.ps1"; DestDir: "{app}\steam-audio"; Flags: ignoreversion
Source: "{#RepoRoot}\scripts\steam-audio\uninstall.ps1"; DestDir: "{app}\steam-audio"; Flags: ignoreversion
#endif

[Icons]
Name: "{autoprograms}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"; Comment: "PalmPad — 把手机变成电脑的触控板、键盘与麦克风"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon
#ifdef HaveSteamDriver
Name: "{autoprograms}\卸载 Steam 虚拟麦克风驱动"; Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\steam-audio\uninstall.ps1"""; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"; Comment: "移除 Valve Steam Streaming Microphone/Speakers 驱动（需要管理员同意 UAC）"
#endif

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#MyAppName}}"; Flags: nowait postinstall skipifsilent
#ifdef HaveSteamDriver
Filename: "powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\steam-audio\install-elevated.ps1"""; StatusMsg: "正在安装 Steam Streaming Microphone 驱动（请在弹出的 UAC 窗口点“是”）…"; Flags: waituntilterminated runasoriginaluser; Tasks: steamdriver
#endif

[UninstallRun]
Filename: "taskkill.exe"; Parameters: "/IM palmpad.exe /F /T"; Flags: runhidden; RunOnceId: "KillPalmPad"

[UninstallDelete]
Type: filesandordirs; Name: "{app}\web"
Type: dirifempty; Name: "{app}"

[Code]
// Stop a running PalmPad before copying files (it usually lives in the tray).
procedure CurStepChanged(CurStep: TSetupStep);
var
  ResultCode: Integer;
begin
  if CurStep = ssInstall then
    Exec('taskkill.exe', '/IM palmpad.exe /F /T', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

// Ask whether to drop user data (%LOCALAPPDATA%\PalmPad). Default: keep.
// Skipped in silent uninstall mode.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
  begin
    DataDir := ExpandConstant('{localappdata}\PalmPad');
    if DirExists(DataDir) then
      if MsgBox('是否同时删除 PalmPad 的用户数据？' + #13#10 + DataDir + #13#10#13#10 +
                '其中包含已配对设备、设置、证书与日志。选择“否”将保留，重新安装后可继续使用。',
                mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(DataDir, True, True, True);
  end;
end;
```

### 5.2 `scripts/steam-audio/install-elevated.ps1`（新增，ASCII 即可）

```powershell
# Run ..\install.ps1 elevated (UAC) and wait for it to finish, propagating the
# exit code. Used by the installer's optional "steamdriver" task.
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot 'install.ps1'
if (-not (Test-Path -LiteralPath $script)) { throw "missing $script" }
$proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @(
  '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $script + '"')
)
exit $proc.ExitCode
```

### 5.3 `scripts/steam-audio/uninstall.ps1`（新增，ASCII 即可）

```powershell
# Remove Valve's Steam Streaming Microphone/Speakers driver packages from the
# Windows driver store. Relaunches itself elevated (UAC) when needed.
# NOTE: Steam's own Remote Play audio uses the same driver; if the Steam client
# is installed it may install the driver again the next time it starts.
$ErrorActionPreference = 'Stop'

$identity  = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
$isAdmin   = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
  $proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList @(
    '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $PSCommandPath + '"')
  )
  exit $proc.ExitCode
}

try {
  $infNames = @(
    Get-CimInstance Win32_PnPSignedDriver -ErrorAction SilentlyContinue |
      Where-Object {
        ($_.DeviceID -match 'STEAMSTREAMING') -or
        ($_.DriverName -match 'SteamStreaming') -or
        ($_.InfName -match 'steamstreaming')
      } |
      ForEach-Object { $_.InfName } |
      Where-Object { $_ } |
      Sort-Object -Unique
  )

  # Fallback: parse `pnputil /enum-drivers` (locale independent: looks for
  # "oemNN.inf" then a line mentioning steamstreaming).
  if ($infNames.Count -eq 0) {
    $cur = $null
    foreach ($line in (& pnputil.exe /enum-drivers 2>$null)) {
      if ($line -match '(oem\d+\.inf)') { $cur = $Matches[1] }
      elseif ($cur -and $line -match 'steamstreaming') { $infNames += $cur; $cur = $null }
    }
    $infNames = @($infNames | Sort-Object -Unique)
  }

  if ($infNames.Count -eq 0) {
    Write-Host 'Steam Streaming driver is not installed. Nothing to remove.'
  } else {
    foreach ($inf in $infNames) {
      Write-Host "Removing driver package $inf ..."
      & pnputil.exe /delete-driver $inf /uninstall /force
      Write-Host "pnputil exit code: $LASTEXITCODE"
    }
  }
} finally {
  if (-not $env:PALMPAD_NOPAUSE) { Read-Host 'Press Enter to close' | Out-Null }
}
```

### 5.4 `scripts/build-windows-bundle-mingw.ps1`（新增）

```powershell
# Build the PalmPad Windows portable payload (staged folder + zip) on a Windows
# host using the MSYS2 mingw-w64 toolchain (Rust target x86_64-pc-windows-gnu).
#
# Usage (from anywhere):
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-windows-bundle-mingw.ps1 [-SkipWeb] [-SkipBuild]
#
# Environment:
#   PALMPAD_BUNDLE_STEAM_AUDIO=1   also bundle Valve's Steam Streaming Microphone driver
#   GPUI_SHADERS_DIR               dir with the 16 gpui_renderer_d3d11 .cso files (required unless -SkipBuild)
#   OPUS_LIB_DIR                   dir containing libopus.a (default C:/msys64/mingw64/lib)
#   CARGO_TARGET_DIR               cargo target dir (default <repo>\target)
#   MINGW_BIN                      dir containing gcc.exe (default C:\msys64\mingw64\bin)
param(
  [switch]$SkipWeb,
  [switch]$SkipBuild,
  [string]$ShadersDir = $env:GPUI_SHADERS_DIR,
  [string]$OpusLibDir = $(if ($env:OPUS_LIB_DIR) { $env:OPUS_LIB_DIR } else { 'C:/msys64/mingw64/lib' }),
  [string]$MingwBin = $(if ($env:MINGW_BIN) { $env:MINGW_BIN } else { 'C:\msys64\mingw64\bin' })
)
$ErrorActionPreference = 'Stop'
function Say([string]$m) { Write-Host "==> $m" }
function Fail([string]$m) { Write-Error "FAIL $m"; exit 1 }

$root = Split-Path -Parent $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) {
  if ([IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) { $env:CARGO_TARGET_DIR } else { Join-Path $root $env:CARGO_TARGET_DIR }
} else {
  Join-Path $root 'target'
}

$verMatch = Select-String -Path (Join-Path $root 'crates\palmpad-desktop\Cargo.toml') -Pattern '^version = "([^"]+)"' | Select-Object -First 1
if (-not $verMatch) { Fail 'cannot read palmpad-desktop version' }
$version = $verMatch.Matches[0].Groups[1].Value
Say "version $version (windows x64, mingw build)"

# --- web PWA ---------------------------------------------------------------
$web = Join-Path $root 'web'
if (-not $SkipWeb) {
  Say 'building web PWA'
  Push-Location $web
  try {
    if (-not (Test-Path (Join-Path $web 'node_modules'))) {
      npm ci
      if ($LASTEXITCODE -ne 0) { Fail 'npm ci failed' }
    }
    npm run build
    if ($LASTEXITCODE -ne 0) { Fail 'npm run build failed' }
  } finally { Pop-Location }
}
if (-not (Test-Path (Join-Path $web 'dist\index.html'))) { Fail 'web\dist\index.html is missing (run without -SkipWeb)' }

# --- release binary (mingw) ------------------------------------------------
$gcc = Join-Path $MingwBin 'gcc.exe'
if (-not (Test-Path $gcc)) { Fail "mingw gcc not found: $gcc" }
$env:PATH = "$MingwBin;$env:USERPROFILE\.cargo\bin;$env:PATH"
if (-not $SkipBuild) {
  if (-not $ShadersDir) {
    $ShadersDir = Join-Path $root 'target\x86_64-pc-windows-gnu\release\build\gpui_renderer_d3d11\380320ddb2dbb1e6\out'
  }
  if (-not (Test-Path (Join-Path $ShadersDir 'quad_ps.cso'))) {
    Fail "GPUI shaders not found in '$ShadersDir' (set GPUI_SHADERS_DIR to the dir with the 16 .cso files)"
  }
  $env:GPUI_SHADERS_DIR = $ShadersDir
  $env:OPUS_STATIC = '1'
  $env:OPUS_LIB_DIR = $OpusLibDir
  $env:OPUS_NO_PKG = '1'
  $env:CARGO_TARGET_DIR = $target
  Say 'building release binary (palmpad-desktop, x86_64-pc-windows-gnu)'
  Push-Location $root
  try {
    cargo build --release -p palmpad-desktop
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build failed' }
  } finally { Pop-Location }
}
$exe = Join-Path $target 'release\palmpad-desktop.exe'
if (-not (Test-Path $exe)) { Fail "release binary not found: $exe" }

# --- stage -----------------------------------------------------------------
$outDir = Join-Path $target 'windows'
$stage = Join-Path $outDir 'PalmPad'
Say "staging $stage"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item $exe (Join-Path $stage 'palmpad.exe')

# strip symbols from the staged copy (32 MB less on disk; the Cargo release profile should
# already do this via strip = "symbols" - this is a safety net for stale/older binaries)
$stagedExe = Join-Path $stage 'palmpad.exe'
$stripExe = Join-Path $MingwBin 'strip.exe'
if (Test-Path $stripExe) {
  $before = (Get-Item $stagedExe).Length
  & $stripExe --strip-all $stagedExe
  if ($LASTEXITCODE -ne 0) { Fail 'strip failed' }
  $after = (Get-Item $stagedExe).Length
  Say ("palmpad.exe {0:N1} MB -> {1:N1} MB after strip" -f ($before / 1MB), ($after / 1MB))
  if ($after -gt 80MB) { Say 'WARNING: palmpad.exe is still large; rebuild with the [profile.release] strip = "symbols" from Cargo.toml' }
} else {
  Say 'WARNING: strip.exe not found; palmpad.exe keeps its COFF symbol table (~30 MB extra)'
}
Copy-Item -Recurse (Join-Path $web 'dist') (Join-Path $stage 'web')
Copy-Item (Join-Path $root 'crates\palmpad-desktop\assets\icons\icon.ico') (Join-Path $stage 'icon.ico')

# mingw runtime DLLs next to the exe (libstdc++ is linked by openh264's C++ code)
foreach ($dll in @('libstdc++-6.dll', 'libgcc_s_seh-1.dll', 'libwinpthread-1.dll')) {
  $src = (& $gcc "-print-file-name=$dll" 2>$null | Select-Object -First 1)
  if (-not $src -or -not (Test-Path $src)) {
    $cand = Join-Path $MingwBin $dll
    if (Test-Path $cand) { $src = $cand }
  }
  if (-not $src -or -not (Test-Path $src)) { Fail "mingw runtime DLL not found: $dll" }
  Copy-Item $src (Join-Path $stage $dll)
  Say "bundled $dll"
}

# launchers (ASCII only; keep CRLF)
$launcher = "@echo off`r`nset `"PALMPAD_WEB_DIR=%~dp0web`"`r`nstart `"`" `"%~dp0palmpad.exe`"`r`n"
Set-Content -Path (Join-Path $stage 'PalmPad.cmd') -Value $launcher -Encoding Ascii -NoNewline
$adminLauncher = "@echo off`r`nstart `"`" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command `"Start-Process -FilePath '%~dp0palmpad.exe' -WorkingDirectory '%~dp0' -Verb RunAs`"`r`n"
Set-Content -Path (Join-Path $stage 'PalmPad-Admin.cmd') -Value $adminLauncher -Encoding Ascii -NoNewline

# --- optional: Valve Steam Streaming Microphone driver ---------------------
if ($env:PALMPAD_BUNDLE_STEAM_AUDIO -eq '1') {
  $steamSrc = Join-Path $root 'scripts\steam-audio'
  foreach ($need in @('x64\SteamStreamingMicrophone.inf', 'x64\SteamStreamingMicrophone.sys', 'x64\steamstreamingmicrophone.cat')) {
    if (-not (Test-Path (Join-Path $steamSrc $need))) { Fail "PALMPAD_BUNDLE_STEAM_AUDIO=1 but scripts\steam-audio\$need is missing" }
  }
  $steamStage = Join-Path $stage 'steam-audio'
  New-Item -ItemType Directory -Force -Path $steamStage | Out-Null
  Copy-Item -Path (Join-Path $steamSrc '*') -Destination $steamStage -Recurse -Force
  $steamLauncher = "@echo off`r`nstart `"`" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command `"Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File ''%~dp0steam-audio\install.ps1''' -WorkingDirectory '%~dp0' -Verb RunAs`"`r`n"
  Set-Content -Path (Join-Path $stage 'Install-Steam-Microphone.cmd') -Value $steamLauncher -Encoding Ascii -NoNewline
  Say 'bundled Steam Streaming Microphone driver'
}

# --- zip -------------------------------------------------------------------
$zip = Join-Path $outDir "PalmPad_${version}_win64.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [System.IO.Compression.CompressionLevel]::Optimal, $true)

# --- verify ----------------------------------------------------------------
$archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
try {
  $names = @($archive.Entries | ForEach-Object { $_.FullName -replace '\\', '/' })
  foreach ($need in @('PalmPad/palmpad.exe', 'PalmPad/PalmPad.cmd', 'PalmPad/web/index.html')) {
    if ($names -notcontains $need) { Fail "zip is missing $need" }
  }
  if (-not ($names | Where-Object { $_ -like 'PalmPad/web/assets/*' })) { Fail 'zip is missing the built PWA assets' }
} finally {
  $archive.Dispose()
}

Say 'done:'
Get-Item $zip | Format-List FullName, Length
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLower()
Write-Host "SHA256 $hash  $(Split-Path -Leaf $zip)"
```

### 5.5 `scripts/build-windows-installer.ps1`（新增）

```powershell
# Compile the PalmPad Windows installer (Inno Setup 6) from a staged payload.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-windows-installer.ps1
#   ... [-StageDir <dir>] [-OutDir <dir>] [-Iscc <path to ISCC.exe>]
#
# Defaults: StageDir/OutDir = <CARGO_TARGET_DIR or <repo>\target>\windows\PalmPad and ...\windows
# ISCC.exe lookup order: -Iscc, %ISCC_EXE%, C:\ppbuild\InnoSetup\ISCC.exe,
#   %LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe, Program Files (x86)\Inno Setup 6\ISCC.exe,
#   Program Files\Inno Setup 6\ISCC.exe, PATH.
param(
  [string]$StageDir,
  [string]$OutDir,
  [string]$Iscc
)
$ErrorActionPreference = 'Stop'
function Say([string]$m) { Write-Host "==> $m" }
function Fail([string]$m) { Write-Error "FAIL $m"; exit 1 }

$root = Split-Path -Parent $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) {
  if ([IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) { $env:CARGO_TARGET_DIR } else { Join-Path $root $env:CARGO_TARGET_DIR }
} else {
  Join-Path $root 'target'
}
if (-not $StageDir) { $StageDir = Join-Path $target 'windows\PalmPad' }
if (-not $OutDir) { $OutDir = Join-Path $target 'windows' }
if (-not (Test-Path -LiteralPath $StageDir)) { Fail "stage dir not found: $StageDir (run scripts\build-windows-bundle-mingw.ps1 first)" }
$StageDir = (Resolve-Path -LiteralPath $StageDir).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

foreach ($need in @('palmpad.exe', 'web\index.html', 'PalmPad.cmd')) {
  if (-not (Test-Path -LiteralPath (Join-Path $StageDir $need))) { Fail "stage is incomplete, missing $need" }
}
if (-not (Test-Path -LiteralPath (Join-Path $StageDir 'steam-audio\x64\SteamStreamingMicrophone.inf'))) {
  Write-Warning 'stage has no steam-audio\: building an installer WITHOUT the optional virtual microphone driver (set PALMPAD_BUNDLE_STEAM_AUDIO=1 and rerun the bundle script to include it)'
}

if (-not $Iscc) {
  $candidates = @(
    $env:ISCC_EXE,
    'C:\ppbuild\InnoSetup\ISCC.exe',
    (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
    (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
    (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
  ) | Where-Object { $_ }
  foreach ($c in $candidates) { if (Test-Path -LiteralPath $c) { $Iscc = $c; break } }
  if (-not $Iscc) {
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($cmd) { $Iscc = $cmd.Source }
  }
}
if (-not $Iscc -or -not (Test-Path -LiteralPath $Iscc)) {
  Fail 'ISCC.exe not found. Install Inno Setup 6 (see docs\plan-windows-installer.md), or pass -Iscc <path> or set ISCC_EXE.'
}

$verMatch = Select-String -Path (Join-Path $root 'crates\palmpad-desktop\Cargo.toml') -Pattern '^version = "([^"]+)"' | Select-Object -First 1
if (-not $verMatch) { Fail 'cannot read palmpad-desktop version' }
$version = $verMatch.Matches[0].Groups[1].Value

Say "compiling installer with $Iscc"
& $Iscc "/DMyAppVersion=$version" "/DStageDir=$StageDir" "/DRepoRoot=$root" "/DOutputDir=$OutDir" (Join-Path $root 'installer\palmpad.iss')
if ($LASTEXITCODE -ne 0) { Fail "ISCC failed with exit code $LASTEXITCODE" }

$setup = Join-Path $OutDir "PalmPad_${version}_setup.exe"
if (-not (Test-Path -LiteralPath $setup)) { Fail "installer not found: $setup" }
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $setup).Hash.ToLower()
Say 'done:'
Get-Item -LiteralPath $setup | Format-List FullName, Length, LastWriteTime
Write-Host "SHA256 $hash  $(Split-Path -Leaf $setup)"
```

### 5.6 `docs/packaging.md` 需要补的文字

在 `docs/packaging.md` 的 Windows 小节里，找到包含 ``Output: `target/windows/PalmPad_<version>_win64.zip`, laid out as:`` 的那一行，**在它之后、原来的条目列表之前**插入下面这块（用 `####` 标题，与后文 `#### Phone microphone` 同级）：

````markdown
#### Windows installer (setup.exe with uninstall entry)

Besides the portable zip, an Inno Setup 6 installer can be layered on top of a
staged payload. Build the payload first (on this Windows host with the MSYS2
mingw toolchain, or with the MSVC script / Linux cross script — the installer
only reads the staged folder):

```powershell
$env:CARGO_TARGET_DIR = 'C:\ppbuild\target'
$env:PALMPAD_BUNDLE_STEAM_AUDIO = '1'   # optional: offer the Steam mic driver
scripts\build-windows-bundle-mingw.ps1 [-SkipWeb] [-SkipBuild]
scripts\build-windows-installer.ps1      # needs ISCC.exe from Inno Setup 6
# -> target/windows/PalmPad_<version>_setup.exe (+ SHA256 printed)
```

The installer is per-user (`PrivilegesRequired=lowest`, no UAC), installs to
`%LOCALAPPDATA%\Programs\PalmPad` by default, creates a Start Menu shortcut
(optional desktop icon), registers an uninstall entry under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}_is1`
(visible in Settings → Apps and Control Panel → Programs and Features), and
stops a running `palmpad.exe` before copying files. Uninstalling removes the
program, shortcuts and registry entry, then asks (default: No) whether to
delete user data in `%LOCALAPPDATA%\PalmPad`; silent uninstall (`/VERYSILENT`)
never deletes user data. The optional Steam Streaming Microphone driver task is
unchecked by default, requires UAC when selected, and is never removed by the
app uninstaller (a separate Start Menu entry "卸载 Steam 虚拟麦克风驱动" runs
`steam-audio\uninstall.ps1`). Silent install:
`PalmPad_<version>_setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`.
The setup executable is not code-signed, so SmartScreen shows "unknown
publisher" on first run. Release builds use the workspace root `Cargo.toml`
`[profile.release]` (`strip = "symbols"`, `lto = "thin"`): the executable
drops from ~100 MB (unstripped) to ~70 MB or less on disk, and the
LZMA2-compressed setup is ~20–32 MB.

Full implementation plan: `docs/plan-windows-installer.md`.
````

> 注：上面外层用四个反引号包住，是为了原样包含内层的三个反引号代码块；写入 `docs/packaging.md` 时内层代码块保持原样（与文档里其他代码块风格一致）。

### 5.7 `.github/workflows/package.yml` 二阶段参考（本次不做）

将来要让 CI 出安装包时，在 `windows:` job 的 `Build Windows package` 之后加：

```yaml
      - name: Install Inno Setup
        shell: pwsh
        run: choco install innosetup -y --no-progress
      - name: Build Windows installer
        shell: pwsh
        run: ./scripts/build-windows-installer.ps1
```

并把 `Upload Windows package` 的 `path:` 增加两行：`target/windows/PalmPad_*_setup.exe`、`target/windows/PalmPad_*.exe.sha256`（若加了校验文件）。注意 CI 的 stage 由 `build-windows-bundle.ps1` 产出（`target/windows/PalmPad`），默认不含 `steam-audio`，要含驱动则需在 job 里设 `PALMPAD_BUNDLE_STEAM_AUDIO=1`。**本次不要改这个文件。**

### 5.8 根 `Cargo.toml`：追加 `[profile.release]` 体积优化（修改）

打开仓库根目录 `Z:\palmpad\Cargo.toml`，在**文件最末尾**追加下面三行（该文件当前没有任何 `[profile]` 段）。除了这三行，**不要改任何其他内容**，不要动 `Cargo.lock`：

```toml
[profile.release]
strip = "symbols"
lto = "thin"
```

说明（了解即可，不用改）：

- `strip = "symbols"`：去掉 exe 尾部的 COFF 符号表。本机实测当前 exe 102.4 MiB → 70.4 MiB，功能不变；代价是崩溃回溯（backtrace）里没有函数名。已用最小工程验证 `x86_64-pc-windows-gnu` 下生效（1.82 MB vs 2.90 MB）。
- `lto = "thin"`：跨 crate 做 thin LTO，通常能再小 10–20% 并略快；代价是 release 构建变慢（本机 2 核，改 profile 后首次全量重编预计 20–35 分钟，**耐心等，不要中断**）。已用最小工程验证可编译、可运行；若真遇到链接失败（极罕见），按 §8 最后一行处理。
- **不要**顺手加 `panic = "abort"`、`opt-level = "s"`/`"z"`、`codegen-units = 1`：分别影响错误处理、音视频热路径性能、并行度/内存。
- 改完 `Cargo.toml` 后第一次 `cargo build --release` 会全量重编所有依赖（旧指纹失效），这是预期行为。
- 这三行对现有 `scripts/build-windows-bundle.ps1`（MSVC 宿主）/ `build-windows-bundle.sh`（Linux 交叉）发布的 release 同样生效，属于收益，不需要回退。

---

## 6. 本机（`DESKTOP-VEDBI7T`）分步执行手册

每一步都给出命令与预期结果。用 PowerShell 7（pwsh）从 `Z:\palmpad` 根目录执行。

### 步骤 1：确认基线

```powershell
Set-Location Z:\palmpad
git -c core.filemode=false status --short     # 预期：无输出（干净）
git log -3 --oneline                          # 预期：能看到 99c65b5 docs: add Inno Setup Windows installer implementation plan（或更新提交）
```

若 `status` 有输出（例如 `web/src/app.css` 被改），**不要提交它**，先问用户。

### 步骤 2：写入本文档第 5 节的文件

1. 新建 `installer\palmpad.iss`（内容 §5.1，**UTF-8 with BOM**）。
2. 新建 `scripts\steam-audio\install-elevated.ps1`（§5.2）。
3. 新建 `scripts\steam-audio\uninstall.ps1`（§5.3）。
4. 新建 `scripts\build-windows-bundle-mingw.ps1`（§5.4）。
5. 新建 `scripts\build-windows-installer.ps1`（§5.5）。
6. 修改 `docs\packaging.md`（§5.6）。
7. 修改仓库根 `Cargo.toml`：末尾追加 §5.8 的 `[profile.release]`（共三行）。

写完后校验语法：

```powershell
# PowerShell 语法检查（不执行）
foreach ($f in 'scripts\steam-audio\install-elevated.ps1','scripts\steam-audio\uninstall.ps1','scripts\build-windows-bundle-mingw.ps1','scripts\build-windows-installer.ps1') {
  $errors = $null
  [System.Management.Automation.Language.Parser]::ParseFile((Join-Path 'Z:\palmpad' $f), [ref]$null, [ref]$errors) | Out-Null
  if ($errors) { Write-Host "SYNTAX ERROR in $f"; $errors | ForEach-Object { Write-Host $_.Message } } else { Write-Host "OK $f" }
}
# .iss 的 BOM 检查：前 3 个字节应为 EF BB BF
$b = [IO.File]::ReadAllBytes('Z:\palmpad\installer\palmpad.iss')
'{0:X2} {1:X2} {2:X2}' -f $b[0], $b[1], $b[2]
```

### 步骤 3：安装 Inno Setup 6（只做一次）

```powershell
# 3.1 已装过就跳过：存在即已安装
Test-Path 'C:\ppbuild\InnoSetup\ISCC.exe'

# 3.2 下载（约 7 MB）
Invoke-WebRequest -Uri 'https://jrsoftware.org/download.php/is.exe' -OutFile 'C:\ppbuild\innosetup.exe' -TimeoutSec 300
(Get-Item 'C:\ppbuild\innosetup.exe').Length      # 预期：几 MB 的安装器

# 3.3 静默安装到固定目录（装到用户目录，不用管理员）
Start-Process -FilePath 'C:\ppbuild\innosetup.exe' -Wait -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-','/DIR=C:\ppbuild\InnoSetup'
& 'C:\ppbuild\InnoSetup\ISCC.exe' | Select-Object -First 2      # 预期：Inno Setup 6 命令行编译器版本号
Get-ChildItem 'C:\ppbuild\InnoSetup\Languages' | Where-Object { $_.Name -match 'Chinese|Default' } | Select-Object Name
```

- 如果 `Invoke-WebRequest` 很慢或失败：换时间重试一次；仍失败就告诉用户“请手动从 https://jrsoftware.org/isdl.php 下载 Inno Setup 6 安装程序放到 `C:\ppbuild\innosetup.exe`”，然后从 3.3 继续。**不要**从不明来源下载。
- `Languages` 目录里没有 `ChineseSimplified.isl` 时（概率低）：

```powershell
Invoke-WebRequest -Uri 'https://raw.githubusercontent.com/jrsoftware/issrc/main/Files/Languages/Unofficial/ChineseSimplified.isl' -OutFile 'C:\ppbuild\InnoSetup\Languages\ChineseSimplified.isl' -TimeoutSec 120
```

### 步骤 4：生成 stage + zip（带驱动）

```powershell
$env:CARGO_TARGET_DIR = 'C:\ppbuild\target'
$env:PALMPAD_BUNDLE_STEAM_AUDIO = '1'
powershell -NoProfile -ExecutionPolicy Bypass -File Z:\palmpad\scripts\build-windows-bundle-mingw.ps1 -SkipWeb -SkipBuild
```

期望：
- exit 0；末尾打印 `SHA256 ...  PalmPad_0.1.0_win64.zip`；
- 打印 `palmpad.exe 102.4 MB -> 70.4 MB after strip`（若 §5.8 的 profile 已生效，第一项可能已是 60–70 MB 左右，正常），且 `C:\ppbuild\target\windows\PalmPad\palmpad.exe` 小于 75 MB；
- `C:\ppbuild\target\windows\PalmPad\` 下有 `palmpad.exe`、`web\index.html`、`libstdc++-6.dll`、`libgcc_s_seh-1.dll`、`libwinpthread-1.dll`、`icon.ico`、`PalmPad.cmd`、`PalmPad-Admin.cmd`、`steam-audio\`、`Install-Steam-Microphone.cmd`。
- **因为改了 `[profile.release]`，第一次必须去掉 `-SkipBuild` 全量重编**（预计 20–35 分钟；旧 `C:\ppbuild\target\release\palmpad-desktop.exe` 是未优化的 102.4 MiB，不要拿它凑合）。若 `-SkipBuild` 因 `C:\ppbuild\target\release\palmpad-desktop.exe` 不存在而失败：去掉 `-SkipBuild` 重新跑；如果报 `GPUI shaders not found`，确认 `Z:\palmpad\target\x86_64-pc-windows-gnu\release\build\gpui_renderer_d3d11\380320ddb2dbb1e6\out\quad_ps.cso` 存在，否则停下来问用户。
- 想在打包前刷新前端：去掉 `-SkipWeb`（会跑 `npm run build`，需要 `web\node_modules`，已存在）。**注意**：`web\src\app.css` 等前端文件若有未提交改动会被打进新 dist，这是预期行为，但要在汇报里说明。

### 步骤 5：编译安装包

```powershell
$env:CARGO_TARGET_DIR = 'C:\ppbuild\target'
powershell -NoProfile -ExecutionPolicy Bypass -File Z:\palmpad\scripts\build-windows-installer.ps1
```

期望：
- exit 0；打印 `FullName : C:\ppbuild\target\windows\PalmPad_0.1.0_setup.exe` 与 `SHA256 ...`；
- 文件大小约 20–32 MB（LZMA2 压缩 strip 后的 60–70 MB exe；102.4 MiB 未优化 exe 的 gzip 实测 29.8 MiB）。

### 步骤 6：自动化冒烟（静默安装 → 校验 → 卸载）

> 这一段会真实写入 `%LOCALAPPDATA%\Programs\PalmPad` 与卸载注册表项，**不要**在 `C:\PalmPadNew\PalmPad` 上操作；测试完确认没有残留。执行前确认当前没有运行中的 `palmpad.exe`（若有，用户正在用，先问用户）。

```powershell
$setup = 'C:\ppbuild\target\windows\PalmPad_0.1.0_setup.exe'

# 6.1 静默安装
$p = Start-Process -FilePath $setup -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART' -Wait -PassThru
$p.ExitCode                                  # 预期 0

# 6.2 校验安装结果
$app = Join-Path $env:LOCALAPPDATA 'Programs\PalmPad'
Get-ChildItem $app | Select-Object Name,Length          # palmpad.exe/web/3 个 dll/icon.ico/cmd/unins000.exe/steam-audio 等
Test-Path (Join-Path $app 'web\index.html')              # True
Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}_is1'
Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}_is1' |
  Select-Object DisplayName,DisplayVersion,Publisher,InstallLocation,UninstallString,EstimatedSize,DisplayIcon
Get-ChildItem (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs') -Filter 'PalmPad*' -ErrorAction SilentlyContinue
# 预期：DisplayName=PalmPad，DisplayVersion=0.1.0，Publisher=PalmPad，UninstallString="...\unins000.exe"，开始菜单有 PalmPad.lnk（及“卸载 Steam 虚拟麦克风驱动.lnk”与“Steam Streaming Microphone”相关项视安装而定）

# 6.3 启动已安装的 exe 验证（可选，会占用 12000 端口；若 C:\PalmPadNew 的 palmpad 正运行，先别做或先退出它）
Start-Process -FilePath (Join-Path $app 'palmpad.exe') -WorkingDirectory $app
Start-Sleep 6
(Invoke-WebRequest -Uri 'http://127.0.0.1:12000/health' -TimeoutSec 5 -NoProxy).StatusCode   # 预期 200

# 6.4 静默卸载
$unins = Join-Path $app 'unins000.exe'
$p = Start-Process -FilePath $unins -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART' -Wait -PassThru
$p.ExitCode                                  # 预期 0（等 3–5 秒；卸载器会把任务交给临时副本）
Start-Sleep 3
Test-Path $app                                           # 预期 False
Test-Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{6F1C2E4A-7B3D-4C5A-9E8F-2A1B3C4D5E6F}_is1'   # 预期 False
Test-Path (Join-Path $env:LOCALAPPDATA 'PalmPad')        # 预期 True（静默卸载不删用户数据）
```

### 步骤 7：人工检查（向导交互部分，尽量做）

1. 双击 `PalmPad_0.1.0_setup.exe`：出现**中文**向导（若英文 → 看 §8）；注意到**没有 UAC 弹窗**；默认目录显示 `C:\Users\<你>\AppData\Local\Programs\PalmPad`；「附加任务」页有「创建桌面快捷方式」（未勾）和（若带驱动）「安装 Steam Streaming Microphone 虚拟麦克风驱动（可选…）」（未勾）。
2. 完成安装：勾选「运行 PalmPad」→ 直接弹出主窗口；开始菜单有「PalmPad」；「设置 → 应用 → 已安装的应用」里有 PalmPad，点「… → 卸载」能弹出卸载确认。
3. 卸载时走到最后一步会弹出「是否同时删除 PalmPad 的用户数据？」——先选「否」，确认目录已删、`%LOCALAPPDATA%\PalmPad` 还在；再装一次、卸载选「是」，确认数据目录也被删。
4. （可选）在向导里勾选驱动任务：应弹 UAC，装完 `C:\Windows\System32\pnputil.exe /enum-drivers | Select-String -Pattern 'SteamStreaming'` 能看到两个包；用开始菜单「卸载 Steam 虚拟麦克风驱动」可移除。**不要在没问过用户的情况下把本机现有的驱动卸掉**（这台机器的虚拟麦克风正依赖它跑着）。

### 步骤 8：收尾

- 确保没有遗留进程/目录：`Get-Process palmpad -ErrorAction SilentlyContinue`、测试安装目录已删。
- `git -c core.filemode=false status --short` 确认只有你写的文件（+ 15 个 mode 噪声时用 `-c core.filemode=false` 查看；`-c core.autocrlf=false` 用于 add/commit）。
- 提交（**只 commit 不 push**）：

```powershell
Set-Location Z:\palmpad
git -c core.filemode=false -c core.autocrlf=false -c user.name=decbe -c user.email=294060408@qq.com add `
  installer/palmpad.iss scripts/build-windows-bundle-mingw.ps1 scripts/build-windows-installer.ps1 `
  scripts/steam-audio/install-elevated.ps1 scripts/steam-audio/uninstall.ps1 docs/packaging.md Cargo.toml
git -c core.filemode=false -c core.autocrlf=false -c user.name=decbe -c user.email=294060408@qq.com commit -m "build(windows): 新增 Inno Setup 安装包（按用户安装、带卸载入口、可选 Steam 虚拟麦克风驱动） [skip ci]"
```

- 向用户汇报：安装包路径、大小、SHA256、验证结果、哪些没验证（例如没在干净系统上测）、有没有残留。

---

## 7. 验收清单（交付前逐项打勾）

| # | 检查项 | 命令 / 方法 | 期望 |
|---|---|---|---|
| 1 | 安装包已生成 | `Test-Path C:\ppbuild\target\windows\PalmPad_0.1.0_setup.exe` | True，20–32 MB |
| 2 | 绿色包未被破坏 | 脚本跑了 zip 校验段；`C:\ppbuild\target\windows\PalmPad_0.1.0_win64.zip` 存在 | True |
| 3 | setup.exe 版本信息 | `(Get-Item $setup).VersionInfo | Select FileVersion,ProductName` | ProductName=PalmPad，FileVersion=0.1.0 |
| 4 | 静默安装成功 | §6 步骤 6.1 | ExitCode 0 |
| 5 | 文件齐全 | §6 步骤 6.2 | palmpad.exe、web\index.html、3 个 DLL、icon.ico、unins000.exe、steam-audio\ |
| 6 | 卸载入口存在 | §6 步骤 6.2 的注册表查询 | DisplayName=PalmPad，DisplayVersion=0.1.0，Publisher=PalmPad，UninstallString 指向 unins000.exe，EstimatedSize>0 |
| 7 | 开始菜单快捷方式 | §6 步骤 6.2 | PalmPad.lnk 存在 |
| 8 | 安装后能启动 | §6 步骤 6.3 | `/health` 返回 200；日志 `%LOCALAPPDATA%\PalmPad\logs\palmpad.log` 有新启动记录 |
| 9 | 运行中卸载会先杀进程 | 启动 palmpad 后运行 `unins000.exe /SILENT`（人工看）或人工卸载 | 进程被结束，目录被删除，不报“文件占用” |
| 10 | 静默卸载不删数据 | §6 步骤 6.4 | 目录与注册表项消失；`%LOCALAPPDATA%\PalmPad` 保留 |
| 11 | 人工卸载弹窗问数据 | §6 步骤 7.3 | 默认按钮是「否」；选是则数据目录被删 |
| 12 | 中文向导 | 双击 setup | 界面中文 |
| 13 | 无管理员要求 | 双击 setup | 不出现 UAC（除非勾了驱动任务） |
| 14 | 未勾驱动任务不改系统驱动 | 装完 `pnputil /enum-drivers | Select-String SteamStreaming` 数量不变 | 不变 |
| 15 | 脚本语法 | §6 步骤 2 的 ParseFile 检查 | 全部 OK；`.iss` 前三字节 EF BB BF |
| 16 | git 状态 | `git -c core.filemode=false status --short` | 只有预期文件；commit 后干净 |
| 17 | Rust 源码未改 | `git -c core.filemode=false diff 5d2817c -- crates/` | 空 |
| 18 | exe 已去符号表 | `(Get-Item 'C:\ppbuild\target\windows\PalmPad\palmpad.exe').Length` | < 75 MB（未优化 102.4 MiB；只 strip 实测 70.4 MiB） |
| 19 | Cargo.toml 只加了 profile | `git -c core.filemode=false diff -- Cargo.toml` | 只多出 `[profile.release]`、`strip = "symbols"`、`lto = "thin"` 三行 |

---

## 8. 常见问题排错

| 现象 | 原因 | 处理 |
|---|---|---|
| ISCC 报 `Couldn't open file "...\Languages\ChineseSimplified.isl"` | Inno 安装目录缺中文语言文件 | 按 §6 步骤 3 末尾下载放到 `C:\ppbuild\InnoSetup\Languages\`；或临时删掉 `.iss` 的 `[Languages]` 第一行只留 `Default.isl`（不推荐，向导会变英文） |
| 向导里中文是乱码 / 编译报字符错误 | `.iss` 没存成 UTF-8 with BOM | 用 §5 开头的 UTF-8 BOM 写法重写 `installer\palmpad.iss` |
| ISCC 报 `No files found matching "...StageDir\*.dll"` 或 `palmpad.exe` | stage 没生成或 `-StageDir` 传错 | 先跑 `build-windows-bundle-mingw.ps1`；确认 `C:\ppbuild\target\windows\PalmPad\palmpad.exe` 存在；注意 `$env:CARGO_TARGET_DIR` 两个脚本要一致 |
| ISCC 报 `Parameter "StageDir" not found` 或路径含空格被拆开 | `/D` 参数没加引号 | 必须用脚本传参（脚本已加引号）；手敲时写成 `"/DStageDir=C:\path with space"` |
| 编译时提示找不到 `UninstallSilent` 标识符 | Inno 版本过老（< 6.0） | 确认 `ISCC.exe` 是 Inno Setup 6（`ISCC.exe` 不带参数运行会打印版本）；仍不行就把该函数调用的 `(not UninstallSilent)` 改成 `True`（会变成静默卸载也弹窗，不推荐） |
| 安装时覆盖 `palmpad.exe` 失败：文件被占用 | 托盘里的旧 palmpad 没退出 | `.iss` 已经在 `ssInstall` 里 `taskkill /IM palmpad.exe /F /T`；若还失败，确认任务管理器里没有别的同名进程，或用 `PalmPad-Admin.cmd` 以管理员启动过（不同会话）的实例先手工退出 |
| 装完点快捷方式没窗口/没反应 | 之前有旧实例在运行（单实例会唤醒已有窗口）；或 12000 端口被 `C:\PalmPadNew\PalmPad\palmpad.exe` 占着 | 先看托盘/`Get-Process palmpad`；测试时应先退出 `C:\PalmPadNew\PalmPad` 的实例（问过用户再动） |
| 卸载后「设置→应用」里还有 PalmPad | 卸载器用了旧版/注册表项是 HKLM（管理员安装）残留 | 正常 `lowest` 模式只会写 `HKCU\...\Uninstall\{GUID}_is1`；查 `HKCU`、`HKLM`、`HKLM\WOW6432Node` 三处同名键，只清 `HKCU` 的那个（别乱删别的软件） |
| 装完目录 ~100 MB / 安装包很大 | `[profile.release]` 没生效，或用了改配置前编的旧 exe（`C:\ppbuild\target\release\palmpad-desktop.exe` 仍是 102.4 MiB 就说明没重编） | 确认根 `Cargo.toml` 末尾有 §5.8 的三行；去掉 `-SkipBuild` 全量重编；脚本应打印 `102.4 MB -> 70.4 MB after strip`；正常 strip 后 exe ≤ 70.4 MiB、setup 20–32 MB |
| 加了 `lto = "thin"` 后全量编译失败（链接错误 / 内存不足） | 极罕见 | 只删掉 `lto = "thin"` 这一行（保留 `strip = "symbols"`）重跑；其余步骤不变 |
| 双击 setup 出现蓝色 SmartScreen「Windows 已保护你的电脑」 | 未签名 | 点「更多信息 → 仍要运行」；在文档/发布说明里写清 |
| `npm run build` 失败 | node 不在 PATH | 本机 node 在沙箱 PATH 中（`Get-Command node` 能看到）；或直接 `-SkipWeb` 用现成 `web\dist` |
| `cargo build` 报 `GPUI shaders not found` | 默认着色器目录不存在/被清 | 找 `quad_ps.cso` 所在目录，`$env:GPUI_SHADERS_DIR` 指过去，别删那个目录 |
| `cargo build` 报 `opaque_quad_ps.cso` 缺失 | 同上 | 同上 |
| `cargo build` 卡在下载 crate | 阿里云镜像偶发慢 | 等一等或重跑（`~\.cargo\config.toml` 已指向 `sparse+https://mirrors.aliyun.com/crates.io-index/`，别改回 crates.io/清华/rsproxy，本机实测都慢或 504） |
| 文件图标不对（显示默认 exe 图标） | `icon.ico` 没打进 `{app}` | 确认 `[Files]` 里 `icon.ico` 那行没删，`[Icons]` 的 `IconFilename` 指向 `{app}\icon.ico` |

---

## 9. 红线（不要做的事）

1. 不修改 `crates/**`、`Cargo.lock`、`web/**` 的源码（除非用户明确要求重新构建前端；构建产物 `web/dist` 本来就不进 git）；根 `Cargo.toml` **只允许**按 §5.8 在末尾追加 `[profile.release]` 三行，不得改版本号或其他内容。
2. 不修改 `scripts/steam-audio/x64/*`、`install.ps1`、`configure.ps1`（驱动安装逻辑已验收过，不要动）。
3. 不改 `scripts/build-windows-bundle.ps1` / `.sh`（保留给 MSVC 宿主 / Linux 交叉 / CI 用）。
4. 不改 `.github/workflows/package.yml`、不打 tag、不 `git push`、不建 Release、不发布任何东西。
5. 不 `git add .` / `git add -A`；不提交 `web/src/app.css` 等非本次任务的改动；不删除/移动 `C:\PalmPadNew`、`C:\ppbuild`、`Z:\palmpad\target\x86_64-pc-windows-gnu\release\build\gpui_renderer_d3d11\380320ddb2dbb1e6\out`。
6. 不默认勾选、不静默安装 Steam 驱动；不在测试中卸载本机已有驱动；不修改 Windows 默认录音设备。
7. 遇到本文档没覆盖的报错：先按 §8 查；仍无解就把**完整报错原文 + 你执行的命令**告诉用户，不要擅自换方案（例如改用 NSIS、改 AppId、改成管理员安装、改目录结构）。

---

## 10. 附：最终用户体验速览（写发布说明时可直接用）

- **安装**：下载 `PalmPad_0.1.0_setup.exe` → 双击（SmartScreen 点「更多信息 → 仍要运行」）→ 中文向导点「下一步」到「安装」→ 完成。不需要管理员权限；默认装到当前用户的 `AppData\Local\Programs\PalmPad`。
- **启动**：开始菜单「PalmPad」或桌面快捷方式（安装时可选）；程序常驻托盘，关窗口不会退出，托盘菜单可退出。
- **卸载**：设置 → 应用 → 已安装的应用 → PalmPad → 卸载（或开始菜单搜「PalmPad」右键卸载）。卸载会先退出正在运行的 PalmPad；最后询问是否删除用户数据（配对过的手机、设置、证书），默认保留。
- **手机当电脑麦克风（可选）**：安装时在「附加任务」勾选「安装 Steam Streaming Microphone 虚拟麦克风驱动」（需在弹出的 UAC 点「是」，通常需要重启一次）；或在安装目录双击 `Install-Steam-Microphone.cmd`。之后在通话/游戏/录音软件里把麦克风选为 **Microphone (Steam Streaming Microphone)**；需要把软件声音也回送时，把该软件输出选为 **Speakers (Steam Streaming Microphone)**。该驱动来自 Valve（ECL-2.0，2017 年 WHQL 签名）；不安装不影响触控/文本/投屏等功能。不想用了可在开始菜单点「卸载 Steam 虚拟麦克风驱动」（如果电脑上装了 Steam 客户端，Steam 下次启动可能会重装它）。
- **数据位置**：`%LOCALAPPDATA%\PalmPad`（日志在 `logs\palmpad.log`，设备库 `devices.db`，配对密钥 `identity.key`）。