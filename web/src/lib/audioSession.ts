/**
 * Owns the phone's PC-audio playback state across control reconnects.
 *
 * The persisted part is only the user's intent ("this PC's audio was on").
 * The actual stream is rebuilt for every control session: the media lane keys
 * derive from that session's Noise transcript, so an old stream cannot be
 * reused after a reconnect. One controller instance owns the AudioContext and
 * the single active AudioStream, and an epoch rejects stale async results.
 */

import {
  AudioBlockedError,
  AudioStream,
  AudioUnsupportedError,
  type AudioStreamOptions,
} from "./audio";
import {
  forgetAudioIntent,
  loadAudioIntent,
  saveAudioIntent,
  type StorageLike,
} from "./audioIntent";
import { toBase64Url } from "./bytes";
import { RequestError, type AudioTicket } from "./client";

export type AudioStatus =
  | "off"
  | "waiting"
  | "starting"
  | "playing"
  | "interrupted"
  | "error";

/** Minimal client surface, so tests can fake the control lane. */
export interface AudioClient {
  readonly serverPublicKey?: Uint8Array;
  handshakeHash(): Uint8Array | null;
  requestAudio(bitrate?: number): Promise<AudioTicket>;
  stopAudio(): void;
}

/** Minimal stream surface, so tests can fake playback. */
export interface AudioStreamLike {
  start(): Promise<void>;
  stop(): void;
  readonly frameCount: number;
  readonly byteCount: number;
  readonly underrunCount: number;
  readonly coverage: number | null;
  readonly lastFrameAt: number;
}

export interface GestureTarget {
  addEventListener(
    type: string,
    listener: (event: Event) => void,
    options?: AddEventListenerOptions,
  ): void;
  removeEventListener(
    type: string,
    listener: (event: Event) => void,
    options?: EventListenerOptions,
  ): void;
}

/** Optional WebRTC audio path; the legacy WebSocket lane stays as fallback. */
export interface AudioRtcBridge {
  /** True when the host advertises RTC audio and the browser supports it. */
  available(): boolean;
  /** Ask the shared RTC session to carry audio; resolves once negotiated. */
  start(): Promise<void>;
  /** Remove audio from the shared RTC session. */
  stop(): void;
  /** Whether the RTC audio track is connected and flowing. */
  connected(): boolean;
}

export type AudioTransport = "rtc" | "ws";

export interface AudioControllerOptions {
  createStream?: (options: AudioStreamOptions) => AudioStreamLike;
  rtc?: AudioRtcBridge;
  createContext?: () => AudioContext;
  storage?: StorageLike;
  isVisible?: () => boolean;
  now?: () => number;
  /** Window-like target for the one-shot silent-resume listener. */
  gestureTarget?: GestureTarget | null;
  /** Whether an event belongs to the topbar audio toggle (ignored there). */
  isAudioControlEvent?: (event: Event) => boolean;
  onState?: (status: AudioStatus) => void;
  onTransport?: (transport: AudioTransport | null) => void;
  onError?: (message: string, automatic: boolean) => void;
}

const GESTURE_EVENTS = ["pointerdown", "touchstart", "keydown"] as const;
const RESUME_TIMEOUT_MS = 500;
const STALL_MS = 3_000;
/** Backoff for transport-level stream loss; capped at 10 s, never silent-prompted. */
const AUDIO_RETRY_DELAYS_MS = [500, 1_000, 2_000, 4_000, 8_000, 10_000] as const;

export class AudioController {
  private client: AudioClient | null = null;
  private mediaUrl = "";
  private serverKey = "default";
  private intent = false;
  private status: AudioStatus = "off";
  private context: AudioContext | null = null;
  private stream: AudioStreamLike | null = null;
  private epoch = 0;
  private starting = false;
  private restartRequested = false;
  private blocked = false;
  private gestureArmed = false;
  private disposed = false;
  private rtcActive = false;
  private rtcPending = false;
  private rtcFallback = new WeakSet<AudioClient>();
  private rtcSource: MediaStreamAudioSourceNode | null = null;
  private rtcAudioEl: HTMLAudioElement | null = null;
  private pendingRtcStream: MediaStream | null = null;
  private transport: AudioTransport | null = null;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private retryAttempts = 0;
  private readonly options: AudioControllerOptions;

