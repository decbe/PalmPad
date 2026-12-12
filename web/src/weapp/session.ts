/**
 * Mini-program session controller.
 *
 * Owns the saved identity/servers, the control connection, the touchpad
 * gesture model, text/apps/history state, file uploads and the PCM audio
 * player. Pages subscribe to a plain snapshot and call methods; pointer moves
 * never go through `setData`.
 */

import {
  PalmpadClient,
  type AppShortcut,
  type ClientHandlers,
  type CommitResult,
  type Modifiers,
} from "../lib/client";
import { rankTargets, pickAutoTarget, type Candidate } from "../lib/connection";
import type { FoundServer } from "../lib/discovery";
import {
  formatFields,
  sanitizeHud,
  DEFAULT_HUD,
  type HudConfig,
  type HudField,
  type TelemetrySnapshot,
} from "../lib/telemetry";
import { sanitizePointer, PointerMotion, DEFAULT_POINTER, type PointerConfig } from "../lib/pointer";
import { TouchpadTracker, type TouchpadEvent } from "../lib/touchpad";
import type { HistoryItem } from "../lib/history";
import { loadAudioIntent, saveAudioIntent } from "../lib/audioIntent";
import {
  DEFAULT_PORT,
  formatAddress,
  loadServers,
  removeServer,
  shortFingerprint,
  upsertServer,
  type KnownServer,
} from "../lib/servers";
import { loadState, save, type StoredState } from "../lib/storage";
import type { StorageLike } from "../lib/storageLike";
import { fromBase64Url, toBase64Url } from "../lib/bytes";
import { MiniAudio, audioAvailable, PCM_CODEC, type AudioStatus } from "./audio";
import { discover } from "./discovery";
import { wxFileSource } from "./file";
import { parsePairing, type PairingInfo } from "./pairing";
import { deviceName, localIp, sdkVersion, socketFactory, storage } from "./transport";
import type { WxLike, WxTempFile } from "./wx";

export const MINI_CAPABILITIES = ["text", "pointer", "apps", "files", "audio_pcm_v1"];
const PREF_KEY = "palmpad.weapp.prefs";
const RECONNECT_BASE_MS = 500;
const RECONNECT_MAX_MS = 10_000;
const HIDE_CLOSE_MS = 5_000;
const LONG_PRESS_MS = 550;

export type MiniPhase = "idle" | "discovering" | "connecting" | "pairing" | "connected" | "closed";

export interface MiniDevice {
  key: string;
  pk: string;
  name: string;
  fp: string;
  host: string;
  port: number;
  paired: boolean;
  reachable: boolean;
  deviceId: string | null;
  lastOk: number;
}

export interface MiniAudioState {
  available: boolean;
  on: boolean;
  volume: number;
  state: AudioStatus["state"];
  detail: string | null;
  frames: number;
  bytes: number;
  underruns: number;
  coverage: number | null;
}

export interface MiniFileState {
  name: string;
  size: number;
  sent: number;
  state: "uploading" | "done" | "failed" | "cancelled";
  detail: string | null;
}

export type MiniTheme = "auto" | "dark" | "light";
export type MiniHistoryFont = "s" | "m" | "l";

export interface MiniPrefs {
  haptics: boolean;
  volume: number;
  theme: MiniTheme;
  scrollRail: boolean;
  historyFont: MiniHistoryFont;
}

export interface MiniSnapshot {
  phase: MiniPhase;
  sas: string | null;
  error: string | null;
  warning: string | null;
  toast: string | null;
  leaseBlocked: boolean;
  server: KnownServer | null;
  servers: KnownServer[];
  discovered: MiniDevice[];
  apps: AppShortcut[];
  history: HistoryItem[];
  autoSend: boolean;
  hud: HudConfig;
  hudFields: HudField[];
  telemetry: TelemetrySnapshot;
  audio: MiniAudioState;
  file: MiniFileState | null;
  prefs: MiniPrefs;
  deviceName: string;
  sdkVersion: string;
  localIp: string | null;
  capabilities: {
    webAudio: boolean;
    udp: boolean;
    textEncoder: boolean;
    bigint: boolean;
  };
}

interface ConnectTarget {
  host: string;
  port: number;
  token?: string;
  pk?: string;
  fp?: string;
  name?: string;
  deviceId?: string;
  serverPublicKey?: Uint8Array;
}

