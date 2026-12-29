import {
  AudioController,
  type AudioRtcBridge,
  type AudioStatus,
  type AudioTransport,
} from "../audioSession";
import { RtcController, type RtcPhase, type RtcVideoStats } from "../rtcSession";
import { type PhoneMicState } from "../micSession";
import { PalmpadClient, type AppShortcut } from "../client";
    import { MediaRace } from "../mediaRace";
import { isIosWebKit } from "../platform";
import { WsVideoController, type WsVideoStats } from "../wsVideo";
import { WsMicController } from "../wsMic";
    import { loadShortcuts, type ShortcutBinding } from "../shortcuts";
import { HISTORY_FONT_PX, type HistoryItem } from "../history";
import { type UploadItem } from "../upload";
import { DictationController, type AsrHostStatus, type DictationState } from "../asr";
import { DEFAULT_AUDIO_FX, type AudioFxState } from "../audioFx";
import { DEFAULT_ATTACHMENT_LIMITS, type AttachmentLimits } from "../attachments";
import { DEFAULT_MAGNIFIER_SIZE, type MagnifierSize, type VideoCursor } from "../videoView";
import { DEFAULT_POINTER, PointerMotion, type PointerConfig } from "../pointer";
import { TouchpadTracker } from "../touchpad";
import { connectionTone } from "../status";
  import { splitHostPort, type KnownServer } from "../servers";
import { isNative, type DiscoveryHandle, type FoundServer } from "../discovery";
import { rankTargets, type Candidate } from "../connection";
import { parseConnectionSignature, type NetworkSignature } from "../reconnect";
import { DEFAULT_HUD, type HudConfig } from "../telemetry";

import { loadPrefs, type LocalPrefs, type StoredState } from "../storage";
export type Phase = "idle" | "connecting" | "pairing" | "connected" | "closed";

export interface WsVideoCandidate {
  client: PalmpadClient;
  controller: WsVideoController;
  promoted: boolean;
  failed: boolean;
  error?: string;
  surface: HTMLCanvasElement | HTMLVideoElement | null;
  surfaceSize: { width: number; height: number } | null;
  phase: string;
  detail: string;
  stats: WsVideoStats | null;
  startPromise: Promise<void>;
}

interface RippleItem {
  id: number;
  x: number;
  y: number;
  kind: "left" | "right" | "middle";
}

export interface NavigatorConnectionLike {
  type?: string;
  effectiveType?: string;
  addEventListener?: (type: string, listener: () => void) => void;
  removeEventListener?: (type: string, listener: () => void) => void;
}

export function navConnection(): NavigatorConnectionLike | null {
  if (typeof navigator === "undefined") return null;
  const connection = (
    navigator as unknown as { connection?: NavigatorConnectionLike }
  ).connection;
  return connection ?? null;
}

export function readNetworkSignature(): NetworkSignature {
  return parseConnectionSignature(navConnection());
}

export function readHost(): string {
  const query = new URLSearchParams(location.search).get("host");
  if (query) return query;
  try {
    const saved = localStorage.getItem("palmpad.host");
    if (saved) return saved;
  } catch {
    // Storage unavailable: fall through.
  }
  if (location.hostname.endsWith("tauri.localhost")) return "";
  return location.host;
}

