/**
 * PC system audio for the mini program.
 *
 * The PC sends PCM s16le frames on the existing media lane (kind 0x11), so the
 * mini program never needs an Opus decoder. `wx.createWebAudioContext` plays
 * the samples with a small jitter buffer; audio is foreground-only because
 * WeChat suspends the JS thread in the background.
 */

import type { AudioTicket, PalmpadClient, SocketLike } from "../lib/client";
import { LaneCipher } from "../lib/lane";
import { decodeMediaFrame, mediaUrl } from "../lib/media";
import { socketFactory } from "./transport";
import type { WxLike } from "./wx";

/** Must match `AudioCodec::PcmS16Le` on the Rust side. */
export const PCM_CODEC = "pcm_s16_le";
export const KIND_PCM_S16LE = 0x11;

const PREBUFFER_FRAMES = 3;
const MAX_QUEUED_FRAMES = 12;
const FADE_IN_SECONDS = 0.02;
const RESUME_RETRY_MS = 250;

interface AudioBufferLike {
  duration: number;
  getChannelData(channel: number): Float32Array;
  copyToChannel?(source: Float32Array, channel: number, startInChannel?: number): void;
}

interface AudioBufferSourceLike {
  buffer: AudioBufferLike | null;
  onended: (() => void) | null;
  connect(node: unknown): void;
  disconnect?(): void;
  start(when?: number): void;
  stop?(): void;
}

export interface WebAudioContextLike {
  currentTime: number;
  sampleRate: number;
  destination: unknown;
  state?: string;
  createBuffer(channels: number, length: number, sampleRate: number): AudioBufferLike;
  createBufferSource(): AudioBufferSourceLike;
  resume(): Promise<void> | void;
  suspend(): Promise<void> | void;
  close(): Promise<void> | void;
}

export interface AudioStatus {
  state: "off" | "starting" | "playing" | "error";
  detail: string | null;
  frames: number;
  bytes: number;
  underruns: number;
  coverage: number | null;
}

export function audioAvailable(wx: WxLike): boolean {
  return typeof wx.createWebAudioContext === "function";
}

export class MiniAudio {
  private context: WebAudioContextLike | null = null;
  private socket: SocketLike | null = null;
  private rx: LaneCipher | null = null;
  private pending: AudioBufferLike[] = [];
  private sources: AudioBufferSourceLike[] = [];
  private nextStart = 0;
  private lead = 0.02;
  private started = false;
  private sinceUnderrun = 0;
  private firstFrameAt = 0;
  private volume = 0.8;
  private ticket: AudioTicket | null = null;
  private lastStatusAt = 0;
  private status: AudioStatus = {
    state: "off",
    detail: null,
    frames: 0,
    bytes: 0,
    underruns: 0,
    coverage: null,
  };

  constructor(
    private readonly wx: WxLike,
    private readonly onStatus: (status: AudioStatus) => void,
  ) {}

  get snapshot(): AudioStatus {
    return { ...this.status };
  }

  setVolume(volume: number): void {
    this.volume = Math.min(1, Math.max(0, volume));
  }

  /**
   * Create/resume the context synchronously from a user gesture (the audio
   * toggle or a connect tap). WeChat on iOS can leave a context created after
   * the ticket round trip permanently suspended, which plays no sound.
   */
  prime(): void {
    const context = this.ensureContext();
    if (!context) return;
    this.kickResume(context);
    // Base library 2.25.3+ sometimes needs a second resume after creation.
    setTimeout(() => this.kickResume(context), RESUME_RETRY_MS);
  }

  private kickResume(context: WebAudioContextLike): void {
    if (this.context !== context) return;
    if (!context.state || context.state === "running") return;
    try {
      const result = context.resume();
      if (result && typeof (result as Promise<void>).catch === "function") {
        (result as Promise<void>).catch(() => {});
      }
    } catch {
      // `start()` reports the state if it still cannot run.
    }
  }

  private async resumeContext(context: WebAudioContextLike): Promise<boolean> {
    if (!context.state || context.state === "running") return true;
    try {
      await context.resume();
    } catch {
      // Retried below; the context may be closed.
    }
    if (!context.state || context.state === "running") return true;
    await new Promise((resolve) => setTimeout(resolve, RESUME_RETRY_MS));
    try {
      await context.resume();
    } catch {
      // The caller decides whether to recreate or report an error.
    }
    return !context.state || context.state === "running";
  }

  private recreateContext(): WebAudioContextLike | null {
    const previous = this.context;
    this.context = null;
    try {
      void previous?.close?.();
    } catch {
      // Already closed.
    }
    return this.ensureContext();
  }