interface StoredPrefs {
  haptics?: boolean;
  volume?: number;
  theme?: MiniTheme;
  scrollRail?: boolean;
  historyFont?: MiniHistoryFont;
}

export class MiniSession {
  private readonly wx: WxLike;
  private readonly storage: StorageLike;
  private state: StoredState;
  private servers: KnownServer[];
  private prefs: MiniPrefs;

  private client: PalmpadClient | null = null;
  private server: KnownServer | null = null;
  private phase: MiniPhase = "idle";
  private sas: string | null = null;
  private error: string | null = null;
  private warning: string | null = null;
  private toast: string | null = null;
  private leaseBlocked = false;
  private toastTimer: ReturnType<typeof setTimeout> | null = null;

  private discovered: FoundServer[] = [];
  private localAddress: string | null = null;
  private apps: AppShortcut[] = [];
  private history: HistoryItem[] = [];
  private autoSend = true;
  private hud: HudConfig = DEFAULT_HUD;
  private pointerConfig: PointerConfig = DEFAULT_POINTER;
  private inputBackend = "";
  private inputDetail: string | null = null;
  private audioBackend = "";
  private latencyMs: number | null = null;
  private pointerEvents = 0;
  private keyEvents = 0;
  private commits = 0;
  private speed = 0;

  private readonly tracker = new TouchpadTracker();
  private readonly motion = new PointerMotion(DEFAULT_POINTER);
  private longPressTimer: ReturnType<typeof setTimeout> | null = null;
  private lastMoveAt = 0;
  private lastX = 0;
  private lastY = 0;
  private pressedKeys = new Map<string, Modifiers>();
  private pressedButtons = new Set<"left" | "right" | "middle">();
  private dragLocked = false;

  private audioOn = false;
  private audioInterrupted = false;
  private audioStarting = false;
  private audioStatus: AudioStatus = {
    state: "off",
    detail: null,
    frames: 0,
    bytes: 0,
    underruns: 0,
    coverage: null,
  };
  private readonly audio: MiniAudio;

  private file: MiniFileState | null = null;
  private fileUploadId: string | null = null;

  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectAttempt = 0;
  private hideTimer: ReturnType<typeof setTimeout> | null = null;
  private deliberateClose = false;
  private superseded = false;
  private suspended = false;
  private listeners = new Set<(snapshot: MiniSnapshot) => void>();
  private lastEmitAt = 0;

  constructor(wx: WxLike) {
    this.wx = wx;
    this.storage = storage(wx);
    this.state = loadState(this.storage);
    this.servers = loadServers(this.storage);
    this.prefs = this.loadPrefs();
    this.audio = new MiniAudio(wx, (status) => {
      this.audioStatus = status;
      if (status.state === "error") {
        this.audioOn = false;
        if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
        if (status.detail) this.showToast(`音频：${status.detail}`);
      }
      this.emit();
    });
    this.audio.setVolume(this.prefs.volume);
  }

  async init(): Promise<void> {
    this.localAddress = await localIp(this.wx);
    this.emit();
  }

  snapshot(): MiniSnapshot {
    const telemetry = this.telemetry();
    return {
      phase: this.phase,
      sas: this.sas,
      error: this.error,
      warning: this.warning,
      toast: this.toast,
      leaseBlocked: this.leaseBlocked,
      server: this.server,
      servers: this.servers,
      discovered: this.devices(),
      apps: this.apps,
      history: this.history,
      autoSend: this.autoSend,
      hud: this.hud,
      hudFields: formatFields(telemetry),
      telemetry,
      audio: {
        available: audioAvailable(this.wx),
        on: this.audioOn,
        volume: this.prefs.volume,
        ...this.audioStatus,
      },
      file: this.file,
      prefs: this.prefs,
      deviceName: deviceName(this.wx),
      sdkVersion: sdkVersion(this.wx),
      localIp: this.localAddress,
      capabilities: {
        webAudio: audioAvailable(this.wx),
        udp: typeof this.wx.createUDPSocket === "function",
        textEncoder: typeof TextEncoder !== "undefined",
        bigint: typeof BigInt === "function",
      },
    };
  }

  subscribe(listener: (snapshot: MiniSnapshot) => void): () => void {
    this.listeners.add(listener);
    listener(this.snapshot());
    return () => this.listeners.delete(listener);
  }