export function newId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export class AppState {
  stored = $state<StoredState | null>(null);
  phase = $state<Phase>("idle");
  status = $state("未连接");
  sas = $state("");
  error = $state("");
  notice = $state("");
  text = $state("");
  latency = $state<number | null>(null);
  token = $state("");
  manualToken = $state("");
  serverHost = $state(readHost());
  serverTls = $state(false);
  serverName = $state("PalmPad");
  prefs = $state<LocalPrefs>(loadPrefs());
  nativeShell = isNative();
  knownServers = $state<KnownServer[]>([]);
  foundServers = $state<FoundServer[]>([]);
  discoveryHandle: DiscoveryHandle | null = null;
  discoveryNotice = $state("");
  scanning = $state(false);
  deepScanning = $state(false);
  connectingLabel = $state("");
  currentPk = $state<string | null>(null);
  connectMs = $state<number | null>(null);
  connecting = false;
  lastAttemptAt = 0;
  ctrl = $state(false);
  alt = $state(false);
  shift = $state(false);
  shortcuts = $state<ShortcutBinding[]>(loadShortcuts());
  pcShortcuts = $state<ShortcutBinding[]>([]);
  shortcutsOpen = $state(false);
  pad = new TouchpadTracker();
  pointerConfig = $state<PointerConfig>(DEFAULT_POINTER);
  motion = new PointerMotion(DEFAULT_POINTER);
  lastPadAt = 0;
  lastPadX = 0;
  lastPadY = 0;
  padSpeed = 0;
  padTouched = $state(false);
  padEl = $state<HTMLElement | undefined>(undefined);
  padSuspended = false;
  activePointers = new Set<number>();
  finger = $state({ x: 0, y: 0, show: false, two: false });
  ripples = $state<RippleItem[]>([]);
  rippleSeq = 0;
  railPointerId: number | null = null;
  railLastY = 0;
  railCarry = 0;
  railActive = $state(false);
  dragLocked = $state(false);
  padLongPressTimer: ReturnType<typeof setTimeout> | null = null;
  reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  reconnectAttempts = 0;
  reconnectNextAt = $state(0);
  manualClose = false;
  connectAttempt = 0;
  attemptStartedAt = 0;
  networkOffline = $state(
    typeof navigator !== "undefined" && navigator.onLine === false,
  );
  sawOfflineTransition = false;
  networkChanged = false;
  networkSignature = readNetworkSignature();
  connectionChangeTimer: ReturnType<typeof setTimeout> | null = null;
  visibilityResumeAt = 0;
  videoReconnectIntent = false;
  videoReconnectPk = "";
  wsVideoRetryTimer: ReturnType<typeof setTimeout> | null = null;
  wsVideoRetryAttempts = 0;
  wsMicRetryTimer: ReturnType<typeof setTimeout> | null = null;
  wsMicRetryAttempts = 0;
  linkDown = $state(false);
  pendingPairing = $state<Candidate | null>(null);
  pairingRetries = 0;
  appsOpen = $state(false);
  historyOpen = $state(false);
  composerPanel = $state<"keyboard" | null>(null);
  composerExpanded = $state(false);
  composerH = $state(112);
  dictationSeconds = $state(0);
  kbInset = $state(0);
  submitBusy = $state(false);
  coach = $state(false);
  viewportH = $state(0);
  historyEntries = $state<HistoryItem[]>([]);
  leaseBlocked = $state(false);
  desktopControlling = $state(false);
  controlLabel = $state("");
  inputWarning = $state("");
  apps = $state<AppShortcut[]>([]);
  appBusy = $state("");
  audioStatus = $state<AudioStatus>("off");
  audioFx = $state<AudioFxState>({ ...DEFAULT_AUDIO_FX });
  audioTransport = $state<AudioTransport | null>(null);
  asrHost = $state<AsrHostStatus | null>(null);
  dictationState = $state<DictationState>("idle");
  /** After a dictation result or a sent draft, the voice key shows 回车. */
  enterReady = $state(false);
  rtcStatus = $state<Record<string, unknown> | null>(null);
  micWanted = false;
  micState = $state<PhoneMicState>("off");
  micDetail = $state("");
  videoOpen = $state(false);
  videoPhase = $state<RtcPhase>("idle");
  videoDetail = $state("");
  videoStats = $state<RtcVideoStats | null>(null);
  videoStream = $state<MediaStream | null>(null);
  videoSurface = $state<HTMLCanvasElement | HTMLVideoElement | null>(null);
  videoSurfaceSize = $state<{ width: number; height: number } | null>(null);
  videoCursor = $state<VideoCursor | null>(null);
  magnifierSize = $state<MagnifierSize>(DEFAULT_MAGNIFIER_SIZE);
  magnifierOn = $state(false);
  videoBottom = $state(0);
  cursorAvailable = $derived(
    this.rtcStatus?.cursor === true || this.videoCursor?.available === true,
  );
  magnifierMode: "off" | "finger" | "pointer" = $derived(
    !this.magnifierOn ? "off" : this.cursorAvailable ? "pointer" : "finger",
  );
  audioRtcDesired = false;
  rtcSessionKey = "";
  rtcActiveClient: PalmpadClient | null = null;
  rtcReconcileEpoch = 0;
  videoFallback = false;
  micFallback = false;
  rtcFallbackClient: PalmpadClient | null = null;
  wsVideo: WsVideoController | null = null;
  wsMic: WsMicController | null = null;
  wsVideoStats: WsVideoStats | null = null;
  wsCandidate: WsVideoCandidate | null = null;
  raceToken = 0;
  enteringFallback = false;
  iosNoWsVideo = isIosWebKit(
    typeof navigator === "undefined" ? null : navigator,
  );
  hud = $state<HudConfig>(DEFAULT_HUD);
  hudTick = $state(0);
  hudTimer: ReturnType<typeof setInterval> | null = null;
  inputBackend = $state("");
  inputDetail = $state<string | null>(null);
  audioBackend = $state("");
  counters = { pointer: 0, key: 0, commits: 0 };
  client: PalmpadClient | null = null;
  previewTimer: ReturnType<typeof setTimeout> | null = null;
  previewActive = $state(false);
  draftId = newId();
  textareaEl = $state<HTMLTextAreaElement | undefined>(undefined);
  fileInputEl = $state<HTMLInputElement | undefined>(undefined);
  attachLimits = $state<AttachmentLimits>({ ...DEFAULT_ATTACHMENT_LIMITS });
  uploads = $state<UploadItem[]>([]);
  uploadSeq = 0;
  uploadRunning = false;
  uploadTasks = new Map<number, { file: File; controller: AbortController }>();
  uploadsPending = $derived(
    this.uploads.some((item) => item.status === "queued" || item.status === "uploading"),
  );
  uploadedPaths = $derived(
    this.uploads
      .filter((item) => item.status === "done" && item.detail)
      .map((item) => item.detail as string),
  );
  sheet = $state<"error" | "session" | null>(null);
  toastText = $state("");
  toastTimer: ReturnType<typeof setTimeout> | null = null;
  padFb = $state("");
  fbTimer: ReturnType<typeof setTimeout> | null = null;
  fullscreenSupported = $state(false);
  isFullscreen = $state(false);
  sessionActive = $derived(this.phase === "connected");
  connected = $derived(this.phase === "connected" && !this.linkDown);
  connectionToneValue = $derived(connectionTone(this.phase, this.linkDown, this.error));
  reconnectCountdown = $derived.by(() => {
    this.hudTick;
    if (!this.linkDown || this.reconnectNextAt <= 0) return 0;
    return Math.max(0, Math.ceil((this.reconnectNextAt - Date.now()) / 1000));
  });
  paired = $derived(this.knownServers.length > 0);
  canRetry = $derived(this.pendingPairing !== null || this.knownServers.length > 0);
  asrButtonTitle = $derived(
    this.dictationState === "recording"
      ? "点击完成，长按取消"
      : this.dictationState === "transcribing"
        ? "正在识别，点击取消"
        : this.dictationState === "starting"
          ? "正在准备麦克风，点击取消"
          : this.asrHost && !this.asrHost.available
            ? (this.asrHost.detail ?? "电脑端未配置语音识别")
            : "语音输入（电脑本地识别）",
  );
  formattedSas = $derived(this.sas.length === 6 ? `${this.sas.slice(0, 3)} ${this.sas.slice(3)}` : this.sas);
  historyFontPx = $derived(HISTORY_FONT_PX[this.prefs.historyFont]);
  historyRows = $derived.by(() => {
    const rowHeight = this.historyFontPx * 1.35 + 20;
    return Math.max(2, Math.min(6, Math.floor(((this.viewportH || 700) * 0.32) / rowHeight)));
  });
  candidates = $derived.by(() => {
    // Every saved PC is selectable, not only the most recently used one.
    // `rankTargets` merges these history rows with live discovery by pk, so a
    // PC that is currently visible keeps its live addresses.
    const history: FoundServer[] = [...this.knownServers]
      .sort((left, right) => right.lastOk - left.lastOk)
      .slice(0, 8)
      .map((server) => ({
        pk: server.pk,
        fp: server.fp,
        name: server.name,
        address: {
          host: server.host,
          port: server.port,
          ...(server.tls ? { tls: true } : {}),
        },
        source: "history" as const,
      }));
    const pageHost = typeof location !== "undefined" ? location.hostname : undefined;
    const live = [...this.foundServers];
    // A browser cannot discover anything, but the PC that served this page is
    // reachable by construction. Offer it as a first-pairing target instead of
    // showing a spinner that will never resolve.
    if (
      !this.nativeShell &&
      typeof location !== "undefined" &&
      location.host &&
      !location.hostname.endsWith("tauri.localhost")
    ) {
      const address = splitHostPort(location.host);
      const pageTls = location.protocol === "https:";
      const matchesKnown = this.knownServers.some(
        (server) =>
          server.host === address.host &&
          server.port === address.port &&
          (server.tls === true) === pageTls,
      );
      if (
        address.host &&
        !matchesKnown &&
        !live.some(
          (server) =>
            server.address.host === address.host &&
            server.address.port === address.port &&
            (server.address.tls === true) === pageTls,
        )
      ) {
        live.push({
          pk: "",
          fp: "",
          name: "这台电脑",
          address: { ...address, ...(pageTls ? { tls: true } : {}) },
          source: "manual",
        });
      }
    }
    return rankTargets(
      [...live, ...history],
      this.knownServers,
      pageHost,
      typeof location !== "undefined" ? location.protocol : undefined,
    );
  });
  lastInputBlockedToast = 0;

  audio!: AudioController;
  rtc!: RtcController;
  dictation!: DictationController;
  race!: MediaRace;
  audioRtcBridge!: AudioRtcBridge;
}

export const app = new AppState();
