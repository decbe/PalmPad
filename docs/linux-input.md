# Linux 输入注入与 Wayland

PalmPad 在 Linux 上有两条注入路径：

| 路径 | 能到达 | 权限 |
|---|---|---|
| `linux-uinput` | X11、XWayland、**原生 Wayland 窗口** | 需要对 `/dev/uinput` 的写权限 |
| `linux-x11` | X11 和 XWayland 窗口 | 无特殊权限 |
| `linux-none` | 都到不了 | 两条路径都不可用 |

Wayland 会话默认优先 `uinput`，失败后退回 X11。GNOME/KDE 的原生 Wayland
窗口不接收 XTEST 事件，所以在没有 `/dev/uinput` 权限时，手机端会显示
“已上屏”，但文字、点击和按键都不会出现在前台应用里。这不是配对或协议
问题。

## 检查当前路径

- 桌面壳「设置」卡片：`输入注入：linux-uinput` / `linux-x11`，括号里是
  回退原因（例如 `uinput: /dev/uinput is not writable`）。
- `palmpad serve` 启动时打印 `input: ...`，同样带原因。
- `curl -s http://127.0.0.1:12000/health` 返回 `input` 和 `input_detail`。
- 手机连上后，如果服务端检测到 Wayland + X11 回退，会收到一条黄色提示：
  “Wayland 会话正在使用 X11 注入……需要 /dev/uinput 权限”。

如果显示 `linux-none`，括号里的原因会说明 X11 和 uinput 各自为什么失败。
XWayland 曾有一个 bug：它把 8–255 全部 keycode 都映射了，旧代码把“没有空闲
keycode 做 Unicode 临时映射”当成致命错误，导致整个后端变成 `linux-none`。
现在空闲 keycode 是可选的：鼠标、滚轮、按键和粘贴都可用，只有
`TextMode::Type/Direct` 会报 “no spare keycode … use paste mode”。默认的
`paste` 模式不受影响。

## 虚拟键盘与输入法

`uinput` 会注册一个名为 `PalmPad virtual input` 的键盘/鼠标设备。为了避免
影响电脑自己的输入法和键盘布局：

- 设备**第一次真正需要注入时**才创建，启动桌面壳不会热插拔一个键盘。
- 设备标记为 `BUS_VIRTUAL`（不是默认的 `BUS_USB`），合成器不会把它当成新插
  入的物理键盘来切换布局/输入法分组。
- 每次把修饰键和按键放进同一个 `SYN_REPORT` 发送；手机断开时服务端调用
  `release_all()`，释放所有按键。否则一次丢失的 key-up 会让 Ctrl/Shift
  卡在共享 seat 上，直接破坏电脑上的输入法。
- 20 秒没有远程输入后自动关闭设备；下次输入再创建。
- 剪贴板监听只推送**外部**复制的内容：手机 `clipboard_set` 写入的值、粘贴时
  临时写入并恢复的旧值都由输入后端回报给服务端，监听会静默采纳而不回推。
  否则每 1.5 秒的轮询会把手机自己刚发的文字再推回去，覆盖手机上正在编辑或
  正在用输入法组合的文本框。没有在线且具备 `clipboard_read` 的设备时，监听
  根本不会读取剪贴板。手机端在剪贴板框聚焦、有未写入的修改或输入法组合期间
  也会暂缓应用推送，改为显示「载入更新」按钮。

如果仍然出现输入法异常，请记录当时是否刚用过手机的「遥控/屏幕键盘」，以及
`/proc/bus/input/devices` 里是否还有 `PalmPad virtual input`。

## 已知现象

- **手机显示“已上屏”，但前台 Wayland 应用没有文字**：当前是 `linux-x11`，
  目标窗口是原生 Wayland。按上面的步骤启用 uinput。
- **粘贴卡住/一直不返回**：旧版 `wl-copy` 写剪贴板时会等它 fork 出的选择
  持有进程退出；已修复（写路径不再捕获它的 stdout/stderr，并在 Ctrl+V 前
  等待 80 ms）。
- **窗口预览报 `GetImage BadMatch`**：XWayland 不允许抓根窗口；原生 Wayland
  抓屏需要 portal + PipeWire，尚未实现。预览只在真正的 X11 会话可用。
- **音频报 “audio capture is not configured”**：桌面壳和 CLI 现在默认启用音频；
  仍报错说明进程没有编入 `palmpad-server/audio` 特性。Linux 采集依赖会话里的
  `pw-record`（PipeWire）或 `parec`（PulseAudio），不需要 libasound/libopus
  开发包；Opus 由 `audiopus` 在构建时自带源码编译。

## 修复 uinput 权限