  /** Discover PCs, merge with saved ones, and auto-connect a single paired PC. */
  async startDiscovery(): Promise<void> {
    if (this.phase === "connecting" || this.phase === "pairing" || this.phase === "connected") {
      return;
    }
    this.phase = "discovering";
    this.error = null;
    this.emit();
    const found = await discover(this.wx);
    if (this.phase !== "discovering") return;
    this.discovered = found;
    this.phase = "idle";
    this.emit();
    const target = pickAutoTarget(this.candidates());
    if (target && target.paired) void this.connectCandidate(target);
  }

  /** Pair with a QR/manual payload. */
  async pair(info: PairingInfo): Promise<void> {
    // Run inside the tap gesture so WebAudio can start on iOS.
    this.audio.prime();
    await this.connectTo({
      host: info.host,
      port: info.port,
      token: info.token,
      pk: info.pk,
      fp: info.fp,
      name: info.name,
    });
  }

  async pairText(raw: string): Promise<boolean> {
    const info = parsePairing(raw);
    if (!info) {
      this.error = "无法识别二维码内容";
      this.emit();
      return false;
    }
    await this.pair(info);
    return true;
  }

  async connectDevice(device: MiniDevice): Promise<void> {
    this.audio.prime();
    const saved = this.servers.find(
      (item) => item.pk === device.key || item.fp === device.fp,
    );
    if (saved) {
      await this.connectTo({
        host: device.host,
        port: device.port,
        deviceId: saved.deviceId,
        serverPublicKey: fromBase64Url(saved.pk),
        name: saved.name || device.name,
      });
      return;
    }
    await this.connectTo({
      host: device.host,
      port: device.port,
      name: device.name,
      pk: device.pk || undefined,
      fp: device.fp,
    });
  }

  async connectCandidate(candidate: Candidate): Promise<void> {
    this.audio.prime();
    const address = candidate.addresses[0];
    if (!address) return;
    const saved = this.servers.find(
      (item) => (candidate.pk && item.pk === candidate.pk) || (!candidate.pk && item.fp === candidate.fp),
    );
    if (saved) {
      await this.connectTo({
        host: address.host,
        port: address.port,
        deviceId: saved.deviceId,
        serverPublicKey: fromBase64Url(saved.pk),
        name: candidate.name || saved.name,
      });
      return;
    }
    await this.connectTo({
      host: address.host,
      port: address.port,
      name: candidate.name,
      pk: candidate.pk || undefined,
      fp: candidate.fp,
    });
  }

  disconnect(): void {
    this.deliberateClose = true;
    this.clearReconnect();
    this.releaseInputs();
    this.audio.stop();
    this.audioOn = false;
    this.audioInterrupted = false;
    try {
      this.client?.close();
    } catch {
      // Already closed.
    }
    this.client = null;
    this.phase = "idle";
    this.sas = null;
    this.emit();
  }

  forgetServer(pk: string): void {
    this.servers = removeServer(pk, this.storage);
    if (this.server?.pk === pk) this.disconnect();
    this.emit();
  }

  onAppShow(): void {
    this.suspended = false;
    if (this.hideTimer) {
      clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }
    if (this.phase === "connected") {
      // `ensureAlive` drops a half-open socket and reports true; the close
      // handler then schedules the reconnect, which restores the audio intent.
      if (this.client?.ensureAlive(45_000)) return;
      if (this.audioOn) void this.startAudio();
      return;
    }
    if (this.phase === "closed" && this.server) this.reconnectNow();
  }

  onAppHide(): void {
    this.suspended = true;
    this.releaseInputs();
    this.audio.stop();
    if (this.hideTimer) clearTimeout(this.hideTimer);
    this.hideTimer = setTimeout(() => {
      this.hideTimer = null;
      if (this.suspended) {
        try {
          this.client?.close();
        } catch {
          // Already closed.
        }
      }
    }, HIDE_CLOSE_MS);
  }

  onNetworkChange(connected: boolean): void {
    if (!connected) {
      this.warning = "网络已断开，等待恢复";
      this.emit();
      return;
    }
    this.warning = null;
    if (this.phase === "closed" && this.server) this.reconnectNow();
    this.emit();
  }

  setAutoSend(value: boolean): void {
    this.autoSend = value;
    this.emit();
  }

  setHaptics(value: boolean): void {
    this.prefs = { ...this.prefs, haptics: value };
    this.savePrefs();
    this.emit();
  }

