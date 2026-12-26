/**
 * PC → phone screen video over the WebSocket media lane (WebRTC fallback).
 *
 * A one-shot `video_start` ticket upgrades `/ws/media?ticket=…`. Frames arrive
 * as encrypted `MediaFrame` kind 0x11 with an 8-byte width/height prefix and
 * an Annex-B H.264 access unit. The first accepted frame must be an IDR; P
 * frames before it are dropped and an IDR requested.
 *
 * WebCodecs is preferred; if unavailable, an MSE fMP4 source is used. The
 * decoded surface (a canvas or the MSE `<video>`) is handed to the UI via
 * `onSurface` and displayed directly in the VideoViewer stage. No
 * `captureStream()`/MediaStream is used: iOS Safari can render that path black.
 */

import { LaneCipher } from "./lane";
import {
  decodeMediaFrame,
  decodeVideoPayload,
  isVideoKeyframe,
  MEDIA_HEADER_LEN,
  mediaUrl as defaultMediaUrl,
} from "./media";
import {
  avc1CodecFromSps,
  avcCDecoderDescription,
  extractParameterSets,
  fmp4InitSegment,
  fmp4MediaSegment,
  splitAnnexB,
  toAvcc,
} from "./h264";

export type WsVideoPhase = "idle" | "connecting" | "starting" | "playing" | "closed" | "error";

export interface WsVideoStats {
  framesReceived: number;
  framesDecoded: number;
  framesDropped: number;
  keyframes: number;
  width: number;
  height: number;
  fps: number;
  bytesReceived: number;
  bitrateKbps: number;
  packetsLost: number;
  jitterMs: number;
}

export interface WsVideoClientLike {
  requestWsVideo(options?: {
    max_fps?: number;
    max_width?: number;
    max_height?: number;
    max_bitrate_kbps?: number;
  }): Promise<{
    ticket: string;
    codec: string;
    width: number;
    height: number;
    fps: number;
  }>;
  requestWsVideoKeyframe(): void;
  stopWsVideo(): void;
}

export interface SocketLike {
  binaryType?: string;
  readyState: number;
  send(data: ArrayBuffer | Uint8Array): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onclose: ((event: unknown) => void) | null;
  onerror: ((event: unknown) => void) | null;
}

export interface MediaSourceLike {
  addSourceBuffer(mime: string): { appendBuffer(data: Uint8Array | ArrayBuffer): void };
}

export interface DecoderConfig {
  codec: string;
  codedWidth: number;
  codedHeight: number;
  description?: Uint8Array;
}

export interface VideoFrameLike {
  displayWidth?: number;
  displayHeight?: number;
  close(): void;
}

export interface WsVideoSurface {
  element: HTMLCanvasElement | HTMLVideoElement;
  kind: "canvas" | "video";
  width: number;
  height: number;
}

export interface VideoDecoderLike {
  readonly decodeQueueSize?: number;
  configure(config: DecoderConfig): void;
  decode(data: { data: Uint8Array; keyFrame: boolean; timestamp: number }): void;
  flush(): Promise<void>;
  close(): void;
  reset?(): void;
  onconfig: ((config: { displayWidth?: number; displayHeight?: number }) => void) | null;
  onframe: ((frame: VideoFrameLike) => void) | null;
}

export interface WsVideoOptions {
  controlUrl: string;
  handshakeHash: Uint8Array;
  client: WsVideoClientLike;
  canvas?: HTMLCanvasElement | null;
  /** Direct-render surface shown by VideoViewer. `null` means no surface. */
  onSurface?: (surface: WsVideoSurface | null) => void;
  onPhase?: (phase: WsVideoPhase, detail?: string) => void;
  onStats?: (stats: WsVideoStats) => void;
  onError?: (message: string) => void;
  maxFps?: number;
  maxWidth?: number;
  maxHeight?: number;
  maxBitrateKbps?: number;
  socketFactory?: (url: string) => SocketLike;
  createDecoder?: (config: DecoderConfig, onFrame: (frame: VideoFrameLike) => void, onConfig: (config: { displayWidth?: number; displayHeight?: number }) => void, onError: (message: string) => void) => VideoDecoderLike | null;
  createMediaSource?: () => MediaSourceLike | null;
  /** Decode exclusively through MSE (<video>) instead of WebCodecs + canvas. */
  preferMse?: boolean;
  mediaUrl?: (controlUrl: string) => string;
  videoElement?: HTMLVideoElement | null;
  /** Milliseconds to wait for MediaSource `sourceopen` before failing. */
  sourceOpenTimeoutMs?: number;
}

/** Decode one encrypted media message into an access unit. Exported for tests. */
export function parseVideoMessage(
  sealed: Uint8Array,
  rx: LaneCipher,
  haveKeyframe: boolean,
): { annexB: Uint8Array; width: number; height: number; keyframe: boolean; ptsMs: number; bytes: number; seq: number } | null {
  let plain: Uint8Array;
  try {
    plain = rx.open(sealed);
  } catch {
    return null;
  }
  let frame: ReturnType<typeof decodeMediaFrame>;
  try {
    frame = decodeMediaFrame(plain);
  } catch {
    return null;
  }
  if (frame.kind !== 0x11) return null;
  const keyframe = isVideoKeyframe(frame);
  if (!haveKeyframe && !keyframe) return null;
  let decoded: ReturnType<typeof decodeVideoPayload>;
  try {
    decoded = decodeVideoPayload(frame);
  } catch {
    return null;
  }
  if (decoded.annexB.length === 0) return null;
  return {
    annexB: decoded.annexB,
    width: decoded.width,
    height: decoded.height,
    keyframe,
    ptsMs: frame.ptsMs,
    bytes: plain.length,
    seq: frame.seq,
  };
}