  constructor(options: AudioControllerOptions = {}) {
    this.options = options;
  }

  get state(): AudioStatus {
    return this.status;
  }

  get wanted(): boolean {
    return this.intent;
  }

  /** Which transport is carrying audio right now, if any. */
  get currentTransport(): AudioTransport | null {
    return this.transport;
  }

  get usingRtc(): boolean {
    return this.rtcActive;
  }

  get frameCount(): number {
    return this.stream?.frameCount ?? 0;
  }

  get byteCount(): number {
    return this.stream?.byteCount ?? 0;
  }

  get underrunCount(): number {
    return this.stream?.underrunCount ?? 0;
  }

  get coverage(): number | null {
    return this.stream?.coverage ?? null;
  }

  /** Called on every control connection. Always stops the previous stream. */
  attach(client: AudioClient, mediaUrl: string): void {
    if (this.disposed) return;
    this.resetRetry();
    this.epoch += 1;
    this.stopStream();
    this.client = client;
    this.mediaUrl = mediaUrl;
    this.serverKey = this.keyFor(client);
    this.intent = loadAudioIntent(this.serverKey, this.options.storage);
    this.blocked = false;
    this.removeGestureListener();
    if (!this.intent) {
      this.setStatus("off");
      return;
    }
    this.setStatus("waiting");
    void this.autoStart();
  }

  /** Called when the control socket closes; keeps the context and intent. */
  detach(): void {
    this.resetRetry();
    this.epoch += 1;
    this.client = null;
    this.stopStream();
    this.blocked = false;
    this.removeGestureListener();
    this.setStatus(this.intent ? "waiting" : "off");
  }

  /** The topbar audio button: a plain intent toggle. */
  toggleFromGesture(): void {
    if (this.disposed) return;
    if (this.intent) {
      this.disable();
      return;
    }
    this.intent = true;
    this.resetRetry();
    saveAudioIntent(this.serverKey, true, this.options.storage);
    this.blocked = false;
    this.removeGestureListener();
    // Create/resume synchronously inside the click handler; begin() waits.
    const context = this.ensureContext();
    if (!context) {
      this.markBlocked();
      return;
    }
    if ((context.state as string) !== "running") {
      try {
        void context.resume().catch(() => {
          // Autoplay policy; begin() will arm the gesture fallback.
        });
      } catch {
        // Older engines throw synchronously.
      }
    }
    if (!this.client) {
      this.setStatus("waiting");
      return;
    }
    void this.begin();
  }

  /** Turn the intent off without playing / as a programmatic reset. */
  disable(): void {
    this.intent = false;
    saveAudioIntent(this.serverKey, false, this.options.storage);
    this.resetRetry();
    this.epoch += 1;
    this.stopStream();
    this.blocked = false;
    this.removeGestureListener();
    if (this.context && (this.context.state as string) !== "closed") {
      try {
        void this.context.suspend().catch(() => {
          // Already suspended/closed.
        });
      } catch {
        // Older engines.
      }
    }
    this.setStatus("off");
  }

  forgetServer(serverKey: string): void {
    if (this.serverKey === serverKey) this.disable();
    forgetAudioIntent(serverKey, this.options.storage);
  }

  /** Visible again: restart a dead/stale stream without any prompt. */
  onVisible(): void {
    if (this.disposed || !this.intent) return;
    this.clearRetry();
    if (this.rtcActive) {
      if (this.options.rtc?.connected()) return;
      this.stopStream();
    }
    const context = this.context;
    const stream = this.stream;
    if (stream && context && (context.state as string) === "running") {
      const last = stream.lastFrameAt;
      // Frames arrive every 20 ms on a live lane; 3 s of silence means the
      // media socket died even if the control lane still looks healthy. A
      // stream that has not produced its first frame yet is assumed to be
      // starting up, not stalled.
      if (last === 0 || this.now() - last < STALL_MS) return;
      // The control socket may still look alive while the media lane is dead.
      this.stopStream();
    }
    if (!this.client) {
      this.setStatus("waiting");
      return;
    }
    this.retryAttempts = 0;
    void this.begin();
  }

