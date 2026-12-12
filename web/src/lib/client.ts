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
import {
  parseTextFieldList,
  parseTextSync,
  parseTextTarget,
  parseTextTargetValue,
} from "./textTarget";
import { LaneCipher } from "./lane";
import { NoiseInitiator, type KeyPair } from "./noise";
import { decodeMessage, encodeMessage, type WireMessage } from "./wire";
import { hex, toArrayBuffer } from "./bytes";

const PROTOCOL_VERSION = 4;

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
  /** Answer to `bindText`: whether a concrete input field is now bound. */
  onTextTarget?: (target: TextTargetResult) => void;
  /** Answer to `requestTextFields`. */
  onTextFields?: (list: TextFieldList) => void;
  /** Host-side health transition of a live text session. */
  onTextSync?: (event: TextSyncEvent) => void;
  /** The computer edited the bound field; the phone may adopt this value. */
  onTextTargetValue?: (value: TextTargetValue) => void;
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

export interface TextTargetInfo {
  app: string;
  title?: string;
  role?: string;
  label?: string;
  /** Seed value at bind time; password fields omit it. */
  value?: string;
  secure: boolean;
  /** Safe for continuous mirroring (readable, caret at end, no selection). */
  live: boolean;
  readable: boolean;
  caretAtEnd: boolean;
  hasSelection: boolean;
}

export type TextTargetState =
  | "bound"
  | "needs_focus"
  | "unsupported"
  | "busy"
  | "failed";

export interface TextTargetResult {
  request: string;
  draft: string;
  status: TextTargetState;
  liveId?: string;
  target?: TextTargetInfo;
  detail: string | null;
}

export interface TextField {
  id: string;
  role: string;
  label?: string;
  /** Short identification snippet; password fields omit it. */
  value?: string;
  focused: boolean;
  secure: boolean;
}

export interface TextFieldList {
  request: string;
  app: string;
  title?: string;
  fields: TextField[];
  detail: string | null;
}

export type TextSyncState =
  | "syncing"
  | "paused_focus"
  | "paused_caret"
  | "paused_conflict"
  | "paused_unsupported"
  | "target_lost"
  | "ended";

export interface TextSyncEvent {
  liveId: string;
  state: TextSyncState;
  detail: string | null;
}

export interface TextTargetValue {
  liveId: string;
  text: string;
  at: number;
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
  /** `opus` for the PWA, `pcm_s16le` for the mini program. */
  codec?: string;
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
  /** Optional transfer id, so the caller can cancel it via `cancelFile`. */
  id?: string;
}

export interface UploadResult {
  status: "done" | "failed";
  path: string | null;
  detail: string | null;
}

/**
 * A readable file that may live in a browser `File` or a WeChat temp path.
 * The upload path only needs name/size/type plus chunk reads.
 */
export interface FileSource {
  name: string;
  size: number;
  type?: string;
  /** Read up to `length` bytes at `offset`; shorter only at EOF. */
  read(offset: number, length: number): Promise<Uint8Array>;
}

/** Wrap a browser `File` as a `FileSource`. */
export function blobSource(file: File): FileSource {
  return {
    name: file.name,
    size: file.size,
    type: file.type,
    async read(offset: number, length: number): Promise<Uint8Array> {
      const end = Math.min(offset + length, file.size);
      return new Uint8Array(await file.slice(offset, end).arrayBuffer());
    },
  };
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
  handlers?: ClientHandlers;
  socketFactory?: SocketFactory;
  /** Milliseconds to wait for the WebSocket to open; 0 disables the limit. */
  openTimeoutMs?: number;
  /** Client role advertised in `hello`; the PWA default is unchanged. */
  role?: "phone" | "pwa" | "desktop";
  /** Capability names advertised in `hello`. */
  capabilities?: string[];
}

const DEFAULT_CAPABILITIES = ["text", "pointer", "audio", "files", "text_live_v1"];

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

