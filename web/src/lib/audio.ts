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
}

/** How many decoded frames may sit ahead of playback before we drop the oldest. */
const MAX_QUEUED_FRAMES = 12;
/** Hold the first frames so a slow start does not stutter immediately. */
const PREBUFFER_FRAMES = 3;
/** Fade in over this many seconds after an underrun or at start. */
const FADE_IN_SECONDS = 0.02;

export class AudioStream {
  private ws: SocketLike | null = null;
  private rx: LaneCipher | null = null;
  private context: AudioContext | null = null;
  private gain: GainNode | null = null;
  private paused = false;
  private level = 0;
  private closed = false;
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

  constructor(options: AudioStreamOptions) {
    this.options = options;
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
    this.options.onState?.("playing");
    // Report the frame counter once a second; per-frame UI updates are noise.
    this.ticker = setInterval(() => this.options.onLevel?.(this.level), 1_000);
  }

  setPaused(paused: boolean): void {
    this.paused = paused;
    if (this.gain) this.gain.gain.value = paused ? 0 : 1;
    this.options.onState?.(paused ? "paused" : "playing");
  }

  stop(): void {
    if (this.closed) return;
    this.closed = true;
    if (this.ticker) clearInterval(this.ticker);
    this.ticker = null;
    this.ws?.close();
    this.ws = null;
    this.rx = null;
    this.decoder?.close();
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
    void this.context?.close();
    this.context = null;
    this.gain = null;
    this.options.onState?.("closed");
  }

  private async startPlayback(): Promise<void> {
    if (typeof AudioContext === "undefined") {
      this.options.onError?.("此浏览器不支持 Web Audio 播放");
      return;
    }
    this.context =
        this.options.audioContext ??
        new AudioContext({ sampleRate: 48_000, latencyHint: "interactive" });
    this.gain = this.context.createGain();
    this.gain.connect(this.context.destination);
    if (this.context.state === "suspended") {
      try {
        await this.context.resume();
      } catch {
        // iOS can still refuse; the caller surfaces the frame counter.
      }
    }

    if (typeof AudioDecoder !== "undefined") {
      const decoder = new AudioDecoder({
        output: (frame) => this.enqueue(frame),
        error: (error) => this.options.onError?.(`Opus 解码失败：${error.message}`),
      });
      decoder.configure({ codec: "opus", sampleRate: 48_000, numberOfChannels: 1 });
      this.decoder = decoder;
      return;
    }

    // Safari (notably iOS) has no WebCodecs AudioDecoder. Fall back to the
    // libopus WASM build, which can decode the same 20 ms packets on any
    // browser that supports WebAssembly.
    try {
      const { OpusDecoder } = await import("opus-decoder");
      const decoder = new OpusDecoder({ sampleRate: 48_000, channels: 1 });
      await decoder.ready;
      if (this.closed) {
        decoder.free();
        return;
      }
      this.wasmDecoder = decoder;
    } catch (error) {
      this.options.onError?.(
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
    const samples = new Float32Array(frame.numberOfFrames);
    frame.copyTo(samples, { planeIndex: 0, format: "f32-planar" });
    const rate = frame.sampleRate;
    frame.close();
    this.queueSamples(samples, rate);
  }

  private queueSamples(samples: Float32Array, sampleRate: number): void {
    const context = this.context;
    if (!context || samples.length === 0) return;
    // Copy out of the decoder's buffer: the WASM view is reused by the next
    // frame, and `copyToChannel` wants an ArrayBuffer-backed view.
    const pcm = new Float32Array(samples.length);
    pcm.set(samples);
    const buffer = context.createBuffer(1, pcm.length, sampleRate);
    buffer.copyToChannel(pcm, 0);

    let sum = 0;
    for (const sample of pcm) sum += sample * sample;
    this.level = Math.sqrt(sum / Math.max(pcm.length, 1));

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
      const channel = decoded.channelData[0];
      if (channel) this.queueSamples(channel, decoded.sampleRate);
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