/** Minimal WebCodecs adapter; returns null when the browser lacks support. */
function webCodecsDecoder(
  config: DecoderConfig,
  onFrame: (frame: VideoFrameLike) => void,
  onConfig: (config: { displayWidth?: number; displayHeight?: number }) => void,
  onError: (message: string) => void,
): VideoDecoderLike | null {
  const global = globalThis as unknown as {
    VideoDecoder?: new (init: {
      output: (frame: VideoFrameLike) => void;
      error: (error: unknown) => void;
    }) => { configure(config: DecoderConfig): void; decode(chunk: unknown): void; flush(): Promise<void>; close(): void; decodeQueueSize?: number };
    EncodedVideoChunk?: new (init: {
      type: "key" | "delta";
      timestamp: number;
      data: Uint8Array;
    }) => unknown;
  };
  // Real WebCodecs needs both VideoDecoder and EncodedVideoChunk; a plain
  // object is not accepted by decode() and would throw in a loop.
  if (typeof global.VideoDecoder !== "function" || typeof global.EncodedVideoChunk !== "function") {
    return null;
  }
  const Chunk = global.EncodedVideoChunk;
  const decoder = new global.VideoDecoder({
    output: onFrame,
    error: (error) => onError(error instanceof Error ? error.message : String(error)),
  });
  try {
    decoder.configure(config);
  } catch {
    try {
      decoder.close();
    } catch {
      // ignore
    }
    return null;
  }
  // Expose the controller-facing interface: the real decoder only accepts an
  // EncodedVideoChunk instance, so wrap `decode` to construct one.
  return {
    get decodeQueueSize() { return decoder.decodeQueueSize; },
    configure: (cfg) => decoder.configure(cfg),
    decode: (input) => {
      decoder.decode(new Chunk({
        type: input.keyFrame ? "key" : "delta",
        timestamp: input.timestamp,
        data: input.data,
      }));
    },
    flush: () => decoder.flush(),
    close: () => decoder.close(),
    onconfig: onConfig,
    onframe: onFrame,
  };
}

interface MseSourceBuffer {
  appendBuffer(data: Uint8Array | ArrayBuffer): void;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
  updating?: boolean;
  onupdateend?: (() => void) | null;
  onerror?: (() => void) | null;
}

interface MseMediaSourceLike extends MediaSourceLike {
  readyState?: string;
  addSourceBuffer(mime: string): MseSourceBuffer;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
  endOfStream?(): void;
}

const KEYFRAME_REQUEST_INTERVAL_MS = 500;
/** Every MSE sample gets one 30 fps slot (3000 ticks at 90 kHz). */
const MSE_FRAME_TICKS = 3_000;
/** Keep the WebCodecs decode queue short so Safari VideoToolbox stays healthy. */
const MAX_DECODE_QUEUE = 4;
const MAX_PENDING_CHUNKS = 30;
/** Cap the canvas backing store to limit iOS WebKit compositing/tile pressure. */
const MAX_RENDER_EDGE = 1280;

export class WsVideoController {
  private ws: SocketLike | null = null;
  private rx: LaneCipher | null = null;
  private decoder: VideoDecoderLike | null = null;
  private decoderConfig: DecoderConfig | null = null;
  private objectUrl: string | null = null;
  private source: MseMediaSourceLike | null = null;
  private sourceBuffer: MseSourceBuffer | null = null;
  private appendQueue: Uint8Array[] = [];
  private appending = false;
  private sourceOpenHandler: (() => void) | null = null;
  private sourceOpenTimer: ReturnType<typeof setTimeout> | null = null;
  private bufferUpdateEnd: (() => void) | null = null;
  private bufferError: (() => void) | null = null;
  private videoEl: HTMLVideoElement | null = null;
  private ownedVideo: HTMLVideoElement | null = null;
  private canvas: HTMLCanvasElement | null = null;
  private playbackCheckHandle: number | null = null;
  private timer: ReturnType<typeof setInterval> | null = null;
  private epoch = 0;
  private stopped = false;
  private phaseValue: WsVideoPhase = "idle";
  private haveKeyframe = false;
  private lastWidth = 0;
  private lastHeight = 0;
  private lastFrameAt = 0;
  private lastKeyframeRequestAt = 0;
  private lastVideoTime: number | null = null;
  private lastTotalFrames = 0;
  private videoFrameCallbackId: number | null = null;
  private frameStatsVideo: HTMLVideoElement | null = null;
  private notifiedSurface: { element: HTMLCanvasElement | HTMLVideoElement; width: number; height: number } | null = null;
  private mediaSequence = 1;
  /** One counter for decoder errors, decode throws and draw failures. */
  private consecutiveFailures = 0;
  private decoderGeneration = 0;
  private lastSeq: number | null = null;
  private lastSpps: string | null = null;
  private preferMse = false;
  private pendingChunks: Array<{ data: Uint8Array; keyFrame: boolean; timestamp: number }> = [];
  private pumpTimer: ReturnType<typeof setTimeout> | null = null;
  private lastWebCodecsTimestamp = -1;
  private lastMseDts = -1;
  private bytesWindow = 0;
  private stats: WsVideoStats = {
    framesReceived: 0,
    framesDecoded: 0,
    framesDropped: 0,
    keyframes: 0,
    width: 0,
    height: 0,
    fps: 0,
    bytesReceived: 0,
    bitrateKbps: 0,
    packetsLost: 0,
    jitterMs: 0,
  };

