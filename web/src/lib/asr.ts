/**
 * Phone-side dictation: capture the microphone, resample to the 16 kHz mono
 * s16le PCM the PC's local engine expects, stream it over the encrypted
 * control lane and append the recognised text to the draft (never auto-send).
 *
 * The transcription itself happens on the PC (`asr_start` / `asr_chunk` /
 * `asr_stop` / `asr_cancel` → `asr_result` / `asr_error`); the phone never
 * talks to a cloud service and needs no API key.
 */

export const ASR_SAMPLE_RATE = 16000;
export const ASR_MAX_SECONDS = 60;
export const ASR_MAX_BYTES = ASR_SAMPLE_RATE * 2 * ASR_MAX_SECONDS;

export type DictationState = "idle" | "starting" | "recording" | "transcribing";

export interface AsrResult {
  id: string;
  text: string;
  language?: string | null;
}

/** Minimal control-lane surface, so tests can fake the host. */
export interface AsrClientLike {
  asrStart(id: string): void;
  asrChunk(id: string, data: Uint8Array): void;
  asrStop(id: string): Promise<AsrResult>;
  asrCancel(id: string): void;
}

export interface AsrHostStatus {
  available: boolean;
  detail: string | null;
}

export function sanitizeAsrStatus(value: unknown): AsrHostStatus | null {
  if (!value || typeof value !== "object") return null;
  const record = value as Record<string, unknown>;
  if (typeof record.available !== "boolean") return null;
  return {
    available: record.available,
    detail: typeof record.detail === "string" && record.detail ? record.detail : null,
  };
}

/**
 * Streaming linear resampler from the device sample rate to 16 kHz. Fractional
 * position and the last input sample carry across `push` calls so block
 * boundaries do not click.
 */
export class Pcm16Resampler {
  private readonly ratio: number;
  private carry = new Float32Array(0);
  private position = 0;

  constructor(
    private readonly inputRate: number,
    private readonly outputRate = ASR_SAMPLE_RATE,
  ) {
    if (!(inputRate > 0) || !(outputRate > 0)) {
      throw new Error("invalid sample rate");
    }
    this.ratio = inputRate / outputRate;
  }

  push(samples: Float32Array): Int16Array {
    if (samples.length === 0) return new Int16Array(0);
    const combined = new Float32Array(this.carry.length + samples.length);
    combined.set(this.carry, 0);
    combined.set(samples, this.carry.length);
    const output: number[] = [];
    let position = this.position;
    while (position + 1 < combined.length) {
      const index = Math.floor(position);
      const fraction = position - index;
      const value =
        combined[index] * (1 - fraction) + combined[index + 1] * fraction;
      const clamped = Math.max(-1, Math.min(1, value));
      output.push(Math.round(clamped < 0 ? clamped * 32768 : clamped * 32767));
      position += this.ratio;
    }
    const keepFrom = Math.floor(position);
    this.carry = combined.slice(keepFrom);
    this.position = position - keepFrom;
    return Int16Array.from(output);
  }
}

/** Little-endian s16le bytes for MessagePack `bin`. */
export function pcm16ToBytes(samples: Int16Array): Uint8Array {
  const bytes = new Uint8Array(samples.length * 2);
  const view = new DataView(bytes.buffer);
  for (let index = 0; index < samples.length; index += 1) {
    view.setInt16(index * 2, samples[index], true);
  }
  return bytes;
}

export type MicErrorCode = "unsupported" | "permission" | "no_device" | "busy" | "unknown";

export class MicError extends Error {
  constructor(
    readonly code: MicErrorCode,
    message: string,
  ) {
    super(message);
    this.name = "MicError";
  }
}

export function describeMicError(error: unknown): string {
  if (error instanceof MicError) return error.message;
  const name = (error as { name?: unknown } | null)?.name;
  switch (name) {
    case "NotAllowedError":
    case "PermissionDeniedError":
    case "SecurityError":
      return "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风";
    case "NotFoundError":
    case "DevicesNotFoundError":
      return "没有找到麦克风，请确认手机已连接麦克风";
    case "NotReadableError":
    case "TrackStartError":
      return "麦克风被其他应用占用，请关闭后重试";
    case "OverconstrainedError":
      return "麦克风不支持当前录音参数，请换一个输入设备";
    default:
      break;
  }
  const detail = error instanceof Error ? error.message : String(error ?? "");
  return detail ? `无法开始录音：${detail}` : "无法开始录音";
}