  onHidden(): void {
    // Background audio is allowed to keep playing; the app releases any held
    // pointer/key state separately.
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.resetRetry();
    this.epoch += 1;
    this.stopStream();
    this.removeGestureListener();
    this.client = null;
    const context = this.context;
    this.context = null;
    if (context) {
      try {
        context.onstatechange = null;
      } catch {
        // Not owned by us / already detached.
      }
      try {
        void context.close().catch(() => {
          // Already closed.
        });
      } catch {
        // Older engines.
      }
    }
    this.setStatus("off");
  }

  private async autoStart(): Promise<void> {
    if (this.disposed || !this.intent || !this.client) return;
    const context = this.ensureContext();
    if (!context) {
      this.markBlocked();
      return;
    }
    if ((context.state as string) !== "running") {
      try {
        await withTimeout(context.resume(), RESUME_TIMEOUT_MS);
      } catch {
        // Autoplay policy or interrupted context.
      }
    }
    if (this.disposed || !this.intent || !this.client) return;
    if ((context.state as string) !== "running") {
      this.markBlocked();
      return;
    }
    this.blocked = false;
    await this.begin();
  }

  private async begin(): Promise<void> {
    if (this.starting) {
      this.restartRequested = true;
      return;
    }
    if (this.disposed || !this.intent || !this.client) {
      this.setStatus(this.intent ? "waiting" : "off");
      return;
    }
    const client = this.client;
    this.starting = true;
    const epoch = ++this.epoch;
    try {
      const context = this.ensureContext();
      if (!context) {
        this.markBlocked();
        return;
      }
      if ((context.state as string) !== "running") {
        try {
          await withTimeout(context.resume(), RESUME_TIMEOUT_MS);
        } catch {
          // Handled below.
        }
      }
      if (!this.isCurrent(epoch, client)) return;
      if ((context.state as string) !== "running") {
        this.markBlocked();
        return;
      }
      this.blocked = false;
      const hash = client.handshakeHash();
      if (!hash) return;
      this.setStatus("starting");
      const rtc = this.options.rtc;
      if (rtc && !this.rtcFallback.has(client) && rtc.available()) {
        this.rtcPending = true;
        try {
          await rtc.start();
          if (!this.isCurrent(epoch, client)) return;
          this.rtcActive = true;
          this.retryAttempts = 0;
          this.setTransport("rtc");
          this.setStatus(rtc.connected() ? "playing" : "starting");
          if (this.pendingRtcStream) this.playRtcStream(this.pendingRtcStream);
          return;
        } catch (error) {
          if (!this.isCurrent(epoch, client)) return;
          this.rtcFallback.add(client);
          this.rtcActive = false;
          this.pendingRtcStream = null;
          this.stopRtcPlayback();
          this.setTransport(null);
          try {
            rtc.stop();
          } catch {
            // Control lane may be closing.
          }
          this.options.onError?.(
            error instanceof Error ? error.message : String(error),
            true,
          );
          // Fall through to the existing WebSocket audio lane.
        } finally {
          this.rtcPending = false;
        }
      }
      // Ask for music-grade quality: 96 kbps stereo. The ticket answers with
      // the clamped bitrate and the negotiated channels — a mono-only host
      // (or one without the stereo capture path) answers 1 and the stream
      // follows the ticket below.
      const ticket = await client.requestAudio(96_000);
      if (!this.isCurrent(epoch, client)) return;

      let created: AudioStreamLike | null = null;
      const create = this.options.createStream ?? ((options) => new AudioStream(options));
      const stream = create({
        url: this.mediaUrl,
        ticket: ticket.ticket,
        handshakeHash: hash,
        channels: ticket.channels,
        audioContext: context,
        ownsContext: false,
        isVisible: () => this.isVisible(),
        onState: (state) => {
          if (created && this.stream === created) this.onStreamState(state);
        },
        onError: (message) => {
          if (created && this.stream === created) this.onStreamError(message, true);
        },
      });
      created = stream;
      // Assign before start so a concurrent stop/dispose can reach it.
      this.stream = stream;
      await stream.start();
      if (!this.isCurrent(epoch, client) || this.stream !== stream) {
        if (this.stream === stream) this.stream = null;
        stream.stop();
        return;
      }
      this.retryAttempts = 0;
      this.setTransport("ws");
      this.setStatus("playing");
    } catch (error) {
      if (!this.isCurrent(epoch, client)) return;
      this.handleStartError(error);
    } finally {
      this.starting = false;
      if (this.restartRequested) {
        this.restartRequested = false;
        if (
          this.intent &&
          this.client &&
          !this.stream &&
          !this.disposed
        ) {
          void this.begin();
        }
      }
    }
  }