安装 deb 时不需要额外步骤：包内已经带有
`/etc/udev/rules.d/99-palmpad-uinput.rules`，`postinst` 会 reload udev、加载
`uinput`、把当前用户加入 `input` 组，并立即对 `/dev/uinput` 执行
`setfacl -m u:<user>:rw`。只有从源码或 AppImage 运行时，才需要手动执行一次：

```bash
sudo bash scripts/setup-uinput.sh
```

规则设置 `MODE=0660`、`GROUP=input` 和 `uaccess`；`setfacl` 让**当前登录会话
不需要重新登录就能写**。之后：

1. 重启 PalmPad（桌面壳或 `palmpad serve`）。
2. 确认「设置」显示 `输入注入：linux-uinput`。
3. 在一个原生 Wayland 应用（例如 GNOME 文本编辑器）里测试手机端上屏。

脚本最后会用 `sudo -u <user> test -w /dev/uinput` 检查；如果仍然不可写，
退出并重新登录一次（`input` 组需要新会话），或重启后重新运行脚本。

如果 `getfacl /dev/uinput` 里仍然没有 `user:<你的用户名>:rw-`，说明
`uaccess` 没有拿到 seat，脚本里的 `setfacl` 才是当前会话的兜底；把
`getfacl` 和 `loginctl list-sessions` 的输出发出来即可继续排查。

另一种做法是把用户加入 `input` 组：

```bash
sudo usermod -aG input "$USER"
```

这需要重新登录才生效，而且部分发行版默认没有 `input` 组的 udev 规则；
`uaccess` 方式更直接。

## 输入框识别与实时同步（AT-SPI）

手机的“绑定电脑输入框 / 选择输入框”依赖 Linux 的 AT-SPI2 无障碍树。它只能
看到启用了无障碍的应用：

- GTK 3/4 应用（GNOME 文本编辑器、zenity 等）通常直接可用。
- Chromium / Chrome / Electron 默认只暴露窗口框架，不暴露网页内输入框。需要
  显式开启：启动时加 `--force-renderer-accessibility`，或在
  `chrome://accessibility` 打开全局无障碍。开启后网页 `<input>`/`<textarea>`
  才能被识别；未开启时绑定会返回“当前焦点不是可编辑输入框”，发送仍按一次插
  入工作。
- GNOME 会话如果关闭了无障碍总线，先执行（这是**用户显式操作**，PalmPad 不会
  自动修改）：

  ```bash
  gsettings set org.gnome.desktop.interface toolkit-accessibility true
  ```

  旧应用可能还需要 `NO_AT_BRIDGE=0` 重启应用。如果 PalmPad 启动时连接 AT-SPI
  失败，需要重启 PalmPad 才会重新连接无障碍总线。

桌面壳默认编入 `palmpad-input/a11y`；CLI 默认不编入，需要时用
`cargo run -p palmpad-cli --features a11y -- serve`。无桌面环境/无 AT-SPI 时
`field_access()` 返回 `None`，绑定返回 `unsupported`，原有的发送流程不受影响。

只读探针会在真机上打印当前焦点、可编辑节点、值和光标：

```bash
cargo run -p palmpad-input --features a11y --example atspi_probe
```

实时镜像只对“可读 + 无选区 + 光标在末尾 + 非密码框”的字段开放；其余字段
绑定后是“仅发送时插入”。字段识别和读值需要设备拥有 `fields` scope（默认
关闭，桌面壳设备页勾选后下一帧生效）；密码框永不读取或写入。

## 其他功能的前置条件

- **剪贴板读写**：使用 `wl-copy`/`wl-paste`（Wayland）或 `xsel`/`xclip`
  （X11），不需要 uinput。但设备必须有 `clipboard_read`/`clipboard_write`
  scope；桌面壳设备页勾选后立即生效，不需要重新配对。若 `wl-copy` 未安装，
  手机端会收到明确的 clipboard 错误。
- **窗口预览**：当前只实现 X11 抓屏；Wayland 下没有 portal 抓屏实现，手机端
  会收到 `unsupported`。这是已知限制，不是本次输入修复的一部分。
- **PC → 手机音频**：需要运行中的 PipeWire/PulseAudio 和可用的输出设备；
  没有声音服务器时会返回采集错误。
- **手机麦克风 ASR**：当前只有 `echo`/`silent` 引擎，没有真实模型；要真正
  识别需要 sherpa/whisper 模型或云端密钥（见 `docs/m3-status.md`）。
- **文件传输**：只走网络，不依赖输入后端；共享目录默认
  `~/Downloads/PalmPad/share`，可在桌面壳「设置」里看到实际路径。

## 为什么不在应用里自动提权

修改 `/dev/uinput` 权限需要 root。PalmPad 不会在后台调用 `sudo`/`pkexec`，
也不会自行修改系统规则；安装脚本只写一份 udev 规则，由你决定是否执行。