export interface MediaTrackLike {
  stop(): void;
}

export interface MediaStreamLike {
  getTracks(): MediaTrackLike[];
}

export interface MediaDevicesLike {
  getUserMedia(constraints: MediaStreamConstraints): Promise<MediaStreamLike>;
}

export interface AudioNodeLike {
  connect(destination: AudioNodeLike): void;
  disconnect(): void;
}

export interface ScriptProcessorLike extends AudioNodeLike {
  onaudioprocess:
    | ((event: {
        inputBuffer: {
          numberOfChannels: number;
          length: number;
          getChannelData(channel: number): Float32Array;
        };
      }) => void)
    | null;
}

export interface SourceNodeLike extends AudioNodeLike {}

export interface AudioContextLike {
  readonly sampleRate: number;
  readonly state?: string;
  readonly destination: AudioNodeLike;
  createMediaStreamSource(stream: MediaStreamLike): SourceNodeLike;
  createScriptProcessor?(
    bufferSize: number,
    inputChannels: number,
    outputChannels: number,
  ): ScriptProcessorLike;
  createGain?(): { gain: { value: number } } & AudioNodeLike;
  resume?(): Promise<void>;
  close?(): Promise<void>;
}

export interface MicRecorderOptions {
  mediaDevices?: MediaDevicesLike;
  createContext?: () => AudioContextLike;
  isSecureContext?: () => boolean;
}

export interface RecorderLike {
  start(onPcm: (pcm: Uint8Array) => void): Promise<void>;
  stop(): Promise<void>;
}

/**
 * Microphone capture through getUserMedia + ScriptProcessorNode (widely
 * supported by Chromium WebView and iOS Safari without a separate worklet
 * module file), resampled to 16 kHz mono s16le in JS.
 */
export class MicRecorder implements RecorderLike {
  private stream: MediaStreamLike | null = null;
  private context: AudioContextLike | null = null;
  private source: SourceNodeLike | null = null;
  private processor: ScriptProcessorLike | null = null;
  private sink: AudioNodeLike | null = null;
  private active = false;

  constructor(private readonly options: MicRecorderOptions = {}) {}

  private resolveDevices(): MediaDevicesLike | undefined {
    if (this.options.mediaDevices) return this.options.mediaDevices;
    if (typeof navigator === "undefined") return undefined;
    return (navigator as unknown as { mediaDevices?: MediaDevicesLike }).mediaDevices;
  }

  private resolveSecure(): boolean {
    if (this.options.isSecureContext) return this.options.isSecureContext();
    if (typeof window === "undefined") return true;
    return window.isSecureContext !== false;
  }