  /** Called by the shared RTC controller when the remote audio track arrives. */
  attachRtcTrack(stream: MediaStream): void {
    if (this.disposed || !this.intent) return;
    this.pendingRtcStream = stream;
    if (!this.rtcActive) return;
    this.playRtcStream(stream);
  }

  /** Called when the shared RTC connection reaches connected/playing. */
  onRtcConnected(): void {
    if (this.disposed || !this.intent || !this.rtcActive) return;
    if (this.status === "starting") this.setStatus("playing");
  }

  /**
   * The RTC audio path failed after it was selected (ICE failure, host stop,
   * timeout). Keep the intent and fall back to the legacy WebSocket lane.
   */
  onRtcFailure(message: string): void {
    if (!this.rtcActive && !this.rtcPending) return;
    const wasPending = this.rtcPending;
    this.rtcPending = false;
    const client = this.client;
    this.rtcActive = false;
    this.pendingRtcStream = null;
    this.stopRtcPlayback();
    this.setTransport(null);
    if (client) this.rtcFallback.add(client);
    // Invalidate an in-flight begin() that is still awaiting rtc.start(); its
    // finally block will see `restartRequested` and use the WS fallback.
    if (wasPending) this.epoch += 1;
    try {
      this.options.rtc?.stop();
    } catch {
      // Control lane may already be gone.
    }
    if (this.disposed) return;
    this.clearRetry();
    if (this.intent && this.client) {
      this.options.onError?.(message, true);
      void this.begin();
    } else {
      this.setStatus(this.intent ? "waiting" : "off");
    }
  }

  private handleStartError(error: unknown): void {
    if (error instanceof AudioBlockedError) {
      // start() may already have opened the media socket; close it before
      // waiting for a user gesture.
      this.clearRetry();
      this.stopStream();
      this.markBlocked();
      return;
    }
    if (error instanceof AudioUnsupportedError) {
      this.clearRetry();
      this.stopStream();
      this.setStatus("error");
      this.options.onError?.(error.message, true);
      return;
    }
    if (error instanceof RequestError) {
      if (error.code === "permission" || error.code === "audio_unavailable") {
        this.resetRetry();
        this.intent = false;
        saveAudioIntent(this.serverKey, false, this.options.storage);
        this.stopStream();
        this.setStatus("off");
        this.options.onError?.(error.message, false);
        return;
      }
    }
    // Transient transport/ticket failure: keep the intent and retry with a
    // bounded backoff while the control session is still alive.
    this.stopStream();
    this.setStatus(this.intent ? "waiting" : "off");
    this.options.onError?.(
      error instanceof Error ? error.message : String(error),
      true,
    );
    this.scheduleRetry();
  }

  private onStreamState(state: "connecting" | "playing" | "paused" | "closed"): void {
    if (this.disposed) return;
    if (state === "closed") {
      this.stream = null;
      this.setStatus(this.intent ? "interrupted" : "off");
      if (this.intent && this.client && !this.blocked) this.scheduleRetry();
      return;
    }
    if (state === "connecting") {
      if (this.status !== "playing") this.setStatus("starting");
      return;
    }
    if (state === "playing") {
      this.retryAttempts = 0;
      this.setStatus("playing");
    }
  }

  private onStreamError(message: string, automatic: boolean): void {
    if (this.disposed) return;
    this.stopStream();
    this.setStatus("error");
    this.options.onError?.(message, automatic);
    if (automatic && this.intent && this.client && !this.blocked) this.scheduleRetry();
  }

  private clearRetry(): void {
    if (this.retryTimer) {
      clearTimeout(this.retryTimer);
      this.retryTimer = null;
    }
  }

