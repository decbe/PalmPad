/**
 * Media-lane audio playback.
 *
 * The control lane issues a one-time audio ticket; this class spends it on
 * `/ws/media`, derives the `media` lane keys from the same Noise transcript,
 * decodes Opus frames, and feeds an AudioWorklet ring buffer so playback does
 * not drift from the network.
 *
 * Opus decoding uses `AudioDecoder` (WebCodecs). Where it is unavailable the
 * stream is counted but not played, and the caller is told so instead of
 * silently showing a running meter.
 */

import { LaneCipher } from "./lane";
import { decodeMediaFrame, KIND_AUDIO_OPUS, type MediaFrame } from "./media";
import type { SocketFactory, SocketLike } from "./client";
import type { OpusDecoder as WasmOpusDecoder } from "opus-decoder";

export interface AudioStreamOptions {
  url: string;
  ticket: string;
  handshakeHash: Uint8Array;
  /** Negotiated channel count from the audio ticket (1 mono, 2 stereo). */
  channels?: number;
  onState?: (state: "connecting" | "playing" | "paused" | "closed") => void;
  onError?: (message: string) => void;
  onLevel?: (rms: number) => void;
  socketFactory?: SocketFactory;
  /**
   * Created and resumed inside the click handler on iOS; a context created
   * after the ticket round-trip is no longer inside a user gesture and stays
   * suspended.
   */
  audioContext?: AudioContext;
  /**
   * When false the controller owns the shared AudioContext and this stream
   * must not close it. Defaults to true for standalone users.
   */
  ownsContext?: boolean;
  /** Visibility probe used to pause the stall watchdog while hidden. */
  isVisible?: () => boolean;
}

/** The browser refused to start/resume playback without a user gesture. */
export class AudioBlockedError extends Error {
  constructor(message = "浏览器要求用户手势后才能播放声音") {
    super(message);
    this.name = "AudioBlockedError";
  }
}

/** No Web Audio or Opus decoder is available, so the lane cannot play. */
export class AudioUnsupportedError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "AudioUnsupportedError";
  }
}

/** How many decoded frames may sit ahead of playback before we drop the oldest. */
const MAX_QUEUED_FRAMES = 12;
/** Hold the first frames so a slow start does not stutter immediately. */
const PREBUFFER_FRAMES = 3;
/** Fade in over this many seconds after an underrun or at start. */
const FADE_IN_SECONDS = 0.02;
/** A live 20 ms lane should deliver frames continuously; this long silent is dead. */
const STREAM_STALL_MS = 4_000;
const WATCHDOG_INTERVAL_MS = 1_000;

export class AudioStream {
  private ws: SocketLike | null = null;
  private rx: LaneCipher | null = null;
  private context: AudioContext | null = null;
  private gain: GainNode | null = null;
  private paused = false;
  private level = 0;
  private closed = false;
  /** Decoded-channel count: from the ticket; stereo buffers are interleaved down. */
  private readonly channels: number;
  private frames = 0;
  private bytes = 0;
  private underruns = 0;
  private firstFrameAt = 0;
  private pending: AudioBuffer[] = [];
  private startedPlaying = false;
  /** Small adaptive playout cushion against LAN jitter. */
  private lead = 0.02;
  private sinceUnderrun = 0;
  private ticker: ReturnType<typeof setInterval> | null = null;
  private decoder: AudioDecoder | null = null;
  private wasmDecoder: WasmOpusDecoder<48000> | null = null;
  private readonly options: AudioStreamOptions;
  private readonly decoded: AudioBufferSourceNode[] = [];
  private nextStart = 0;
  private released = false;
  private ownsContext: boolean;
  private lastFrameAtValue = 0;
  private hiddenAt = 0;

  constructor(options: AudioStreamOptions) {
    this.options = options;
    this.channels = options.channels === 2 ? 2 : 1;
    this.ownsContext = options.ownsContext !== false;
  }

  /** `performance.now()` of the last valid audio frame, or 0 before any. */
  get lastFrameAt(): number {
    return this.lastFrameAtValue;
  }

  get frameCount(): number {
    return this.frames;
  }