  setTheme(value: MiniTheme): void {
    this.prefs = { ...this.prefs, theme: value };
    this.savePrefs();
    this.emit();
  }

  setHistoryFont(value: MiniHistoryFont): void {
    this.prefs = { ...this.prefs, historyFont: value };
    this.savePrefs();
    this.emit();
  }

  setScrollRail(value: boolean): void {
    this.prefs = { ...this.prefs, scrollRail: value };
    this.savePrefs();
    this.emit();
  }

  setVolume(value: number): void {
    const volume = Math.min(1, Math.max(0, value));
    this.prefs = { ...this.prefs, volume };
    this.audio.setVolume(volume);
    this.savePrefs();
    this.emit();
  }

  keepScreenOn(on: boolean): void {
    try {
      this.wx.setKeepScreenOn?.({ keepScreenOn: on });
    } catch {
      // Best effort.
    }
  }

  // ---------- touchpad ----------

  padDown(id: number, x: number, y: number, now = Date.now()): void {
    if (this.phase !== "connected") return;
    this.tracker.down(id, x, y, now);
    this.motion.reset();
    this.speed = 0;
    this.lastMoveAt = now;
    this.lastX = x;
    this.lastY = y;
    this.clearLongPress();
    this.longPressTimer = setTimeout(() => {
      this.longPressTimer = null;
      this.handlePadEvents(this.tracker.longPress(Date.now()));
    }, LONG_PRESS_MS);
  }

  padMove(id: number, x: number, y: number, now = Date.now()): void {
    if (this.phase !== "connected") return;
    const dt = Math.max(1, now - this.lastMoveAt);
    const distance = Math.hypot(x - this.lastX, y - this.lastY);
    const instant = distance / dt;
    this.speed = this.speed * 0.55 + instant * 0.45;
    this.lastMoveAt = now;
    this.lastX = x;
    this.lastY = y;
    if (distance > 8) this.clearLongPress();
    this.handlePadEvents(this.tracker.move(id, x, y), this.speed);
  }

  padUp(id: number, now = Date.now()): void {
    this.clearLongPress();
    this.handlePadEvents(this.tracker.up(id, now), this.speed);
    if (this.tracker.pointerCount === 0) this.speed = 0;
  }

  padCancel(): void {
    this.clearLongPress();
    this.handlePadEvents(this.tracker.cancel());
    this.speed = 0;
  }

  // ---------- keyboard ----------

  key(key: string, mods: Modifiers = {}, action: "press" | "down" | "up" = "press"): void {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    client.key(key, mods, action);
    if (action === "down") this.pressedKeys.set(key, mods);
    else if (action === "up") this.pressedKeys.delete(key);
    this.keyEvents += 1;
  }

  // ---------- text / apps / history ----------

  async sendText(text: string, autoSend = this.autoSend): Promise<CommitResult | null> {
    const client = this.client;
    if (!client || this.phase !== "connected") return null;
    const body = text.trim();
    if (!body) return null;
    try {
      const result = await client.commit(randomId(), body, autoSend);
      if (result.status !== "failed") {
        this.commits += 1;
        client.requestHistory(80);
      }
      return result;
    } catch (cause) {
      this.error = cause instanceof Error ? cause.message : String(cause);
      this.emit();
      return null;
    }
  }

  requestHistory(): void {
    this.client?.requestHistory(80);
  }

  activateApp(id: string): void {
    this.client?.activateApp(id);
  }

  takeControl(): void {
    this.leaseBlocked = false;
    this.warning = null;
    this.client?.takeControl();
    this.emit();
  }

  releaseControl(): void {
    this.client?.releaseControl();
  }

  /** User-initiated reconnect from the error sheet. */
  retry(): void {
    if (this.phase !== "closed" && this.phase !== "idle") return;
    void this.reconnectNow();
  }

  /** One-handed edge rail: positive dy scrolls up, like two-finger scroll. */
  scrollBy(dy: number): void {
    if (!this.client || this.phase !== "connected" || dy === 0) return;
    this.client.scroll(dy, 0);
    this.pointerEvents += 1;
  }

  /** Drag latch: holds the left button until toggled off. */
  setDragLock(locked: boolean): void {
    if (!this.client || this.phase !== "connected") return;
    if (this.dragLocked === locked) return;
    this.dragLocked = locked;
    this.client.mouseButton("left", locked);
    if (locked) this.pressedButtons.add("left");
    else this.pressedButtons.delete("left");
    this.vibrate(locked ? "medium" : "light");
    this.pointerEvents += 1;
  }

