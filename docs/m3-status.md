# M3 status — PC audio (local ASR restored additively on v6)

> **Update 2026-12-18.** Local speech recognition is back on the control lane
> (`asr_start`/`asr_chunk`/`asr_stop`/`asr_cancel` → `asr_result`/`asr_error`,
> `asr` scope) using this PC's transcribe-cpp + SenseVoice engine through
> `scripts/asr-helper.mjs`; no cloud service or API key. The phone's mic
> button streams 16 kHz mono s16le PCM and appends the text to the draft. See
> `docs/protocol.md` §4 Voice input. The old "ASR uplink: no real engine yet"
> section below is historical.

> **Update 2026-12-10 (protocol v2).** Window preview and the ASR/PCM uplink
> were removed with the phone's preview and recognition tabs. What remains from
> this milestone is the PC → phone Opus audio lane, now played with a 3-frame
> prebuffer, fade-in after underruns and counters shown in the HUD. Audio pacing
> is deadline-based (a per-frame `sleep` after the work made the lane ~9% slow),
> accepted sockets set `TCP_NODELAY`, the capture queue is capped at 250 ms and
> the phone adds an adaptive 20–120 ms playout cushion. The preview and ASR
> sections below are historical.

M3 turned the phone into a remote screen for the current PC window and added
speech. Three of the four M3 pieces are implemented: **preview end to end**,
the **PC → phone Opus audio lane** (behind the `audio` cargo feature), and the
**phone → PC ASR uplink** with VAD/endpointing and partial/final text. What is
still missing is a real speech engine: no sherpa/whisper model or cloud key
exists on this host, so the pipeline runs with the model-free `echo` engine.

## Preview: implemented

```
phone                                   PC
  │ preview_start {fps,max_width,quality} → │   (control lane, authenticated)
  │ ← preview_ticket {ticket,fps,expires_ms}│   one-time, 60 s, bound to the session
  │ ws://host/ws/media?ticket=…            │   single use, no secret in a URL
  │ ← MediaFrame(kind 0x20) seq/pts/jpeg   │   1–5 fps, media-lane AEAD
```

| Piece | Where |
|---|---|
| One-time ticket minted on the control lane | `state::issue_media_ticket` / `redeem_media_ticket`, `MEDIA_TICKET_TTL = 60 s` |
| Ticket bound to the Noise transcript of the live session | `register_session(device, handshake_hash)` stores it; the media lane re-derives keys from the same hash |
| `preview_start` handling + `preview` scope check | `ws.rs` → `ControlMessage::PreviewTicket` |
| `/ws/media` upgrade, frame loop, skip-unchanged | `crates/palmpad-server/src/media.rs` |
| Frame format | `palmpad_protocol::MediaFrame::preview` (kind `0x20`, 15-byte header) |
| Capture | `palmpad-media`: X11 `_NET_ACTIVE_WINDOW` + root-region `GetImage` → scale → JPEG 30–95 |
| Synthetic source for hosts without a capturable display | `palmpad-media::SyntheticPreview` |
| PWA playback | `web/src/lib/preview.ts` (`PreviewStream`) + the `预览` tab: start/pause/resume/stop, frame counter, frame size, fps picker |
| CLI switch | `PALMPAD_PREVIEW=x11` (real capture) or `synthetic` |
| Desktop shell switch | same `PALMPAD_PREVIEW` variable |

Behaviour:

- Ticket is single-use: replaying the URL is refused with a text frame.
- Missing/expired ticket, a revoked device, or a device without the `preview`
  scope is refused before any frame is produced.
- Capture runs on a blocking worker; identical consecutive frames are skipped so
  a still window costs nothing.
- Frames stop when the phone closes the socket, the device is revoked, or capture
  fails (the error is sent as a text frame first).
- Pause is client-side: the socket stays open but frames are dropped; resume
  shows the newest frame immediately.

## Verified

