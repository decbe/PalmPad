/**
 * Control-lane client for the PWA fallback.
 *
 * Flow: plaintext Hello → Noise XX (first pairing) or IK (known device) →
 * directional lane ciphers → AuthOk/Config → text preview/commit, pointer and
 * audio control over the encrypted lane. The same binary framing is exercised
 * by the cross-language test against the Rust server.
 */

import { blake3 } from "@noble/hashes/blake3";
import { decodeMediaFrame, type MediaFrame } from "./media";
import { encodePointer } from "./fast";
import { parseHistoryList, toHistoryItem, type HistoryItem } from "./history";
import { LaneCipher } from "./lane";
import { NoiseInitiator, type KeyPair } from "./noise";
import { decodeMessage, encodeMessage, type WireMessage } from "./wire";
import { hex, toArrayBuffer } from "./bytes";

const PROTOCOL_VERSION = 6;

/** Control-lane liveness cadence (visible foreground). */
export const PING_INTERVAL_MS = 5_000;
/** Any inbound lane frame counts as alive; no frame in this window is a half-open socket. */
export const PONG_TIMEOUT_MS = 8_000;
/** Resume/visibility idle threshold before forcing a fresh session. */
export const RESUME_IDLE_MS = 12_000;
/** Handshake steps (open → hello → XX/IK → config) must settle in this window. */
export const DEFAULT_HANDSHAKE_TIMEOUT_MS = 8_000;
/** First pairing waits for the PC user's SAS approval for up to two minutes. */
export const DEFAULT_APPROVAL_TIMEOUT_MS = 125_000;

export interface SocketLike {
  binaryType?: string;
  readyState: number;
  send(data: ArrayBuffer | Uint8Array): void;
  close(): void;
  onopen: ((event: unknown) => void) | null;
  onmessage: ((event: { data: unknown }) => void) | null;
  onerror: ((event: unknown) => void) | null;
  onclose: ((event: unknown) => void) | null;
}

export type SocketFactory = (url: string) => SocketLike;

/** A control-lane error that keeps the server's machine-readable code. */
export class RequestError extends Error {
  constructor(
    message: string,
    readonly code: string,
  ) {
    super(message);
    this.name = "RequestError";
  }
}

export interface ClientHandlers {
  onSas?: (sas: string) => void;
  onState?: (state: "connecting" | "pairing" | "connected" | "closed") => void;
  onTextResult?: (result: CommitResult & { id: string }) => void;
  onError?: (message: string) => void;
  onWarning?: (message: string) => void;
  /** Another control session replaced this one; do not auto-reconnect. */
  onSuperseded?: (message: string) => void;
  /** Every `config` push from the PC: auto_send, hud, input backend, … */
  onConfig?: (key: string, value: unknown) => void;
  onLatency?: (milliseconds: number) => void;
  onLease?: (message: string) => void;
  onApps?: (apps: AppShortcut[]) => void;
  onAppResult?: (result: { id: string; status: string }) => void;
  /** The host's sent-text history, newest first. */
  onHistory?: (entries: HistoryItem[]) => void;
  /** The PC pushed `rtc_stop` (sharing stopped, session superseded, revoked). */
  onRtcStop?: (reason: string) => void;
  /** Another device explicitly took over the phone microphone lease. */
  onMicPreempted?: (byDeviceId: string, byDeviceName: string) => void;
  /** An `asr_error` arrived outside an `asrStop` wait (while still recording). */
  onAsrError?: (error: { id: string; code: string; message: string }) => void;
}

export interface AsrResultPayload {
  id: string;
  text: string;
  language?: string | null;
}

interface PendingAsr {
  resolve: (result: AsrResultPayload) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

export interface RtcOptions {
  max_fps?: number;
  max_width?: number;
  max_height?: number;
  max_bitrate_kbps?: number;
}

/** Result of one `text_commit`, including the history row it created. */
export interface CommitResult {
  status: "inserted" | "command" | "failed";
  detail: string | null;
  /** Foreground app the host resolved, when it could name one. */
  app?: string;
  /** Host history row id and timestamp, for an optimistic list insert. */
  entryId?: number;
  at?: number;
}

export interface AppShortcut {
  id: string;
  name: string;
  /** Host icon as a small `data:image/...;base64,...` URI. */
  icon?: string;
}

/** Only image data URIs are accepted as icons; `<img>` never executes SVG script. */
const APP_ICON_URI = /^data:image\/(png|svg\+xml|webp|jpeg);base64,[\w+/]+={0,2}$/;

function appIcon(value: unknown): string | undefined {
  return typeof value === "string" && value.length <= 512 * 1024 && APP_ICON_URI.test(value)
    ? value
    : undefined;
}

export interface AudioTicket {
  ticket: string;
  sampleRate: number;
  channels: number;
  frameMs: number;
  bitrate: number;
  expiresMs: number;
}

/** One-shot ticket for the WebSocket H.264 screen-video fallback. */
export interface WsVideoTicket {
  ticket: string;
  expiresMs: number;
  codec: string;
  width: number;
  height: number;
  maxWidth: number;
  maxHeight: number;
  fps: number;
  bitrateKbps: number;
}

/** One-shot ticket for the WebSocket microphone fallback. */
export interface WsMicTicket {
  ticket: string;
  expiresMs: number;
  codec: string;
  sampleRate: number;
  channels: number;
  frameMs: number;
}

export interface Modifiers {
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
  meta?: boolean;
}

export interface UploadOptions {
  chunkSize?: number;
  onProgress?: (sent: number, total: number) => void;
  signal?: AbortSignal;
  /** Reuse a hash computed by a previous attempt; skips a full re-read. */
  hash?: string;
  /** Called with the BLAKE3 the offer uses, so a retry can cache it. */
  onHash?: (hash: string) => void;
}

export interface UploadResult {
  status: "done" | "failed";
  path: string | null;
  detail: string | null;
}

export interface SharedFile {
  name: string;
  size: number;
  modified: number;
  /** A subdirectory: list it instead of downloading it. */
  dir: boolean;
}

export interface DownloadOptions {
  onProgress?: (received: number, total: number) => void;
  signal?: AbortSignal;
  /** Folder the file lives in, relative to the share root. */
  path?: string | null;
}

export interface DownloadResult {
  status: "done" | "failed" | "cancelled";
  blob: Blob | null;
  detail: string | null;
}

export interface ConnectOptions {
  url: string;
  token?: string;
  deviceName?: string;
  identity: KeyPair;
  deviceId?: string;
  serverPublicKey?: Uint8Array;
  /**
   * First pairing over a multi-address discovery candidate: the static key the
   * announcement claimed. XX checks it before sending the initiator's static
   * key, so a stale address that now belongs to another PC is abandoned
   * without pairing with it.
   */
  expectServerKey?: Uint8Array;
  handlers?: ClientHandlers;
  socketFactory?: SocketFactory;
  /** Milliseconds to wait for the WebSocket to open; 0 disables the limit. */
  openTimeoutMs?: number;
  /** Milliseconds for handshake steps up to AuthOk; 0 disables the limit. */
  handshakeTimeoutMs?: number;
  /** Milliseconds allowed for the PC user to approve a first pairing after SAS. */
  approvalTimeoutMs?: number;
}

export interface SessionInfo {
  deviceId: string;
  serverPublicKey: Uint8Array;
  sas: string;
}

interface PendingText {
  resolve: (result: CommitResult) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

export class PalmpadClient {
  private ws: SocketLike | null = null;
  private tx: LaneCipher | null = null;
  private rx: LaneCipher | null = null;
  private handlers: ClientHandlers = {};
  private frames: Uint8Array[] = [];
  private waiters: Array<{
    resolve: (frame: Uint8Array) => void;
    reject: (error: Error) => void;
  }> = [];
  private failure: Error | null = null;
  private pendingText = new Map<string, PendingText>();
  private serverCapabilities: string[] = [];
  private requestSeq = 0;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private pingSentAt = 0;
  private pingAwaiting = false;
  /** Waiters for probeAlive(): resolved by any inbound lane frame or close. */
  private probeWaiters: Array<(alive: boolean) => void> = [];
  /** Rejections waiting on socket open/close while close() aborts a handshake. */
  private abortListeners = new Set<() => void>();
  /** Last control-lane message, for detecting a half-open socket after resume. */
  private lastReceivedAt = 0;
  private closed = false;
  private pointerSeq = 0;
  private transfers = new Map<string, TransferChannel>();
  private downloads = new Map<string, DownloadChannel>();
  private laneHash: Uint8Array | null = null;
  private audioTicket:
    | {
        resolve: (ticket: AudioTicket) => void;
        reject: (error: Error) => void;
        timer: ReturnType<typeof setTimeout>;
      }
    | null = null;
  private rtcRequests = new Map<
    string,
    {
      resolve: (sdp: string) => void;
      reject: (error: Error) => void;
      timer: ReturnType<typeof setTimeout>;
    }
  >();
  private rtcSeq = 0;
  private asrWaiters = new Map<string, PendingAsr>();
  /** WS media ticket requests, keyed by `request_id`. */
  private wsVideoRequests = new Map<string, {
    resolve: (ticket: WsVideoTicket) => void;
    reject: (error: Error) => void;
    timer: ReturnType<typeof setTimeout>;
  }>();
  private wsMicRequests = new Map<string, {
    resolve: (ticket: WsMicTicket) => void;
    reject: (error: Error) => void;
    timer: ReturnType<typeof setTimeout>;
  }>();
  private controlUrl = "";
  private wsMediaSeq = 0;