  dragLockState(): boolean {
    return this.dragLocked;
  }

  // ---------- files ----------

  async chooseFile(): Promise<void> {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    if (!this.wx.chooseMessageFile) {
      this.showToast("当前微信版本不支持选择文件");
      return;
    }
    const file = await new Promise<WxTempFile | null>((resolve) => {
      this.wx.chooseMessageFile?.({
        count: 1,
        type: "file",
        success: (result) => resolve(result.tempFiles[0] ?? null),
        fail: () => resolve(null),
      });
    });
    if (!file) return;
    this.file = {
      name: file.name,
      size: file.size,
      sent: 0,
      state: "uploading",
      detail: null,
    };
    const uploadId = randomId();
    this.fileUploadId = uploadId;
    this.emit();
    try {
      const result = await client.uploadSource(wxFileSource(this.wx, file), {
        id: uploadId,
        chunkSize: 64 * 1024,
        onProgress: (sent, total) => {
          if (!this.file) return;
          this.file = { ...this.file, sent, size: total };
          this.emitThrottled();
        },
      });
      this.file = {
        ...(this.file ?? {
          name: file.name,
          size: file.size,
          sent: 0,
          state: "uploading" as const,
          detail: null,
        }),
        state: result.status === "done" ? "done" : "failed",
        sent: result.status === "done" ? file.size : this.file?.sent ?? 0,
        detail: result.detail,
      };
      this.showToast(result.status === "done" ? "文件已发送到电脑" : result.detail ?? "文件发送失败");
    } catch (cause) {
      if (this.file && this.file.state === "cancelled") {
        this.emit();
        return;
      }
      this.file = {
        name: file.name,
        size: file.size,
        sent: this.file?.sent ?? 0,
        state: "failed",
        detail: cause instanceof Error ? cause.message : String(cause),
      };
      this.showToast(this.file.detail ?? "文件发送失败");
    } finally {
      this.fileUploadId = null;
      this.emit();
    }
  }

  cancelUpload(): void {
    if (this.fileUploadId) this.client?.cancelFile(this.fileUploadId);
    if (this.file) this.file = { ...this.file, state: "cancelled", detail: "已取消" };
    this.emit();
  }

  clearFile(): void {
    this.file = null;
    this.emit();
  }

  // ---------- audio ----------

  async toggleAudio(): Promise<void> {
    if (this.phase !== "connected" || !this.client) return;
    if (this.audioOn) {
      this.audioOn = false;
      this.audio.stop();
      if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
      this.emit();
      return;
    }
    if (!audioAvailable(this.wx)) {
      this.audioStatus = { ...this.audioStatus, state: "error", detail: "当前微信版本不支持实时音频" };
      this.emit();
      return;
    }
    this.audioOn = true;
    this.audioInterrupted = false;
    // Still inside the tap: create/resume the WebAudio context now.
    this.audio.prime();
    if (this.server) saveAudioIntent(this.server.pk, true, this.storage);
    this.emit();
    await this.startAudio();
  }

  /**
   * Phone call / alarm: stop playback but keep the audio intent. The WebAudio
   * clock freezes while suspended, so resuming the old queue would replay
   * seconds late; `resumeAudio` fetches a fresh ticket instead.
   */
  suspendAudio(): void {
    this.audioInterrupted = true;
    this.audio.stop();
  }

  /** Interruption ended: resume playback or re-request the ticket. */
  resumeAudio(): void {
    this.audioInterrupted = false;
    if (this.audioOn && this.phase === "connected") void this.startAudio();
    else void this.audio.resume();
  }

  private async startAudio(): Promise<void> {
    const client = this.client;
    if (!client || this.phase !== "connected" || !this.audioOn || this.audioInterrupted) return;
    if (this.audioStarting) return;
    this.audioStarting = true;
    try {
      const ticket = await client.requestAudio(48_000, PCM_CODEC);
      // The user may have toggled audio off, or the session may have dropped,
      // while the ticket was in flight. Leave the unused ticket to expire.
      if (this.client !== client || !this.audioOn || this.audioInterrupted || this.phase !== "connected") return;
      await this.audio.start(client, this.controlUrl(), ticket);
    } catch (cause) {
      const detail = cause instanceof Error ? cause.message : String(cause);
      this.audioOn = false;
      this.audioStatus = { ...this.audioStatus, state: "error", detail };
      if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
      this.showToast(`音频：${detail}`);
      this.emit();
    } finally {
      this.audioStarting = false;
    }
  }

