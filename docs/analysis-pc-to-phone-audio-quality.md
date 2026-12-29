# PC → 手机 音频链路音质分析报告

日期：2026-12-30 · 分析对象：develop @ 956ee5b · 现象：电脑输出声音到手机音质差且不稳定，「比一开始还差劲」

---

## 一、链路结构

PC 声音到手机有两条互斥路径（手机端 `audioSession.begin()` 先试 RTC，失败换 WS）：

| | RTC 路径（首选） | WS 路径（兜底） |
|---|---|---|
| 传输 | UDP (str0m, ICE-lite, SRTP) | TCP WebSocket `/ws/media?ticket=` |
| 编码 | libopus（audiopus，服务端 `OpusEncoder`） | 同左 |
| 采样 | 48 kHz **单声道** 20 ms 帧（`AudioFormat::VOICE`） | 同左 |
| 码率 | **硬编码 48 000 bps**（`rtc.rs:235`） | 手机请求 48 000，服务端 clamp [16k, 128k]（`state.rs:1330`） |
| 丢包容错 | **RED 未启用**（`enable_opus(true, false)`，palmpad-webrtc/src/lib.rs:154）；音频码率不参与 BWE（BWE 只调视频 `backend.set_bitrate`） | TCP 重传（有队头阻塞） |
| 采集 | `pw-record --rate 48000 --channels 1 --format s16 --latency 20ms`（sink monitor） | 同左 |
| 采集缓冲 | 250 ms 环形队列，满时**丢最旧**（`MAX_QUEUE=12000`） | 同左 |
| 手机播放 | `createMediaStreamSource` → 输出（浏览器抖动缓冲） | `AudioDecoder`(WebCodecs)/WASM 解码 → 12 帧(240 ms)队列，underrun 淡入，`lead` 20–120 ms 自适应 |
| DSP | `audio_engine`（降噪/滤镜链）**只作用于手机麦→PC 方向**，不在本链路 | 同左 |

## 二、实测证据

1. **实际送达码率 ≈ 48.3 kbps**（日志 55 s 会话：2744 包 / 332 KB → 49.8 包/s、121 B/包；节奏 49.8/50 pps 正常）。会话稳定时帧 pacing 本身没有问题。
2. **RTC 会话频繁重建**：日志同分钟内出现 `RTC session started … audio=true` → `session ended reason=closed elapsed_ms=720 audio_packets=32`（720 ms 内 32 包）→ 又一次 started。每次重建都重启 `pw-record` 采集进程并从头开始，听感即「一卡一卡、时好时坏」。
3. **采集端本机实测干净**：`pw-record`（PipeWire 1.4.2，`--raw` 分支正确）连续 4 s 采样：无削波（峰值 78%，0 个 clip）、RMS 25%、无异常直流。**采集不是损失源**。
4. 代码对比初版（d7dfc3c）：播放端调校（`MAX_QUEUED_FRAMES=12`、`PREBUFFER=3`、`lead` 20–120 ms）、采集参数、48 kbps 码率**均未变**；变的是初版**只有 WS/TCP**，后来（8a7f671）接入 RTC/UDP 并成为首选。

## 三、音质损失源（按影响排序）

### 1. 【结构性，一直存在】48 kbps 单声道上限
音乐类内容在 Opus 48 kbps mono 下明显发闷、高频缺失、声场塌成单声道。这是「音质差劲」的底噪，但初版同样如此，**解释不了「比一开始还差」**。

### 2. 【主要退化原因】RTC/UDP 路径无任何丢包容错 — WiFi 丢包直接变成爆音/丢块
- `enable_opus(true, false)`：**RED（Opus 冗余编码）关闭**——每个包丢了就真丢了；
- 音频码率**固定 48 kbps，不受 BWE 保护**：`EgressBitrateEstimate` 只调视频编码器（`rtc.rs:1172 backend.set_bitrate`），网络变差时视频降码率、音频照发 48k，丢包率上升；
- str0m 协商 Opus 时带 `use_inband_fec=true` 应答，但**服务端编码器从未开 FEC**（libopus 需要显式 `set_inband_fec` 且给足码率才生效）。
- 结论：初版走 TCP（慢但稳），现在走 UDP（快但脆）。WiFi 一抖，听感劣化立现——**这就是「比一开始还差劲」**。

### 3. RTC 会话churn → 采集反复重启
每次 RTC 会话结束（视频开关、竞速切换、ICE 抖动、页面隐藏）都会杀掉 `pw-record` 再重启：设备切换爆音 + 启动探针 200 ms + 前几帧突发。日志已见 720 ms 短命会话。手机端 MediaRace 在 RTC/WS 间切换时同样重启整个会话。

