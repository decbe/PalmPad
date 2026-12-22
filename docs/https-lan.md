# 局域网 HTTPS（本地 CA）与 iPhone 语音输入

iPhone Safari 只在**安全上下文**（HTTPS 或 localhost）里提供
`navigator.mediaDevices`。用 `http://<电脑IP>:12000` 打开 PWA 时，点输入框
麦克风会提示“当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开”；
顶栏的“手机麦克风”开关虽然可见，点击同样会提示需要 HTTPS。
PalmPad 因此在同一个服务里额外监听一个 HTTPS 端口（默认 **12443**），复用
同一套 Axum Router：静态 PWA、`/health`、`/ws/control`、`/ws/media` 和全部
API 在 HTTP 与 HTTPS 上行为一致。原来的 HTTP 12000 继续保留，老配对、Android
壳和扫码都不受影响。

## 启动参数与日志

| 环境变量 | 默认 | 说明 |
|---|---|---|
| `PALMPAD_PORT` | 12000（自动向后找空闲端口） | HTTP 端口，行为不变 |
| `PALMPAD_TLS_PORT` | 12443 | HTTPS 端口；`0` 表示临时端口 |
| `PALMPAD_TLS` | 开启 | 设为 `off` / `0` / `false` 可关闭 HTTPS 监听 |

启动时（桌面壳日志 `<data>/logs/palmpad.log` 和 CLI 输出）会打印：

- `https server listening`，带 HTTPS 地址、CA 状态（`created` / `reused`）、
  叶证书状态（`renewed` / `reused`）、SAN 列表；
- `iPhone CA profile: http://<host>:<port>/palm-pad-ca.mobileconfig`。

TLS 端口绑定失败、证书生成/加载失败只会打印 warn 并继续以 HTTP 运行，不会让
服务崩溃或影响 12000 端口。

## 本地 CA 与服务器证书

首次启用时在数据目录的 `tls/` 下生成并持久化（Linux 为
`~/.local/share/palmpad/tls/`；可用 `PALMPAD_DATA_DIR` 覆盖数据目录）：

| 文件 | 内容 | 权限 |
|---|---|---|
| `ca.crt` | 本地根 CA「PalmPad Local CA」，有效期约 10 年 | 0644 |
| `ca.key` | CA 私钥（ECDSA P-256） | **0600**，绝不通过 HTTP/HTTPS 提供 |
| `server.crt` | 服务器叶证书，有效期 364 天（满足 Apple ≤398 天限制） | 0644 |
| `server.key` | 叶证书私钥 | **0600** |

叶证书 SAN 覆盖当前本机的所有非回环 IPv4/IPv6 地址、`localhost`、
`127.0.0.1`、`::1`、主机名以及 `<主机名>.local`；EKU 为 `serverAuth`。
启动时如果叶证书缺失、30 天内到期、当前 IP 不在 SAN 中，或与当前 CA/私钥
不匹配，会用**同一个 CA** 自动重签叶证书；手机不需要重装 CA。只有
`ca.crt`/`ca.key` 缺失时才会新建 CA（此时需要重新安装描述文件并开启信任）。

手机可下载的公开材料（HTTP 与 HTTPS 都提供，无需登录）：

- `GET /palm-pad-ca.mobileconfig` — iOS 描述文件（`application/x-apple-aspen-config`），内含 CA DER（base64）、
  `PayloadType = com.apple.security.root`、友好名称 `PalmPad Local CA`；
- `GET /palm-pad-ca.crt` — CA 证书 DER（`application/x-x509-ca-cert`），Safari 也可直接下载；
- `GET /palm-pad-ca.pem` — CA 证书 PEM（`application/x-pem-file`），给
  `curl --cacert` / `openssl` 等工具用。

## iPhone 安装与信任步骤（必须按顺序）

1. 手机与电脑连接同一个局域网，确认电脑端 PalmPad 已启动且桌面概览页显示
   `HTTPS 已启用`。
2. 用 **Safari** 打开电脑概览页给出的 CA 地址（例如
   `http://192.168.110.25:12000/palm-pad-ca.mobileconfig`；也可打开
   `http://192.168.110.25:12000/palm-pad-ca.crt`）。
   - 弹窗询问是否允许下载描述文件时点 **允许**。
   - 打开 **设置 → 已下载描述文件 → PalmPad Local CA → 安装 → 安装**。
3. **必须手动开启完全信任**（iOS 不会自动信任用户安装的根证书）：
   **设置 → 通用 → 关于本机 → 证书信任设置 → 打开「PalmPad Local CA」的
   完全信任开关**。
4. 用 Safari 打开桌面概览页的 HTTPS 配对地址/二维码，例如
   `https://192.168.110.25:12443/#token=<一次性令牌>`（令牌 120 秒内有效；
   也可以在 PWA 手动输入框粘贴 `palmpad://pair` 配对链接（带 `tls=1`）或
   `https://...` 地址）。首次连接需要在电脑上确认 6 位配对码。
5. 配对完成后即可在输入框点麦克风使用本地语音识别；第一次会弹出系统麦克风
   权限，点 **允许**。可以把页面「添加到主屏幕」当作 PWA 使用。