  // ---------- internals ----------

  private async connectTo(target: ConnectTarget): Promise<void> {
    if (this.phase === "connecting" || this.phase === "pairing") return;
    this.clearReconnect();
    this.deliberateClose = false;
    this.superseded = false;
    this.phase = "connecting";
    this.sas = null;
    this.error = null;
    this.warning = null;
    this.leaseBlocked = false;
    this.emit();

    const client = new PalmpadClient();
    this.client = client;
    const handlers: ClientHandlers = {
      onSas: (sas) => {
        if (this.client !== client) return;
        this.sas = sas;
        this.phase = "pairing";
        this.emit();
      },
      onState: (state) => {
        if (this.client !== client) return;
        if (state === "connecting") this.phase = "connecting";
        else if (state === "pairing") this.phase = "pairing";
        else if (state === "connected") {
          this.phase = "connected";
          this.reconnectAttempt = 0;
          this.leaseBlocked = false;
        } else if (state === "closed") {
          this.phase = "closed";
          this.audio.stop();
          if (!this.deliberateClose && !this.superseded && !this.suspended) {
            this.error = this.error ?? "连接已断开";
            this.scheduleReconnect();
          }
        }
        this.emit();
      },
      onConfig: (key, value) => {
        if (this.client !== client) return;
        if (key === "auto_send" && typeof value === "boolean") this.autoSend = value;
        else if (key === "hud") this.hud = sanitizeHud(value);
        else if (key === "input" && value && typeof value === "object") {
          const record = value as Record<string, unknown>;
          this.inputBackend = String(record.backend ?? "");
          this.inputDetail =
            typeof record.detail === "string" && record.detail ? record.detail : null;
        } else if (key === "audio" && typeof value === "string") {
          this.audioBackend = value;
        } else if (key === "pointer") {
          this.pointerConfig = sanitizePointer(value);
          this.motion.setConfig(this.pointerConfig);
        }
        this.emitThrottled();
      },
      onApps: (apps) => {
        if (this.client !== client) return;
        this.apps = apps;
        this.emit();
      },
      onHistory: (entries) => {
        if (this.client !== client) return;
        this.history = entries;
        this.emit();
      },
      onAppResult: (result) => {
        if (this.client !== client) return;
        this.showToast(result.status === "launched" ? "已切换到电脑应用" : `启动失败：${result.status}`);
      },
      onError: (message) => {
        if (this.client !== client) return;
        this.error = message;
        this.emit();
      },
      onWarning: (message) => {
        if (this.client !== client) return;
        this.warning = message;
        this.emit();
      },
      onSuperseded: (message) => {
        if (this.client !== client) return;
        this.superseded = true;
        this.error = message || "此电脑已被另一台设备接管";
        this.emit();
      },
      onLease: (message) => {
        if (this.client !== client) return;
        this.leaseBlocked = true;
        this.warning = message || "另一台设备正在控制电脑";
        this.emit();
      },
      onLatency: (milliseconds) => {
        if (this.client !== client) return;
        this.latencyMs = milliseconds;
        this.emitThrottled();
      },
    };

    try {
      const info = await withTimeout(
        client.connect({
          url: this.controlUrlFor(target.host, target.port),
          token: target.token,
          deviceName: deviceName(this.wx),
          identity: this.state.identity,
          deviceId: target.deviceId,
          serverPublicKey: target.serverPublicKey,
          socketFactory: socketFactory(this.wx),
          role: "phone",
          capabilities: MINI_CAPABILITIES,
          handlers,
        }),
        target.deviceId ? 5_000 : 0,
        () => client.close(),
      );
      if (this.client !== client) {
        client.close();
        return;
      }
      const actualPk = toBase64Url(info.serverPublicKey);
      if (target.pk && target.pk !== actualPk) {
        client.close();
        throw new Error("电脑公钥与二维码不一致，已中止连接");
      }
      if (target.fp && target.fp !== shortFingerprint(info.serverPublicKey)) {
        client.close();
        throw new Error("电脑指纹与二维码不一致，已中止连接");
      }
      const server: KnownServer = {
        pk: actualPk,
        fp: shortFingerprint(info.serverPublicKey),
        name: target.name || this.discoveredName(actualPk) || "PalmPad",
        host: target.host,
        port: target.port,
        deviceId: info.deviceId,
        lastOk: Date.now(),
      };
      this.server = server;
      this.servers = upsertServer(server, this.storage);
      this.state.deviceId = info.deviceId;
      this.state.serverPublicKey = info.serverPublicKey;
      save(this.state, this.storage);
      this.phase = "connected";
      this.reconnectAttempt = 0;
      this.audioOn = loadAudioIntent(server.pk, this.storage);
      this.emit();
      if (this.audioOn) void this.startAudio();
    } catch (cause) {
      if (this.client === client) {
        this.client = null;
        this.phase = "closed";
        this.error = cause instanceof Error ? cause.message : String(cause);
        this.sas = null;
        this.emit();
        if (target.deviceId) this.scheduleReconnect();
      }
      try {
        client.close();
      } catch {
        // Already closed.
      }
    }
  }