interface PendingTarget {
  resolve: (target: TextTargetResult) => void;
  reject: (error: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

interface PendingFieldList {
  resolve: (list: TextFieldList) => void;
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
  private pendingTargets = new Map<string, PendingTarget>();
  private pendingFieldLists = new Map<string, PendingFieldList>();
  private serverCapabilities: string[] = [];
  private requestSeq = 0;
  private previewSeq = 0;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private pingSentAt = 0;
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

  get deviceId(): string | undefined {
    return this.session?.deviceId;
  }

  get serverPublicKey(): Uint8Array | undefined {
    return this.session?.serverPublicKey;
  }

  /** True when the host can mirror a draft into a concrete input field. */
  get supportsTextLive(): boolean {
    return this.serverCapabilities.includes("text_live_v1");
  }

  private session?: SessionInfo;

  async connect(options: ConnectOptions): Promise<SessionInfo> {
    this.handlers = options.handlers ?? {};
    this.closed = false;
    this.failure = null;
    this.frames = [];
    this.waiters = [];
    this.handlers.onState?.("connecting");

    const factory: SocketFactory =
      options.socketFactory ?? ((url) => new WebSocket(url) as unknown as SocketLike);

    const url = options.token
      ? appendQuery(options.url, "token", options.token)
      : options.url;

    const ws = factory(url);
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    ws.onmessage = (event) => {
      void this.onFrame(event.data);
    };
    ws.onerror = () => {
      this.fail(new Error("WebSocket error"));
    };
    ws.onclose = () => {
      this.fail(new Error("connection closed"));
      if (!this.closed) {
        this.closed = true;
        this.stopPing();
        const closed = new Error("connection closed");
        this.rejectPending(closed);
        this.abortAuxiliary(closed);
        this.handlers.onState?.("closed");
      }
    };

    await this.waitOpen(ws, options.openTimeoutMs ?? 3000);

    this.sendPlain({
      type: "hello",
      protocol: PROTOCOL_VERSION,
      device_id: options.deviceId ?? null,
      device_name: options.deviceName ?? "Browser",
      role: options.role ?? "pwa",
      capabilities: options.capabilities ?? DEFAULT_CAPABILITIES,
    });

    const serverHello = await this.nextPlain();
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

    const noise =
      options.deviceId && options.serverPublicKey
        ? await this.handshakeIk(options, serverHello)
        : await this.handshakeXx(options);

    const hash = noise.handshakeHash();
    this.laneHash = hash;
    const lanes = LaneCipher.forPeer(hash, "control", "i2r");
    this.tx = lanes.tx;
    this.rx = lanes.rx;

    const sas = noise.sas();
    this.handlers.onSas?.(sas);
    this.handlers.onState?.("pairing");

    const authOk = await this.nextLane();
    if (authOk.type !== "auth_ok") {
      if (authOk.type === "error") {
        const detail = authOk.message ?? authOk.code ?? "server rejected the connection";
        throw new Error(String(detail));
      }
      throw new Error(`expected auth_ok, got ${String(authOk.type)}`);
    }
    const config = await this.nextLane();
    if (config.type !== "config") {
      throw new Error(`expected config, got ${String(config.type)}`);
    }
    // The first config carries `auto_send`; dispatch it like any later push so
    // the phone's composer starts with the PC's actual setting.
    this.dispatch(config);

    const serverPublicKey =
      noise.remoteStaticKey ?? options.serverPublicKey;
    if (!serverPublicKey) throw new Error("server static key missing");

    this.session = {
      deviceId: String(authOk.device_id),
      serverPublicKey,
      sas,
    };

    this.startPing();
    this.lastReceivedAt = Date.now();
    // Ask for the read-only HUD facts (input backend, audio backend, HUD look).
    this.sendLane({ type: "config", key: "telemetry", value: "on" });
    // The app shortcut row is a PC-owned list; only ids and names come back.
    this.sendLane({ type: "config", key: "apps", value: "on" });
    // Recent sent-text history lives on the host; this is the first page.
    this.requestHistory(80);
    this.handlers.onState?.("connected");
    void this.readLoop();
    return this.session;
  }

  preview(
    id: string,
    text: string,
    options: { liveId?: string | null; composing?: boolean } = {},
  ): void {
    if (!this.tx) return;
    this.previewSeq += 1;
    const message: WireMessage = {
      type: "text_preview",
      id,
      text,
      seq: this.previewSeq,
    };
    if (options.liveId) message.live_id = options.liveId;
    if (options.composing === true) message.composing = true;
    this.sendLane(message);
  }

  async commit(
    id: string,
    text: string,
    autoSend: boolean,
    options: { liveId?: string | null; force?: boolean } = {},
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

    this.sendLane({
      type: "text_commit",
      id,
      text,
      auto_send: autoSend,
      live_id: options.liveId ?? null,
      force: options.force === true,
    });
    return result;
  }

  /**
   * Ask the host to bind a live target: the focused field by default, or a
   * field handle from a recent `requestTextFields()`.
   */
  bindText(draft: string, field?: string | null): Promise<TextTargetResult> {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (!this.supportsTextLive) {
      return Promise.reject(new Error("the host does not support live text"));
    }
    const request = this.nextRequestId("B");
    return new Promise<TextTargetResult>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingTargets.delete(request);
        reject(new Error("text bind timed out"));
      }, 12_000);
      this.pendingTargets.set(request, { resolve, reject, timer });
      this.sendLane({
        type: "text_bind",
        request,
        draft,
        field: field ?? null,
      });
    });
  }

  /** List the editable fields of the focused window (needs the fields scope). */
  requestTextFields(): Promise<TextFieldList> {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (!this.supportsTextLive) {
      return Promise.reject(new Error("the host does not support field discovery"));
    }
    const request = this.nextRequestId("F");
    return new Promise<TextFieldList>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingFieldLists.delete(request);
        reject(new Error("field list timed out"));
      }, 12_000);
      this.pendingFieldLists.set(request, { resolve, reject, timer });
      this.sendLane({ type: "text_field_list", request });
    });
  }

  /** End a live session: keep what is in the field, or restore the bind value. */
  cancelText(id: string, liveId?: string | null, restore = false): void {
    if (!this.tx) return;
    this.sendLane({
      type: "text_cancel",
      id,
      live_id: liveId ?? null,
      restore,
    });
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
   * Called when the page becomes visible again. Mobile browsers can leave a
   * WebSocket half-open across a long background period; close it once so the
   * reconnect path builds a fresh session.
   */
  ensureAlive(maxIdleMs = 45_000, now = Date.now()): boolean {
    if (this.closed || !this.ws) return false;
    if (this.idleMs(now) > maxIdleMs) {
      this.dropSocket();
      return true;
    }
    return false;
  }

  /**
   * Ask for a one-time audio ticket. The ticket upgrades `/ws/media` and the
   * server streams Opus frames (kind 0x10) of the PC's system audio.
   */
  requestAudio(bitrate = 48_000, codec?: string): Promise<AudioTicket> {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (this.audioTicket) {
      return Promise.reject(new Error("audio request already pending"));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.audioTicket = null;
        reject(new Error("audio request timed out"));
      }, 5_000);
      this.audioTicket = { resolve, reject, timer };
      this.sendLane({
        type: "audio_start",
        sample_rate: 48_000,
        channels: 1,
        frame_ms: 20,
        bitrate,
        ...(codec ? { codec } : {}),
      });
    });
  }

  stopAudio(): void {
    this.sendRemote({ type: "audio_stop", stream: 1 });
  }

  /**
   * Upload a file in acknowledged chunks. The server resumes from a previous
   * partial file and verifies BLAKE3 before returning the final path.
   */
  async uploadFile(file: File, options: UploadOptions = {}): Promise<UploadResult> {
    return this.uploadSource(blobSource(file), options);
  }

  /**
   * Upload any `FileSource` in acknowledged chunks. This is the shared path for
   * the PWA's `File` and the mini program's `wx` temp files.
   */
  async uploadSource(source: FileSource, options: UploadOptions = {}): Promise<UploadResult> {
    if (!this.tx) throw new Error("not connected");
    const id = options.id ?? randomId();
    const chunkSize = Math.min(
      Math.max(options.chunkSize ?? 512 * 1024, 1024),
      4 * 1024 * 1024,
    );
    const total = source.size;
    const channel = new TransferChannel();
    this.transfers.set(id, channel);

    try {
      const hash = await hashSource(source, chunkSize);
      this.sendLane({
        type: "file_offer",
        id,
        name: source.name,
        size: total,
        mime: source.type || null,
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
        const data = await source.read(offset, chunkSize);
        if (data.length === 0) {
          throw new Error("file source returned no data before EOF");
        }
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
    this.closed = true;
    this.lastReceivedAt = 0;
    this.stopPing();
    const closed = new Error("client closed");
    this.rejectPending(closed);
    this.abortAuxiliary(closed);
    this.ws?.close();
    this.ws = null;
    this.tx = null;
    this.rx = null;
    this.laneHash = null;
  }

  private sendRemote(message: WireMessage): void {
    if (!this.tx) return;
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
    return consumed;
  }

  private async handshakeXx(options: ConnectOptions): Promise<NoiseInitiator> {
    const noise = new NoiseInitiator("xx", options.identity);
    this.sendPlain({ type: "auth", message: noise.xxFirst() });
    const challenge = await this.nextPlain();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.xxSecond(asBytes(challenge.message));
    this.sendPlain({ type: "auth", message: noise.xxThird() });
    return noise;
  }

  private async handshakeIk(
    options: ConnectOptions,
    serverHello: WireMessage,
  ): Promise<NoiseInitiator> {
    if (serverHello.type !== "hello") throw new Error("unreachable");
    const noise = new NoiseInitiator(
      "ik",
      options.identity,
      options.serverPublicKey!,
    );
    this.sendPlain({ type: "auth", message: noise.ikFirst() });
    const challenge = await this.nextPlain();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.ikSecond(asBytes(challenge.message));
    return noise;
  }

  private async readLoop(): Promise<void> {
    for (;;) {
      try {
        const message = await this.nextLane();
        this.dispatch(message);
      } catch (error) {
        if (!this.closed) {
          this.handlers.onError?.(error instanceof Error ? error.message : String(error));
        }
        return;
      }
    }
  }

  private dispatch(message: WireMessage): void {
    this.lastReceivedAt = Date.now();
    switch (message.type) {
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
      case "text_target": {
        const target = parseTextTarget(message);
        const pending = this.pendingTargets.get(target.request);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingTargets.delete(target.request);
          pending.resolve(target);
        }
        this.handlers.onTextTarget?.(target);
        break;
      }
      case "text_field_list_result": {
        const list = parseTextFieldList(message);
        const pending = this.pendingFieldLists.get(list.request);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingFieldLists.delete(list.request);
          pending.resolve(list);
        }
        this.handlers.onTextFields?.(list);
        break;
      }
      case "text_sync": {
        this.handlers.onTextSync?.(parseTextSync(message));
        break;
      }
      case "text_target_value": {
        this.handlers.onTextTargetValue?.(parseTextTargetValue(message));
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
          codec: typeof message.codec === "string" ? message.codec : undefined,
        };
        if (this.audioTicket) {
          clearTimeout(this.audioTicket.timer);
          const waiter = this.audioTicket;
          this.audioTicket = null;
          waiter.resolve(ticket);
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
      case "config": {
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
        const error = new RequestError(text, code);
        const handledInline = this.abortAuxiliary(error);
        if (code === "lease") this.handlers.onLease?.(text);
        if (!handledInline) this.handlers.onError?.(text);
        break;
      }
      default:
        break;
    }
  }

  private startPing(): void {
    this.stopPing();
    this.pingTimer = setInterval(() => {
      if (!this.tx) return;
      // Timers keep running while hidden on some platforms but message
      // delivery may be frozen; only judge liveness while visible. The
      // visibility/pageshow handlers call `ensureAlive()` on resume.
      const visible =
        typeof document === "undefined" || document.visibilityState === "visible";
      if (visible && this.ensureAlive()) return;
      this.pingSentAt = Date.now();
      this.sendLane({ type: "ping", t: this.pingSentAt });
    }, 15_000);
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
    this.ws?.send(toArrayBuffer(this.tx.seal(bytes)));
  }

  private async nextPlain(): Promise<WireMessage> {
    const message = decodeMessage(await this.nextFrame());
    if (message.type === "auth" || message.type === "auth_challenge") {
      // Pass through; handshake callers inspect it.
      return message;
    }
    if (message.type === "error") {
      throw new Error(String(message.message ?? "server error"));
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
    if (!this.failure) {
      this.failure = error;
      const waiters = this.waiters.splice(0);
      for (const waiter of waiters) waiter.reject(error);
    }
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
      const finish = (opened: boolean): void => {
        if (settled) return;
        settled = true;
        if (timer) clearTimeout(timer);
        if (opened) resolve();
        else reject(new Error("cannot open WebSocket"));
      };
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
    for (const pending of this.pendingTargets.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingTargets.clear();
    for (const pending of this.pendingFieldLists.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingFieldLists.clear();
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

async function hashSource(source: FileSource, blockSize: number): Promise<string> {
  const hasher = blake3.create();
  for (let offset = 0; offset < source.size; offset += blockSize) {
    const block = await source.read(offset, blockSize);
    if (block.length === 0) break;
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

/** Append a query parameter without relying on the browser `URL` class. */
export function appendQuery(url: string, key: string, value: string): string {
  const encoded = `${encodeURIComponent(key)}=${encodeURIComponent(value)}`;
  const hashIndex = url.indexOf("#");
  const beforeHash = hashIndex >= 0 ? url.slice(0, hashIndex) : url;
  const hash = hashIndex >= 0 ? url.slice(hashIndex) : "";
  const separator = beforeHash.includes("?") ? "&" : "?";
  return `${beforeHash}${separator}${encoded}${hash}`;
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