  get url(): string {
    return this.controlUrl;
  }

  get deviceId(): string | undefined {
    return this.session?.deviceId;
  }

  /** Feature advertised by the host in its `hello.capabilities`. */
  supports(feature: string): boolean {
    return this.serverCapabilities.includes(feature);
  }

  get serverPublicKey(): Uint8Array | undefined {
    return this.session?.serverPublicKey;
  }

  private session?: SessionInfo;

  async connect(options: ConnectOptions): Promise<SessionInfo> {
    this.handlers = options.handlers ?? {};
    this.closed = false;
    this.failure = null;
    this.frames = [];
    this.waiters = [];
    this.pingAwaiting = false;
    this.probeWaiters = [];
    this.abortListeners.clear();
    this.handlers.onState?.("connecting");

    const handshakeTimeoutMs =
      options.handshakeTimeoutMs ?? DEFAULT_HANDSHAKE_TIMEOUT_MS;
    const approvalTimeoutMs =
      options.approvalTimeoutMs ?? DEFAULT_APPROVAL_TIMEOUT_MS;

    const factory: SocketFactory =
      options.socketFactory ?? ((url) => new WebSocket(url) as unknown as SocketLike);

    const url = new URL(options.url);
    if (options.token) url.searchParams.set("token", options.token);
    this.controlUrl = url.toString();

    const ws = factory(url.toString());
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    ws.onmessage = (event) => {
      if (this.ws !== ws || this.closed) return;
      void this.onFrame(event.data);
    };
    ws.onerror = () => {
      if (this.ws !== ws || this.closed) return;
      this.fail(new Error("WebSocket error"));
    };
    ws.onclose = () => {
      if (this.ws !== ws || this.closed) return;
      this.handleTransportClosed(new Error("connection closed"));
    };

    await this.withTimeout(
      this.waitOpen(ws, options.openTimeoutMs ?? 3000),
      handshakeTimeoutMs,
      "连接握手超时",
    );
    this.ensureOpen();
    const handshakeDeadline = Date.now() + handshakeTimeoutMs;

    this.sendPlain({
      type: "hello",
      protocol: PROTOCOL_VERSION,
      device_id: options.deviceId ?? null,
      device_name: options.deviceName ?? "Browser",
      role: "pwa",
      capabilities: ["text", "pointer", "audio", "video", "rtc", "files", "asr", "mic", "ws_media"],
    });

    const serverHello = await this.withDeadline(
      this.nextPlain(),
      handshakeDeadline,
      "连接握手超时",
    );
    this.ensureOpen();
    if (serverHello.type !== "hello") {
      throw new Error(`expected hello, got ${String(serverHello.type)}`);
    }
    if (serverHello.protocol !== PROTOCOL_VERSION) {
      throw new Error(`server protocol ${String(serverHello.protocol)} is not supported`);
    }
    this.serverCapabilities = Array.isArray(serverHello.capabilities)
      ? serverHello.capabilities.filter(
          (value): value is string => typeof value === "string",
        )
      : [];

    // XX is the first pairing (SAS approval on the PC); IK is a reconnect
    // authenticated by the saved static key, where the PC shows no code.
    const firstPairing = !(options.deviceId && options.serverPublicKey);
    const noise = firstPairing
      ? await this.handshakeXx(options, handshakeDeadline)
      : await this.handshakeIk(options, serverHello, handshakeDeadline);
    this.ensureOpen();

    const hash = noise.handshakeHash();
    this.laneHash = hash;
    const lanes = LaneCipher.forPeer(hash, "control", "i2r");
    this.tx = lanes.tx;
    this.rx = lanes.rx;

    const sas = firstPairing ? noise.sas() : "";
    if (firstPairing) {
      this.handlers.onSas?.(sas);
      this.handlers.onState?.("pairing");
    }

    // The PC may take up to its approval timeout to answer a first pairing;
    // a paired IK reconnect must answer inside the normal handshake budget.
    const approvalDeadline = Date.now() + approvalTimeoutMs;
    const authOk = await this.withDeadline(
      this.nextLane(),
      firstPairing ? approvalDeadline : handshakeDeadline,
      firstPairing ? "配对等待超时，请重试" : "连接握手超时",
    );
    this.ensureOpen();
    const finishDeadline = Date.now() + handshakeTimeoutMs;
    if (authOk.type !== "auth_ok") {
      if (authOk.type === "error") {
        const detail = authOk.message ?? authOk.code ?? "server rejected the connection";
        throw new RequestError(String(detail), String(authOk.code ?? ""));
      }
      throw new Error(`expected auth_ok, got ${String(authOk.type)}`);
    }
    const config = await this.withDeadline(
      this.nextLane(),
      finishDeadline,
      "连接握手超时",
    );
    this.ensureOpen();
    if (config.type !== "config") {
      throw new Error(`expected config, got ${String(config.type)}`);
    }
    // The first config is normally `auto_send`, but forward every key: the
    // phone's UI must see the host-owned mode before `connect()` resolves.
    this.applyConfigMessage(config);

    const serverPublicKey =
      noise.remoteStaticKey ?? options.serverPublicKey;
    if (!serverPublicKey) throw new Error("server static key missing");

    this.session = {
      deviceId: String(authOk.device_id),
      serverPublicKey,
      sas,
    };

    this.ensureOpen();
    this.startPing();
    this.lastReceivedAt = Date.now();
    // Resolve RTC capabilities before announcing `connected`: AudioController
    // must know whether the host offers RTC audio before choosing a transport,
    // otherwise the first audio attach would always pick the legacy WS lane.
    this.sendLane({ type: "config", key: "rtc", value: "status" });
    // The server pushes `input_warning` and `control` right after `auto_send`,
    // before answering the RTC query. Consume messages by type/key instead of
    // assuming the next frame is the RTC reply, and forward every config so
    // the initial control lease state is not swallowed.
    for (;;) {
      const message = await this.withDeadline(
        this.nextLane(),
        finishDeadline,
        "连接握手超时",
      );
      this.ensureOpen();
      if (message.type === "config") {
        this.applyConfigMessage(message);
        if (message.key === "rtc") break;
        continue;
      }
      if (message.type === "error") {
        throw new RequestError(
          String(message.message ?? "server error"),
          String(message.code ?? ""),
        );
      }
      throw new Error(`expected config rtc, got ${String(message.type)}`);
    }
    // Ask for the read-only HUD facts (input backend, audio backend, HUD look).
    this.sendLane({ type: "config", key: "telemetry", value: "on" });
    // The app shortcut row is a PC-owned list; only ids and names come back.
    this.sendLane({ type: "config", key: "apps", value: "on" });
    // The PC-owned shortcut mappings ride the same config mechanism; the
    // reply (and later edits) arrive through onConfig.
    this.sendLane({ type: "config", key: "shortcuts", value: "on" });
    // Attachment support/limits are host policy; the reply enables the
    // composer picker and carries max_files/max_bytes.
    this.sendLane({ type: "config", key: "attachments", value: "on" });
    // Ask whether this PC has the local ASR engine/model ready to transcribe.
    // Older hosts do not advertise the capability and would reply with a
    // plain echo (or mishandle `asr_*`), so only ask when it is supported.
    if (this.supports("asr")) {
      this.sendLane({ type: "config", key: "asr", value: "on" });
    }
    // Recent sent-text history lives on the host; this is the first page.
    this.requestHistory(80);
    this.ensureOpen();
    this.handlers.onState?.("connected");
    void this.readLoop();
    return this.session;
  }