  private controlUrl(): string {
    return this.server ? this.controlUrlFor(this.server.host, this.server.port) : "";
  }

  private controlUrlFor(host: string, port: number): string {
    return `ws://${formatAddress(host, port)}/ws/control`;
  }

  private candidates(): Candidate[] {
    const found: FoundServer[] = [...this.discovered];
    for (const server of this.servers) {
      if (found.some((item) => item.pk === server.pk)) continue;
      found.push({
        pk: server.pk,
        fp: server.fp,
        name: server.name,
        address: { host: server.host, port: server.port },
        source: "history",
        local: false,
      });
    }
    return rankTargets(found, this.servers, this.localAddress ?? undefined);
  }

  private devices(): MiniDevice[] {
    return this.candidates()
      .map((candidate) => {
        const address = candidate.addresses[0];
        if (!address) return null;
        const saved = this.servers.find(
          (item) => (candidate.pk && item.pk === candidate.pk) || (!candidate.pk && item.fp === candidate.fp),
        );
        return {
          key: candidate.pk || candidate.fp,
          pk: candidate.pk,
          name: candidate.name,
          fp: candidate.fp,
          host: address.host,
          port: address.port,
          paired: candidate.paired,
          reachable: candidate.reachable,
          deviceId: saved?.deviceId ?? null,
          lastOk: candidate.lastOk,
        } satisfies MiniDevice;
      })
      .filter((device): device is MiniDevice => device !== null);
  }

  private discoveredName(pk: string): string | undefined {
    return this.discovered.find((item) => item.pk === pk)?.name;
  }

  private handlePadEvents(events: TouchpadEvent[], speed = this.speed): void {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    for (const event of events) {
      // The drag latch owns the left button; taps must not click or release it.
      if (this.dragLocked && (event.kind === "click" || event.kind === "button")) continue;
      switch (event.kind) {
        case "move": {
          const step = this.motion.step(event.dx, event.dy, speed);
          if (step.dx !== 0 || step.dy !== 0) {
            client.move(step.dx, step.dy);
            this.pointerEvents += 1;
          }
          break;
        }
        case "scroll":
          if (event.dx !== 0 || event.dy !== 0) {
            client.scroll(event.dy, event.dx);
            this.pointerEvents += 1;
          }
          break;
        case "zoom":
          client.zoom(event.delta);
          this.pointerEvents += 1;
          break;
        case "click":
          client.click(event.button);
          this.pointerEvents += 1;
          this.vibrate(event.button === "left" ? "light" : "medium");
          break;
        case "button":
          client.mouseButton(event.button, event.down);
          if (event.down) this.pressedButtons.add(event.button);
          else this.pressedButtons.delete(event.button);
          if (event.down) this.vibrate("light");
          break;
        case "swipe":
          this.handleSwipe(event.fingers, event.direction);
          break;
      }
    }
  }

  private handleSwipe(fingers: 3 | 4, direction: "left" | "right" | "up" | "down"): void {
    if (!this.pointerConfig.gestures) return;
    this.vibrate("medium");
    if (fingers === 3) {
      this.key("tab", { alt: true, shift: direction === "right" });
    } else if (direction === "left") {
      this.key("left", { alt: true });
    } else if (direction === "right") {
      this.key("right", { alt: true });
    }
  }

