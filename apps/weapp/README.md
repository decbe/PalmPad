# PalmPad 微信小程序

把手机当作电脑的触控板、键盘、应用启动器和音频端点。原生 WXML/WXSS/JS，
复用 `web/src/lib` 的协议核心（Noise、lane、触控板、指针加速），无需 Taro/uni-app。

- 项目目录：在微信开发者工具中打开本目录（`apps/weapp`）。
- AppID：`wx6d8e33143b3e4b89`（已写入 `project.config.json`）。
- 基础库：建议 3.10.0，最低 2.24.0（BigInt X25519）。
- 语音输入：使用官方“微信同声传译”插件（AppID `wx069ba97219f66d99`）。
  需在 mp.weixin.qq.com 的「设置 → 第三方设置 → 插件管理」先添加；插件在
  开发者工具模拟器中不可用，请用真机预览测试。
- 界面与 PWA 一比一：同一套配色变量、顶栏胶囊、连接/配对页、全屏触控板、
  底部输入卡片、快捷按键、应用面板、发送记录和连接偏好抽屉。
- 弹窗使用微信原生能力：`wx.showActionSheet`（+ 菜单、异常处理）、
  `wx.showModal`（确认）、`wx.showToast`（提示）、`page-container`（偏好抽屉）。
- `miniprogram/lib/palmpad.js` 是生成文件，已提交；改了 `web/src/**` 后重新构建。
- `miniprogram/assets/icons/` 中的品牌图标直接复制自 web/iOS 官方 PNG；
  线性图标沿用 web/iOS 的 Lucide 几何，按 PWA 的明暗/强调色栅格化为 PNG。
- `assets/app-icon.png`（1024×1024）就是 web/iOS 的官方图标，可直接上传到微信
  公众平台的“小程序头像/图标”设置。

## 构建

在仓库根目录：

```bash
cd web
npm ci
npm run build:weapp      # 生成 miniprogram/lib/palmpad.js
npm run check:weapp      # 体积/导出/node 内建依赖检查
npm run build:weapp:icons  # 修改图标时重新生成 PNG
```

`npm test` 也会构建 bundle，并用真实 Rust CLI 跑小程序会话测试。

## 运行服务端

```bash
# Linux / macOS，带音频
cargo run -p palmpad-cli --features audio -- 0.0.0.0:12000

# 或桌面壳（已启用音频，带 QR 和配对确认 UI）
cd apps/desktop && npm run dev
```

防火墙放行 TCP 12000–12099 与 UDP 12001；手机和电脑需在同一网段。

## 开发者工具设置

1. 详情 → 本地设置：勾选“不校验合法域名、web-view（业务域名）、TLS 版本以及 HTTPS 证书”。
2. 开启“ES6 转 ES5”和“增强编译”。
3. 编译后首页会自动 UDP 发现电脑；也可以扫码或手动输入 `IP:端口`。
4. 真机预览前，在 mp.weixin.qq.com 把微信号加入开发者/体验成员。

Win10 虚拟机通过共享文件夹打开本目录即可，不需要在虚拟机里安装 Node/npm。

## 功能

文本（发送模型，支持中文/emoji/剪贴板/历史）、微信同声传译语音输入、
触控板全手势、应用快捷方式、HUD、从微信聊天选文件上传（BLAKE3 校验）、
PC 系统音频（PCM s16le，仅前台，约 150–300ms 延迟）。

小程序不实现实时文本字段绑定（`text_live_v1`）和麦克风音频上传；语音输入
走微信同声传译插件，仅在手机侧转成文字后按普通文本发送。

## 限制

- 后台约 5 秒后 JS 线程挂起，音频和连接会断开；回前台自动重连。
- 不支持 mDNS；用 UDP 广播、二维码、手动地址。iOS 首次连接需允许“本地网络”。
- 访客 Wi-Fi/AP 隔离会阻断局域网连接。
- 未提交审核；发布需企业主体、类目和隐私政策（剪贴板/文件/局域网）。

完整说明、排错和真机清单见 [`docs/weapp.md`](../../docs/weapp.md)。