  preview(id: string, text: string): void {
    if (!this.tx) return;
    const message: WireMessage = {
      type: "text_preview",
      id,
      text,
    };
    this.sendLane(message);
  }

  /**
   * Commit a draft to the host. The phone always sends immediately: the old
   * manual-confirm mode was only a client-side switch and is gone.
   */
  async commit(
    id: string,
    text: string,
    attachments: string[] = [],
  ): Promise<CommitResult> {
    if (!this.tx) throw new Error("not connected");

    const existing = this.pendingText.get(id);
    if (existing) {
      clearTimeout(existing.timer);
      this.pendingText.delete(id);
    }

    const result = new Promise<CommitResult>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingText.delete(id);
        reject(new Error("text commit timed out"));
      }, 10_000);
      this.pendingText.set(id, { resolve, reject, timer });
    });

    const message: WireMessage = {
      type: "text_commit",
      id,
      text,
      auto_send: true,
    };
    // Keep text-only commits byte-identical to the pre-attachment protocol;
    // the host defaults a missing field to an empty list.
    if (attachments.length > 0) message.attachments = attachments;
    this.sendLane(message);
    return result;
  }

  private nextRequestId(prefix: string): string {
    this.requestSeq += 1;
    return `${prefix}${Date.now().toString(36)}-${this.requestSeq}`;
  }

  /** Ask for the host's recent send history (newest first). */
  requestHistory(limit = 80): void {
    this.sendRemote({ type: "config", key: "history", value: { limit } });
  }

  /** Move the PC pointer. Deltas are relative and clamped to i16. */
  move(dx: number, dy: number, buttons = 0, mods = 0): void {
    if (!this.tx) return;
    const ws = this.ws;
    if (ws && typeof ws.readyState === "number" && ws.readyState !== 1) return;
    this.pointerSeq += 1;
    this.sendLaneBytes(encodePointer(this.pointerSeq, dx, dy, buttons, mods));
  }

  scroll(delta: number, horizontal = 0): void {
    this.sendRemote({
      type: "mouse",
      action: "wheel",
      dx: 0,
      dy: 0,
      button: null,
      delta: Math.round(delta),
      hdelta: Math.round(horizontal),
    });
  }

  click(button: "left" | "right" | "middle" = "left"): void {
    this.sendRemote({
      type: "mouse",
      action: "click",
      dx: 0,
      dy: 0,
      button,
      delta: 0,
      hdelta: 0,
    });
  }

  /** Hold or release a button, e.g. for tap-drag. */
  mouseButton(button: "left" | "right" | "middle", down: boolean): void {
    this.sendRemote({
      type: "mouse",
      action: down ? "down" : "up",
      dx: 0,
      dy: 0,
      button,
      delta: 0,
      hdelta: 0,
    });
  }

  /** Pinch zoom is Ctrl+wheel, the gesture desktop apps expect. */
  zoom(steps: number): void {
    if (!this.tx || steps === 0) return;
    this.key("ctrl", {}, "down");
    this.scroll(steps, 0);
    this.key("ctrl", {}, "up");
  }

  key(
    key: string,
    mods: Modifiers = {},
    action: "press" | "down" | "up" = "press",
  ): void {
    this.sendRemote({
      type: "key",
      key,
      // The protocol carries real booleans; spreading optional modifiers over
      // the defaults would otherwise encode `undefined` as unit/nil and make
      // the server reject the whole control session.
      mods: {
        ctrl: mods.ctrl === true,
        alt: mods.alt === true,
        shift: mods.shift === true,
        meta: mods.meta === true,
      },
      action,
    });
  }

  /** Ask the PC to raise or launch one of its registered apps. */
  activateApp(id: string): void {
    this.sendRemote({ type: "app_activate", id });
  }

  /** Take over pointer/keyboard control from another device. */
  takeControl(): void {
    this.sendRemote({ type: "config", key: "control", value: "take" });
  }

  /** Give up the control lease. */
  releaseControl(): void {
    this.sendRemote({ type: "config", key: "control", value: "release" });
  }

  /**
   * Noise transcript, so other lanes (media) can derive their keys without a
   * second handshake.
   */
  handshakeHash(): Uint8Array | null {
    return this.laneHash;
  }

  /** Milliseconds since the last control-lane message; 0 before the first. */
  idleMs(now = Date.now()): number {
    return this.lastReceivedAt > 0 ? now - this.lastReceivedAt : 0;
  }

  /**
   * Close only the underlying socket so the normal `onclose` path still
   * reports `closed` and the app can reconnect. Unlike `close()`, this does
   * not mark the client as deliberately closed.
   */
  dropSocket(): void {
    try {
      this.ws?.close();
    } catch {
      // Already closing.
    }
  }

  /**
   * True while the control lane can actually transmit. `ws.close()` on a
   * half-open mobile socket moves readyState to CLOSING and web browsers
   * silently discard send() calls in that state while waiting for the close
   * handshake; treat that as disconnected instead of letting requests wait
   * for their 5 s timeout.
   */
  private isOpen(): boolean {
    const ws = this.ws;
    return (
      this.tx !== null &&
      ws !== null &&
      (typeof ws.readyState !== "number" || ws.readyState === 1)
    );
  }

  /**
   * Called when the page becomes visible again. Mobile browsers can leave a
   * WebSocket half-open across a long background period. Tear the connection
   * down synchronously (instead of only calling ws.close() and waiting for a
   * possibly delayed `onclose`) so the app immediately enters the reconnect
   * path and pending media ticket requests fail fast.
   */
  ensureAlive(maxIdleMs = RESUME_IDLE_MS, now = Date.now()): boolean {
    if (this.closed || !this.ws) return false;
    if (this.idleMs(now) > maxIdleMs) {
      this.handleTransportClosed(new Error("connection closed"));
      return true;
    }
    return false;
  }

  /**
   * Synchronously mark the transport dead (heartbeat timeout, network
   * offline/switch). Unlike `close()`, this runs the normal `closed` callback
   * so the app keeps its session/retry state.
   */
  forceDrop(error: Error = new Error("connection closed")): void {
    if (this.closed) return;
    this.handleTransportClosed(error);
  }

  /**
   * Send a timestamped ping and resolve true on any inbound control frame
   * before `timeoutMs`, or false when closed/silent. Used after online or
   * visibility changes to test a socket that may be half-open without
   * immediately rebuilding a healthy LAN session.
   */
  probeAlive(timeoutMs = 1500): Promise<boolean> {
    if (this.closed || !this.isOpen()) return Promise.resolve(false);
    return new Promise<boolean>((resolve) => {
      let settled = false;
      let timer: ReturnType<typeof setTimeout> | null = null;
      const finish = (alive: boolean): void => {
        if (settled) return;
        settled = true;
        if (timer) clearTimeout(timer);
        const index = this.probeWaiters.indexOf(finish);
        if (index >= 0) this.probeWaiters.splice(index, 1);
        resolve(alive && !this.closed);
      };
      this.probeWaiters.push(finish);
      timer = setTimeout(() => finish(false), timeoutMs);
      try {
        const now = Date.now();
        if (this.pingSentAt === 0) this.pingSentAt = now;
        this.sendLane({ type: "ping", t: now });
      } catch {
        finish(false);
      }
    });
  }

  private resolveProbe(alive: boolean): void {
    const waiters = this.probeWaiters.splice(0);
    for (const waiter of waiters) waiter(alive);
  }

  /**
   * Ask for a one-time audio ticket. The ticket upgrades `/ws/media` and the
   * server streams Opus frames (kind 0x10) of the PC's system audio.
   */
  requestAudio(bitrate = 48_000): Promise<AudioTicket> {
    if (!this.isOpen()) return Promise.reject(new Error("not connected"));
    if (this.audioTicket) {
      return Promise.reject(new Error("audio request already pending"));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.audioTicket = null;
        reject(new Error("audio request timed out"));
      }, 5_000);
      this.audioTicket = { resolve, reject, timer };
      try {
        this.sendLane({
          type: "audio_start",
          sample_rate: 48_000,
          channels: 1,
          frame_ms: 20,
          bitrate,
        });
      } catch (error) {
        clearTimeout(timer);
        this.audioTicket = null;
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  stopAudio(): void {
    this.sendRemote({ type: "audio_stop", stream: 1 });
  }

  /**
   * Voice dictation on the PC's local engine. Capture is streamed as
   * `asr_chunk` (16 kHz mono s16le in MessagePack `bin`) between `asr_start`
   * and `asr_stop`; the result arrives on the control lane.
   */
  asrStart(id: string): void {
    this.sendLane({ type: "asr_start", id });
  }

  asrChunk(id: string, data: Uint8Array): void {
    this.sendLane({ type: "asr_chunk", id, data });
  }

  asrStop(id: string, timeoutMs = 60_000): Promise<AsrResultPayload> {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    const existing = this.asrWaiters.get(id);
    if (existing) {
      clearTimeout(existing.timer);
      this.asrWaiters.delete(id);
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.asrWaiters.delete(id);
        reject(new RequestError("语音识别超时，请重试", "engine_timeout"));
      }, timeoutMs);
      const pending: PendingAsr = { resolve, reject, timer };
      this.asrWaiters.set(id, pending);
      try {
        this.sendLane({ type: "asr_stop", id });
      } catch (error) {
        clearTimeout(timer);
        this.asrWaiters.delete(id);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  asrCancel(id: string): void {
    const pending = this.asrWaiters.get(id);
    if (pending) {
      clearTimeout(pending.timer);
      this.asrWaiters.delete(id);
      pending.reject(new RequestError("cancelled", "cancelled"));
    }
    if (this.tx) {
      try {
        this.sendLane({ type: "asr_cancel", id });
      } catch {
        // The lane may have just closed.
      }
    }
  }

  /**
   * Send an SDP offer over the encrypted control lane and wait for the host's
   * sendonly answer. The WebRTC media itself is UDP and never touches this
   * WebSocket.
   */
  requestRtc(offerSdp: string, options?: RtcOptions): Promise<string> {
    if (!this.isOpen()) return Promise.reject(new Error("not connected"));
    const requestId = `rtc-${Date.now().toString(36)}-${++this.rtcSeq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.rtcRequests.delete(requestId);
        reject(new Error("rtc request timed out"));
      }, 3_000);
      this.rtcRequests.set(requestId, { resolve, reject, timer });
      try {
        this.sendLane({
          type: "rtc_offer",
          request_id: requestId,
          sdp: offerSdp,
          options: options ?? null,
        });
      } catch (error) {
        clearTimeout(timer);
        this.rtcRequests.delete(requestId);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  stopRtc(requestId?: string): void {
    this.sendRemote({ type: "rtc_stop", request_id: requestId ?? null, reason: null });
  }

  /** Request a one-shot WebSocket screen-video ticket from the host. */
  requestWsVideo(options?: RtcOptions): Promise<WsVideoTicket> {
    if (!this.isOpen()) return Promise.reject(new Error("not connected"));
    const requestId = `wsv-${Date.now().toString(36)}-${++this.wsMediaSeq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.wsVideoRequests.delete(requestId);
        reject(new Error("video request timed out"));
      }, 5_000);
      this.wsVideoRequests.set(requestId, { resolve, reject, timer });
      try {
        this.sendLane({
          type: "video_start",
          request_id: requestId,
          options: options ?? null,
        });
      } catch (error) {
        clearTimeout(timer);
        this.wsVideoRequests.delete(requestId);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  stopWsVideo(): void {
    this.sendRemote({ type: "video_stop", request_id: null });
  }

  /** Ask the host encoder for an IDR on the WebSocket video stream. */
  requestWsVideoKeyframe(): void {
    this.sendRemote({ type: "video_keyframe", request_id: null });
  }

  /** Request a one-shot WebSocket microphone ticket from the host. */
  requestWsMic(): Promise<WsMicTicket> {
    if (!this.isOpen()) return Promise.reject(new Error("not connected"));
    const requestId = `wsm-${Date.now().toString(36)}-${++this.wsMediaSeq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.wsMicRequests.delete(requestId);
        reject(new Error("mic request timed out"));
      }, 5_000);
      this.wsMicRequests.set(requestId, { resolve, reject, timer });
      try {
        this.sendLane({ type: "mic_start", request_id: requestId });
      } catch (error) {
        clearTimeout(timer);
        this.wsMicRequests.delete(requestId);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  stopWsMic(): void {
    this.sendRemote({ type: "mic_stop", request_id: null });
  }

  /** Report the browser's microphone permission for the lazy PC node gate. */
  reportMicPermission(state: "granted" | "prompt" | "denied" | "unknown"): void {
    this.sendRemote({ type: "mic_permission", state });
  }

  /** Release an active microphone lease immediately (turn off / preempted). */
  releaseMic(requestId?: string): void {
    this.sendRemote({ type: "mic_release", request_id: requestId ?? null });
  }

  private rejectWsMedia(error: Error): void {
    for (const requests of [this.wsVideoRequests, this.wsMicRequests]) {
      for (const pending of requests.values()) {
        clearTimeout(pending.timer);
        pending.reject(error);
      }
      requests.clear();
    }
  }

  private rejectRtcRequests(error: Error): void {
    for (const pending of this.rtcRequests.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.rtcRequests.clear();
  }

  /**
   * Upload a file in acknowledged chunks. The server resumes from a previous
   * partial file and verifies BLAKE3 before returning the final path.
   */
  async uploadFile(file: File, options: UploadOptions = {}): Promise<UploadResult> {
    if (!this.tx) throw new Error("not connected");
    const id = randomId();
    const chunkSize = Math.min(
      Math.max(options.chunkSize ?? 512 * 1024, 1024),
      4 * 1024 * 1024,
    );
    const total = file.size;
    const channel = new TransferChannel();
    this.transfers.set(id, channel);
    let offered = false;
    const onAbort = () => {
      try {
        if (offered) this.cancelFile(id);
      } finally {
        channel.fail(new Error("upload cancelled"));
      }
    };
    if (options.signal?.aborted) {
      this.transfers.delete(id);
      throw new Error("upload cancelled");
    }
    options.signal?.addEventListener("abort", onAbort, { once: true });

    try {
      const hash = options.hash ?? (await hashFile(file, chunkSize, options.signal));
      options.onHash?.(hash);
      if (options.signal?.aborted) throw new Error("upload cancelled");
      offered = true;
      this.sendLane({
        type: "file_offer",
        id,
        name: file.name,
        size: total,
        mime: file.type || null,
        hash,
      });

      let message = await channel.next(20_000);
      if (message.type === "file_result") return fileResult(message);
      if (message.type !== "file_accept") {
        throw new Error(`expected file_accept, got ${message.type}`);
      }
      let offset = Number(message.offset);
      if (!Number.isFinite(offset) || offset < 0 || offset > total) {
        throw new Error("server returned an invalid resume offset");
      }
      options.onProgress?.(offset, total);

      while (offset < total) {
        if (options.signal?.aborted) throw new Error("upload cancelled");
        const end = Math.min(offset + chunkSize, total);
        const data = new Uint8Array(await file.slice(offset, end).arrayBuffer());
        this.sendLane({ type: "file_chunk", id, offset, data });

        message = await channel.next(30_000);
        if (message.type === "file_result") return fileResult(message);
        if (message.type !== "file_ack") {
          throw new Error(`expected file_ack, got ${message.type}`);
        }
        offset = Number(message.offset);
        options.onProgress?.(offset, total);
      }

      this.sendLane({ type: "file_complete", id, hash });
      message = await channel.next(180_000);
      if (message.type !== "file_result") {
        throw new Error(`expected file_result, got ${message.type}`);
      }
      return fileResult(message);
    } finally {
      options.signal?.removeEventListener("abort", onAbort);
      this.transfers.delete(id);
    }
  }

  /**
   * List the files the PC shares for download. `path` selects a subdirectory
   * (relative to the share root); `null` is the root.
   */
  async listSharedFiles(path: string | null = null): Promise<SharedFile[]> {
    if (!this.tx) throw new Error("not connected");
    const channel = new TransferChannel();
    this.transfers.set(SHARED_LIST_ID, channel);
    try {
      this.sendLane({ type: "file_list", path });
      const message = await channel.next(15_000);
      if (message.type !== "file_list_result") {
        throw new Error(`expected file_list_result, got ${message.type}`);
      }
      if (typeof message.detail === "string" && message.detail) {
        throw new Error(message.detail);
      }
      const entries = Array.isArray(message.entries) ? message.entries : [];
      return entries.map((entry) => {
        const record = entry as Record<string, unknown>;
        return {
          name: String(record.name ?? ""),
          size: Number(record.size ?? 0),
          modified: Number(record.modified ?? 0),
          dir: Boolean(record.dir),
        };
      });
    } finally {
      this.transfers.delete(SHARED_LIST_ID);
    }
  }

  /**
   * Download a shared file. The server offers the size and BLAKE3, streams
   * acknowledged chunks, and the result is verified before it is returned.
   */
  async downloadFile(name: string, options: DownloadOptions = {}): Promise<DownloadResult> {
    if (!this.tx) throw new Error("not connected");
    const id = randomId();
    const channel = new DownloadChannel();
    this.downloads.set(id, channel);

    try {
      this.sendLane({ type: "file_fetch", id, name, path: options.path ?? null });

      let message = await channel.next(20_000);
      if (message.type === "file_result") return downloadResult(message, null);
      if (message.type !== "file_offer") {
        throw new Error(`expected file_offer, got ${message.type}`);
      }
      const total = Number(message.size ?? 0);
      const expectedHash = String(message.hash ?? "").toLowerCase();
      const chunks: Uint8Array[] = [];
      let received = 0;

      for (;;) {
        if (options.signal?.aborted) {
          this.sendLane({ type: "file_cancel", id });
          return { status: "cancelled", blob: null, detail: "download cancelled" };
        }
        message = await channel.next(60_000);
        if (message.type === "file_chunk") {
          const offset = Number(message.offset ?? 0);
          if (offset !== received) {
            throw new Error(`chunk offset ${offset} does not follow ${received}`);
          }
          const data = asBytes(message.data);
          chunks.push(data);
          received += data.length;
          options.onProgress?.(received, total);
          this.sendLane({ type: "file_ack", id, offset: received });
          continue;
        }
        if (message.type === "file_result") {
          if (message.status !== "done") return downloadResult(message, null);
          break;
        }
        throw new Error(`unexpected message during download: ${message.type}`);
      }

      const body = concatBytes(chunks, received);
      const actualHash = hex(blake3(body));
      if (expectedHash && actualHash !== expectedHash) {
        return {
          status: "failed",
          blob: null,
          detail: "BLAKE3 mismatch after download",
        };
      }
      const buffer = body.buffer.slice(
        body.byteOffset,
        body.byteOffset + body.byteLength,
      ) as ArrayBuffer;
      return {
        status: "done",
        blob: new Blob([buffer], { type: "application/octet-stream" }),
        detail: null,
      };
    } finally {
      this.downloads.delete(id);
    }
  }

  /** Abort an upload; the server keeps the partial file for a later resume. */
  cancelFile(id: string): void {
    if (!this.tx) return;
    this.sendLane({ type: "file_cancel", id });
    this.transfers.get(id)?.fail(new Error("upload cancelled"));
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.lastReceivedAt = 0;
    this.pingAwaiting = false;
    this.stopPing();
    const error = new Error("client closed");
    const ws = this.ws;
    this.ws = null;
    this.tx = null;
    this.rx = null;
    this.laneHash = null;
    this.fail(error);
    this.rejectPending(error);
    this.abortAuxiliary(error);
    this.frames = [];
    this.resolveProbe(false);
    // Unblock a handshake still waiting for open/close before releasing the
    // socket itself.
    const aborts = [...this.abortListeners];
    this.abortListeners.clear();
    for (const abort of aborts) {
      try {
        abort();
      } catch {
        // Best-effort.
      }
    }
    if (ws) {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onclose = null;
      try {
        ws.close();
      } catch {
        // Already closing.
      }
    }
  }

  private sendRemote(message: WireMessage): void {
    if (!this.tx) return;
    // Sends into a closing socket are silently discarded by browsers; skip
    // them instead of throwing from UI event handlers.
    const ws = this.ws;
    if (ws && typeof ws.readyState === "number" && ws.readyState !== 1) return;
    this.sendLane(message);
  }

  /**
   * Fail everything waiting on an auxiliary request. Returns true when a
   * ticket waiter was rejected: the caller then already shows the message
   * inline, so the connection-level banner must stay quiet.
   */
  private abortAuxiliary(error: Error): boolean {
    let consumed = false;
    for (const channel of this.downloads.values()) channel.fail(error);
    if (this.audioTicket) {
      clearTimeout(this.audioTicket.timer);
      const waiter = this.audioTicket;
      this.audioTicket = null;
      waiter.reject(error);
      consumed = true;
    }
    for (const channel of this.transfers.values()) channel.fail(error);
    this.rejectRtcRequests(error);
    this.rejectWsMedia(error);
    if (this.asrWaiters.size > 0) {
      for (const pending of this.asrWaiters.values()) {
        clearTimeout(pending.timer);
        pending.reject(error);
      }
      this.asrWaiters.clear();
      consumed = true;
    }
    return consumed;
  }

  private async handshakeXx(
    options: ConnectOptions,
    deadline: number,
  ): Promise<NoiseInitiator> {
    const noise = new NoiseInitiator("xx", options.identity);
    this.sendPlain({ type: "auth", message: noise.xxFirst() });
    const challenge = await this.withDeadline(
      this.nextPlain(),
      deadline,
      "连接握手超时",
    );
    this.ensureOpen();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.xxSecond(asBytes(challenge.message));
    // Verify the responder before revealing this phone's static key. A
    // discovery candidate can list several addresses; an address that now
    // belongs to a different PC must be skipped, not paired with.
    if (
      options.expectServerKey &&
      !sameBytes(noise.remoteStaticKey, options.expectServerKey)
    ) {
      throw new RequestError("server identity mismatch", "identity_mismatch");
    }
    this.sendPlain({ type: "auth", message: noise.xxThird() });
    return noise;
  }

  private async handshakeIk(
    options: ConnectOptions,
    serverHello: WireMessage,
    deadline: number,
  ): Promise<NoiseInitiator> {
    if (serverHello.type !== "hello") throw new Error("unreachable");
    const noise = new NoiseInitiator(
      "ik",
      options.identity,
      options.serverPublicKey!,
    );
    this.sendPlain({ type: "auth", message: noise.ikFirst() });
    const challenge = await this.withDeadline(
      this.nextPlain(),
      deadline,
      "连接握手超时",
    );
    this.ensureOpen();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.ikSecond(asBytes(challenge.message));
    return noise;
  }

  private async readLoop(): Promise<void> {
    for (;;) {
      if (this.closed) return;
      try {
        const message = await this.nextLane();
        if (this.closed) return;
        this.dispatch(message);
      } catch (error) {
        if (!this.closed) {
          this.handlers.onError?.(error instanceof Error ? error.message : String(error));
        }
        return;
      }
    }
  }

  private applyConfigMessage(message: WireMessage): void {
    const key = String(message.key ?? "");
    this.handlers.onConfig?.(key, message.value);
    if (key === "input_warning" && typeof message.value === "string") {
      this.handlers.onWarning?.(message.value);
    }
    if (key === "app" && message.value && typeof message.value === "object") {
      const value = message.value as Record<string, unknown>;
      this.handlers.onAppResult?.({
        id: String(value.id ?? ""),
        status: String(value.status ?? ""),
      });
    }
  }

  private dispatch(message: WireMessage): void {
    this.lastReceivedAt = Date.now();
    this.pingAwaiting = false;
    this.resolveProbe(true);
    switch (message.type) {
      case "rtc_answer": {
        const id = String(message.request_id ?? "");
        const pending = this.rtcRequests.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.rtcRequests.delete(id);
          pending.resolve(String(message.sdp ?? ""));
        }
        break;
      }
      case "rtc_error": {
        const id = String(message.request_id ?? "");
        const pending = this.rtcRequests.get(id);
        const detail = String(message.message ?? message.code ?? "rtc rejected");
        const code = String(message.code ?? "");
        if (pending) {
          clearTimeout(pending.timer);
          this.rtcRequests.delete(id);
          pending.reject(new RequestError(detail, code));
        }
        break;
      }
      case "rtc_stop":
        this.handlers.onRtcStop?.(String(message.reason ?? "stopped"));
        break;
      case "mic_preempted":
        this.handlers.onMicPreempted?.(
          String(message.by_device_id ?? ""),
          String(message.by_device_name ?? ""),
        );
        break;
      case "text_result": {
        const id = String(message.id);
        const pending = this.pendingText.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingText.delete(id);
          const status = message.status as "inserted" | "command" | "failed";
          const detail = (message.detail as string | null) ?? null;
          const entryId = Number(message.entry_id);
          const at = Number(message.at);
          const result: CommitResult = {
            status,
            detail,
            app:
              typeof message.app === "string" && message.app.length > 0
                ? message.app
                : undefined,
            entryId: Number.isFinite(entryId) ? entryId : undefined,
            at: Number.isFinite(at) && at > 0 ? at : undefined,
          };
          pending.resolve(result);
          this.handlers.onTextResult?.({ ...result, id });
        }
        break;
      }
      case "asr_result": {
        const id = String(message.id ?? "");
        const pending = this.asrWaiters.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.asrWaiters.delete(id);
          pending.resolve({
            id,
            text: String(message.text ?? ""),
            language: typeof message.language === "string" ? message.language : null,
          });
        }
        break;
      }
      case "asr_error": {
        const id = String(message.id ?? "");
        const code = String(message.code ?? "engine_error");
        const text = String(message.message ?? code);
        const pending = this.asrWaiters.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.asrWaiters.delete(id);
          pending.reject(new RequestError(text, code));
        } else {
          this.handlers.onAsrError?.({ id, code, message: text });
        }
        break;
      }
      case "audio_ticket": {
        const ticket: AudioTicket = {
          ticket: String(message.ticket ?? ""),
          sampleRate: Number(message.sample_rate ?? 48_000),
          channels: Number(message.channels ?? 1),
          frameMs: Number(message.frame_ms ?? 20),
          bitrate: Number(message.bitrate ?? 48_000),
          expiresMs: Number(message.expires_ms ?? 0),
        };
        if (this.audioTicket) {
          clearTimeout(this.audioTicket.timer);
          const waiter = this.audioTicket;
          this.audioTicket = null;
          waiter.resolve(ticket);
        }
        break;
      }
      case "video_ticket": {
        const id = String(message.request_id ?? "");
        const pending = this.wsVideoRequests.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.wsVideoRequests.delete(id);
          const ticket: WsVideoTicket = {
            ticket: String(message.ticket ?? ""),
            expiresMs: Number(message.expires_ms ?? 0),
            codec: String(message.codec ?? "avc1.42c028"),
            width: Number(message.width ?? 0),
            height: Number(message.height ?? 0),
            maxWidth: Number(message.max_width ?? 0),
            maxHeight: Number(message.max_height ?? 0),
            fps: Number(message.fps ?? 30),
            bitrateKbps: Number(message.bitrate_kbps ?? 0),
          };
          pending.resolve(ticket);
        }
        break;
      }
      case "video_error": {
        const id = String(message.request_id ?? "");
        const pending = this.wsVideoRequests.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.wsVideoRequests.delete(id);
          pending.reject(
            new RequestError(
              String(message.message ?? "video error"),
              String(message.code ?? "video_error"),
            ),
          );
        }
        break;
      }
      case "mic_ticket": {
        const id = String(message.request_id ?? "");
        const pending = this.wsMicRequests.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.wsMicRequests.delete(id);
          const ticket: WsMicTicket = {
            ticket: String(message.ticket ?? ""),
            expiresMs: Number(message.expires_ms ?? 0),
            codec: String(message.codec ?? "pcm16"),
            sampleRate: Number(message.sample_rate ?? 48_000),
            channels: Number(message.channels ?? 1),
            frameMs: Number(message.frame_ms ?? 20),
          };
          pending.resolve(ticket);
        }
        break;
      }
      case "mic_error": {
        const id = String(message.request_id ?? "");
        const pending = this.wsMicRequests.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.wsMicRequests.delete(id);
          pending.reject(
            new RequestError(
              String(message.message ?? "mic error"),
              String(message.code ?? "mic_error"),
            ),
          );
        }
        break;
      }
      case "file_accept":
      case "file_ack":
      case "file_result": {
        const id = String(message.id ?? "");
        this.transfers.get(id)?.push(message);
        this.downloads.get(id)?.push(message);
        break;
      }
      case "file_offer":
      case "file_chunk": {
        const id = String(message.id ?? "");
        this.downloads.get(id)?.push(message);
        break;
      }
      case "file_list_result":
        this.transfers.get(SHARED_LIST_ID)?.push(message);
        break;
      case "app_list": {
        const raw = Array.isArray(message.apps) ? message.apps : [];
        this.handlers.onApps?.(
          raw.map((app) => {
            const value = app as Record<string, unknown>;
            return {
              id: String(value.id ?? ""),
              name: String(value.name ?? ""),
              icon: appIcon(value.icon),
            };
          }),
        );
        break;
      }
      case "history_list": {
        this.handlers.onHistory?.(parseHistoryList(message.entries));
        break;
      }
      case "config":
        this.applyConfigMessage(message);
        break;
      case "ping": {
        // Server liveness probe over the encrypted control lane: answer with a
        // pong so /ws/control neither times out nor sends protocol pings that
        // a hidden mobile browser might stall.
        try {
          this.sendLane({ type: "pong", t: Number(message.t ?? Date.now()) });
        } catch {
          // Send failures surface through the socket error/close path.
        }
        break;
      }
      case "pong":
        if (this.pingSentAt > 0) {
          this.handlers.onLatency?.(Date.now() - this.pingSentAt);
          this.pingSentAt = 0;
        }
        break;
      case "error": {
        const text = String(message.message ?? message.code ?? "server error");
        const code = String(message.code ?? "");
        if (code === "superseded") this.handlers.onSuperseded?.(text);
        // A `lease` error means another device (or the desktop) owns control.
        // It is a control UI hint, not a transport failure: pending ASR/RTC/
        // upload waiters must stay alive.
        if (code !== "lease") {
          const error = new RequestError(text, code);
          const handledInline = this.abortAuxiliary(error);
          if (!handledInline) this.handlers.onError?.(text);
        } else {
          this.handlers.onLease?.(text);
        }
        break;
      }
      default:
        break;
    }
  }

  private startPing(): void {
    this.stopPing();
    this.pingAwaiting = false;
    this.pingTimer = setInterval(() => {
      if (!this.tx || this.closed) return;
      // Timers keep running while hidden on some platforms but message
      // delivery may be frozen; never judge liveness while hidden. The
      // visibility/pageshow handlers call `ensureAlive()` on resume.
      const visible =
        typeof document === "undefined" || document.visibilityState === "visible";
      const now = Date.now();
      if (visible) {
        if (
          this.pingAwaiting &&
          this.lastReceivedAt > 0 &&
          now - this.lastReceivedAt >= PONG_TIMEOUT_MS
        ) {
          this.forceDrop(new Error("heartbeat timeout"));
          return;
        }
        if (this.ensureAlive()) return;
      }
      this.pingSentAt = now;
      this.pingAwaiting = true;
      try {
        this.sendLane({ type: "ping", t: now });
      } catch {
        // A send failure is reported by the socket error/close path.
      }
    }, PING_INTERVAL_MS);
  }

  private stopPing(): void {
    if (this.pingTimer) clearInterval(this.pingTimer);
    this.pingTimer = null;
  }

  private sendPlain(message: WireMessage): void {
    this.ws?.send(toArrayBuffer(encodeMessage(message)));
  }

  private sendLane(message: WireMessage): void {
    this.sendLaneBytes(encodeMessage(message));
  }

  private sendLaneBytes(bytes: Uint8Array): void {
    if (!this.tx) throw new Error("lane is not ready");
    const ws = this.ws;
    if (!ws || (typeof ws.readyState === "number" && ws.readyState !== 1)) {
      throw new Error("connection closed");
    }
    try {
      ws.send(toArrayBuffer(this.tx.seal(bytes)));
    } catch (error) {
      this.fail(error instanceof Error ? error : new Error(String(error)));
      throw error;
    }
  }

  /**
   * Single teardown path for a transport that has gone away (socket close,
   * forced half-open drop on resume). Runs once and tells the app to
   * reconnect; later `onclose` events are ignored.
   */
  private handleTransportClosed(error: Error): void {
    if (this.closed) return;
    this.closed = true;
    this.lastReceivedAt = 0;
    this.pingAwaiting = false;
    this.stopPing();
    const ws = this.ws;
    this.ws = null;
    this.tx = null;
    this.rx = null;
    this.laneHash = null;
    this.fail(error);
    this.rejectPending(error);
    this.abortAuxiliary(error);
    this.frames = [];
    this.resolveProbe(false);
    const aborts = [...this.abortListeners];
    this.abortListeners.clear();
    for (const abort of aborts) {
      try {
        abort();
      } catch {
        // Best-effort.
      }
    }
    if (ws) {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onclose = null;
      try {
        ws.close();
      } catch {
        // Already closing.
      }
    }
    this.handlers.onState?.("closed");
  }

  private ensureOpen(): void {
    if (this.closed) throw new Error("client closed");
  }

  private withDeadline<T>(promise: Promise<T>, deadline: number, message: string): Promise<T> {
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      this.close();
      return Promise.reject(new Error(message));
    }
    return this.withTimeout(promise, remaining, message);
  }

  private withTimeout<T>(promise: Promise<T>, ms: number, message: string): Promise<T> {
    if (ms <= 0) {
      return promise.then((value) => {
        this.ensureOpen();
        return value;
      });
    }
    return new Promise<T>((resolve, reject) => {
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        this.close();
        reject(new Error(message));
      }, ms);
      promise.then(
        (value) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          if (this.closed) {
            reject(new Error("client closed"));
            return;
          }
          resolve(value);
        },
        (error) => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          reject(error);
        },
      );
    });
  }

  private async nextPlain(): Promise<WireMessage> {
    const message = decodeMessage(await this.nextFrame());
    if (message.type === "auth" || message.type === "auth_challenge") {
      // Pass through; handshake callers inspect it.
      return message;
    }
    if (message.type === "error") {
      throw new RequestError(
        String(message.message ?? "server error"),
        String(message.code ?? ""),
      );
    }
    return message;
  }

  private async nextLane(): Promise<WireMessage> {
    if (!this.rx) throw new Error("lane is not ready");
    const frame = await this.nextFrame();
    return decodeMessage(this.rx.open(frame));
  }

  private nextFrame(): Promise<Uint8Array> {
    if (this.frames.length > 0) return Promise.resolve(this.frames.shift()!);
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      this.waiters.push({ resolve, reject });
    });
  }

  private async onFrame(data: unknown): Promise<void> {
    let bytes: Uint8Array;
    try {
      bytes = await asFrameBytes(data);
    } catch (error) {
      this.fail(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    const waiter = this.waiters.shift();
    if (waiter) waiter.resolve(bytes);
    else this.frames.push(bytes);
  }

  private fail(error: Error): void {
    if (!this.failure) this.failure = error;
    const waiters = this.waiters.splice(0);
    for (const waiter of waiters) waiter.reject(error);
    this.rejectWsMedia(error);
  }

  private waitOpen(ws: SocketLike, timeoutMs: number): Promise<void> {
    if (ws.readyState === 1) return Promise.resolve();
    return new Promise((resolve, reject) => {
      let settled = false;
      const timer =
        timeoutMs > 0
          ? setTimeout(() => {
              if (settled) return;
              settled = true;
              try {
                ws.close();
              } catch {
                // Already closing.
              }
              reject(new Error(`连接超时（${timeoutMs}ms）`));
            }, timeoutMs)
          : null;
      const abort = (): void => finish(false);
      const finish = (opened: boolean): void => {
        if (settled) return;
        settled = true;
        this.abortListeners.delete(abort);
        if (timer) clearTimeout(timer);
        if (opened) resolve();
        else reject(new Error(this.closed ? "client closed" : "cannot open WebSocket"));
      };
      this.abortListeners.add(abort);
      const previousError = ws.onerror;
      ws.onopen = () => finish(true);
      ws.onerror = (event) => {
        previousError?.(event);
        finish(false);
      };
    });
  }

  private rejectPending(error: Error): void {
    for (const pending of this.pendingText.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingText.clear();
  }
}

const SHARED_LIST_ID = "__share_list__";

/** Queue for one download: offers, chunks and the final result. */
class DownloadChannel {
  private queue: WireMessage[] = [];
  private waiter:
    | {
        resolve: (message: WireMessage) => void;
        reject: (error: Error) => void;
      }
    | null = null;
  private failure: Error | null = null;

  push(message: WireMessage): void {
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }

  fail(error: Error): void {
    this.failure = error;
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.reject(error);
    }
  }

  next(timeoutMs: number): Promise<WireMessage> {
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift()!);
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiter = null;
        reject(new Error("download timed out"));
      }, timeoutMs);
      this.waiter = {
        resolve: (message) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      };
    });
  }
}

function downloadResult(message: WireMessage, blob: Blob | null): DownloadResult {
  const status = message.status;
  return {
    status:
      status === "done" ? "done" : status === "cancelled" ? "cancelled" : "failed",
    blob,
    detail: typeof message.detail === "string" ? message.detail : null,
  };
}

function concatBytes(parts: Uint8Array[], total: number): Uint8Array {
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

class TransferChannel {
  private queue: WireMessage[] = [];
  private waiter: {
    resolve: (message: WireMessage) => void;
    reject: (error: Error) => void;
  } | null = null;
  private failure: Error | null = null;

  push(message: WireMessage): void {
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }

  fail(error: Error): void {
    this.failure = error;
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.reject(error);
    }
  }

  next(timeoutMs: number): Promise<WireMessage> {
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift()!);
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiter = null;
        reject(new Error("transfer timed out"));
      }, timeoutMs);
      this.waiter = {
        resolve: (message) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      };
    });
  }
}

async function hashFile(
  file: File,
  blockSize: number,
  signal?: AbortSignal,
): Promise<string> {
  const hasher = blake3.create();
  for (let offset = 0; offset < file.size; offset += blockSize) {
    if (signal?.aborted) throw new Error("upload cancelled");
    const end = Math.min(offset + blockSize, file.size);
    const block = new Uint8Array(await file.slice(offset, end).arrayBuffer());
    hasher.update(block);
  }
  return Array.from(hasher.digest(), (b) => b.toString(16).padStart(2, "0")).join("");
}

function fileResult(message: WireMessage): UploadResult {
  return {
    status: message.status === "done" ? "done" : "failed",
    path: typeof message.path === "string" ? message.path : null,
    detail: typeof message.detail === "string" ? message.detail : null,
  };
}

function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

async function asFrameBytes(data: unknown): Promise<Uint8Array> {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (typeof Blob !== "undefined" && data instanceof Blob) {
    return new Uint8Array(await data.arrayBuffer());
  }
  throw new Error("unexpected WebSocket frame type");
}

function asBytes(value: unknown): Uint8Array {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  throw new Error("expected binary handshake payload");
}

/** Constant-time-ish comparison for two short public keys. */
function sameBytes(left: Uint8Array | undefined, right: Uint8Array): boolean {
  if (!left || left.length !== right.length) return false;
  let diff = 0;
  for (let index = 0; index < left.length; index += 1) {
    diff |= left[index] ^ right[index];
  }
  return diff === 0;
}