# PalmPad mDNS 自动发现 / 匹配 / 扫描

## Context

现在手机连接电脑只有两条路：扫电脑上的二维码打开网页（带一次性 token），或手填 `IP:端口`。客户端只记住**最后一个** host，重连最多 5 次（2/4/8/15/15s）后彻底放弃；端口被占时服务端直接启动失败；多网卡/VM 环境下地址还可能选错。仓库里 **没有任何 mDNS/DNS-SD/组播代码**（`docs/platform-matrix.md:30` 的 ✅ 是计划态）。

本次目标是让"已配对手机 → 同一局域网电脑"变成零输入、零点击、IP/端口变化后自动恢复。所谓"100 倍"按可测指标定义，而不是口号：

| 指标 | 现状 | 目标 |
|---|---|---|
| 连接所需点击/输入 | 4–6 次（打开、找 IP、输入、连接） | **0 次**（唯一已配对电脑） |
| 冷启动到已连接 p50 | 20–60s（手填/扫码） | **≤1.5s** |
| 电脑 IP / 端口变化 | 5 次重试后永久失败 | **≤2s 自动恢复** |
| 断线重连窗口 | 约 44s 后停止 | 前台无限重连，10s 上限 + 发现事件立即唤醒 |
| 端口冲突 | 应用无法启动 | 自动选 12000–12099 下一个空闲端口，手机无感 |
| 发现耗时（原生） | n/a | mDNS ≤500ms；UDP 广播 ≤350ms |

## 设计总览

**身份锚点**：服务端 `Identity::short_fingerprint()`（`crates/palmpad-crypto/src/handshake.rs:173`，SHA-256(公钥) 前 8 字节大写 hex）和公钥。mDNS TXT / UDP 广播 / `/health` 里的指纹和公钥**只作提示**，真正的身份由 Noise IK 握手校验；首次配对仍必须走 PC 端 SAS 确认，发现机制绝不自动配对。

**服务端广播**
- mDNS 服务类型 `_palmpad._tcp.local.`，实例名 `PalmPad-<hostname>-<fp6>`，SRV 端口用**实际绑定端口**，`enable_addr_auto()` 通告所有网卡地址。
- TXT（约 120 字节，单包）：`v=1`、`proto=3`、`fp=<16位大写hex>`、`pk=<base64url 43字符>`、`name=<显示名>`、`path=/ws/control`、`pair=1`。
- UDP 广播应答器：固定 UDP 端口 12001（`PALMPAD_DISCOVER_PORT` 可改），收到 `PALMPAD_DISCOVER/1` 后单播回复一行 JSON `{v,service,name,fp,pk,port,protocol}`。**端口无关**，解决 12000 被占后的发现；只回应私有/链路本地源地址，避免成为公网反射器。
- `/health` 增加 `name`、`fp`、`pk` 字段，供深度扫描与探测识别同一台电脑。
- `PALMPAD_MDNS=0` 可整体关闭广播；绑定回环地址时自动不广播并打印原因。

**客户端发现（Android / Tauri 壳）**
- 新增 Tauri 命令 `discovery_start` / `discovery_stop` / `discovery_snapshot` / `discovery_scan(mode, ports)` / `discovery_probe(host, port)`，事件 `palmpad:discovery`。
- mDNS 浏览（`mdns-sd`）+ UDP 广播探测并行；深度扫描（用户点击"深度扫描"才触发）按 `if-addrs` 网段对 12000–12009 + 已保存端口逐个请求 `/health`，识别指纹。
- Android：Manifest 补 `ACCESS_NETWORK_STATE`、`ACCESS_WIFI_STATE`、`CHANGE_WIFI_MULTICAST_STATE`、`ACCESS_LOCAL_NETWORK`；`MainActivity` 在 `onResume/onPause` 持有/释放 `WifiManager.MulticastLock`（否则很多机型收不到组播）。
- PWA 不支持 mDNS：改为"历史地址并行连通性探测 + 无限重连 + QR"，跨源 `/health` 受 CORS 限制时只做连通性提示，最终仍由 IK 校验服务器公钥。

**匹配与排序**（纯函数，易测）
1. `pk` 与本地已配对公钥一致且可达
2. `pk` 一致但暂不可达
3. 未配对但可达且与手机同网段
4. 未配对但可达
5. 未配对不可达
同层按 `lastOk` 降序、RTT 升序；按 `pk` 去重并合并多个地址。

**连接策略**
- 启动时先用历史最后地址立即发起连接，同时后台发现/探测纠错；不等发现完成。
- 恰好一台已配对目标被找到 → 零点击直连（IK）。未配对目标一律需要手动点选并走 SAS；已配对目标握手失败绝不降级到 XX，只提示"服务器身份不匹配"。
- 多台已配对目标 → 列表展示，默认选中最近使用；多台未配对 → 列表 + 配对按钮。
- 地址尝试：同一目标的多个地址顺序尝试，每个 1.5s 预算；地址串优先 IPv4、非 link-local。
- 重连：前台无限次，`min(500ms * 2^n, 10s) + jitter`；`visibilitychange` 可见、发现事件出现匹配指纹时立即重试。
- 给 `PalmpadClient.waitOpen` 加 3s 超时；IK 路径整体 5s 超时；XX 首次配对不设短超时（要等 PC 端确认）。