  get byteCount(): number {
    return this.bytes;
  }

  get underrunCount(): number {
    return this.underruns;
  }

  /** Received frames divided by the frames 20 ms pacing expected so far. */
  get coverage(): number | null {
    if (this.firstFrameAt === 0) return null;
    const expected = (performance.now() - this.firstFrameAt) / 20;
    if (expected <= 0) return null;
    return Math.min(1, this.frames / expected);
  }

  async start(): Promise<void> {
    if (this.closed) return;
    const factory: SocketFactory =
      this.options.socketFactory ??
      ((url) => new WebSocket(url) as unknown as SocketLike);
    const url = new URL(this.options.url);
    url.searchParams.set("ticket", this.options.ticket);
    const ws = factory(url.toString());
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    this.rx = LaneCipher.forPeer(this.options.handshakeHash, "media", "i2r").rx;
    this.options.onState?.("connecting");

    ws.onmessage = (event) => this.onMessage(event.data);
    ws.onerror = () => {
      if (!this.closed) this.options.onError?.("音频连接出错");
    };
    ws.onclose = () => {
      if (this.closed) return;
      this.closed = true;
      this.release();
      this.options.onState?.("closed");
    };

    await new Promise<void>((resolve, reject) => {
      if (ws.readyState === 1) {
        resolve();
        return;
      }
      const previousError = ws.onerror;
      ws.onopen = () => resolve();
      ws.onerror = (event) => {
        previousError?.(event);
        reject(new Error("无法打开音频连接"));
      };
    });

    await this.startPlayback();
    // The stream may have been stopped while the WASM fallback was loading.
    if (this.closed) {
      this.release();
      return;
    }
    this.options.onState?.("playing");
    // Report the frame counter once a second; per-frame UI updates are noise.
    this.ticker = setInterval(() => {
      this.watchStall();
      this.options.onLevel?.(this.level);
    }, WATCHDOG_INTERVAL_MS);
  }

  private isVisible(): boolean {
    if (this.options.isVisible) return this.options.isVisible();
    return typeof document === "undefined" || document.visibilityState === "visible";
  }

  /**
   * Detect a half-open media socket on a live stream. Hidden time is excluded
   * from the stall budget so a backgrounded tab is not killed; once visible
   * again, a stream that stopped before/while hidden gets its normal 4 s.
   */
  private watchStall(): void {
    if (this.closed) return;
    const now = performance.now();
    if (!this.isVisible()) {
      if (this.hiddenAt === 0) this.hiddenAt = now;
      return;
    }
    if (this.hiddenAt > 0) {
      const hiddenFor = now - this.hiddenAt;
      this.hiddenAt = 0;
      if (hiddenFor > 0 && this.lastFrameAtValue > 0) {
        this.lastFrameAtValue += hiddenFor;
        if (this.firstFrameAt > 0) this.firstFrameAt += hiddenFor;
      }
    }
    if (!this.startedPlaying && this.firstFrameAt === 0) return;
    if (this.lastFrameAtValue <= 0) return;
    if (now - this.lastFrameAtValue < STREAM_STALL_MS) return;
    const message = "音频流已中断：长时间未收到音频帧";
    this.options.onError?.(message);
    if (this.closed) return;
    this.closed = true;
    this.release();
    this.options.onState?.("closed");
  }

  setPaused(paused: boolean): void {
    this.paused = paused;
    if (this.gain) this.gain.gain.value = paused ? 0 : 1;
    this.options.onState?.(paused ? "paused" : "playing");
  }

  stop(): void {
    if (this.closed) {
      // `onclose` already set `closed` and released everything; stay
      // idempotent without skipping cleanup if a caller got here first.
      this.release();
      return;
    }
    this.closed = true;
    this.release();
    this.options.onState?.("closed");
  }