6. 如果还想把手机当作电脑麦克风（反向 WebRTC，电脑端需为 Linux + PipeWire，
   并运行带 `audio` feature 的 PalmPad）：
   - 在电脑端「设备」页为这台手机勾选「麦克风」（`mic` scope，默认不勾选）；
   - 电脑端需有 `pw-loopback`/`pw-cat`（`PALMPAD_MIC=off` 可关闭虚拟源）；
     CLI 启动输出会显示 `mic: pipewire (pw-loopback)` 或不可用原因（桌面端
     概览页目前不单独显示这一行，日志里会记录 `virtual microphone` 状态）；
   - 在 HTTPS 页面顶栏点手机麦克风按钮，浏览器弹出麦克风权限时点 **允许**；
     再次点击关闭会立即停止手机采集；
   - 电脑应用里会出现输入设备 `PalmPad 手机麦克风`（PipeWire 节点
     `palmpad_mic`）；默认输入设备不会被切换。手机麦克风默认关闭，刷新、
     重连后不会自动重开；电脑端取消「麦克风」权限会立即停止虚拟麦。

> **HTTPS 页面需要重新配对一次。** 浏览器按 origin 隔离存储：`http://ip:12000`
> 和 `https://ip:12443` 的 localStorage 不共享，已保存的配对只属于原来那个
> origin。在 HTTPS 页面重新扫码配对即可，电脑端不需要重新安装任何东西。

## 手动验证

```bash
# 启动一个测试实例（不要占用正在运行的 12000）
PALMPAD_PORT=12087 PALMPAD_TLS_PORT=12447 \
  PALMPAD_DATA_DIR=/tmp/palmpad-test-ws \
  PALMPAD_AUTO_APPROVE=1 PALMPAD_ASR=off PALMPAD_VIDEO=off PALMPAD_AUDIO=off \
  PALMPAD_MIC=off PALMPAD_TEXT_SINK=log PALMPAD_WEB_DIR=web/dist \
  cargo run -p palmpad-cli -- 0.0.0.0:12087

# CA（DER 用 openssl 转成 PEM，或直接取 <data>/tls/ca.crt）
curl --cacert /tmp/palmpad-test-ws/tls/ca.crt https://127.0.0.1:12447/health

# 校验证书链、IP SAN 与 ServerAuth
openssl s_client -connect 127.0.0.1:12447 -CAfile /tmp/palmpad-test-ws/tls/ca.crt \
  -verify_return_error -verify_ip 127.0.0.1 </dev/null
```

`wss://…/ws/control` 与明文路由使用同一个处理函数，`cargo test -p
palmpad-server --test m7_https` 会用 rustls 客户端校验证书链与 IP SAN，完成
`/health`、CA 下载和 WebSocket 升级（Hello 往返）。手机麦克风的服务端接收、
解码与虚拟麦路径由 `cargo test -p palmpad-server --features audio --test
m8_mic` 覆盖；真实 PipeWire 虚拟源可用 `cargo test -p palmpad-media --lib --
--ignored live_virtual_mic` 验证（使用临时节点名并清理）。

## 已知限制

- 只提供局域网自签 CA，不接入公网 ACME/Let's Encrypt；手机或其他设备需要
  一次性安装并信任该 CA。任何信任了该 CA 的设备都依赖 `tls/ca.key` 的保密性，
  请保持数据目录与私钥文件（0600）不被其他用户读取。
- CA/叶证书在**启动时**检查与续签；设备运行中 IP 变化或叶证书到期前，重启
  PalmPad 即可自动重签。
- PC 自己的浏览器默认不信任这个 CA；在 PC 上打开 HTTPS 地址会看到证书警告，
  可在 PC 上导入 `ca.crt` 或继续使用 HTTP 地址。
- HTTP origin 与 HTTPS origin 的配对/偏好各存一份；HTTPS 页面不能发起
  `ws://`（浏览器会拦截混合内容），因此 HTTPS 页面只连 `wss://`。Android
  原生壳仍使用默认 HTTP 12000。
- 电脑端 `PALMPAD_TLS=off` 时 CA 下载端点返回 404，配对链接只包含 HTTP。
- 手机麦克风（虚拟麦克风）需要 HTTPS 安全上下文、`mic` scope，以及 Linux +
  PipeWire 的虚拟麦后端（`pw-loopback`/`pw-cat` + `audio` feature）；其他平台
  或关闭该后端时按钮会给出不可用提示，不影响语音识别和电脑声音。详见
  `docs/protocol.md` 的 WebRTC 章节和 `docs/mic-spike.md`。
- 同一个虚拟源 `palmpad_mic` 同时只建议供一个 PC 进程使用：多个手机 mic
  会话会混音到同一节点，桌面端与带 `--features audio` 的 CLI 同时运行会创建
  同名 PipeWire 节点。启动探针只检查 helper 150 ms 内未退出；后续异常会通过
  `available()` 或写入失败（`mic_failed`）反馈。
- 在视频/电脑声音 RTC 会话进行中开启手机麦克风时，新会话会先完成麦克风采集
  和主机协商再切换；权限拒绝、无设备或主机 `mic_unavailable` 等失败不会拆掉
  原有视频/电脑声音会话。已建立的共享会话若之后发生 `mic_failed`/ICE 失败，
  则整个共享会话结束，界面显示相应错误。
