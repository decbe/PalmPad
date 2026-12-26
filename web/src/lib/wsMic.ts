/**
 * Phone → PC microphone over the WebSocket media lane (WebRTC fallback).
 *
 * The control lane issues a one-shot `mic_start` ticket; the phone then opens
 * `/ws/media?ticket=…`, captures `getUserMedia`, resamples to 48 kHz mono
 * s16le and sends 20 ms frames (960 samples / 1920 bytes) as `MediaFrame`
 * kind 0x12, sealed with the media lane `i2r` cipher.
 */

import { LaneCipher } from "./lane";
import {
  encodeMediaFrame,
  KIND_MIC_PCM16,
  MIC_PCM_FRAME_SAMPLES,
  mediaUrl as defaultMediaUrl,
} from "./media";
import { Pcm16Resampler } from "./asr";
import { describeRtcMicError, rememberMicPermission, type MicPermission } from "./micSession";

export const WS_MIC_SAMPLE_RATE = 48_000;

/** Minimal control-lane surface for tests. */
export interface WsMicClientLike {
  requestWsMic(): Promise<{ ticket: string; sampleRate: number; channels: number; frameMs: number }>;
  stopWsMic(): void;
  reportMicPermission?(state: MicPermission): void;
  releaseMic?(): void;
}

export interface MicStreamLike {
  getTracks(): Array<{ stop(): void }>;
}

export interface AudioContextLike {
  sampleRate: number;
  state?: string;
  destination: unknown;
  resume?(): Promise<unknown>;
  createMediaStreamSource(stream: MicStreamLike): { connect(node: unknown): void; disconnect(): void };
  createScriptProcessor(bufferSize: number, inputChannels: number, outputChannels: number): {
    onaudioprocess: ((event: AudioProcessEvent) => void) | null;
    connect(node: unknown): void;
    disconnect(): void;
  };
  createGain(): { gain: { value: number }; connect(node: unknown): void; disconnect(): void };
  close(): Promise<unknown>;
}

interface AudioProcessEvent {
  inputBuffer: {
    numberOfChannels: number;
    getChannelData(channel: number): Float32Array;
  };
}

export interface SocketLike {
  binaryType?: string;
  readyState: number;
  send(data: ArrayBuffer | Uint8Array): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export type WsMicState = "idle" | "connecting" | "capturing" | "closed" | "error";

export interface WsMicOptions {
  /** URL of `/ws/control`; converted to `/ws/media` by `mediaUrl`. */
  controlUrl: string;
  handshakeHash: Uint8Array;
  client: WsMicClientLike;
  onState?: (state: WsMicState) => void;
  onError?: (message: string) => void;
  /** Test hooks. Defaults to browser globals. */
  socketFactory?: (url: string) => SocketLike;
  getUserMedia?: (constraints: unknown) => Promise<MicStreamLike>;
  createContext?: () => AudioContextLike;
  mediaUrl?: (controlUrl: string) => string;
  secure?: () => boolean;
  isSecureContext?: boolean;
}

export class WsMicError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "WsMicError";
  }
}

/** Map getUserMedia failures to the same codes the RTC mic path uses. */
export function mapMicError(cause: unknown, secure: boolean): WsMicError {
  if (cause instanceof WsMicError) return cause;
  const name = (cause as { name?: unknown } | null)?.name;
  if (name === "NotAllowedError" || name === "PermissionDeniedError" || name === "SecurityError") {
    return new WsMicError("permission", "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风");
  }
  if (name === "NotFoundError" || name === "DevicesNotFoundError") {
    return new WsMicError("no_device", "没有找到麦克风，请确认手机已连接麦克风");
  }
  if (name === "NotReadableError" || name === "TrackStartError") {
    return new WsMicError("busy", "麦克风被其他应用占用，请关闭后重试");
  }
  if (!secure) {
    return new WsMicError("mic_insecure", "当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开");
  }
  return new WsMicError("mic_failed", cause instanceof Error ? cause.message : String(cause));
}

/** Split a PCM stream into fixed 20 ms frames; a short tail is padded. */
export function pcmFrames(samples: Int16Array): Uint8Array[] {
  const frames: Uint8Array[] = [];
  for (let offset = 0; offset < samples.length; offset += MIC_PCM_FRAME_SAMPLES) {
    const size = Math.min(MIC_PCM_FRAME_SAMPLES, samples.length - offset);
    const frame = new Uint8Array(MIC_PCM_FRAME_SAMPLES * 2);
    const view = new DataView(frame.buffer);
    for (let i = 0; i < size; i++) {
      view.setInt16(i * 2, samples[offset + i], true);
    }
    frames.push(frame);
  }
  return frames;
}