- `cargo test -p palmpad-server --test m3_media` (3 tests): encrypted JPEG
  stream (two changing frames, SOI/EOI, increasing seq), single-use replay
  rejection, missing ticket, permission error without the scope, `unsupported`
  when no capture source is configured.
- `web/tests/cross-language.test.ts` against the real CLI with
  `PALMPAD_PREVIEW=synthetic`: requests a ticket, starts `PreviewStream`,
  receives ≥2 frames as `blob:` URLs, then pauses and asserts the frame counter
  stops moving.
- In the in-app browser: the `预览` tab streamed 960×540 synthetic frames at
  2 fps (≈22 KB/frame), pause froze the counter at 28 for 1.2 s, resume
  continued, stop returned to the start screen. `audit.jsonl` recorded
  `preview_start`, `preview_stream`, `preview_stop {frames: 50}`.

## Audio: implemented (feature-gated)

```
phone                                    PC
  │ audio_start {sample_rate,…}          → │   control lane, needs the `audio` scope
  │ ← audio_ticket {ticket,48k,1,20,bitrate,expires_ms}
  │ ws://host/ws/media?ticket=…           │   one use, media-lane AEAD
  │ ← MediaFrame(kind 0x10) seq/pts/opus  │   20 ms Opus frames
```

| Piece | Where |
|---|---|
| Opus encode/decode | `crates/palmpad-media/src/opus.rs` (`audiopus`, 48 kHz mono, 32–96 kbps) |
| Capture | `palmpad-media/src/linux/audio.rs`: `pw-record` (PipeWire) or `parec` (PulseAudio) on a reader thread, raw `s16le` 48 kHz mono → bounded queue |
| Source selection | System audio only: `pw-record` gets `stream.capture.sink=true` (sink monitor) and `parec` uses `@DEFAULT_MONITOR@`; the microphone is never captured. `PALMPAD_AUDIO_DEVICE` overrides `--target`/`--device` |
| Synthetic source for CI | `SyntheticAudio` (440 Hz), selected by `PALMPAD_AUDIO=synthetic` |
| Ticket + lane | `state::issue_audio_ticket` / `redeem_media_ticket`, `media::stream_audio` |
| Frame format | `MediaFrame::audio` (kind `0x10`) |
| PWA playback | `web/src/lib/audio.ts`: WebCodecs `AudioDecoder` → `AudioBufferSourceNode` scheduling with a 12-frame queue cap; where `AudioDecoder` is missing (iOS Safari) it lazy-loads `opus-decoder` (libopus WASM) and feeds the same scheduler; `音频` tab with level meter, pause (gain 0) and stop |
| Build switch | `--features palmpad-server/audio` (enables `palmpad-media/audio`; `audiopus` vendors the Opus sources) |

Behaviour:

- Without the feature the ticket is still issued, but the lane answers with a
  text frame: `this build has no Opus encoder (rebuild with --features audio)`.
  The PWA shows that message instead of hanging.
- Capture runs on a blocking worker behind a `Mutex`; the stream loop
  `select!`s between the pacing timer and socket input, so a stop or a closed
  socket ends capture promptly.
- A revoked device or a device without the `audio` scope is refused before the
  lane opens; audit records `audio_start` / `audio_stream` / `audio_stop`.
- Pause is client-side (gain 0); frames keep arriving so resume is instant.
- The phone remembers the on/off choice per PC and restores it after a control
  reconnect, page reload, or screen lock. The media stream is a lease on the
  current control session: a newer session/ticket retires the old stream, and
  a replaced tab receives `error {code:"superseded"}` instead of auto-
  reconnecting. If a browser refuses to resume without a gesture, the phone
  waits silently and resumes on the next touch/key press (no prompt or
  dedicated restore button).

### Building it without system development packages

`audiopus` vendors the Opus sources and builds them in `OUT_DIR`, and Linux
capture shells out to `pw-record` (PipeWire) or `parec` (PulseAudio), so
`libasound2-dev`/`libopus-dev` are not needed:

```bash
cargo test --workspace --features palmpad-server/audio
```

`pipewire-bin` (or `pulseaudio-utils`) only has to be present at runtime. The
synthetic source still covers headless CI; the ignored `live_*` tests exercise
the real sink monitor when audio is playing.

## Verified

- `cargo test -p palmpad-server --test m3_media` (3 tests): encrypted JPEG
  stream (two changing frames, SOI/EOI, increasing seq), single-use replay
  rejection, missing ticket, permission error without the scope, `unsupported`
  when no capture source is configured.
- `cargo test -p palmpad-server --test m3_audio` (3 tests, feature-aware):
  ticket issuance + scope check, Opus round trip through the lane, and the
  "no encoder" refusal when built without the feature.
- `palmpad-media` unit tests: Opus round trip of a tone, unsupported sample
  rate, resampler lengths, synthetic audio pacing.
- `web/tests/cross-language.test.ts` against the real CLI with
  `PALMPAD_PREVIEW=synthetic`: requests a ticket, starts `PreviewStream`,
  receives ≥2 frames as `blob:` URLs, then pauses and asserts the frame counter
  stops moving. The same test opens the audio lane and accepts either Opus
  frames or the "Opus encoder" refusal, depending on the build.
- In the in-app browser: the `预览` tab streamed 960×540 synthetic frames at
  2 fps (≈22 KB/frame), pause froze the counter at 28 for 1.2 s, resume
  continued, stop returned to the start screen. `audit.jsonl` recorded
  `preview_start`, `preview_stream`, `preview_stop {frames: 50}`.
- In the in-app browser: the `音频` tab with `PALMPAD_AUDIO=synthetic` showed
  `播放中 · 已接收 96 帧`; pause held the counter at 316, resume continued to 379;
  audit recorded `audio_start` / `audio_stream`.
- On the Android emulator (native shell, `apps/mobile`): the rebuilt APK paired
  over `10.0.2.2`, the `预览` tab streamed 960×540 frames at 2 fps (`帧 19 ·
  21,889 B`), and the `音频` tab showed the "no Opus encoder" message for the
  default build. Audit lines carry `device_name: "PalmPad · Android"`.

## ASR uplink: implemented (no real engine yet)

```
phone                                          PC
  │ asr_start {engine,language,hotwords,source} → │  control lane, needs the `asr` scope
  │ ← asr_ticket {ticket,engine,48k,1,20,…}       │  one-time, 60 s, session-bound
  │ ws://host/ws/media?ticket=…  →                │  phone sends Opus, nothing returns here
  │ ← asr_partial {text,stable} / asr_final {text}│  pushed on the control lane
```

| Piece | Where |
|---|---|
| Energy VAD + endpointing | `palmpad-asr/src/vad.rs` (adaptive floor, warm-up, hangover, 15 s cap) |
| Pipeline with pre-roll and post-processor | `palmpad-asr/src/pipeline.rs` |
| Development engines | `palmpad-asr/src/echo.rs` (`echo`), `pipeline::SilentFactory` (`silent`) |
| Ticket issuance + scope check | `state::issue_asr_ticket`, `ws.rs` → `ControlMessage::AsrTicket` |
| Opus receive, resample, run pipeline | `palmpad-server/src/media.rs::stream_asr` |
| Text back to the phone | `publish_asr` → `push_to_device` (`asr_partial`/`asr_final`/`asr_error`) |
| Phone capture + encode | `web/src/lib/uplink.ts` (`AsrUplink`: AudioWorklet → WebCodecs Opus) |
| PWA tab | `识别` tab: engine picker, level meter, live partial, 上屏 / 暂停 / 停止 |
| CLI switch | `PALMPAD_ASR=echo\|silent\|on` |
| Android permission | `RECORD_AUDIO` + `MODIFY_AUDIO_SETTINGS` in the manifest; the generated Tauri `RustWebChromeClient` maps the WebView request to them |