**多电脑配对**：把 `storage.ts` 的单条 `deviceId/serverPublicKey` 扩展为 `servers: [{pk, fp, name, host, port, deviceId, lastOk}]`，同一客户端身份可分别配对多台电脑；保留旧字段只读迁移，避免升级后丢配对。

## 实施阶段

### 阶段 0：新 crate `crates/palmpad-discovery`
- 加入根 `Cargo.toml` members 和 `workspace.dependencies`：`mdns-sd = { version = "0.22", default-features = false }`、`if-addrs = "0.16"`、`hostname = "0.4"`、`serde_json`、`base64`、`hex`、`thiserror`。
- `src/lib.rs`：`SERVICE_TYPE`、`AdvertConfig`、`BeaconInfo`、`DiscoveredServer`、`KnownServer`、`rank()`、`start_presence()`（mDNS + 广播应答器，返回 RAII 句柄，Drop 时 unregister/shutdown/goodbye）。
- `src/txt.rs`：TXT 构造/解析（未知 key 忽略，缺 fp 拒绝）。
- `src/browse.rs`：包装 `ServiceDaemon::browse` + `ServiceEvent`，把 `ServiceInfo` 的多地址展开为公告项。
- `src/beacon.rs`：广播请求/应答编解码、应答器（私有源校验、限速）、探测器（枚举接口定向广播 + 255.255.255.255）。
- `src/probe.rs`：极简 HTTP/1.1 GET `/health`（connect/read 超时、Content-Length），解析 JSON。
- `src/scan.rs`：网段计算（netmask、>1024 主机降级为本地 /24、跳过自身）+ 线程池并发探测。
- `examples/discover.rs`：`--advertise` 注册假服务，便于本机双进程验证 mDNS/广播。
- 测试：TXT 往返、排序/去重、网段计算、HTTP 解析（本地 TcpListener 假响应）；真实组播测试标 `#[ignore = "requires multicast"]`。

### 阶段 1：服务端
- `crates/palmpad-server/src/net.rs`（新）：`bind_with_fallback(ip, preferred, 12000..=12099)`，显式端口只试一次；全占则 `:0`；返回 `(TcpListener, u16)`。
- `crates/palmpad-server/src/state.rs`：加 `server_name` 字段 + 读写方法（默认 `"PalmPad"`，避免改所有测试构造签名）。
- `crates/palmpad-server/src/lib.rs:308`：`/health` 增加 `name/fp/pk`；补测试断言与 `state.identity` 一致。
- `crates/palmpad-cli/src/main.rs`：先 bind（含回退）再按实际端口构造 `AppState`/配对 URI；启动 `start_presence` 并保持到进程结束；打印 `mdns` 实例名与实际端口；`PALMPAD_MDNS=0` 关闭。
- `apps/desktop/src-tauri/src/lib.rs`：先 bind 再把实际端口传给 `build_state`（修掉 `AppState.port` 用绑定前端口的隐患）；`app.manage(presence)`；新增 `discovery_info` 命令；桌面 UI 显示一行"局域网发现：已广播 / 已关闭"。
- `apps/desktop/src-tauri/Cargo.toml`：加 `palmpad-discovery`。
- 测试：端口回退（先占用随机端口再选下一个）、健康字段。

### 阶段 2：Web 客户端
- `web/package.json`：加 `@tauri-apps/api: ^2`。
- `web/src/lib/servers.ts`（新）：`palmpad.servers.v1` 持久化、旧 `palmpad.host` + `serverPublicKey` 迁移、`shortFingerprint()`（`@noble/hashes` SHA-256，与 Rust 算法一致）、按 pk 去重/上限 20。
- `web/src/lib/discovery.ts`（新）：Tauri 检测 + 动态 import 调用命令/监听事件；`probeKnown()`（PWA 用 `fetch` + AbortController 400ms）；`FoundServer` 合并去重。
- `web/src/lib/connection.ts`（新）：`rankTargets`、`pickAutoTarget`（恰好一台已配对）、`tryAddresses`（顺序地址、每地址 1.5s）、`withTimeout`；全部可注入假 `connectFn` 做单测。
- `web/src/lib/client.ts`：`waitOpen` 3s 超时（`openTimeoutMs`）；`close()` 能中断进行中的连接。
- `web/src/App.svelte`：
  - setup 页改为"正在查找电脑…" + 服务器列表（名称、`ip:port`、指纹、已配对徽标、RTT），手动输入收进 `<details>`；保留 token/QR 流程与 `?host=` 优先级。
  - 启动即用历史地址连接，同时开发现；发现到唯一已配对目标时立即连接；断开后无限重连 + 发现事件唤醒 + 可见时立即重连。
  - "扫描局域网"（广播）与"深度扫描"（/24）按钮仅原生壳显示；无结果时提示 AP 隔离/不同 Wi-Fi。
  - `connectMs` 与发现来源写入 HUD/日志，用于实测。