export class WsMicController {
  private ws: SocketLike | null = null;
  private stream: MicStreamLike | null = null;
  private context: AudioContextLike | null = null;
  private processor: ReturnType<AudioContextLike["createScriptProcessor"]> | null = null;
  private sink: { disconnect(): void } | null = null;
  private source: unknown = null;
  private tx: LaneCipher | null = null;
  private seq = 0;
  private epoch = 0;
  private state: WsMicState = "idle";
  private stopped = false;

  constructor(private readonly options: WsMicOptions) {}

  get currentState(): WsMicState {
    return this.state;
  }

  private setState(state: WsMicState): void {
    this.state = state;
    this.options.onState?.(state);
  }

  /** Take a ticket, open the media socket and start capturing. */
  async start(): Promise<void> {
    const epoch = ++this.epoch;
    this.stopped = false;
    this.setState("connecting");
    try {
      const secure =
        this.options.secure?.() ??
        this.options.isSecureContext ??
        (typeof globalThis.isSecureContext === "boolean" ? globalThis.isSecureContext : false);
      const devices = this.options.getUserMedia ?? ((constraints: unknown) => {
        const media = (navigator as unknown as { mediaDevices?: { getUserMedia(constraints: unknown): Promise<MicStreamLike> } }).mediaDevices;
        if (!media || typeof media.getUserMedia !== "function") {
          throw new WsMicError("mic_unsupported", "当前浏览器不支持麦克风录音");
        }
        return media.getUserMedia(constraints);
      });
      if (!secure) {
        throw new WsMicError("mic_insecure", "当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开");
      }
      let stream: MicStreamLike;
      try {
        stream = await devices({
          audio: {
            echoCancellation: true,
            noiseSuppression: true,
            autoGainControl: true,
            channelCount: 1,
          },
        });
      } catch (cause) {
        const mapped = mapMicError(cause, secure);
        if (mapped.code === "permission") {
          rememberMicPermission("denied");
          this.options.client.reportMicPermission?.("denied");
        }
        throw mapped;
      }
      if (epoch !== this.epoch || this.stopped) {
        for (const track of stream.getTracks()) track.stop();
        return;
      }
      rememberMicPermission("granted");
      this.options.client.reportMicPermission?.("granted");
      this.stream = stream;

      let ticket;
      try {
        ticket = await this.options.client.requestWsMic();
      } catch (cause) {
        const rawCode = (cause as { code?: string } | null)?.code;
        const rawMessage = (cause as { message?: string } | null)?.message;
        if (rawCode) {
          // Server `mic_error` codes have well-defined Chinese UI messages.
          const code = rawCode === "scope" ? "permission" : rawCode;
          throw new WsMicError(code, describeRtcMicError(code, rawMessage));
        }
        // Local failures (timeouts, not connected, ...) are not write failures.
        const localMessage = rawMessage?.trim() || "手机麦克风启动失败，请重试";
        throw new WsMicError("mic_request_failed", localMessage);
      }
      if (epoch !== this.epoch || this.stopped) return;

      const url = (this.options.mediaUrl ?? defaultMediaUrl)(this.options.controlUrl);
      const withTicket = new URL(url);
      withTicket.searchParams.set("ticket", ticket.ticket);
      const factory =
        this.options.socketFactory ??
        ((value: string) => new WebSocket(value) as unknown as SocketLike);
      const ws = factory(withTicket.toString());
      this.ws = ws;
      ws.binaryType = "arraybuffer";
      this.tx = LaneCipher.forPeer(this.options.handshakeHash, "media", "i2r").tx;
      ws.onclose = () => {
        if (this.stopped || epoch !== this.epoch) return;
        this.stop();
        this.options.onError?.("麦克风连接已关闭");
      };
      ws.onerror = () => {
        if (this.stopped || epoch !== this.epoch) return;
        // Open failures are handled by the promise below; runtime errors are
        // reported once and the stream is torn down.
        if (ws.readyState === 1) {
          this.stop();
          this.options.onError?.("麦克风连接出错");
        }
      };
      await new Promise<void>((resolve, reject) => {
        if (ws.readyState === 1) {
          resolve();
          return;
        }
        ws.onopen = () => resolve();
        const previous = ws.onerror;
        ws.onerror = (event) => {
          previous?.(event);
          reject(new WsMicError("transport", "无法打开麦克风连接"));
        };
      });
      if (epoch !== this.epoch || this.stopped) return;

      const create =
        this.options.createContext ??
        (() => new AudioContext({ latencyHint: "interactive" }) as unknown as AudioContextLike);
      const context = create();
      this.context = context;
      if (context.state === "suspended" && context.resume) {
        await context.resume().catch(() => undefined);
      }
      if (epoch !== this.epoch || this.stopped) return;

      const source = context.createMediaStreamSource(stream);
      this.source = source;
      const processor = context.createScriptProcessor(4096, 1, 1);
      this.processor = processor;
      source.connect(processor);
      const rate = Number.isFinite(context.sampleRate) && context.sampleRate > 0 ? context.sampleRate : WS_MIC_SAMPLE_RATE;
      const resampler = new Pcm16Resampler(rate, WS_MIC_SAMPLE_RATE);
      // The shared ASR resampler intentionally drops the final sample to avoid
      // a discontinuity across blocks; at native 48 kHz convert directly so a
      // full 960-sample callback yields exactly one 20 ms frame.
      const toPcm16 = (values: Float32Array): Int16Array => {
        if (rate === WS_MIC_SAMPLE_RATE) {
          const out = new Int16Array(values.length);
          for (let i = 0; i < values.length; i++) {
            const v = Math.max(-1, Math.min(1, values[i]));
            out[i] = Math.round(v < 0 ? v * 32768 : v * 32767);
          }
          return out;
        }
        return resampler.push(values);
      };
      if (typeof context.createGain === "function") {
        const gain = context.createGain();
        gain.gain.value = 0;
        processor.connect(gain);
        gain.connect(context.destination);
        this.sink = gain;
      } else {
        processor.connect(context.destination);
        this.sink = processor;
      }
      let carry = new Int16Array(0);
      processor.onaudioprocess = (event) => {
        if (this.stopped || epoch !== this.epoch || !this.tx || ws.readyState !== 1) return;
        const input = event.inputBuffer;
        const channels = Math.max(1, input.numberOfChannels);
        const mono = new Float32Array(input.getChannelData(0).length);
        for (let i = 0; i < mono.length; i++) {
          let value = 0;
          for (let c = 0; c < channels; c++) value += input.getChannelData(c)[i];
          mono[i] = value / channels;
        }
        const pcm = toPcm16(mono);
        const combined = new Int16Array(carry.length + pcm.length);
        combined.set(carry);
        combined.set(pcm, carry.length);
        const frames = pcmFrames(combined);
        const complete = Math.floor(combined.length / MIC_PCM_FRAME_SAMPLES);
        carry = combined.subarray(complete * MIC_PCM_FRAME_SAMPLES);
        for (let index = 0; index < complete; index++) {
          const frame = frames[index];
          const sealed = this.tx.seal(
            encodeMediaFrame(KIND_MIC_PCM16, 1, this.seq++, 0, 0, frame),
          );
          ws.send(sealed);
        }
      };
      this.setState("capturing");
    } catch (cause) {
      // A stop/reset/replacement invalidates this start: its late ticket
      // timeout must not surface as a fresh mic error on the new session.
      if (epoch !== this.epoch || this.stopped) return;
      const secure =
        this.options.secure?.() ??
        this.options.isSecureContext ??
        (typeof globalThis.isSecureContext === "boolean" ? globalThis.isSecureContext : false);
      const error = mapMicError(cause, secure);
      const ws = this.ws;
      this.release();
      if (ws) {
        try {
          ws.onopen = null;
          ws.onclose = null;
          ws.onerror = null;
          ws.close();
        } catch {
          // ignore
        }
      }
      this.setState("error");
      this.options.onError?.(error.message);
      throw error;
    }
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.epoch++;
    const ws = this.ws;
    this.release();
    this.setState("closed");
    this.options.client.releaseMic?.();
    this.options.client.stopWsMic();
    if (ws) {
      try {
        ws.close();
      } catch {
        // Already closed.
      }
    }
  }

  private release(): void {
    const processor = this.processor;
    if (processor) {
      processor.onaudioprocess = null;
      try {
        processor.disconnect();
      } catch {
        // Already disconnected.
      }
      this.processor = null;
    }
    if (this.source && typeof (this.source as { disconnect?: () => void }).disconnect === "function") {
      try {
        (this.source as { disconnect: () => void }).disconnect();
      } catch {
        // ignore
      }
    }
    this.source = null;
    if (this.sink) {
      try {
        this.sink.disconnect();
      } catch {
        // ignore
      }
      this.sink = null;
    }
    if (this.context) {
      try {
        void this.context.close();
      } catch {
        // ignore
      }
      this.context = null;
    }
    if (this.stream) {
      for (const track of this.stream.getTracks()) {
        try {
          track.stop();
        } catch {
          // ignore
        }
      }
      this.stream = null;
    }
    if (this.ws) {
      this.ws.onopen = null;
      this.ws.onclose = null;
      this.ws.onerror = null;
    }
    this.ws = null;
    this.tx = null;
  }
}