  /** Create/resume the context from a user gesture (the audio toggle). */
  private ensureContext(): WebAudioContextLike | null {
    if (this.context) return this.context;
    const factory = this.wx.createWebAudioContext;
    if (typeof factory !== "function") return null;
    try {
      const created = factory.call(this.wx) as WebAudioContextLike;
      if (!created || typeof created.createBuffer !== "function") return null;
      this.context = created;
      return created;
    } catch {
      return null;
    }
  }

  async start(client: PalmpadClient, controlUrl: string, ticket: AudioTicket): Promise<void> {
    this.stop();
    this.ticket = ticket;
    if (ticket.codec !== PCM_CODEC) {
      // Older servers omit `codec` and stream Opus; only PCM can be played here.
      this.fail("电脑端返回的音频编码不是 PCM，请升级电脑端");
      return;
    }
    let context = this.ensureContext();
    if (!context) {
      this.fail("当前微信版本不支持实时音频");
      return;
    }
    if (!(await this.resumeContext(context))) {
      // iOS 17.5+ high-performance mode cannot resume a context that was
      // suspended in the background; a fresh context is required.
      context = this.recreateContext() ?? context;
    }
    if (!(await this.resumeContext(context))) {
      this.fail("音频未启动。请在手机上再点一次扬声器；若仍无声，请关闭静音键并调高媒体音量");
      return;
    }
    const hash = client.handshakeHash();
    if (!hash) {
      this.fail("音频密钥尚未就绪");
      return;
    }
    this.rx = LaneCipher.forPeer(hash, "media", "i2r").rx;
    this.firstFrameAt = 0;
    this.started = false;
    this.nextStart = 0;
    this.pending = [];
    this.status = {
      state: "starting",
      detail: null,
      frames: 0,
      bytes: 0,
      underruns: 0,
      coverage: null,
    };
    this.emitStatus(true);

    const url = `${mediaUrl(controlUrl)}?ticket=${encodeURIComponent(ticket.ticket)}`;
    let socket: SocketLike;
    try {
      socket = socketFactory(this.wx)(url);
    } catch {
      this.fail("无法打开音频连接");
      return;
    }
    this.socket = socket;
    socket.onmessage = (event) => {
      void this.onFrame(event.data);
    };
    socket.onerror = () => {
      this.fail("音频连接出错");
    };
    socket.onclose = () => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.rx = null;
      if (this.status.state === "playing" || this.status.state === "starting") {
        this.status = { ...this.status, state: "off", detail: "音频连接已断开" };
        this.emitStatus(true);
      }
    };
  }

  stop(): void {
    this.release();
    if (this.status.state !== "off" || this.status.detail) {
      this.status = {
        state: "off",
        detail: null,
        frames: this.status.frames,
        bytes: this.status.bytes,
        underruns: this.status.underruns,
        coverage: null,
      };
      this.emitStatus(true);
    }
  }

  private release(): void {
    const socket = this.socket;
    this.socket = null;
    try {
      socket?.close();
    } catch {
      // Already closed.
    }
    this.rx = null;
    this.pending = [];
    for (const source of this.sources) {
      try {
        source.stop?.();
      } catch {
        // Already ended.
      }
      try {
        source.disconnect?.();
      } catch {
        // Already disconnected.
      }
    }
    this.sources = [];
    this.nextStart = 0;
    this.started = false;
    this.ticket = null;
  }

  private emitStatus(force: boolean): void {
    const now = Date.now();
    if (!force && now - this.lastStatusAt < 500) return;
    this.lastStatusAt = now;
    this.onStatus(this.snapshot);
  }

  async suspend(): Promise<void> {
    try {
      await this.context?.suspend();
    } catch {
      // The context may already be closed.
    }
  }

  async resume(): Promise<void> {
    try {
      await this.context?.resume();
    } catch {
      // The user may need to tap the audio button again.
    }
  }

  private async onFrame(data: unknown): Promise<void> {
    const rx = this.rx;
    if (!rx) return;
    if (typeof data === "string") {
      this.fail(data);
      return;
    }
    let bytes: Uint8Array;
    if (data instanceof ArrayBuffer) {
      bytes = new Uint8Array(data);
    } else if (ArrayBuffer.isView(data)) {
      bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    } else {
      this.fail("音频帧格式不正确");
      return;
    }
    let frame;
    try {
      frame = decodeMediaFrame(rx.open(bytes));
    } catch (cause) {
      this.fail(cause instanceof Error ? cause.message : "音频解密失败");
      return;
    }
    if (frame.kind !== KIND_PCM_S16LE) {
      this.fail("电脑端仍在发送 Opus 音频，请升级电脑端");
      return;
    }
    this.status.frames += 1;
    this.status.bytes += frame.payload.length;
    if (this.firstFrameAt === 0) this.firstFrameAt = Date.now();
    this.push(frame.payload);
  }

  private push(payload: Uint8Array): void {
    const context = this.context;
    const ticket = this.ticket;
    if (!context || !ticket || payload.length < 2) return;
    const channels = Math.max(1, Math.min(2, ticket.channels));
    const total = payload.length >> 1;
    const frames = Math.floor(total / channels);
    if (frames <= 0) return;
    const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
    const buffer = context.createBuffer(channels, frames, ticket.sampleRate);
    if (channels === 1) {
      const pcm = new Float32Array(frames);
      for (let index = 0; index < frames; index += 1) {
        pcm[index] = (view.getInt16(index * 2, true) / 32768) * this.volume;
      }
      this.fill(buffer, pcm, 0);
    } else {
      const left = new Float32Array(frames);
      const right = new Float32Array(frames);
      for (let index = 0; index < frames; index += 1) {
        left[index] = (view.getInt16(index * 4, true) / 32768) * this.volume;
        right[index] = (view.getInt16(index * 4 + 2, true) / 32768) * this.volume;
      }
      this.fill(buffer, left, 0);
      this.fill(buffer, right, 1);
    }
    this.pending.push(buffer);
    // Hold the first frames for the jitter buffer, then drain eagerly.
    if (this.started || this.pending.length >= PREBUFFER_FRAMES) this.flush();
  }

  private fill(buffer: AudioBufferLike, pcm: Float32Array, channel: number): void {
    if (buffer.copyToChannel) {
      buffer.copyToChannel(pcm, channel, 0);
      return;
    }
    const target = buffer.getChannelData(channel);
    target.set(pcm);
  }

  private flush(): void {
    const context = this.context;
    if (!context) return;
    while (this.pending.length > 0) {
      const buffer = this.pending.shift();
      if (!buffer) break;
      const underrun = this.started && this.nextStart < context.currentTime + 0.005;
      if (underrun) {
        this.status.underruns += 1;
        this.lead = Math.min(0.12, this.lead + 0.015);
        this.sinceUnderrun = 0;
      } else {
        this.sinceUnderrun += 1;
        if (this.sinceUnderrun > 250) {
          this.lead = Math.max(0.02, this.lead - 0.002);
          this.sinceUnderrun = 250;
        }
      }
      const startAt = Math.max(this.nextStart, context.currentTime + this.lead);
      const gap = startAt - this.nextStart > FADE_IN_SECONDS;
      if (underrun || gap) this.fadeIn(buffer, startAt);
      const source = context.createBufferSource();
      source.buffer = buffer;
      source.connect(context.destination);
      source.start(startAt);
      // `duration` is standard, but keep the ticket's frame length as a
      // fallback for older WeChat AudioBuffer implementations.
      const duration =
        typeof buffer.duration === "number" && Number.isFinite(buffer.duration)
          ? buffer.duration
          : (this.ticket?.frameMs ?? 20) / 1000;
      this.nextStart = startAt + duration;
      this.started = true;
      this.sources.push(source);
      source.onended = () => {
        const index = this.sources.indexOf(source);
        if (index >= 0) this.sources.splice(index, 1);
        try {
          source.disconnect?.();
        } catch {
          // Already disconnected.
        }
      };
      while (this.sources.length > MAX_QUEUED_FRAMES) {
        const oldest = this.sources.shift();
        try {
          oldest?.stop?.();
        } catch {
          // Already finished.
        }
      }
    }
    if (this.nextStart < context.currentTime) this.nextStart = context.currentTime;
    const wasPlaying = this.status.state === "playing";
    this.status.state = "playing";
    this.status.detail = null;
    this.status.coverage = this.coverage();
    // Surface the starting → playing transition immediately; rate-limit the
    // periodic coverage updates while frames keep flowing.
    this.emitStatus(!wasPlaying);
  }

  /** Scale the first samples of a frame instead of relying on GainNode. */
  private fadeIn(buffer: AudioBufferLike, startAt: number): void {
    const context = this.context;
    if (!context) return;
    const frames = Math.min(960, Math.max(1, Math.round(FADE_IN_SECONDS * (this.ticket?.sampleRate ?? 48_000))));
    for (let channel = 0; channel < (this.ticket?.channels ?? 1); channel += 1) {
      const data = buffer.getChannelData(channel);
      const count = Math.min(frames, data.length);
      for (let index = 0; index < count; index += 1) {
        data[index] *= index / count;
      }
    }
    void startAt;
  }

  private coverage(): number | null {
    if (this.firstFrameAt === 0 || !this.ticket) return null;
    const expected = (Date.now() - this.firstFrameAt) / this.ticket.frameMs;
    if (expected <= 0) return null;
    return Math.min(1, this.status.frames / expected);
  }

  private fail(detail: string): void {
    this.status = { ...this.status, state: "error", detail };
    this.release();
    this.emitStatus(true);
  }
}