  private resetRetry(): void {
    this.clearRetry();
    this.retryAttempts = 0;
  }

  /** Schedule one transport retry, guarded by client/epoch/visibility/intent. */
  private scheduleRetry(): void {
    if (this.disposed || !this.intent || !this.client || this.blocked) return;
    if (!this.isVisible() || this.retryTimer) return;
    const client = this.client;
    const epoch = this.epoch;
    const delay =
      AUDIO_RETRY_DELAYS_MS[Math.min(this.retryAttempts, AUDIO_RETRY_DELAYS_MS.length - 1)];
    this.retryAttempts += 1;
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      if (
        this.disposed ||
        !this.intent ||
        !this.client ||
        this.client !== client ||
        this.epoch !== epoch
      ) {
        return;
      }
      if (this.blocked || !this.isVisible()) return;
      if (this.stream || this.rtcActive || this.rtcPending || this.starting) return;
      this.setStatus("waiting");
      void this.begin();
    }, delay);
  }

  private stopStream(): void {
    const stream = this.stream;
    this.stream = null;
    if (stream) {
      try {
        stream.stop();
      } catch {
        // Already closed.
      }
    }
    this.rtcActive = false;
    this.pendingRtcStream = null;
    this.stopRtcPlayback();
    this.setTransport(null);
    try {
      // Also cancels an RTC start still in flight; the bridge ignores a stop
      // when audio was never desired.
      this.options.rtc?.stop();
    } catch {
      // Control lane may already be gone.
    }
  }

  private playRtcStream(stream: MediaStream): void {
    this.stopRtcPlayback();
    const context = this.context;
    if (!context) {
      this.markBlocked();
      return;
    }
    try {
      if (typeof context.createMediaStreamSource !== "function") {
        throw new Error("AudioContext cannot play a media stream");
      }
      // Chromium does not feed a remote WebRTC audio track into WebAudio
      // until something plays the MediaStream as a media resource. Prime the
      // receiver with a muted, hidden audio element; the audible path stays
      // the AudioContext source below so autoplay and gesture handling are
      // unchanged.
      this.primeRtcAudioElement(stream);
      const source = context.createMediaStreamSource(stream);
      source.connect(context.destination);
      this.rtcSource = source;
      this.pendingRtcStream = null;
      if ((context.state as string) === "running") {
        this.setStatus("playing");
      } else {
        this.setStatus("starting");
        try {
          void context.resume().catch(() => {
            // Autoplay policy; the gesture handler will retry.
          });
        } catch {
          // Older engines.
        }
      }
    } catch (error) {
      this.onRtcFailure(error instanceof Error ? error.message : String(error));
    }
  }

  private primeRtcAudioElement(stream: MediaStream): void {
    if (typeof Audio === "undefined") return;
    try {
      const el = new Audio();
      el.muted = true;
      el.autoplay = true;
      el.style.display = "none";
      el.srcObject = stream;
      try {
        document.body?.appendChild(el);
      } catch {
        // Detached playback is enough in most engines.
      }
      this.rtcAudioEl = el;
      const started = el.play();
      if (started && typeof started.catch === "function") {
        void started.catch(() => {
          // Muted autoplay should be allowed; WebAudio still gets the track
          // once a gesture unlocks the context.
        });
      }
    } catch {
      // Best-effort priming; WebAudio remains the playback path.
    }
  }

  private stopRtcPlayback(): void {
    const source = this.rtcSource;
    this.rtcSource = null;
    if (source) {
      try {
        source.disconnect();
      } catch {
        // Already disconnected.
      }
    }
    const el = this.rtcAudioEl;
    this.rtcAudioEl = null;
    if (el) {
      try {
        el.pause();
        el.srcObject = null;
        el.remove();
      } catch {
        // Already detached.
      }
    }
  }

  private setTransport(transport: AudioTransport | null): void {
    if (this.transport === transport) return;
    this.transport = transport;
    this.options.onTransport?.(transport);
  }

  private ensureContext(): AudioContext | null {
    if (this.context) {
      if ((this.context.state as string) !== "closed") return this.context;
      this.context = null;
    }
    try {
      const context = this.options.createContext
        ? this.options.createContext()
        : typeof AudioContext === "undefined"
          ? null
          : new AudioContext({ sampleRate: 48_000, latencyHint: "interactive" });
      if (!context) return null;
      try {
        context.onstatechange = () => this.onContextState(context);
      } catch {
        // Some test doubles do not support the property.
      }
      this.context = context;
      return context;
    } catch {
      return null;
    }
  }

  private onContextState(context: AudioContext): void {
    if (this.disposed || !this.intent) return;
    if (!this.isVisible()) return;
    if ((context.state as string) !== "running") {
      this.stopStream();
      this.markBlocked();
    }
  }

  /** Unlock silently on the next user interaction; no prompt is shown. */
  private markBlocked(): void {
    this.clearRetry();
    this.blocked = true;
    if (this.context && (this.context.state as string) !== "running") {
      const context = this.context;
      this.context = null;
      try {
        context.onstatechange = null;
      } catch {
        // Test double.
      }
      try {
        void context.close().catch(() => {
          // Already closed.
        });
      } catch {
        // Older engines.
      }
    }
    this.armGestureListener();
    this.setStatus(this.intent ? "waiting" : "off");
  }

  private armGestureListener(): void {
    if (this.gestureArmed) return;
    const target = this.gestureTarget();
    if (!target) return;
    this.gestureArmed = true;
    for (const type of GESTURE_EVENTS) {
      target.addEventListener(type, this.onGesture, {
        passive: true,
        capture: true,
      });
    }
  }

  private removeGestureListener(): void {
    if (!this.gestureArmed) return;
    this.gestureArmed = false;
    const target = this.gestureTarget();
    if (!target) return;
    for (const type of GESTURE_EVENTS) {
      target.removeEventListener(type, this.onGesture, { capture: true });
    }
  }

  private readonly onGesture = (event: Event): void => {
    if (this.disposed || !this.intent || !this.blocked) return;
    if (this.isAudioControlEvent(event)) return;
    this.removeGestureListener();
    void this.resumeFromGesture();
  };

  private async resumeFromGesture(): Promise<void> {
    if (this.disposed || !this.intent) return;
    const client = this.client;
    const context = this.ensureContext();
    if (!context) {
      this.markBlocked();
      return;
    }
    if ((context.state as string) !== "running") {
      try {
        await withTimeout(context.resume(), RESUME_TIMEOUT_MS);
      } catch {
        // Still blocked.
      }
    }
    if (this.disposed || !this.intent) return;
    if ((context.state as string) !== "running") {
      this.markBlocked();
      return;
    }
    this.blocked = false;
    if (!client || this.client !== client) {
      this.setStatus("waiting");
      return;
    }
    void this.begin();
  }

  private isCurrent(epoch: number, client: AudioClient): boolean {
    return (
      !this.disposed &&
      this.intent &&
      this.client === client &&
      this.epoch === epoch
    );
  }

  private setStatus(status: AudioStatus): void {
    if (this.status === status) return;
    this.status = status;
    this.options.onState?.(status);
  }

  private keyFor(client: AudioClient): string {
    const key = client.serverPublicKey;
    return key && key.length > 0 ? toBase64Url(key) : "default";
  }

  private now(): number {
    return this.options.now
      ? this.options.now()
      : typeof performance !== "undefined"
        ? performance.now()
        : Date.now();
  }

  private isVisible(): boolean {
    return this.options.isVisible
      ? this.options.isVisible()
      : typeof document === "undefined" || document.visibilityState === "visible";
  }

  private gestureTarget(): GestureTarget | null {
    if (this.options.gestureTarget !== undefined) return this.options.gestureTarget;
    if (typeof window === "undefined") return null;
    return window as unknown as GestureTarget;
  }

  private isAudioControlEvent(event: Event): boolean {
    if (this.options.isAudioControlEvent) {
      return this.options.isAudioControlEvent(event);
    }
    const target = (event as Event & { target?: EventTarget | null }).target;
    if (!target || typeof (target as Element).closest !== "function") return false;
    return Boolean((target as Element).closest(".audio-toggle"));
  }
}

/** Reject when a promise has not settled within `ms` (resume() can hang). */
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