Behaviour:

- Without `--features audio` there is no Opus decoder, so the lane refuses with
  a text frame (`this build has no Opus decoder …`) and the PWA shows it.
- Audio is decoded to 48 kHz mono, resampled to 16 kHz, and fed to the pipeline;
  `asr_final` leaves on the control lane because that is where the phone renders
  text and where `text_commit` already lives.
- A revoked device stops the lane on its next frame; closing the socket flushes
  the open utterance so the tail is not lost.
- `上屏` reuses `text_commit`, so dictionary/commands apply to ASR text too.
- The PWA needs a secure context for `AudioEncoder`; over plain HTTP it reports
  a clear error instead of a silent microphone. Inside the native shell the page
  is served from `tauri.localhost`, which is secure.

### Verified

- `cargo test -p palmpad-asr` (20 tests): VAD warm-up/short-blip/endpoint/
  max-length/noise-floor, pipeline pre-roll replay, partial→final ordering,
  post-processor application, missing-engine refusal, echo-engine counter.
- `cargo test -p palmpad-server --test m3_asr` (2 tests without `audio`, 3 with):
  ticket issuance bound to the session, `permission` without the `asr` scope,
  and — with the feature — 110 Opus frames (1.2 s tone + 1 s silence) producing
  an `asr_final` on the control lane.
- `web/tests/cross-language.test.ts`: requests the ASR ticket, opens the lane,
  and accepts either the refusal text or a streamed lane.
- In the in-app browser: the `识别` tab renders, `开始识别` surfaces
  `找不到麦克风：请连接麦克风，或改用手机上的原生壳` (the browser has no mic), and
  `audit.jsonl` records `asr_start` then `asr_denied`.
- On the Android emulator: `开始识别` triggered the OS microphone prompt, and
  after granting it the phone streamed **812 real microphone frames**
  (`识别中 · 已上传 440 帧` on screen); audit recorded
  `asr_stream` then `asr_stop {frames: 812, utterances: 0}` — no utterance
  because the emulator's virtual microphone is silent.

## Blocked on this host

- **Real window capture**: this session is Wayland. `GetImage` on the Xwayland
  root returns `BadMatch`, and native Wayland windows are invisible to X11.
  Native Wayland capture needs `xdg-desktop-portal` + PipeWire, whose dev
  libraries are not installed. The X11 path itself is covered by an `#[ignore]`d
  test that runs on a real X11 session.
- **Real audio capture**: verified on this PipeWire host. `pw-record` with
  `stream.capture.sink=true` connects to the default sink's monitor ports; the
  ignored tests `live_system_capture_returns_audible_samples` and
  `live_system_audio_reaches_the_media_lane` play a tone on the sink and assert
  non-silent PCM/Opus frames. The packaged desktop shell builds with
  `palmpad-server/audio`; no libasound/libopus development packages are needed
  because `audiopus` vendors Opus and capture shells out to
  `pw-record`/`parec`.
- **ASR engines**: no sherpa-onnx/whisper models and no cloud keys on this
  host. The pipeline, VAD and uplink are exercised with the `echo` engine, which
  proves ordering and endpointing but transcribes nothing.
- **A real microphone**: the emulator's virtual microphone is silent, so the
  Android run streamed 812 frames but produced no utterance. Endpointing with
  real speech is covered by the Rust integration test's synthetic tone.

## Next

1. Wayland capture through the portal (or verify on an X11 desktop with
   `PALMPAD_PREVIEW=x11`).
2. Real capture check on a desktop with PulseAudio/PipeWire, then a jitter
   buffer with latency readout.
3. sherpa-onnx behind `EngineFactory`, then a model manager (download, SHA-256,
   CPU/GPU choice) and hotword injection.
4. Cloud engine with per-device consent, usage display and no audio retention.