### 4. WS 兜底路径：TCP 队头阻塞 + 手机 240 ms 队列丢帧
网络抖动时 TCP 拥塞 → 帧突然后到 → 手机 `pending`/`decoded` 超过 12 帧即 `stop()` 丢最旧（audio.ts flushPending），听感为周期性「吞字」。capture 侧 250 ms 丢旧策略在服务端同样产生突发缺口（RTP 时间戳继续走，手机 PLC 掩盖有限）。

### 5. 次要
- `--latency 20ms` 采集量子偏激进，系统负载高时 PipeWire xrun 概率上升（本机空闲态实测无此问题）；
- 采集为 sink-monitor **单声道**下混（`--channels 1`），立体声音乐先天塌缩；
- RTC 会话里音频与视频同生死：开关视频会拆掉音频会话重建。

## 四、已排除项

- 手机端 DSP（降噪/滤镜）不作用于本链路（`process_phone_mic_i16` 只在手机麦方向调用）；
- 采集内容本身干净（实测无削波、无直流）；
- 播放端参数与初版一致，不是退化来源；
- mono 编码 / SDP 2ch 协商不匹配对 Opus 解码无害；
- `pw-record --raw` 的 PipeWire 1.0/1.4 兼容分支正确（本地 1.4.2 走 `--raw`）。

## 五、实施状态（2026-12-30 已落地）

1. ✅ **编码升级到 MUSIC 档**：`AudioFormat::MUSIC`（48 kHz 立体声，`palmpad-media/src/lib.rs`）。Linux 采集按请求声道传参（`pw-record --channels 2`）；macOS FFI 仍只支持单声道，RTC/WS 路径先试立体声、失败自动回退 mono（`rtc.rs` 的 MUSIC→VOICE 回退；WS 路径按手机请求的 `channels` 协商，ticket 回带实际值）。
2. ✅ **码率提升**：RTC 音频固定 48 kbps → 立体声 96 kbps（mono 回退 64 kbps）；WS 路径手机端 `requestAudio(96_000)`，服务端 clamp [16k, 128k] 不变，ticket 回带实际格式。
3. ✅ **In-band FEC**：`OpusEncoder::new` 在码率 ≥64 kbps 时开启 `set_inband_fec` + `set_packet_loss_perc(10)`。注意：str0m 0.26 的 RED 只是接收侧解包/SDP 协商，**发送侧 RED 载荷需调用方自组**，故本阶段以 in-band FEC + 浏览器 Opus PLC 作为丢包掩蔽，RED 未启用（后续若仍不足可评估自组 RED 载荷）。
4. ⏳ **会话 churn 抑制**（音频与视频解耦、采集进程池化）：未实施，单列后续任务。
5. ✅ **手机解码端按 ticket 协商声道**：`AudioStreamOptions.channels`，WebCodecs `numberOfChannels` 与 WASM 解码器均跟随；`queueSamples` 重构为多平面（planar）入队，立体声原生播放，不再先验 mono。

未改动（确认无需）：`AudioStart`/`AudioTicket` 协议字段已有 `channels`，无 wire 变更，`PROTOCOL_VERSION = 6` 保持。验证：`cargo test --workspace` 41 个测试二进制全过、clippy 0 警告、`web` check+380 测试+build 通过、`pw-record --channels 2` 实测运行正常。

## 六、改进建议（后续可选，按优先级）

1. **抑制会话churn**：音频会话与视频解耦（开关视频不重建音频 feed）；MediaRace 切换不清音频；会话重建时复用采集进程（`CommandSource` 支持跨会话池化）。
2. 采集量子从 20 ms 放宽到 40–60 ms（pacing 已有绝对 deadline 追平逻辑，不影响延迟上限）。
3. 排障辅助：手机 HUD 已有 `audioUnderruns/audioCoverage`（WS 路径）；给 RTC 路径补一个丢包率/码率遥测，现场可直接区分「编码上限」与「传输丢包」两类劣化。
4. 若 FEC 后 WiFi 丢包听感仍差：评估发送侧自组 RFC 2198 RED 载荷（把前一帧作为冗余块拼进当前包，str0m 接收侧已支持解包）。

## 七、快速验证方法

- 开启「详细遥测」HUD，看 `underruns`/`coverage`：coverage 长期 ≈1 而音质差 → 是编码上限问题；coverage <1 或 underruns 持续增长 → 传输丢包/队列丢弃问题。
- 同一场景手动把手机 WiFi 信号衰减对比：RTC 路径劣化陡增即印证 §3.2。
- 电脑端 `pw-record` 直录对照（本报告已做）：排除采集端。