  constructor(private readonly options: WsVideoOptions) {}

  get currentPhase(): WsVideoPhase {
    return this.phaseValue;
  }

  private phase(value: WsVideoPhase, detail?: string): void {
    this.phaseValue = value;
    this.options.onPhase?.(value, detail);
  }

  /** Terminal failure: tear everything down and leave the UI in `error`. */
  private fail(message: string): void {
    if (this.stopped) return;
    this.stop("failed");
    // `stop` emits `closed`; override with a terminal error phase so the UI
    // never stays stuck on "starting".
    this.phase("error", message);
    this.options.onError?.(message);
  }

  private emitStats(): void {
    if (this.bytesWindow > 0) {
      this.stats.bitrateKbps = Math.round((this.bytesWindow * 8) / 1_000);
      this.bytesWindow = 0;
    }
    this.options.onStats?.({ ...this.stats });
  }

  private requestKeyframe(force = false): void {
    const now = Date.now();
    if (!force && now - this.lastKeyframeRequestAt < KEYFRAME_REQUEST_INTERVAL_MS) return;
    this.lastKeyframeRequestAt = now;
    this.options.client.requestWsVideoKeyframe();
  }

  async start(): Promise<void> {
    const epoch = ++this.epoch;
    this.stopped = false;
    this.haveKeyframe = false;
    this.consecutiveFailures = 0;
    this.preferMse = this.options.preferMse === true;
    this.lastSeq = null;
    this.lastSpps = null;
    this.lastWebCodecsTimestamp = -1;
    this.lastMseDts = -1;
    this.lastVideoTime = null;
    this.lastTotalFrames = 0;
    this.lastFrameAt = 0;
    this.phase("connecting");
    try {
      const ticket = await this.options.client.requestWsVideo({
        max_fps: this.options.maxFps,
        max_width: this.options.maxWidth,
        max_height: this.options.maxHeight,
        max_bitrate_kbps: this.options.maxBitrateKbps,
      });
      if (epoch !== this.epoch || this.stopped) return;
      this.phase("starting");
      const url = (this.options.mediaUrl ?? defaultMediaUrl)(this.options.controlUrl);
      const withTicket = new URL(url);
      withTicket.searchParams.set("ticket", ticket.ticket);
      const factory =
        this.options.socketFactory ??
        ((value: string) => new WebSocket(value) as unknown as SocketLike);
      const ws = factory(withTicket.toString());
      this.ws = ws;
      ws.binaryType = "arraybuffer";
      this.rx = LaneCipher.forPeer(this.options.handshakeHash, "media", "i2r").rx;
      ws.onmessage = (event) => this.onMessage(event.data, epoch);
      const runtimeError = () => {
        if (!this.stopped && epoch === this.epoch) this.stop("transport_error");
      };
      ws.onerror = runtimeError;
      ws.onclose = () => {
        if (!this.stopped && epoch === this.epoch) this.stop("server_closed");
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
          reject(new Error("无法打开视频连接"));
        };
      });
      // Restore the runtime handler after opening so later errors still stop us.
      ws.onerror = runtimeError;
      if (epoch !== this.epoch || this.stopped) return;
      this.timer = setInterval(() => this.emitStats(), 1_000);
    } catch (cause) {
      // A stop/reset/replacement invalidates this start: its late ticket
      // timeout must not surface as a fresh video error on the new session.
      if (epoch !== this.epoch || this.stopped) return;
      const message = cause instanceof Error ? cause.message : String(cause);
      this.stop(message);
      this.phase("error", message);
      this.options.onError?.(message);
      throw cause;
    }
  }

  private onMessage(data: unknown, epoch: number): void {
    if (this.stopped || epoch !== this.epoch || !this.rx) return;
    let bytes: Uint8Array;
    if (data instanceof ArrayBuffer) bytes = new Uint8Array(data);
    else if (data && typeof (data as { byteLength: number }).byteLength === "number") {
      bytes = new Uint8Array(data as ArrayBuffer);
    } else return;
    const parsed = parseVideoMessage(bytes, this.rx, this.haveKeyframe);
    if (!parsed) {
      this.stats.framesDropped++;
      if (this.haveKeyframe) this.resetStreamAfterGap();
      else this.requestKeyframe();
      return;
    }
    this.stats.framesReceived++;
    this.stats.bytesReceived += parsed.bytes;
    this.bytesWindow += parsed.bytes;
    if (parsed.keyframe) this.stats.keyframes++;
    // Strict sequence check: an IDR is self-contained and may arrive with a
    // non-contiguous seq, but a P frame must follow the accepted frame exactly.
    if (this.haveKeyframe && !parsed.keyframe && this.lastSeq !== null &&
        parsed.seq !== ((this.lastSeq + 1) >>> 0)) {
      this.stats.framesDropped++;
      this.resetStreamAfterGap();
      return;
    }
    // A keyframe whose SPS/PPS changed must reconfigure even at the same size.
    let paramsChanged = false;
    if (parsed.keyframe) {
      const { sps: newSps, pps: newPps } = extractParameterSets(splitAnnexB(parsed.annexB));
      if (newSps && newPps) {
        const key = `${Array.from(newSps).join(",")}|${Array.from(newPps).join(",")}`;
        paramsChanged = this.lastSpps !== null && this.lastSpps !== key;
      }
    }
    if (!this.haveKeyframe || paramsChanged || parsed.width !== this.lastWidth || parsed.height !== this.lastHeight) {
      if (!parsed.keyframe && this.haveKeyframe) {
        this.stats.framesDropped++;
        this.resetStreamAfterGap();
        return;
      }
      this.lastWidth = parsed.width;
      this.lastHeight = parsed.height;
      this.stats.width = parsed.width;
      this.stats.height = parsed.height;
      this.haveKeyframe = true;
      this.lastSeq = parsed.seq;
      this.configureDecoder(parsed);
      if (!this.decoder && !this.source) return;
    } else {
      this.lastSeq = parsed.seq;
    }
    this.decode(parsed);
  }

  /** A corrupt frame or sequence gap invalidates the reference chain. */
  private resetStreamAfterGap(): void {
    this.haveKeyframe = false;
    this.lastSeq = null;
    this.closeDecoder();
    this.requestKeyframe(true);
  }

  private closeDecoder(): void {
    this.decoderGeneration++;
    this.clearPendingChunks();
    if (!this.decoder) return;
    const decoder = this.decoder;
    this.decoder = null;
    this.decoderConfig = null;
    try {
      decoder.close();
    } catch {
      // ignore
    }
  }

  private configureDecoder(parsed: NonNullable<ReturnType<typeof parseVideoMessage>>): void {
    this.closeDecoder();
    // Only tear down an MSE source. A WebCodecs resolution change reuses the
    // same canvas; tearing it down would detach the visible surface.
    if (this.source) this.teardownMediaSource();
    const nalus = splitAnnexB(parsed.annexB);
    const { sps, pps } = extractParameterSets(nalus);
    if (!sps || !pps) {
      this.haveKeyframe = false;
      this.requestKeyframe(true);
      return;
    }
    const description = avcCDecoderDescription(sps, pps);
    const codec = avc1CodecFromSps(sps);
    const spsKey = `${Array.from(sps).join(",")}|${Array.from(pps).join(",")}`;
    this.lastSpps = spsKey;
    const config: DecoderConfig = {
      codec,
      codedWidth: parsed.width,
      codedHeight: parsed.height,
      description,
    };
    // Only `preferMse` (a platform policy or a permanent downgrade) skips
    // WebCodecs. A changed SPS/PPS still uses WebCodecs, just with a fresh
    // decoder carrying the new avcC; `closeDecoder()` above already retired
    // the old generation.
    let decoder = this.preferMse ? null : this.createDecoder(config, this.decoderGeneration);
    if (!decoder) {
      // WebCodecs unavailable (or permanently downgraded) → MSE fallback with
      // the new description and width/height.
      if (this.setupMediaSource(codec, description, parsed)) return;
      // `preferMse` is only a preference (e.g. iOS prefers MSE to avoid the
      // WebKit canvas draw path). A browser without MSE constructors (iPhone
      // Safari before iOS 17.1 has VideoDecoder but no ManagedMediaSource)
      // must still be allowed to use WebCodecs instead of failing here.
      if (this.preferMse && this.options.preferMse === true) {
        this.preferMse = false;
        decoder = this.createDecoder(config, this.decoderGeneration);
      }
      if (!decoder) {
        this.haveKeyframe = false;
        this.fail("当前浏览器不支持 H.264 解码");
        return;
      }
    }
    this.decoder = decoder;
    this.decoderConfig = config;
    // No MediaSource was set up on the WebCodecs path; avoid tearing down the
    // canvas surface that may already exist from a previous resolution.
    if (this.source) this.teardownMediaSource();
  }

  /** Create a generation-scoped WebCodecs decoder wrapper. */
  private createDecoder(config: DecoderConfig, generation: number): VideoDecoderLike | null {
    const create =
      this.options.createDecoder ??
      ((cfg, onFrame, onConfig, onError) => webCodecsDecoder(cfg, onFrame, onConfig, onError));
    const decoder = create(
      config,
      (frame) => this.onFrame(frame, generation),
      (cfg) => {
        if (generation !== this.decoderGeneration || this.stopped) return;
        if (cfg.displayWidth) this.stats.width = cfg.displayWidth;
        if (cfg.displayHeight) this.stats.height = cfg.displayHeight;
      },
      (message) => this.onDecoderError(message, generation),
    );
    return decoder;
  }

  /** Immediate decoder error: never surface as a global banner before the threshold. */
  private onDecoderError(message: string, generation: number): void {
    if (this.stopped || generation !== this.decoderGeneration) return;
    this.noteFailure(message);
  }

  /** After 3 consecutive failures, permanently switch to MSE when available. */
  private downgradeToMse(message: string): void {
    this.closeDecoder();
    this.consecutiveFailures = 0;
    this.haveKeyframe = false;
    this.lastSeq = null;
    const canMse =
      typeof this.options.createMediaSource === "function" &&
      typeof URL !== "undefined" &&
      typeof URL.createObjectURL === "function";
    if (canMse) {
      this.preferMse = true;
      this.requestKeyframe(true);
      return;
    }
    this.fail(message);
  }

  /** Wire a MediaSource/ManagedMediaSource to a visible <video> surface. */
  private setupMediaSource(
    codec: string,
    description: Uint8Array,
    parsed: NonNullable<ReturnType<typeof parseVideoMessage>>,
  ): boolean {
    const create = this.options.createMediaSource;
    if (!create || typeof URL === "undefined" || !URL.createObjectURL) return false;
    const source = create() as MseMediaSourceLike | null;
    if (!source) return false;
    const video = this.options.videoElement ?? this.createSurfaceVideo();
    if (!video) return false;
    const mime = `video/mp4; codecs="${codec}"`;

    this.source = source;
    this.videoEl = video;
    this.sourceBuffer = null;
    this.appendQueue = [fmp4InitSegment(description, parsed.width, parsed.height)];
    this.appending = false;
    // A fresh source starts at tick 0 even if WebCodecs was playing for
    // seconds before the downgrade.
    this.lastMseDts = -1;
    this.phase("starting");

    // iOS Safari uses ManagedMediaSource: `disableRemotePlayback` belongs on
    // the <video> element, not on the MediaSource object. Set it before src.
    (video as HTMLVideoElement & { disableRemotePlayback?: boolean }).disableRemotePlayback = true;

    const onError = () => {
      if (this.stopped) return;
      this.fail("视频缓冲写入失败");
    };
    const clearSourceOpenTimer = () => {
      if (this.sourceOpenTimer) {
        clearTimeout(this.sourceOpenTimer);
        this.sourceOpenTimer = null;
      }
    };
    const open = () => {
      if (this.stopped || this.source !== source) return;
      clearSourceOpenTimer();
      if (!this.sourceBuffer) {
        let buffer: MseSourceBuffer;
        try {
          buffer = source.addSourceBuffer(mime) as MseSourceBuffer;
        } catch {
          this.fail("当前浏览器无法创建视频缓冲");
          return;
        }
        this.sourceBuffer = buffer;
        // Register each handler exactly once; do not also use onupdateend /
        // onerror properties, which would overwrite each other.
        this.bufferUpdateEnd = () => this.flushAppendQueue();
        this.bufferError = () => {
          if (!this.stopped) this.fail("视频缓冲写入失败");
        };
        buffer.addEventListener?.("updateend", this.bufferUpdateEnd);
        buffer.addEventListener?.("error", this.bufferError);
      }
      this.flushAppendQueue();
      video.play?.().catch?.(() => undefined);
    };
    this.sourceOpenHandler = open;
    source.addEventListener?.("sourceopen", open);
    const objectUrl = URL.createObjectURL(source as unknown as MediaSource);
    this.objectUrl = objectUrl;
    video.src = objectUrl;
    video.muted = true;
    video.playsInline = true;
    video.autoplay = true;
    video.play?.().catch?.(() => undefined);
    // The MSE <video> is the visible surface; VideoViewer mounts it into the
    // stage. `playing` waits for a real frame via startPlaybackCheck().
    this.emitSurface(video, parsed.width, parsed.height);
    this.startFrameStats(video);
    this.startPlaybackCheck(video);
    if (source.readyState === "open") {
      open();
    } else {
      // A source that never opens must not leave the UI stuck on "starting".
      this.sourceOpenTimer = setTimeout(() => {
        if (!this.stopped && this.source === source && !this.sourceBuffer) {
          this.fail("视频连接超时，请重试");
        }
      }, this.options.sourceOpenTimeoutMs ?? 6_000);
    }
    return true;
  }

  private createSurfaceVideo(): HTMLVideoElement | null {
    if (typeof document === "undefined") return null;
    const video = document.createElement("video");
    video.muted = true;
    video.playsInline = true;
    video.autoplay = true;
    (video as HTMLVideoElement & { disableRemotePlayback?: boolean }).disableRemotePlayback = true;
    this.ownedVideo = video;
    return video;
  }

  private ensureSurfaceCanvas(width: number, height: number): HTMLCanvasElement | null {
    if (this.canvas) return this.canvas;
    if (this.options.canvas) {
      this.canvas = this.options.canvas;
      this.canvas.width = width;
      this.canvas.height = height;
      return this.canvas;
    }
    if (typeof document === "undefined") return null;
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    this.canvas = canvas;
    return canvas;
  }

  private emitSurface(
    element: HTMLCanvasElement | HTMLVideoElement,
    width: number,
    height: number,
  ): void {
    const last = this.notifiedSurface;
    if (last && last.element === element && last.width === width && last.height === height) return;
    this.notifiedSurface = { element, width, height };
    const kind = element.tagName?.toLowerCase() === "video" ? "video" : "canvas";
    this.options.onSurface?.({ element, kind, width, height });
  }

  /** Clear the notified surface exactly once (used on stop/failure). */
  private clearSurface(): void {
    if (!this.notifiedSurface) return;
    this.notifiedSurface = null;
    this.options.onSurface?.(null);
  }

  /** Count real presented frames on the MSE <video> for the HUD stats. */
  private startFrameStats(video: HTMLVideoElement): void {
    // A new source/new resolution resets the baseline: the new video starts at
    // currentTime 0 and a fresh decode pipeline, so old values are meaningless.
    this.lastVideoTime = null;
    this.lastTotalFrames = 0;
    this.lastFrameAt = 0;
    this.frameStatsVideo = video;
    const withCallback = video as HTMLVideoElement & {
      requestVideoFrameCallback?: (cb: (now: number) => void) => number;
      cancelVideoFrameCallback?: (id: number) => void;
    };
    if (typeof withCallback.requestVideoFrameCallback === "function") {
      const onFrame = () => {
        if (this.stopped || this.frameStatsVideo !== video) return;
        this.noteDecodedFrame();
        this.videoFrameCallbackId = withCallback.requestVideoFrameCallback!(onFrame);
      };
      this.videoFrameCallbackId = withCallback.requestVideoFrameCallback(onFrame);
      return;
    }
    // Fallback: getVideoPlaybackQuality().totalVideoFrames is a monotonic
    // decoded-frame count, far more accurate than a per-rAF currentTime check.
    const quality = video as HTMLVideoElement & {
      getVideoPlaybackQuality?: () => { totalVideoFrames: number };
    };
    if (typeof quality.getVideoPlaybackQuality === "function") {
      this.videoFrameCallbackId = -1; // marker: use rAF quality polling
      return;
    }
    // Last resort: currentTime with a small threshold to avoid double counting
    // within the same media frame.
    this.videoFrameCallbackId = -2;
  }

  private pollFrameStats(video: HTMLVideoElement): void {
    if (this.videoFrameCallbackId === -1) {
      const quality = video as HTMLVideoElement & {
        getVideoPlaybackQuality?: () => { totalVideoFrames: number };
      };
      const total = quality.getVideoPlaybackQuality?.().totalVideoFrames ?? 0;
      if (total > this.lastTotalFrames) {
        const added = total - this.lastTotalFrames;
        this.lastTotalFrames = total;
        for (let i = 0; i < added; i++) this.noteDecodedFrame();
      }
    } else if (this.videoFrameCallbackId === -2) {
      const time = video.currentTime;
      if (this.lastVideoTime === null || time - this.lastVideoTime >= 0.016) {
        this.lastVideoTime = time;
        this.noteDecodedFrame();
      }
    }
  }

  /** Wait for a real decoded frame (not just sourceopen) before `playing`. */
  private startPlaybackCheck(video: HTMLVideoElement): void {
    if (this.playbackCheckHandle !== null) return;
    if (typeof requestAnimationFrame !== "function") return;
    const check = () => {
      this.playbackCheckHandle = null;
      if (this.stopped || this.videoEl !== video) return;
      this.pollFrameStats(video);
      if (
        this.sourceBuffer &&
        video.readyState >= 2 &&
        video.videoWidth > 0 &&
        video.videoHeight > 0
      ) {
        if (this.phaseValue !== "playing") this.phase("playing");
        this.emitSurface(video, video.videoWidth, video.videoHeight);
        // Playback is live: stop the 60 fps probe. Frame statistics continue
        // through requestVideoFrameCallback where available.
        this.stopPlaybackCheck();
        return;
      }
      this.playbackCheckHandle = requestAnimationFrame(check);
    };
    this.playbackCheckHandle = requestAnimationFrame(check);
  }

  /** Cancel the 60 fps MSE readiness probe (called while hidden/stopping). */
  stopPlaybackCheck(): void {
    if (this.playbackCheckHandle !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(this.playbackCheckHandle);
    }
    this.playbackCheckHandle = null;
  }

  /** Restart the readiness probe when returning to the foreground early. */
  resumePlaybackCheck(): void {
    if (this.stopped || !this.source || !this.videoEl) return;
    if (this.phaseValue === "playing") return;
    this.startPlaybackCheck(this.videoEl);
  }

  private flushAppendQueue(): void {
    const buffer = this.sourceBuffer;
    if (!buffer || this.appending || this.appendQueue.length === 0) return;
    if (buffer.updating) return;
    this.appending = true;
    const data = this.appendQueue.shift()!;
    let settled = false;
    const done = () => {
      if (settled) return;
      settled = true;
      buffer.removeEventListener?.("updateend", done);
      this.appending = false;
      this.flushAppendQueue();
    };
    // Listen for this append's completion on top of the persistent handlers
    // registered in setupMediaSource; remove only our own listener afterwards.
    buffer.addEventListener?.("updateend", done);
    try {
      buffer.appendBuffer(data);
    } catch {
      buffer.removeEventListener?.("updateend", done);
      this.appending = false;
      this.fail("视频缓冲写入失败");
    }
  }

  private clearPendingChunks(): void {
    this.pendingChunks = [];
    if (this.pumpTimer) {
      clearTimeout(this.pumpTimer);
      this.pumpTimer = null;
    }
  }

  /** Feed queued chunks in strict FIFO while the decoder's queue has room. */
  private pumpDecodeQueue(): void {
    const decoder = this.decoder;
    if (!decoder || this.stopped) return;
    // Re-read decodeQueueSize every iteration: a pump that starts empty must
    // not dump all 30 pending chunks into a decoder that fills up as we go.
    while (this.pendingChunks.length > 0 && (decoder.decodeQueueSize ?? 0) < MAX_DECODE_QUEUE) {
      // The decoder may close itself on failure; stop pumping stale chunks.
      if (decoder !== this.decoder) return;
      const chunk = this.pendingChunks.shift()!;
      try {
        decoder.decode(chunk);
      } catch {
        this.noteFailure("视频解码失败，请重试");
        return;
      }
    }
    if (this.pendingChunks.length > 0 && this.pumpTimer === null && decoder === this.decoder) {
      this.pumpTimer = setTimeout(() => {
        this.pumpTimer = null;
        this.pumpDecodeQueue();
      }, 8);
    }
  }

  /** All decode/draw failures share one consecutive counter. */
  private noteFailure(message: string): void {
    this.consecutiveFailures++;
    this.closeDecoder();
    this.haveKeyframe = false;
    this.lastSeq = null;
    if (this.consecutiveFailures >= 3) {
      this.downgradeToMse(message);
      return;
    }
    this.requestKeyframe(true);
  }

  private decode(parsed: NonNullable<ReturnType<typeof parseVideoMessage>>): void {
    const nalus = splitAnnexB(parsed.annexB);
    // With an avcC description the samples must carry only slice data; SPS/PPS
    // in-band duplicates can confuse VideoToolbox on Safari.
    const slices = nalus.filter((n) => {
      const type = n.length > 0 ? n[0] & 0x1f : 0;
      return type !== 7 && type !== 8 && type !== 9;
    });
    if (slices.length === 0) {
      this.stats.framesDropped++;
      this.resetStreamAfterGap();
      return;
    }
    const avcc = toAvcc(slices);
    if (this.decoder) {
      const timestamp = this.nextWebCodecsTimestamp(parsed.ptsMs);
      // Strict FIFO: appending to the tail keeps the reference chain intact
      // even when an earlier chunk is still waiting for decoder capacity.
      this.pendingChunks.push({ data: avcc, keyFrame: parsed.keyframe, timestamp });
      if (this.pendingChunks.length > MAX_PENDING_CHUNKS) {
        this.stats.framesDropped += this.pendingChunks.length;
        this.resetStreamAfterGap();
        return;
      }
      this.pumpDecodeQueue();
    }
    if (this.source) {
      const dts = this.nextMseDts();
      this.appendQueue.push(
        fmp4MediaSegment(avcc, dts, MSE_FRAME_TICKS, this.mediaSequence++, parsed.keyframe),
      );
      this.flushAppendQueue();
    }
  }

  private nextWebCodecsTimestamp(ptsMs: number): number {
    const ts = Math.round(ptsMs * 1000);
    if (ts <= this.lastWebCodecsTimestamp) {
      this.lastWebCodecsTimestamp += 1000;
      return this.lastWebCodecsTimestamp;
    }
    this.lastWebCodecsTimestamp = ts;
    return ts;
  }

  /**
   * Keep the MSE timeline contiguous: each sample gets the next 30 fps slot.
   * Preserving sparse capture gaps would start a new buffered range with a
   * non-IDR sample, which Chromium drops, freezing the picture after a still
   * screen. Contiguous samples extend the current range instead.
   */
  private nextMseDts(): number {
    if (this.lastMseDts < 0) {
      this.lastMseDts = 0;
      return 0;
    }
    this.lastMseDts += MSE_FRAME_TICKS;
    return this.lastMseDts;
  }

  private noteDecodedFrame(): void {
    this.stats.framesDecoded++;
    const now = performance.now();
    if (this.lastFrameAt > 0 && now > this.lastFrameAt) {
      const fps = 1000 / (now - this.lastFrameAt);
      this.stats.fps = this.stats.fps > 0 ? this.stats.fps * 0.8 + fps * 0.2 : fps;
    }
    this.lastFrameAt = now;
  }

  private onFrame(frame: VideoFrameLike, generation: number): void {
    // Always release the hardware frame, even when it can no longer be used.
    const stale = this.stopped || generation !== this.decoderGeneration;
    if (!stale) this.noteDecodedFrame();
    const width = (frame.displayWidth ?? this.stats.width) | 0;
    const height = (frame.displayHeight ?? this.stats.height) | 0;
    let drawn = false;
    if (!stale && width > 0 && height > 0) {
      // Cap the backing store so iOS WebKit does not churn large GPU tiles.
      // Compute the size first: `ensureSurfaceCanvas` may size a caller-owned
      // canvas on creation, and we must never allocate 2560×1440 then shrink.
      let renderW = width;
      let renderH = height;
      if (Math.max(width, height) > MAX_RENDER_EDGE) {
        const scale = MAX_RENDER_EDGE / Math.max(width, height);
        renderW = Math.max(2, Math.round((width * scale) / 2) * 2);
        renderH = Math.max(2, Math.round((height * scale) / 2) * 2);
      }
      const canvas = this.ensureSurfaceCanvas(renderW, renderH);
      if (canvas) {
        const ctx = canvas.getContext("2d");
        const image = frame as unknown as CanvasImageSource;
        if (canvas.width !== renderW) canvas.width = renderW;
        if (canvas.height !== renderH) canvas.height = renderH;
        try {
          if (ctx) {
            ctx.drawImage(image, 0, 0, renderW, renderH);
            drawn = true;
          }
        } catch {
          // Some Safari builds cannot draw a VideoFrame directly.
        }
        if (drawn) this.emitSurface(canvas, renderW, renderH);
      }
    }
    frame.close();
    if (stale) return;
    if (!drawn) {
      this.noteFailure("视频画面绘制失败，请重试");
      return;
    }
    // Only a genuinely drawn frame clears the consecutive failure counter.
    this.consecutiveFailures = 0;
    // Drain queued chunks after the decoder has visually produced a frame.
    this.pumpDecodeQueue();
    if (this.phaseValue !== "playing") this.phase("playing");
  }

  private teardownMediaSource(): void {
    const source = this.source;
    const buffer = this.sourceBuffer;
    if (this.videoFrameCallbackId !== null && this.frameStatsVideo) {
      const cancel = (this.frameStatsVideo as HTMLVideoElement & {
        cancelVideoFrameCallback?: (id: number) => void;
      }).cancelVideoFrameCallback;
      if (this.videoFrameCallbackId >= 0 && typeof cancel === "function") {
        try {
          cancel.call(this.frameStatsVideo, this.videoFrameCallbackId);
        } catch {
          // ignore
        }
      }
    }
    this.videoFrameCallbackId = null;
    this.frameStatsVideo = null;
    this.lastVideoTime = null;
    this.lastTotalFrames = 0;
    this.lastFrameAt = 0;
    this.stopPlaybackCheck();
    if (this.sourceOpenTimer) {
      clearTimeout(this.sourceOpenTimer);
      this.sourceOpenTimer = null;
    }
    if (buffer) {
      if (this.bufferUpdateEnd) {
        try {
          buffer.removeEventListener?.("updateend", this.bufferUpdateEnd);
        } catch {
          // ignore
        }
      }
      if (this.bufferError) {
        try {
          buffer.removeEventListener?.("error", this.bufferError);
        } catch {
          // ignore
        }
      }
      buffer.onupdateend = null;
      buffer.onerror = null;
    }
    this.bufferUpdateEnd = null;
    this.bufferError = null;
    if (source && this.sourceOpenHandler) {
      try {
        source.removeEventListener?.("sourceopen", this.sourceOpenHandler);
      } catch {
        // ignore
      }
    }
    this.source = null;
    this.sourceBuffer = null;
    this.sourceOpenHandler = null;
    this.appendQueue = [];
    this.appending = false;
    this.lastMseDts = -1;
    if (this.objectUrl) {
      try {
        URL.revokeObjectURL(this.objectUrl);
      } catch {
        // ignore
      }
      this.objectUrl = null;
    }
    const videoToRemove = this.videoEl ?? this.ownedVideo;
    if (this.videoEl) {
      try {
        this.videoEl.pause();
        this.videoEl.removeAttribute("src");
        this.videoEl.load?.();
      } catch {
        // ignore
      }
      this.videoEl = null;
    }
    if (this.ownedVideo) {
      try {
        this.ownedVideo.pause();
        this.ownedVideo.removeAttribute("src");
        this.ownedVideo.remove?.();
      } catch {
        // ignore
      }
      this.ownedVideo = null;
    }
    // Only clear the surface when the removed MSE video is the one currently
    // shown; a WebCodecs canvas surface must stay mounted.
    if (this.notifiedSurface?.element === videoToRemove) this.clearSurface();
  }

  stop(reason = "stopped"): void {
    if (this.stopped) return;
    this.stopped = true;
    this.epoch++;
    if (this.timer) {
      clearInterval(this.timer);
      this.timer = null;
    }
    const ws = this.ws;
    this.ws = null;
    this.rx = null;
    this.closeDecoder(); // also clears pending chunks
    this.teardownMediaSource();
    if (this.canvas && this.canvas !== this.options.canvas) {
      try {
        // Release the backing store before removing to avoid large GPU buffers
        // lingering on iOS WebKit.
        this.canvas.width = 0;
        this.canvas.height = 0;
        this.canvas.remove?.();
      } catch {
        // ignore
      }
    }
    this.canvas = null;
    this.clearSurface();
    this.options.client.stopWsVideo();
    if (ws) {
      try {
        ws.close();
      } catch {
        // ignore
      }
    }
    this.phase("closed", reason);
    this.emitStats();
  }
}