  private releaseInputs(): void {
    const client = this.client;
    if (!client) return;
    this.dragLocked = false;
    for (const button of this.pressedButtons) client.mouseButton(button, false);
    this.pressedButtons.clear();
    for (const [key, mods] of this.pressedKeys) client.key(key, mods, "up");
    this.pressedKeys.clear();
    this.handlePadEvents(this.tracker.cancel());
  }

  private clearLongPress(): void {
    if (this.longPressTimer) {
      clearTimeout(this.longPressTimer);
      this.longPressTimer = null;
    }
  }

  private vibrate(type: "light" | "medium" | "heavy"): void {
    if (!this.prefs.haptics) return;
    try {
      this.wx.vibrateShort?.({ type });
    } catch {
      // Best effort.
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer || this.superseded || this.suspended || !this.server) return;
    const delay =
      Math.min(RECONNECT_BASE_MS * 2 ** this.reconnectAttempt, RECONNECT_MAX_MS) +
      Math.floor(Math.random() * 250);
    this.reconnectAttempt += 1;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.reconnectNow();
    }, delay);
  }

  private async reconnectNow(): Promise<void> {
    if (this.phase === "connected" || this.phase === "connecting" || this.phase === "pairing") {
      return;
    }
    const server = this.server;
    if (!server) return;
    await this.connectTo({
      host: server.host,
      port: server.port,
      deviceId: server.deviceId,
      serverPublicKey: fromBase64Url(server.pk),
      name: server.name,
    });
  }

  private clearReconnect(): void {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private showToast(message: string): void {
    this.toast = message;
    if (this.toastTimer) clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => {
      this.toast = null;
      this.emit();
    }, 2_000);
    this.emit();
  }

  private telemetry(): TelemetrySnapshot {
    return {
      connected: this.phase === "connected",
      latencyMs: this.latencyMs,
      audioFrames: this.audioStatus.frames,
      audioBytes: this.audioStatus.bytes,
      audioUnderruns: this.audioStatus.underruns,
      audioCoverage: this.audioStatus.coverage,
      autoSend: this.autoSend,
      inputBackend: this.inputBackend,
      inputDetail: this.inputDetail,
      audioBackend: this.audioBackend,
      pointerEvents: this.pointerEvents,
      keyEvents: this.keyEvents,
      commits: this.commits,
      pointerSpeed: this.speed,
      host: this.server ? formatAddress(this.server.host, this.server.port) : "",
      paired: Boolean(this.server),
    };
  }

  private emit(): void {
    this.lastEmitAt = Date.now();
    const snapshot = this.snapshot();
    for (const listener of this.listeners) listener(snapshot);
  }

  private emitThrottled(): void {
    const now = Date.now();
    if (now - this.lastEmitAt < 200) return;
    this.emit();
  }

  private loadPrefs(): MiniPrefs {
    try {
      const raw = this.storage.getItem(PREF_KEY);
      if (!raw) {
        return {
          haptics: true,
          volume: 0.8,
          theme: "auto",
          scrollRail: true,
          historyFont: "m",
        };
      }
      const value = JSON.parse(raw) as StoredPrefs;
      return {
        haptics: typeof value.haptics === "boolean" ? value.haptics : true,
        volume:
          typeof value.volume === "number" && Number.isFinite(value.volume)
            ? Math.min(1, Math.max(0, value.volume))
            : 0.8,
        theme:
          value.theme === "dark" || value.theme === "light" || value.theme === "auto"
            ? value.theme
            : "auto",
        scrollRail: typeof value.scrollRail === "boolean" ? value.scrollRail : true,
        historyFont:
          value.historyFont === "s" || value.historyFont === "l" || value.historyFont === "m"
            ? value.historyFont
            : "m",
      };
    } catch {
      return { haptics: true, volume: 0.8, theme: "auto", scrollRail: true, historyFont: "m" };
    }
  }

  private savePrefs(): void {
    try {
      this.storage.setItem(PREF_KEY, JSON.stringify(this.prefs));
    } catch {
      // Storage quota: preferences remain in memory for this session.
    }
  }
}

function withTimeout<T>(promise: Promise<T>, ms: number, onTimeout?: () => void): Promise<T> {
  if (ms <= 0) return promise;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      onTimeout?.();
      reject(new Error(`连接超时（${ms}ms）`));
    }, ms);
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

function randomId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}