  /** Idempotent teardown shared by `stop()` and the socket `onclose` path. */
  private release(): void {
    if (this.released) return;
    this.released = true;
    if (this.ticker) clearInterval(this.ticker);
    this.ticker = null;
    this.ws?.close();
    this.ws = null;
    this.rx = null;
    try {
      this.decoder?.close();
    } catch {
      // Already closed.
    }
    this.decoder = null;
    try {
      this.wasmDecoder?.free();
    } catch {
      // Already freed.
    }
    this.wasmDecoder = null;
    this.pending = [];
    for (const source of this.decoded.splice(0)) {
      try {
        source.stop();
      } catch {
        // Already finished.
      }
    }
    try {
      this.gain?.disconnect();
    } catch {
      // Not connected.
    }
    this.gain = null;
    const context = this.context;
    this.context = null;
    if (context && this.ownsContext) {
      void context.close().catch(() => {
        // Already closed.
      });
    }
  }

  private async startPlayback(): Promise<void> {
    let context = this.options.audioContext;
    if (!context) {
      if (typeof AudioContext === "undefined") {
        throw new AudioUnsupportedError("此浏览器不支持 Web Audio 播放");
      }
      context = new AudioContext({ sampleRate: 48_000, latencyHint: "interactive" });
    }
    this.context = context;
    if ((context.state as string) === "closed") {
      // A closed context can never resume; let the controller discard it and
      // recreate one inside the next user gesture.
      throw new AudioBlockedError("音频上下文已关闭");
    }
    this.gain = context.createGain();
    this.gain.connect(context.destination);
    if ((context.state as string) !== "running") {
      try {
        // Safari reports "interrupted" at runtime (not in the TS type); a
        // resume attempt is the same as for "suspended".
        await withTimeout(context.resume(), 500);
      } catch {
        // Autoplay policy or a still-suspended context; caller decides.
      }
    }
    if (this.closed) throw new Error("音频流已停止");
    if ((context.state as string) !== "running") {
      throw new AudioBlockedError();
    }

    if (typeof AudioDecoder !== "undefined") {
      const decoder = new AudioDecoder({
        output: (frame) => this.enqueue(frame),
        error: (error) => this.options.onError?.(`Opus 解码失败：${error.message}`),
      });
      try {
        decoder.configure({
          codec: "opus",
          sampleRate: 48_000,
          numberOfChannels: this.channels,
        });
      } catch (error) {
        try {
          decoder.close();
        } catch {
          // Already closed.
        }
        throw new AudioUnsupportedError(
          `Opus 解码器初始化失败：${
            error instanceof Error ? error.message : String(error)
          }`,
        );
      }
      this.decoder = decoder;
      return;
    }

    // Safari (notably iOS) has no WebCodecs AudioDecoder. Fall back to the
    // libopus WASM build, which can decode the same 20 ms packets on any
    // browser that supports WebAssembly.
    try {
      const { OpusDecoder } = await import("opus-decoder");
      const decoder = new OpusDecoder({ sampleRate: 48_000, channels: this.channels });
      await decoder.ready;
      if (this.closed) {
        decoder.free();
        throw new Error("音频流已停止");
      }
      this.wasmDecoder = decoder;
    } catch (error) {
      if (error instanceof AudioUnsupportedError) throw error;
      throw new AudioUnsupportedError(
        `此浏览器不支持 WebCodecs，Opus 回退解码器加载失败：${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
  }

  private enqueue(frame: AudioData): void {
    if (!this.context || !this.gain) {
      frame.close();
      return;
    }
    const planes: Float32Array[] = [];
    const rate = frame.sampleRate;
    const frameCount = frame.numberOfFrames;
    for (let plane = 0; plane < frame.numberOfChannels; plane += 1) {
      const samples = new Float32Array(frameCount);
      frame.copyTo(samples, { planeIndex: plane, format: "f32-planar" });
      planes.push(samples);
    }
    frame.close();
    this.queueSamples(planes, rate);
  }

  private queueSamples(planes: Float32Array[], sampleRate: number): void {
    const context = this.context;
    const channels = Math.min(planes.length, this.channels);
    if (!context || planes.length === 0 || channels === 0) return;
    const frameCount = planes[0].length;
    // Copy out of the decoder's buffers: the WASM views are reused by the
    // next frame, and `copyToChannel` wants ArrayBuffer-backed views.
    const buffer = context.createBuffer(channels, frameCount, sampleRate);
    for (let channel = 0; channel < channels; channel += 1) {
      const source = planes[Math.min(channel, planes.length - 1)];
      buffer.copyToChannel(new Float32Array(source), channel);
    }

    let sum = 0;
    let count = 0;
    for (const plane of planes) {
      for (const sample of plane) sum += sample * sample;
      count += plane.length;
    }
    this.level = Math.sqrt(sum / Math.max(count, 1));

    this.pending.push(buffer);
    if (!this.startedPlaying || this.pending.length >= PREBUFFER_FRAMES) {
      this.flushPending();
    }
  }

  private flushPending(): void {
    const context = this.context;
    const gain = this.gain;
    if (!context || !gain) return;
    while (this.pending.length > 0) {
      const buffer = this.pending.shift()!;
      // The next packet missed its slot: raise the cushion so the following
      // packets have room for jitter, and fade in instead of clicking.
      const underrun =
        this.startedPlaying && this.nextStart < context.currentTime + 0.005;
      if (underrun) {
        this.underruns += 1;
        this.lead = Math.min(0.12, this.lead + 0.015);
        this.sinceUnderrun = 0;
      } else {
        this.sinceUnderrun += 1;
        // After a long clean run, give the latency back slowly.
        if (this.sinceUnderrun > 250) {
          this.lead = Math.max(0.02, this.lead - 0.002);
          this.sinceUnderrun = 250;
        }
      }
      const startAt = Math.max(this.nextStart, context.currentTime + this.lead);
      const gap = startAt - this.nextStart > FADE_IN_SECONDS;
      const source = context.createBufferSource();
      source.buffer = buffer;
      if (underrun || gap) {
        const fade = context.createGain();
        fade.gain.setValueAtTime(0, startAt);
        fade.gain.linearRampToValueAtTime(1, startAt + FADE_IN_SECONDS);
        source.connect(fade);
        fade.connect(gain);
      } else {
        source.connect(gain);
      }
      source.start(startAt);
      this.nextStart = startAt + buffer.duration;
      this.startedPlaying = true;
      this.decoded.push(source);
      source.onended = () => {
        const index = this.decoded.indexOf(source);
        if (index >= 0) this.decoded.splice(index, 1);
      };
      // Bound the queue so a stalled tab cannot grow memory without limit.
      while (this.decoded.length > MAX_QUEUED_FRAMES) {
        const oldest = this.decoded.shift();
        try {
          oldest?.stop();
        } catch {
          // Already finished.
        }
      }
    }
    if (this.nextStart < context.currentTime) this.nextStart = context.currentTime;
  }

  private onMessage(data: unknown): void {
    const rx = this.rx;
    if (!rx || this.closed) return;
    let frame: MediaFrame;
    try {
      frame = decodeMediaFrame(rx.open(asBytes(data)));
    } catch (error) {
      if (typeof data === "string") {
        this.options.onError?.(data);
        return;
      }
      this.options.onError?.(
        error instanceof Error ? error.message : String(error),
      );
      return;
    }
    if (frame.kind !== KIND_AUDIO_OPUS) return;
    this.frames += 1;
    this.bytes += frame.payload.length;
    this.lastFrameAtValue = performance.now();
    if (this.firstFrameAt === 0) this.firstFrameAt = performance.now();
    if (this.paused) return;
    if (this.decoder) {
      const timestamp = Math.round(frame.ptsMs * 1000);
      this.decoder.decode(
        new EncodedAudioChunk({
          type: "key",
          timestamp,
          duration: 20_000,
          data: frame.payload,
        }),
      );
      return;
    }
    if (!this.wasmDecoder) return;
    try {
      const decoded = this.wasmDecoder.decodeFrame(frame.payload);
      if (decoded.channelData.length > 0) {
        this.queueSamples(decoded.channelData, decoded.sampleRate);
      }
    } catch (error) {
      this.options.onError?.(
        `Opus 回退解码失败：${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }
}

function asBytes(data: unknown): Uint8Array {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (typeof data === "string") return new TextEncoder().encode(data);
  throw new Error("unexpected media frame type");
}

/** Reject when `promise` has not settled within `ms`; used for resume(). */
function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("音频上下文恢复超时")), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      },
    );
  });
}