- 测试：`web/tests/servers.test.ts`、`discovery.test.ts`、`connection.test.ts`（伪造发现源和客户端、fake timers：唯一已配对自动连、未配对不自动连、发现事件唤醒、无限重试）。

### 阶段 3：Android 壳
- `apps/mobile/src-tauri/Cargo.toml`：加 `palmpad-discovery`。
- `src/lib.rs`：注册上述命令 + 后台浏览线程 + 快照/事件节流（150ms）；启动时预热发现，WebView 加载完即可拿到结果。
- `AndroidManifest.xml`：补四个权限；`MainActivity.kt` 前后台持有/释放 MulticastLock。若 API 37 上 `ACCESS_LOCAL_NETWORK` 是运行时权限，补请求逻辑。
- 注意：`gen/android` 是生成目录，`tauri android init` 重跑会覆盖，记录到 README。

### 阶段 4：文档
- `docs/protocol.md`：新增 Discovery 章节（服务类型、TXT 键、广播报文、`/health` 字段、安全边界）。
- `docs/platform-matrix.md`：把 mDNS 行拆成"广播"和"发现"两行，按实际实现更新；补 Android 权限与 PWA 限制。
- `README.md`：自动发现用法、`PALMPAD_MDNS` / `PALMPAD_NAME` / `PALMPAD_DISCOVER_PORT`、端口回退。
- `apps/mobile/README.md`：权限、MulticastLock、真机验证步骤。

## 关键文件

新增：`crates/palmpad-discovery/**`、`crates/palmpad-server/src/net.rs`、`web/src/lib/{servers,discovery,connection}.ts`、`web/tests/{servers,discovery,connection}.test.ts`
修改：根 `Cargo.toml`、`crates/palmpad-server/src/{lib,state}.rs`、`crates/palmpad-cli/src/main.rs`、`apps/desktop/src-tauri/src/lib.rs`、`apps/desktop/ui/main.js`、`apps/mobile/src-tauri/{Cargo.toml,src/lib.rs}`、`apps/mobile/src-tauri/gen/android/app/src/main/{AndroidManifest.xml,java/dev/palmpad/mobile/MainActivity.kt}`、`web/{package.json,src/App.svelte,src/lib/client.ts}`、四份文档

## 安全不变量

1. TXT/广播/`/health` 一律不可信；只用于候选排序，身份由 Noise IK 的服务器静态公钥决定。
2. 已配对目标握手失败只报错，绝不自动降级 XX 或换一台电脑。
3. 首次配对必须 PC 端 SAS 确认（或 QR token）；发现机制不自动批准。
4. 广播内容不含配对 token、不含已配对设备列表；只含公钥和指纹（本就公开）。
5. 广播应答器只回应私有/链路本地源地址并限速；`PALMPAD_MDNS=0` 可完全关闭。
6. 自动连接仅限"恰好一台已配对且身份校验通过"的目标。

## 验证

1. `cargo fmt --all --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`（新增 crate 单测；组播集成测试 `#[ignore]` 避免 CI 抖动）
4. `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml`
5. `cd web && npm run check && npm test && npm run build`
6. 本机端到端：`cargo run -p palmpad-cli -- 0.0.0.0:12000`，另开 `cargo run -p palmpad-discovery --example discover` 确认 mDNS 与广播都能发现，TXT/JSON 与 `/health` 指纹一致。
7. 端口回退：先 `nc -l 12000` 占位，启动桌面/CLI，确认选中 12001 且广播端口正确。
8. Android 真机（模拟器 NAT 下 mDNS/广播不可靠）：已配对冷启动零点击、电脑换 IP、端口冲突、关闭 mDNS 后广播/深度扫描、双电脑列表、错误指纹告警。
9. 记录 HUD `connectMs` 与发现来源，核对上表指标。

## 非目标

- iOS 构建（本机无 Xcode/工程）：只写代码路径与 `NSLocalNetworkUsageDescription` / `NSBonjourServices` 文档；iOS 的原始组播需要 Apple multicast entitlement，后续用平台 NSD。
- 二维码相机扫描（需相机插件/权限，建议下一轮单独做）。
- PWA 的 mDNS（浏览器无 UDP 能力），只保留历史地址 + 连通性 + 无限重连。
- 跨网段/公网发现、云中继。

## 风险与处置

- `mdns-sd` 未在本机 cargo 缓存：阶段 0 先 `cargo fetch` 验证；若仓库不可达，退化为自研最小 mDNS 应答/浏览实现（仅覆盖本方案用到的 A/SRV/TXT/PTR）。
- CI 组播不稳定：网络集成测试 `#[ignore]`，用本机 example 做验收。
- Android 厂商组播过滤：MulticastLock + 权限；仍失败时自动提示改用广播/深度扫描。
- 单机多实例：广播 UDP 端口占用时只记录并继续，mDNS 实例名不同仍可发现。

实施完成后只做收尾与验证说明，不执行任何部署/发布操作。