  async start(onPcm: (pcm: Uint8Array) => void): Promise<void> {
    const devices = this.resolveDevices();
    if (!devices || typeof devices.getUserMedia !== "function") {
      throw new MicError(
        "unsupported",
        this.resolveSecure()
          ? "当前浏览器不支持麦克风录音"
          : "当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开",
      );
    }
    let stream: MediaStreamLike;
    try {
      stream = await devices.getUserMedia({
        audio: {
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
    } catch (cause) {
      const name = (cause as { name?: unknown } | null)?.name;
      if (
        name === "NotAllowedError" ||
        name === "PermissionDeniedError" ||
        name === "SecurityError"
      ) {
        throw new MicError(
          "permission",
          "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风",
        );
      }
      if (name === "NotFoundError" || name === "DevicesNotFoundError") {
        throw new MicError("no_device", "没有找到麦克风，请确认手机已连接麦克风");
      }
      if (name === "NotReadableError" || name === "TrackStartError") {
        throw new MicError("busy", "麦克风被其他应用占用，请关闭后重试");
      }
      throw cause;
    }

    const stopTracks = () => {
      for (const track of stream.getTracks()) {
        try {
          track.stop();
        } catch {
          // Already stopped.
        }
      }
    };

    let context: AudioContextLike;
    try {
      const create =
        this.options.createContext ??
        (() =>
          new AudioContext({ latencyHint: "interactive" }) as unknown as AudioContextLike);
      context = create();
    } catch (cause) {
      stopTracks();
      const detail = cause instanceof Error ? cause.message : String(cause);
      throw new MicError("unknown", `无法初始化音频采集：${detail}`);
    }

    try {
      if (context.state === "suspended" && context.resume) {
        await context.resume().catch(() => undefined);
      }
      const source = context.createMediaStreamSource(stream);
      if (typeof context.createScriptProcessor !== "function") {
        throw new MicError("unsupported", "当前浏览器不支持 PCM 录音");
      }
      const processor = context.createScriptProcessor(4096, 1, 1);
      // Wire the mic source into the processor: ScriptProcessorNode fires
      // with an all-zero input buffer unless something feeds its input.
      source.connect(processor);
      const rate =
        Number.isFinite(context.sampleRate) && context.sampleRate > 0
          ? context.sampleRate
          : 48_000;
      const resampler = new Pcm16Resampler(rate, ASR_SAMPLE_RATE);
      let sink: AudioNodeLike | null = null;
      if (typeof context.createGain === "function") {
        const gain = context.createGain();
        gain.gain.value = 0;
        processor.connect(gain);
        gain.connect(context.destination);
        sink = gain;
      } else {
        // ScriptProcessorNode only fires when connected to the destination;
        // its output buffer is left silent.
        processor.connect(context.destination);
        sink = processor;
      }
      processor.onaudioprocess = (event) => {
        if (!this.active) return;
        const input = event.inputBuffer;
        const channels = Math.max(1, input.numberOfChannels);
        let mono: Float32Array;
        if (channels === 1) {
          mono = input.getChannelData(0);
        } else {
          mono = new Float32Array(input.length);
          for (let channel = 0; channel < channels; channel += 1) {
            const data = input.getChannelData(channel);
            for (let index = 0; index < data.length; index += 1) {
              mono[index] += data[index] / channels;
            }
          }
        }
        const pcm = resampler.push(mono);
        if (pcm.length === 0) return;
        onPcm(pcm16ToBytes(pcm));
      };
      this.stream = stream;
      this.context = context;
      this.source = source;
      this.processor = processor;
      this.sink = sink;
      this.active = true;
    } catch (cause) {
      stopTracks();
      void context.close?.().catch(() => undefined);
      if (cause instanceof MicError) throw cause;
      const detail = cause instanceof Error ? cause.message : String(cause);
      throw new MicError("unknown", `无法开始录音：${detail}`);
    }
  }

  async stop(): Promise<void> {
    this.active = false;
    const processor = this.processor;
    const source = this.source;
    const sink = this.sink;
    const stream = this.stream;
    const context = this.context;
    this.processor = null;
    this.source = null;
    this.sink = null;
    this.stream = null;
    this.context = null;
    if (processor) {
      processor.onaudioprocess = null;
      try {
        processor.disconnect();
      } catch {
        // Already disconnected.
      }
    }
    for (const node of [source, sink]) {
      if (!node) continue;
      try {
        node.disconnect();
      } catch {
        // Already disconnected.
      }
    }
    if (stream) {
      for (const track of stream.getTracks()) {
        try {
          track.stop();
        } catch {
          // Already stopped.
        }
      }
    }
    if (context?.close) {
      await context.close().catch(() => undefined);
    }
  }
}

export interface DictationHooks {
  onState?: (state: DictationState) => void;
  onText?: (text: string) => void;
  onError?: (message: string) => void;
  onNotice?: (message: string) => void;
  onReset?: () => void;
  createRecorder?: () => RecorderLike;
  newId?: () => string;
}

interface ActiveDictation {
  id: string;
  client: AsrClientLike;
  recorder: RecorderLike;
  bytes: number;
  stopping: boolean;
  epoch: number;
}

export function describeAsrErrorCode(code: string, message?: string | null): string {
  switch (code) {
    case "permission":
      return "电脑未授予语音识别权限，请在电脑端「设备」页开启「语音识别」";
    case "asr_unavailable":
      return message?.trim() || "电脑端未配置语音识别 API，请在电脑端「触控与显示」页填写";
    case "too_long":
      return message?.trim() || `单次录音最长 ${ASR_MAX_SECONDS} 秒，请缩短后重试`;
    case "empty_audio":
      return message?.trim() || "没有识别到语音，请重试";
    case "invalid_state":
    case "not_ready":
      return message?.trim() || "录音会话已失效，请重新连接后重试";
    case "engine_timeout":
      return message?.trim() || "语音识别 API 请求超时，请重试";
    case "engine_error":
      return message?.trim() || "语音识别 API 调用失败，请检查电脑端配置";
    case "cancelled":
      return "";
    default:
      return message?.trim() || "语音识别失败，请重试";
  }
}

function mapHostError(message: string): string {
  if (/scope:\s*asr/i.test(message)) {
    return "电脑未授予语音识别权限，请在电脑端「设备」页开启「语音识别」";
  }
  if (/malformed|unsupported/i.test(message)) {
    return "电脑端不支持语音识别，请更新电脑端 PalmPad";
  }
  return `语音识别失败：${message}`;
}

function newDictationId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `asr-${crypto.randomUUID()}`;
  }
  return `asr-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * Append recognised text to the user's draft. Dictation never sends on its
 * own: the user still reviews the draft and taps send.
 */
export function appendDictation(draft: string, recognized: string): string {
  const addition = recognized.trim();
  if (!addition) return draft;
  if (!draft) return addition;
  const last = draft[draft.length - 1];
  const first = addition[0];
  if (/[A-Za-z0-9]/.test(last) && /[A-Za-z0-9]/.test(first)) {
    return `${draft} ${addition}`;
  }
  return draft + addition;
}

export class DictationController {
  private state: DictationState = "idle";
  private active: ActiveDictation | null = null;
  private epoch = 0;

  constructor(private readonly hooks: DictationHooks = {}) {}

  get current(): DictationState {
    return this.state;
  }

  get activeId(): string | null {
    return this.active?.id ?? null;
  }

  private setState(next: DictationState): void {
    if (this.state === next) return;
    this.state = next;
    this.hooks.onState?.(next);
  }

  private makeId(): string {
    return this.hooks.newId ? this.hooks.newId() : newDictationId();
  }

  private makeRecorder(): RecorderLike {
    return this.hooks.createRecorder ? this.hooks.createRecorder() : new MicRecorder();
  }

  /** One button: start → stop & recognise; transcribing → cancel. */
  async toggle(client: AsrClientLike | null, connected: boolean): Promise<void> {
    switch (this.state) {
      case "idle":
        await this.start(client, connected);
        return;
      case "starting":
        // Permission prompt in progress: a second tap cancels it.
        this.epoch += 1;
        this.setState("idle");
        return;
      case "recording":
        await this.finish();
        return;
      case "transcribing":
        this.cancel();
        return;
    }
  }

  private async start(client: AsrClientLike | null, connected: boolean): Promise<void> {
    if (!client || !connected) {
      this.hooks.onError?.("未连接电脑，无法使用语音输入");
      return;
    }
    const id = this.makeId();
    const recorder = this.makeRecorder();
    const epoch = ++this.epoch;
    this.setState("starting");
    try {
      await recorder.start((pcm) => this.onPcm(epoch, pcm));
    } catch (cause) {
      await recorder.stop().catch(() => undefined);
      if (epoch !== this.epoch) return;
      this.setState("idle");
      this.hooks.onError?.(describeMicError(cause));
      return;
    }
    if (epoch !== this.epoch) {
      await recorder.stop().catch(() => undefined);
      return;
    }
    this.active = {
      id,
      client,
      recorder,
      bytes: 0,
      stopping: false,
      epoch,
    };
    try {
      client.asrStart(id);
    } catch (cause) {
      this.epoch += 1;
      this.active = null;
      this.setState("idle");
      await recorder.stop().catch(() => undefined);
      const detail = cause instanceof Error ? cause.message : String(cause);
      this.hooks.onError?.(`发送录音失败：${detail}`);
      return;
    }
    this.setState("recording");
  }

  private onPcm(epoch: number, pcm: Uint8Array): void {
    const active = this.active;
    if (!active || active.epoch !== epoch || this.state !== "recording") return;
    if (pcm.length === 0) return;
    const remaining = ASR_MAX_BYTES - active.bytes;
    let reachedLimit = false;
    if (remaining > 0) {
      const slice = pcm.length > remaining ? pcm.subarray(0, remaining) : pcm;
      try {
        active.client.asrChunk(active.id, slice);
      } catch (cause) {
        this.failActive(active.epoch, cause instanceof Error ? cause.message : String(cause));
        return;
      }
      active.bytes += slice.length;
      reachedLimit = slice.length < pcm.length || active.bytes >= ASR_MAX_BYTES;
    } else {
      reachedLimit = true;
    }
    if (reachedLimit && !active.stopping) {
      this.hooks.onNotice?.(`录音已达 ${ASR_MAX_SECONDS} 秒上限，自动结束识别`);
      void this.finish();
    }
  }

  private async finish(): Promise<void> {
    const active = this.active;
    if (!active || this.state !== "recording" || active.stopping) return;
    active.stopping = true;
    this.setState("transcribing");
    await active.recorder.stop().catch(() => undefined);
    if (this.active !== active || this.epoch !== active.epoch) return;
    let result: AsrResult;
    try {
      result = await active.client.asrStop(active.id);
    } catch (cause) {
      if (this.active !== active || this.epoch !== active.epoch) return;
      this.active = null;
      this.setState("idle");
      const code = (cause as { code?: unknown } | null)?.code;
      if (code === "cancelled") return;
      const message = cause instanceof Error ? cause.message : String(cause);
      const mapped =
        typeof code === "string" && code.trim()
          ? describeAsrErrorCode(code, message)
          : /closed|disconnect|network/i.test(message)
            ? "连接已断开，语音识别已取消"
            : describeAsrErrorCode("", message || "语音识别失败");
      this.hooks.onError?.(mapped);
      return;
    }
    if (this.active !== active || this.epoch !== active.epoch) return;
    this.active = null;
    this.setState("idle");
    const text = (result.text ?? "").trim();
    if (!text) {
      this.hooks.onError?.("没有识别到语音，请重试");
      return;
    }
    this.hooks.onText?.(text);
  }

  private failActive(epoch: number, message: string): void {
    const active = this.active;
    if (!active || active.epoch !== epoch) return;
    this.epoch += 1;
    this.active = null;
    this.setState("idle");
    void active.recorder.stop().catch(() => undefined);
    this.hooks.onError?.(message);
  }

  /** User tapped the button while transcribing: stop and discard. */
  cancel(): void {
    const active = this.active;
    this.epoch += 1;
    this.active = null;
    this.setState("idle");
    if (!active) return;
    void active.recorder.stop().catch(() => undefined);
    try {
      active.client.asrCancel(active.id);
    } catch {
      // The control lane may already be gone.
    }
  }

  /**
   * Asynchronous `asr_error` while recording (e.g. the host's scope check or
   * length cap rejected a frame before `asr_stop`). Returns true when the
   * error belonged to this dictation.
   */
  handleRemoteError(id: string, code: string, message: string): boolean {
    const active = this.active;
    if (!active || active.id !== id) return false;
    this.epoch += 1;
    this.active = null;
    this.setState("idle");
    void active.recorder.stop().catch(() => undefined);
    const mapped = describeAsrErrorCode(code, message);
    if (mapped) this.hooks.onError?.(mapped);
    return true;
  }

  /**
   * A control-lane `error` arrived while dictating. Stop capturing locally
   * (without sending another rejected frame) and show a readable reason.
   * Returns false when no dictation was active.
   */
  handleHostError(message: string): boolean {
    if (!this.active && this.state === "idle") return false;
    this.epoch += 1;
    const active = this.active;
    this.active = null;
    this.setState("idle");
    if (active) void active.recorder.stop().catch(() => undefined);
    this.hooks.onError?.(mapHostError(message));
    return true;
  }

  /** Connection dropped or page hid: stop quietly and drop the request. */
  reset(): void {
    this.epoch += 1;
    const active = this.active;
    this.active = null;
    this.setState("idle");
    if (active) void active.recorder.stop().catch(() => undefined);
    this.hooks.onReset?.();
  }
}
