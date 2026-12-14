<script lang="ts">
  import { onMount } from "svelte";
  import { AudioController, type AudioStatus } from "./lib/audioSession";
  import {
    PalmpadClient,
    RequestError,
    type AppShortcut,
    type ConnectOptions,
    type TextFieldList,
    type TextSyncEvent,
    type TextSyncState,
    type TextTargetInfo,
    type TextTargetResult,
    type TextTargetValue,
  } from "./lib/client";
  import {
    canAdoptRemote,
    canOverwrite,
    seedChoice,
    targetLabel,
    targetPhase,
    targetStatus,
  } from "./lib/textTarget";
  import { mediaUrl } from "./lib/media";
  import type { ComboKey } from "./lib/keyboard";
  import {
    HISTORY_FONT_PX,
    isHistoryFont,
    mergeEntries,
    type HistoryFont,
    type HistoryItem,
  } from "./lib/history";
  import AppsPanel from "./components/AppsPanel.svelte";
  import KeyboardDrawer from "./components/KeyboardDrawer.svelte";
  import HistoryStrip from "./components/HistoryStrip.svelte";
  import HistorySheet from "./components/HistorySheet.svelte";
  import TextTargetSheet from "./components/TextTargetSheet.svelte";
  import {
    DEFAULT_POINTER,
    PointerMotion,
    sanitizePointer,
    type PointerConfig,
  } from "./lib/pointer";
  import { TouchpadTracker, type TouchpadEvent } from "./lib/touchpad";
  import { forget, loadState, save, type StoredState } from "./lib/storage";
  import { fromBase64Url, toBase64Url } from "./lib/bytes";
  import {
    formatAddress,
    loadServers,
    migrateLegacy,
    removeServer,
    shortFingerprint,
    splitHostPort,
    upsertServer,
    type KnownServer,
  } from "./lib/servers";
  import {
    isNative,
    mergeFound,
    probeKnown,
    startNativeDiscovery,
    type DiscoveryHandle,
    type FoundServer,
  } from "./lib/discovery";
  import {
    candidateFromKnown,
    pickAutoTarget,
    rankTargets,
    tryAddresses,
    withTimeout,
    type Candidate,
  } from "./lib/connection";
  import {
    nextDelay,
    pairingDelay,
    pairingRetriesLeft,
    shouldReconnect,
    shouldWakeOnDiscovery,
  } from "./lib/reconnect";
  import {
    DEFAULT_HUD,
    formatFields,
    formatMain,
    formatVars,
    sanitizeHud,
    type HudConfig,
    type TelemetrySnapshot,
  } from "./lib/telemetry";

  type Phase = "idle" | "connecting" | "pairing" | "connected" | "closed";
  type ThemeMode = "auto" | "dark" | "light";

  interface LocalPrefs {
    theme: ThemeMode;
    scrollRail: boolean;
    haptics: boolean;
    /** Row font size of the ambient history list. */
    historyFont: HistoryFont;
  }

  interface RippleItem {
    id: number;
    x: number;
    y: number;
    kind: "left" | "right" | "middle";
  }

  const DEFAULT_PREFS: LocalPrefs = {
    theme: "auto",
    scrollRail: true,
    haptics: true,
    historyFont: "m",
  };

  let stored = $state<StoredState | null>(null);
  let phase = $state<Phase>("idle");
  let status = $state("未连接");
  let sas = $state("");
  let error = $state("");
  let notice = $state("");
  let text = $state("");
  let autoSend = $state(true);
  let latency = $state<number | null>(null);
  let token = $state("");
  let manualToken = $state("");
  let serverHost = $state(readHost());
  let serverName = $state("PalmPad");

  let prefs = $state<LocalPrefs>(loadPrefs());

  // Discovery state. `knownServers` is persisted; `foundServers` is the live
  // set from mDNS/beacon/probe and is replaced by every native snapshot.
  const nativeShell = isNative();
  let knownServers = $state<KnownServer[]>([]);
  let foundServers = $state<FoundServer[]>([]);
  let discoveryHandle: DiscoveryHandle | null = null;
  let discoveryNotice = $state("");
  let scanning = $state(false);
  let deepScanning = $state(false);
  let connectingLabel = $state("");
  let currentPk = $state<string | null>(null);
  let connectMs = $state<number | null>(null);
  let connecting = false;
  let lastAttemptAt = 0;

  let ctrl = $state(false);
  let alt = $state(false);
  let shift = $state(false);
  const pad = new TouchpadTracker();
  let pointerConfig = $state<PointerConfig>(DEFAULT_POINTER);
  const motion = new PointerMotion(DEFAULT_POINTER);
  let lastPadAt = 0;
  let lastPadX = 0;
  let lastPadY = 0;
  // Smoothed finger speed, only feeding pointer acceleration; not rendered.
  let padSpeed = 0;
  let padTouched = $state(false);
  let padEl = $state<HTMLElement | undefined>(undefined);
  const activePointers = new Set<number>();
  let finger = $state({ x: 0, y: 0, show: false, two: false });
  let ripples = $state<RippleItem[]>([]);
  let rippleSeq = 0;

  // Single-hand right-edge scroll rail state
  let railPointerId: number | null = null;
  let railLastY = 0;
  let railCarry = 0;
  let railActive = $state(false);

  // Touchpad drag latch: keeps the left button down until the button is
  // tapped again, so one hand can drag without holding a second control.
  let dragLocked = $state(false);

  let padLongPressTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectAttempts = 0;
  let reconnectNextAt = $state(0);
  let manualClose = false;

  // A live session whose transport dropped. The UI keeps the pad, draft and
  // last live-text target; inputs are disabled through `connected`.
  let linkDown = $state(false);
  // A first pairing the user started; eligible for a few quick retries.
  let pendingPairing = $state<Candidate | null>(null);
  let pairingRetries = 0;
  // The field the phone was mirroring before the drop, so it can offer a
  // one-tap rebind after reconnecting (the host ended the old live session).
  let rebindTarget = $state<TextTargetInfo | null>(null);
  let lastBindField: string | null = null;

  // Overlay surfaces. Everything the phone shows besides the pad is a layer,
  // so opening or closing it never changes the pad's size.
  let appsOpen = $state(false);
  let historyOpen = $state(false);

  // The composer is a persistent bottom card. `composerPanel` opens a tools
  // grid or the on-screen keyboard below it; `composerH` feeds the bottom
  // offsets of the ambient history/mouse rail; `kbInset` is the iOS fallback
  // for browsers that overlay the layout viewport with the system keyboard.
  let composerPanel = $state<"tools" | "keyboard" | null>(null);
  let composerH = $state(198);
  let kbInset = $state(0);
  let submitBusy = $state(false);
  let coach = $state(false);
  let viewportH = $state(0);
  let historyEntries = $state<HistoryItem[]>([]);

  let leaseBlocked = $state(false);
  let inputWarning = $state("");
  let apps = $state<AppShortcut[]>([]);
  let appBusy = $state("");

  let audioStatus = $state<AudioStatus>("off");
  const audio = new AudioController({
    onState: (state) => {
      audioStatus = state;
    },
    onError: (message, automatic) => {
      if (automatic) {
        // Restore attempts stay silent; keep a diagnostic breadcrumb only.
        console.info("palmpad audio:", message);
      } else {
        error = message;
      }
    },
  });

  let hud = $state<HudConfig>(DEFAULT_HUD);
  let hudTick = $state(0);
  let hudTimer: ReturnType<typeof setInterval> | null = null;
  let inputBackend = $state("");
  let inputDetail = $state<string | null>(null);
  let audioBackend = $state("");
  const counters = { pointer: 0, key: 0, commits: 0 };

  let client: PalmpadClient | null = null;
  let previewTimer: ReturnType<typeof setTimeout> | null = null;
  let previewActive = $state(false);
  let draftId = newId();
  let textareaEl = $state<HTMLTextAreaElement | undefined>(undefined);

  // Live text target: the host binds one concrete OS input field. `lastSentText`
  // is the text the host already knows, so remote edits may replace the
  // textarea only while the draft is idle.
  let liveId = $state<string | null>(null);
  let liveTarget = $state<TextTargetInfo | null>(null);
  let liveSync = $state<TextSyncState | null>(null);
  let liveDetail = $state<string | null>(null);
  let bindBusy = $state(false);
  let bindSeq = 0;
  let targetSheetOpen = $state(false);
  let fieldList = $state<TextFieldList | null>(null);
  let fieldsBusy = $state(false);
  let seedValue = $state<string | null>(null);
  let remoteValue = $state<string | null>(null);
  let composing = $state(false);
  let lastSentText = "";

  let sheet = $state<"error" | "session" | null>(null);
  let toastText = $state("");
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let padFb = $state("");
  let fbTimer: ReturnType<typeof setTimeout> | null = null;

  let fullscreenSupported = $state(false);
  let isFullscreen = $state(false);

  // `sessionActive` keeps the pad on screen while a reconnect is running;
  // `connected` stays the input gate so nothing is sent into a dead socket.
  const sessionActive = $derived(phase === "connected");
  const connected = $derived(phase === "connected" && !linkDown);
  // Seconds until the next retry; `hudTick` (4 Hz) drives the countdown.
  const reconnectCountdown = $derived.by(() => {
    hudTick;
    if (!linkDown || reconnectNextAt <= 0) return 0;
    return Math.max(0, Math.ceil((reconnectNextAt - Date.now()) / 1000));
  });
  function liveTextSupported(): boolean {
    return connected && client !== null && client.supportsTextLive;
  }
  const supportsLive = $derived(liveTextSupported());
  const paired = $derived(knownServers.length > 0);
  const formattedSas = $derived(sas.length === 6 ? `${sas.slice(0, 3)} ${sas.slice(3)}` : sas);
  const historyFontPx = $derived(HISTORY_FONT_PX[prefs.historyFont]);
  /** Ambient history rows that fit roughly a third of the screen. */
  const historyRows = $derived.by(() => {
    const rowHeight = historyFontPx * 1.35 + 20;
    return Math.max(2, Math.min(6, Math.floor(((viewportH || 700) * 0.32) / rowHeight)));
  });

  const candidates = $derived.by(() => {
    // Every saved PC is selectable, not only the most recently used one.
    // `rankTargets` merges these history rows with live discovery by pk, so a
    // PC that is currently visible keeps its live addresses.
    const history: FoundServer[] = [...knownServers]
      .sort((left, right) => right.lastOk - left.lastOk)
      .slice(0, 8)
      .map((server) => ({
        pk: server.pk,
        fp: server.fp,
        name: server.name,
        address: { host: server.host, port: server.port },
        source: "history" as const,
      }));
    const pageHost = typeof location !== "undefined" ? location.hostname : undefined;
    const live = [...foundServers];
    // A browser cannot discover anything, but the PC that served this page is
    // reachable by construction. Offer it as a first-pairing target instead of
    // showing a spinner that will never resolve.
    if (
      !nativeShell &&
      typeof location !== "undefined" &&
      location.host &&
      !location.hostname.endsWith("tauri.localhost")
    ) {
      const address = splitHostPort(location.host);
      const matchesKnown = knownServers.some(
        (server) => server.host === address.host && server.port === address.port,
      );
      if (
        address.host &&
        !matchesKnown &&
        !live.some(
          (server) =>
            server.address.host === address.host && server.address.port === address.port,
        )
      ) {
        live.push({
          pk: "",
          fp: "",
          name: "这台电脑",
          address,
          source: "manual",
        });
      }
    }
    return rankTargets([...live, ...history], knownServers, pageHost);
  });

  // One snapshot feeds both HUD forms. `hudTick` nudges it while the audio
  // counters mutate inside the non-reactive AudioController instance.
  const telemetry = $derived.by((): TelemetrySnapshot => {
    hudTick;
    return {
      connected,
      latencyMs: latency,
      audioFrames: audio.frameCount,
      audioBytes: audio.byteCount,
      audioUnderruns: audio.underrunCount,
      audioCoverage: audio.coverage,
      autoSend,
      inputBackend,
      inputDetail,
      audioBackend,
      pointerEvents: counters.pointer,
      keyEvents: counters.key,
      commits: counters.commits,
      host: serverHost,
      paired,
      pointerSpeed: padSpeed,
    };
  });

  const hudMain = $derived(formatMain(telemetry));
  const hudVars = $derived(formatVars(telemetry));
  const hudFields = $derived(formatFields(telemetry));

  function loadPrefs(): LocalPrefs {
    try {
      const raw = localStorage.getItem("palmpad.prefs");
      if (!raw) return { ...DEFAULT_PREFS };
      const parsed = JSON.parse(raw) as Partial<LocalPrefs>;
      return {
        theme:
          parsed.theme === "dark" || parsed.theme === "light" || parsed.theme === "auto"
            ? parsed.theme
            : "auto",
        scrollRail: typeof parsed.scrollRail === "boolean" ? parsed.scrollRail : true,
        haptics: typeof parsed.haptics === "boolean" ? parsed.haptics : true,
        historyFont: isHistoryFont(parsed.historyFont) ? parsed.historyFont : "m",
      };
    } catch {
      return { ...DEFAULT_PREFS };
    }
  }

  function savePrefs(next: LocalPrefs): void {
    prefs = next;
    applyTheme(next.theme);
    try {
      localStorage.setItem("palmpad.prefs", JSON.stringify(next));
    } catch {
      // Storage unavailable.
    }
  }

  function applyTheme(mode: ThemeMode): void {
    if (typeof document === "undefined") return;
    if (mode === "auto") {
      document.documentElement.removeAttribute("data-theme");
    } else {
      document.documentElement.setAttribute("data-theme", mode);
    }
  }

  function haptic(ms = 8): void {
    if (!prefs.haptics) return;
    try {
      navigator.vibrate?.(ms);
    } catch {
      // Vibrate unsupported.
    }
  }

  onMount(() => {
    applyTheme(prefs.theme);
    stored = loadState();
    knownServers = loadServers();
    if (knownServers.length === 0 && stored.deviceId && stored.serverPublicKey) {
      knownServers = migrateLegacy({
        host: readHost(),
        deviceId: stored.deviceId,
        serverPublicKey: stored.serverPublicKey,
      });
    }
    token = readToken();
    if (location.hostname.endsWith("tauri.localhost") && knownServers.length > 0) {
      const latest = [...knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
      serverHost = formatAddress(latest.host, latest.port);
      serverName = latest.name || "PalmPad";
    }

    hudTimer = setInterval(() => {
      hudTick += 1;
    }, 250);

    // Chrome honours `interactive-widget=resizes-content` and shrinks the
    // layout viewport for the IME; iOS and older WebViews overlay it instead.
    // Track the visual viewport so the composer card never hides under the
    // keyboard on those browsers.
    let viewportRaf = 0;
    const updateViewport = () => {
      viewportH = window.innerHeight;
      const vv = window.visualViewport;
      const inset = vv
        ? Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop))
        : 0;
      kbInset = inset > 40 ? inset : 0;
      // A rotation or IME resize changes the available height; re-clamp the
      // inline textarea height so the card never keeps a stale tall size.
      syncTextareaHeight();
    };
    const scheduleViewport = () => {
      if (viewportRaf) return;
      viewportRaf = requestAnimationFrame(() => {
        viewportRaf = 0;
        updateViewport();
      });
    };
    updateViewport();
    window.addEventListener("resize", scheduleViewport);
    window.visualViewport?.addEventListener("resize", scheduleViewport);
    window.visualViewport?.addEventListener("scroll", scheduleViewport);

    // The three-line hint used to sit on the pad forever. Show it once for a
    // few seconds, then never again.
    let coached = false;
    try {
      coached = localStorage.getItem("palmpad.coach") === "1";
    } catch {
      // Storage unavailable: show it this session.
    }
    if (!coached) {
      coach = true;
      setTimeout(() => {
        coach = false;
        try {
          localStorage.setItem("palmpad.coach", "1");
        } catch {
          // Nothing to persist.
        }
      }, 3200);
    }

    fullscreenSupported = Boolean(
      document.fullscreenEnabled &&
        typeof document.documentElement.requestFullscreen === "function",
    );
    const onFullscreenChange = () => {
      isFullscreen = Boolean(document.fullscreenElement);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pageshow", onVisibility);

    void bootstrap();
    return () => {
      if (hudTimer) clearInterval(hudTimer);
      if (padLongPressTimer) clearTimeout(padLongPressTimer);
      if (toastTimer) clearTimeout(toastTimer);
      if (fbTimer) clearTimeout(fbTimer);
      clearReconnect();
      if (viewportRaf) cancelAnimationFrame(viewportRaf);
      window.removeEventListener("resize", scheduleViewport);
      window.visualViewport?.removeEventListener("resize", scheduleViewport);
      window.visualViewport?.removeEventListener("scroll", scheduleViewport);
      document.removeEventListener("fullscreenchange", onFullscreenChange);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pageshow", onVisibility);
      discoveryHandle?.stop();
      releaseDrag(true);
      audio.dispose();
      client?.close();
    };
  });

  $effect(() => {
    const message = notice;
    if (!message) return;
    showToast(message);
    notice = "";
  });

  function readHost(): string {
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

  function readToken(): string {
    const hash = new URLSearchParams(location.hash.replace(/^#/, ""));
    if (hash.get("token")) return hash.get("token")!;
    return new URLSearchParams(location.search).get("token") ?? "";
  }

  function wsUrl(): string {
    const { host, port } = splitHostPort(serverHost || location.host);
    return wsUrlFor(host, port);
  }

  function wsUrlFor(host: string, port: number): string {
    const shown = formatAddress(host, port);
    const scheme = shown === location.host && location.protocol === "https:" ? "wss" : "ws";
    return `${scheme}://${shown}/ws/control`;
  }

  function deviceName(): string {
    const native = location.hostname.endsWith("tauri.localhost");
    const platform = /Android/i.test(navigator.userAgent)
      ? "Android"
      : /iPhone|iPad/i.test(navigator.userAgent)
        ? "iOS"
        : navigator.platform || "browser";
    return `${native ? "PalmPad" : "PWA"} · ${platform}`.slice(0, 48);
  }

  function clearReconnect(): void {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    reconnectNextAt = 0;
  }

  /** Whether a retry is allowed right now; every trigger shares this gate. */
  function canReconnect(): boolean {
    return shouldReconnect({
      manualClose,
      connecting,
      phase,
      linkDown,
      pairedCount: knownServers.length,
      hasPendingPairing: pendingPairing !== null,
      hidden: typeof document !== "undefined" && document.visibilityState !== "visible",
    });
  }

  function scheduleReconnect(immediate = false): void {
    if (!canReconnect() || reconnectTimer) return;
    const pairing = knownServers.length === 0 && pendingPairing !== null;
    if (pairing && pairingRetriesLeft(pairingRetries) <= 0) return;
    const delay = immediate
      ? 0
      : pairing
        ? pairingDelay(pairingRetries)
        : nextDelay(reconnectAttempts);
    if (pairing) pairingRetries += 1;
    else reconnectAttempts += 1;
    reconnectNextAt = Date.now() + delay;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      reconnectNextAt = 0;
      if (!manualClose) void reconnectNow();
    }, delay);
  }

  async function reconnectNow(): Promise<void> {
    if (!canReconnect()) return;
    // A first pairing retries the exact target the user picked; a paired
    // session prefers a live candidate and falls back to the latest success.
    if (knownServers.length === 0 && pendingPairing) {
      await connectTo(pendingPairing, { silent: true, background: true });
      return;
    }
    const auto = pickAutoTarget(candidates);
    if (auto) {
      await connectTo(auto, { silent: true, background: true });
      return;
    }
    const latest = [...knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
    if (latest) await connectTo(candidateFromKnown(latest), { silent: true, background: true });
  }

  function onVisibility(): void {
    if (document.visibilityState !== "visible") {
      // Leaving the page must not leave the PC's left button held down.
      releaseDrag(true);
      return;
    }
    if (manualClose) return;
    // A long background can leave the WebSocket half-open. Close it first so
    // the normal reconnect path builds a fresh session; the attach handler
    // then restores audio without any prompt.
    const dropped = phase === "connected" && !linkDown && client?.ensureAlive();
    if (linkDown || phase === "closed") scheduleReconnect(true);
    if (!dropped) audio.onVisible();
    void probeSaved();
  }

  async function bootstrap(): Promise<void> {
    if (!stored) return;
    void startDiscovery();
    const host = readHost();
    const supplied = token || manualToken;
    if (supplied && host) {
      await connectTo(candidateForAddress(host, supplied), { token: supplied });
      return;
    }
    const auto = pickAutoTarget(candidates);
    if (auto) await connectTo(auto, { silent: true });
  }

  async function startDiscovery(): Promise<void> {
    if (!nativeShell) {
      await probeSaved();
      return;
    }
    discoveryHandle = await startNativeDiscovery((list) => {
      foundServers = list;
      onDiscoveryUpdate();
    });
    if (!discoveryHandle) await probeSaved();
  }

  async function probeSaved(): Promise<void> {
    if (knownServers.length === 0) return;
    const found = await probeKnown(knownServers);
    if (found.length === 0) return;
    foundServers = mergeFound(foundServers, found);
    onDiscoveryUpdate();
  }

  /// A live update is also a reconnect trigger: the PC may have just come
  /// back with a new address. The 1.5s guard keeps a stale mDNS record from
  /// turning a failed attempt into a tight loop.
  function onDiscoveryUpdate(): void {
    if (
      !shouldWakeOnDiscovery({
        manualClose,
        connecting,
        phase,
        linkDown,
        pairedCount: knownServers.length,
        hasPendingPairing: pendingPairing !== null,
        lastAttemptAt,
        now: Date.now(),
      })
    ) {
      return;
    }
    const auto = pickAutoTarget(candidates);
    if (!auto) return;
    clearReconnect();
    void connectTo(auto, { silent: true, background: linkDown });
  }

  function candidateForAddress(value: string, suppliedToken?: string): Candidate {
    const { host, port } = splitHostPort(value);
    const known = knownServers.find((server) => server.host === host && server.port === port);
    if (known) return candidateFromKnown(known);
    // A legacy pairing at a new address: IK against the saved key is safe,
    // because a different PC fails the handshake instead of pairing silently.
    // With a QR token and no known PC, the user means a new first pairing.
    if (!suppliedToken && stored?.deviceId && stored.serverPublicKey) {
      return {
        pk: toBase64Url(stored.serverPublicKey),
        fp: shortFingerprint(stored.serverPublicKey),
        name: "已配对的电脑",
        addresses: [{ host, port }],
        paired: true,
        reachable: true,
        inSubnet: false,
        rttMs: null,
        lastOk: 0,
        sources: ["history"],
      };
    }
    return {
      pk: "",
      fp: "",
      name: "电脑",
      addresses: [{ host, port }],
      paired: false,
      reachable: true,
      inSubnet: false,
      rttMs: null,
      lastOk: 0,
      sources: ["manual"],
    };
  }

  async function connectTo(
    candidate: Candidate,
    options: { token?: string; silent?: boolean; background?: boolean } = {},
  ): Promise<void> {
    if (!stored || connecting || phase === "pairing") return;
    // A background retry keeps the pad on screen: the session stays
    // `connected` and only the transport is re-established.
    const background = options.background === true && phase === "connected";
    const known = knownServers.find((server) => server.pk && server.pk === candidate.pk);
    const legacyMatches = Boolean(
      !known &&
        candidate.pk &&
        stored.serverPublicKey &&
        toBase64Url(stored.serverPublicKey) === candidate.pk,
    );
    const deviceId = known?.deviceId ?? (legacyMatches ? stored.deviceId : undefined);
    const serverPublicKey = known
      ? fromBase64Url(known.pk)
      : legacyMatches
        ? stored.serverPublicKey
        : undefined;
    const isPaired = Boolean(deviceId && serverPublicKey);
    if (!background) {
      // Remember a first pairing so a failed attempt can be retried without
      // making the user tap again; a paired target needs no such memory.
      // Only a fresh user choice resets the bounded retry count: automatic
      // retries call connectTo again with pendingPairing already set.
      if (isPaired) {
        pendingPairing = null;
      } else {
        if (!pendingPairing) pairingRetries = 0;
        pendingPairing = candidate;
      }
    }
    const suppliedToken = options.token ?? (manualToken || token);
    const connectToken = isPaired ? undefined : suppliedToken || undefined;
    const addresses =
      candidate.addresses.length > 0 ? candidate.addresses : addressFrom(serverHost);
    // A discovered candidate carries one pk for all of its addresses. First
    // pairing may walk them because XX verifies that key before revealing the
    // phone's static key; a stale address that now belongs to another PC is
    // abandoned instead of pairing with it. A hand-typed address has no
    // identity to check, so it stays a single attempt.
    const expectedKey =
      !isPaired && candidate.pk ? fromBase64Url(candidate.pk) : undefined;
    const attempts = isPaired || expectedKey ? addresses : addresses.slice(0, 1);
    if (attempts.length === 0 || !attempts[0].host) {
      error = "请先填写电脑地址，例如 192.168.1.20:12000";
      return;
    }

    connecting = true;
    manualClose = false;
    lastAttemptAt = Date.now();
    clearReconnect();
    if (!background) {
      audio.detach();
      releaseDrag(true);
      // A fresh connection to (possibly) another PC must not offer a rebind
      // for the previous PC's field.
      rebindTarget = null;
      currentPk = candidate.pk || null;
      connectMs = null;
      error = "";
      notice = "";
      sas = "";
      latency = null;
      leaseBlocked = false;
      inputWarning = "";
      apps = [];
      serverName = candidate.name && candidate.name !== "电脑" ? candidate.name : "PalmPad";
      linkDown = false;
      phase = "connecting";
      status = isPaired ? "连接中…" : "等待电脑确认…";
      connectingLabel = `${candidate.name || "电脑"} · ${formatAddress(attempts[0].host, attempts[0].port)}`;
    } else {
      status = "正在重新连接…";
    }
    const started = performance.now();
    // Seeing a SAS means the PC already showed an approval prompt; retrying
    // automatically would pop it again, so this attempt forbids that.
    let sawSasThisAttempt = false;

    try {
      const info = await tryAddresses(
        attempts,
        async (address) => {
        serverHost = formatAddress(address.host, address.port);
        client?.close();
        const current = new PalmpadClient();
        client = current;
        let established = false;
        const connectOptions: ConnectOptions = {
          url: wsUrlFor(address.host, address.port),
          token: connectToken,
          identity: stored!.identity,
          deviceId,
          serverPublicKey,
          expectServerKey: expectedKey,
          deviceName: deviceName(),
          openTimeoutMs: 3000,
          handlers: {
            onSas: (code) => {
              // XX only (client.ts no longer reports SAS on IK reconnects).
              if (client !== current) return;
              sawSasThisAttempt = true;
              sas = code;
              phase = "pairing";
              status = "等待电脑确认";
            },
            onState: (state) => {
              // A replaced client may still deliver its close; it must not
              // touch the session the app has already moved on to.
              if (client !== current) return;
              if (state === "connected") {
                established = true;
                phase = "connected";
                linkDown = false;
                status = "已连接";
                error = "";
                leaseBlocked = false;
                reconnectAttempts = 0;
                pairingRetries = 0;
                pendingPairing = null;
                clearReconnect();
                audio.attach(current, mediaUrl(wsUrl()));
              } else if (state === "closed" && established) {
                // Keep the session on screen. The host has already ended the
                // live-text binding, so remember the field for a one-tap
                // rebind and clear the stale live id.
                if (liveTarget) rebindTarget = liveTarget;
                clearLiveLocal();
                phase = "connected";
                linkDown = true;
                status = "已断开，正在重连…";
                notice = "";
                audio.detach();
                // The socket is gone; dropping the client keeps every guarded
                // input from touching a closed lane (releaseDrag included).
                client = null;
                releaseDrag(true);
                padCancel();
                submitBusy = false;
                if (previewTimer) {
                  clearTimeout(previewTimer);
                  previewTimer = null;
                }
                scheduleReconnect();
              }
            },
            onSuperseded: (message) => {
              // A stale client can deliver this after the app already moved
              // on; only the current control session may change global state.
              if (client !== current) return;
              manualClose = true;
              clearReconnect();
              audio.detach();
              releaseDrag(true);
              linkDown = false;
              rebindTarget = null;
              phase = "closed";
              status = "已在另一页面使用";
              error = message || "已在另一页面使用";
              openSheet("error");
            },
            onTextResult: (result) => {
              previewActive = false;
              if (result.status === "failed") {
                error = `上屏失败：${result.detail ?? "未知原因"}`;
              } else {
                haptic(10);
                notice = result.status === "command" ? "已执行命令" : "已上屏";
              }
            },
            onError: (message) => {
              error = message;
            },
            onWarning: (message) => {
              inputWarning = message;
            },
            onLease: () => {
              leaseBlocked = true;
            },
            onLatency: (ms) => {
              latency = ms;
            },
            onApps: (list) => {
              apps = list;
            },
            onHistory: (list) => {
              historyEntries = mergeEntries(historyEntries, list);
            },
            onTextSync: (event) => {
              handleTextSync(event);
            },
            onTextTargetValue: (value) => {
              handleRemoteValue(value);
            },
            onAppResult: (result) => {
              appBusy = "";
              notice =
                result.status === "launched"
                  ? "已切换到电脑上的应用"
                  : `切换失败：${result.status}`;
              if (result.status !== "launched") error = notice;
            },
            onConfig: (key, value) => {
              if (key === "auto_send" && typeof value === "boolean") {
                autoSend = value;
              } else if (key === "hud") {
                hud = sanitizeHud(value);
              } else if (key === "input" && value && typeof value === "object") {
                const record = value as Record<string, unknown>;
                inputBackend = String(record.backend ?? "");
                inputDetail =
                  typeof record.detail === "string" && record.detail
                    ? record.detail
                    : null;
              } else if (key === "audio" && typeof value === "string") {
                audioBackend = value;
              } else if (key === "pointer") {
                pointerConfig = sanitizePointer(value);
                motion.setConfig(pointerConfig);
              }
            },
          },
        };
        try {
          return await (isPaired
            ? withTimeout(current.connect(connectOptions), 5000, () => current.close())
            : current.connect(connectOptions));
        } catch (failure) {
          current.close();
          throw failure;
        }
        },
        {
          // A wrong identity is just a stale address: try the next one.
          // A rejected pairing or a dead protocol is final for this candidate.
          stopOn: (failure) =>
            sawSasThisAttempt ||
            (isFatalConnectError(failure) && !isIdentityMismatch(failure)),
        },
      );

      connectMs = Math.round(performance.now() - started);
      const actualPk = toBase64Url(info.serverPublicKey);
      const actualFp = shortFingerprint(info.serverPublicKey);
      const parsed = splitHostPort(serverHost);
      const resolvedName =
        candidate.name && candidate.name !== "电脑" && candidate.name !== "手动地址"
          ? candidate.name
          : "PalmPad";
      serverName = resolvedName;
      knownServers = upsertServer({
        pk: actualPk,
        fp: actualFp,
        name: resolvedName,
        host: parsed.host,
        port: parsed.port,
        deviceId: info.deviceId,
        lastOk: Date.now(),
      });
      stored = {
        ...stored,
        deviceId: info.deviceId,
        serverPublicKey: info.serverPublicKey,
        deviceName: deviceName(),
      };
      save(stored);
      try {
        localStorage.setItem("palmpad.host", serverHost);
      } catch {
        // Host will be re-entered next time.
      }
      if (history.replaceState) {
        history.replaceState(null, "", location.pathname);
      }
      token = "";
      manualToken = "";
      currentPk = actualPk;
      pendingPairing = null;
      linkDown = false;
      notice = background
        ? "已恢复连接"
        : options.silent
          ? "已连接"
          : `已连接（${connectMs}ms）`;
      console.info(
        `[palmpad] connected in ${connectMs}ms src=${candidate.sources.join("+")} addr=${serverHost}`,
      );
    } catch (cause) {
      const fatal = isFatalConnectError(cause);
      if (background) {
        // Stay on the pad and keep retrying unless the pairing itself is gone.
        status = fatal ? "连接已失效" : "已断开，正在重连…";
        if (fatal) {
          linkDown = false;
          phase = "closed";
          error = describeConnectError(cause, isPaired);
          audio.detach();
        } else {
          scheduleReconnect();
        }
      } else {
        phase = "closed";
        linkDown = false;
        status = "连接失败";
        error = describeConnectError(cause, isPaired);
        audio.detach();
        // A first pairing that already showed a SAS must not retry by
        // itself: the PC would get another approval prompt.
        if (!fatal && !sawSasThisAttempt) scheduleReconnect();
        else pendingPairing = null;
      }
    } finally {
      connecting = false;
    }
  }

  const FATAL_CONNECT_CODES = new Set([
    "unknown_device",
    "device_revoked",
    "device_mismatch",
    "pairing_rejected",
    "invalid_token",
    "unsupported",
  ]);

  /** Errors that retrying cannot fix; the user must re-pair or update. */
  function isFatalConnectError(cause: unknown): boolean {
    if (cause instanceof RequestError && FATAL_CONNECT_CODES.has(cause.code)) {
      return true;
    }
    const text = cause instanceof Error ? cause.message : String(cause);
    return /unknown device|protocol|device revoked|pairing rejected|invalid token|expired token/i.test(
      text,
    );
  }

  /** The address answered with a different PC; the next address may be right. */
  function isIdentityMismatch(cause: unknown): boolean {
    return (
      (cause instanceof RequestError && cause.code === "identity_mismatch") ||
      /identity mismatch/i.test(cause instanceof Error ? cause.message : String(cause))
    );
  }

  function addressFrom(value: string): Array<{ host: string; port: number }> {
    const { host, port } = splitHostPort(value || location.host);
    return host ? [{ host, port }] : [];
  }

  function describeConnectError(cause: unknown, isPaired: boolean): string {
    const text = cause instanceof Error ? cause.message : String(cause);
    if (cause instanceof RequestError) {
      switch (cause.code) {
        case "unknown_device":
          return "电脑已不再认识这台手机，请在电脑上刷新二维码后重新配对。";
        case "device_revoked":
          return "这台手机已被电脑移除，请重新扫码配对。";
        case "device_mismatch":
          return "手机与电脑保存的设备密钥不一致，请重新扫码配对。";
        case "pairing_rejected":
          return "电脑拒绝了这次配对。";
        case "invalid_token":
          return "二维码已过期，请在电脑上刷新二维码后重试。";
        case "identity_mismatch":
          return isPaired
            ? "电脑身份与本地记录不一致，为安全起见已停止连接。"
            : "该地址上的电脑与发现信息不一致，已跳过。";
        default:
          break;
      }
    }
    if (isIdentityMismatch(cause)) {
      return isPaired
        ? "电脑身份与本地记录不一致，为安全起见已停止连接。"
        : "该地址上的电脑与发现信息不一致，已跳过。";
    }
    if (/cannot open WebSocket|WebSocket error|connection closed/i.test(text)) {
      return "无法连接电脑：请确认电脑端 PalmPad 正在运行，且手机与电脑在同一网络。";
    }
    if (/超时|timed out/i.test(text)) {
      return "连接超时：请确认手机和电脑在同一 Wi-Fi，且电脑端防火墙允许该端口。";
    }
    if (/unknown device/i.test(text)) {
      return "电脑已不再认识这台手机，请在电脑上刷新二维码后重新配对。";
    }
    if (/protocol/i.test(text)) {
      return "电脑端协议版本不匹配，请更新 PalmPad 后重试。";
    }
    if (/mismatch/i.test(text)) {
      return "电脑身份与本地记录不一致，为安全起见已停止连接。";
    }
    return isPaired ? `连接失败：${text}` : `配对失败：${text}`;
  }

  async function scanLan(mode: "broadcast" | "deep"): Promise<void> {
    if (!discoveryHandle) return;
    if (mode === "broadcast") scanning = true;
    else deepScanning = true;
    discoveryNotice = "";
    try {
      const ports = [
        ...new Set([...knownServers.map((server) => server.port), 12000, 12001, 12002]),
      ];
      const found = await discoveryHandle.scan(mode, ports);
      foundServers = mergeFound(foundServers, found);
      if (found.length === 0) {
        discoveryNotice =
          mode === "deep"
            ? "深度扫描没有找到电脑：确认在同一网络，且电脑端已启动。"
            : "广播没有收到回应；路由器可能隔离了广播，可以试深度扫描。";
      } else {
        onDiscoveryUpdate();
      }
    } catch (cause) {
      discoveryNotice = `扫描失败：${cause instanceof Error ? cause.message : String(cause)}`;
    } finally {
      scanning = false;
      deepScanning = false;
    }
  }

  function choose(candidate: Candidate): void {
    haptic(6);
    // A tap is a fresh user intent: reset the bounded pairing retry counter.
    pairingRetries = 0;
    pendingPairing = null;
    if (candidate.paired) {
      void connectTo(candidate);
    } else {
      void connectTo(candidate, { token: manualToken || undefined });
    }
  }

  async function connectManual(): Promise<void> {
    if (!serverHost.trim()) {
      error = "请先填写电脑地址，例如 192.168.1.20:12000";
      return;
    }
    pairingRetries = 0;
    pendingPairing = null;
    await connectTo(candidateForAddress(serverHost, manualToken || token || undefined), {
      token: manualToken || token || undefined,
    });
  }

  function cancelPairing(): void {
    manualClose = true;
    clearReconnect();
    releaseDrag(true);
    client?.close();
    client = null;
    connecting = false;
    linkDown = false;
    pendingPairing = null;
    pairingRetries = 0;
    reconnectAttempts = 0;
    phase = "idle";
    status = "未连接";
    sas = "";
    error = "";
  }

  function disconnectSession(): void {
    manualClose = true;
    clearReconnect();
    audio.detach();
    releaseDrag(true);
    padCancel();
    client?.close();
    client = null;
    clearLiveLocal();
    if (previewTimer) {
      clearTimeout(previewTimer);
      previewTimer = null;
    }
    composerPanel = null;
    submitBusy = false;
    linkDown = false;
    pendingPairing = null;
    pairingRetries = 0;
    reconnectAttempts = 0;
    rebindTarget = null;
    phase = "idle";
    status = "未连接";
    latency = null;
    leaseBlocked = false;
    inputWarning = "";
    sheet = null;
  }

  /** "立即重试" on the reconnect bar: skip the remaining backoff. */
  function retryNow(): void {
    clearReconnect();
    void reconnectNow();
  }

  /**
   * "切换电脑" on the reconnect bar: end the retained session and return to
   * the picker. The saved list stays, so the user can pick another PC (or the
   * same one) without re-pairing.
   */
  function switchComputer(): void {
    manualClose = true;
    clearReconnect();
    audio.detach();
    releaseDrag(true);
    padCancel();
    client?.close();
    client = null;
    linkDown = false;
    pendingPairing = null;
    pairingRetries = 0;
    reconnectAttempts = 0;
    rebindTarget = null;
    phase = "closed";
    status = "已断开";
    latency = null;
    leaseBlocked = false;
    inputWarning = "";
    error = "";
  }

  /** One button, two states: the controller owns the stream and intent. */
  function toggleAudio(): void {
    audio.toggleFromGesture();
  }

  function syncTextareaHeight(): void {
    if (!textareaEl) return;
    const visual = window.visualViewport?.height ?? viewportH ?? 700;
    const max = Math.min(200, Math.round(visual * 0.32));
    textareaEl.style.height = "auto";
    textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, max)}px`;
  }

  function onInput(): void {
    syncTextareaHeight();
    if (!connected) return;
    previewActive = text.trim().length > 0;
    // While the IME is composing, tell the host not to write yet; the timer is
    // still used so a burst of composition updates collapses into one message.
    schedulePreview(composing ? 0 : 150);
  }

  /** Previews may write only after the bind-time seed choice is resolved. */
  function previewLiveId(): string | null {
    return seedValue === null ? liveId : null;
  }

  function schedulePreview(delay: number): void {
    if (previewTimer) clearTimeout(previewTimer);
    previewTimer = setTimeout(() => {
      previewTimer = null;
      if (!client || !connected) return;
      lastSentText = text;
      client.preview(draftId, text, { liveId: previewLiveId(), composing });
    }, delay);
  }

  function sendPreviewNow(): void {
    if (!client || !connected) return;
    if (previewTimer) {
      clearTimeout(previewTimer);
      previewTimer = null;
    }
    lastSentText = text;
    client.preview(draftId, text, { liveId: previewLiveId(), composing });
  }

  function onCompositionStart(): void {
    composing = true;
  }

  function onCompositionEnd(): void {
    composing = false;
    // The final `input` event may land just after compositionend; flush once
    // the textarea value has settled so the host writes the committed text.
    setTimeout(() => {
      if (connected) sendPreviewNow();
    }, 0);
  }

  function clearDraft(): void {
    text = "";
    previewActive = false;
    remoteValue = null;
    if (previewTimer) {
      clearTimeout(previewTimer);
      previewTimer = null;
    }
    lastSentText = "";
    client?.preview(draftId, "", { liveId: previewLiveId() });
    syncTextareaHeight();
    textareaEl?.focus();
  }

  /** The tools grid and the shortcut keyboard share one slot below the card. */
  function toggleComposerPanel(panel: "tools" | "keyboard"): void {
    haptic(5);
    if (composerPanel === panel) {
      composerPanel = null;
      return;
    }
    // The system IME and a custom panel must never be open together.
    textareaEl?.blur();
    composerPanel = panel;
  }

  function onComposerFocus(): void {
    composerPanel = null;
  }

  function onComposerKeydown(event: KeyboardEvent): void {
    if (event.key !== "Enter" || event.shiftKey) return;
    if (event.isComposing || composing || event.keyCode === 229) return;
    if (!text.trim() || seedValue !== null || submitBusy || !connected) return;
    event.preventDefault();
    sendFromComposer();
  }

  function sendFromComposer(): void {
    if (composerPanel === null) textareaEl?.focus({ preventScroll: true });
    void submitDraft(false);
  }

  function openHistoryFromComposer(): void {
    haptic(6);
    composerPanel = null;
    historyOpen = true;
    client?.requestHistory(80);
  }

  function bindFromComposer(): void {
    if (!supportsLive || bindBusy) return;
    if (liveId) {
      composerPanel = null;
      openTargetSheet();
      return;
    }
    composerPanel = null;
    bindTarget();
  }

  function clearLiveLocal(): void {
    bindSeq += 1;
    liveId = null;
    liveTarget = null;
    liveSync = null;
    liveDetail = null;
    bindBusy = false;
    seedValue = null;
    remoteValue = null;
    fieldList = null;
    targetSheetOpen = false;
  }

  /** End the live session on the host and locally; the field content is kept. */
  function endLive(restore = false): void {
    const id = liveId;
    clearLiveLocal();
    if (client && id) client.cancelText(draftId, id, restore);
  }

  function bindTarget(field: string | null = null): void {
    if (!client || !connected) return;
    const current = client;
    const seq = ++bindSeq;
    lastBindField = field;
    bindBusy = true;
    liveDetail = null;
    seedValue = null;
    remoteValue = null;
    current
      .bindText(text, field)
      .then((result) => {
        if (seq !== bindSeq || !connected) {
          // The connection dropped while the host was resolving the field.
          if (result.status === "bound" && result.liveId) {
            current.cancelText(draftId, result.liveId, false);
          }
          return;
        }
        bindBusy = false;
        applyBindResult(result);
      })
      .catch((cause) => {
        if (seq !== bindSeq) return;
        bindBusy = false;
        liveDetail = cause instanceof Error ? cause.message : String(cause);
      });
  }

  /** Re-bind the field that was mirrored before the connection dropped. */
  function rebindLive(): void {
    if (!rebindTarget || !connected || bindBusy) return;
    const field = lastBindField;
    rebindTarget = null;
    bindTarget(field);
  }

  function applyBindResult(result: TextTargetResult): void {
    if (result.status !== "bound" || !result.liveId || !result.target) {
      // Keep an older session: a failed rebind must not strand the draft.
      if (result.status === "busy") {
        liveDetail = "另一台设备正在同步输入框，请先在那边结束";
      } else if (result.status === "needs_focus") {
        liveDetail = "先在电脑上点一下目标输入框，再回来绑定";
      } else if (result.detail?.startsWith("permission")) {
        liveDetail = "电脑未授权输入框识别（fields），请在电脑控制台勾选";
      } else {
        liveDetail = result.detail ?? "电脑无法绑定这个输入框";
      }
      return;
    }
    liveId = result.liveId;
    liveTarget = result.target;
    liveSync = "syncing";
    liveDetail = result.detail;
    remoteValue = null;
    targetSheetOpen = false;
    fieldList = null;
    rebindTarget = null;
    // Only a live-capable field seeds the draft: in monitor mode the text is
    // inserted once at send time, so seeding would duplicate the field value.
    const value = result.target.live ? result.target.value : undefined;
    const choice = seedChoice(text, value);
    if (choice === "seed" && value) {
      text = value;
      // The host already holds this value; no preview is needed.
      lastSentText = value;
      syncTextareaHeight();
    } else if (choice === "ask") {
      seedValue = value ?? null;
    }
    // A draft typed before binding should start mirroring immediately; the
    // host diffs from the current field value to the phone text.
    if (choice === "none" && text !== "" && text !== (value ?? "")) {
      sendPreviewNow();
    }
  }

  function loadSeedValue(): void {
    if (seedValue === null) return;
    text = seedValue;
    lastSentText = seedValue;
    seedValue = null;
    syncTextareaHeight();
    void Promise.resolve().then(placeCaretAtEnd);
  }

  function overwriteSeed(): void {
    seedValue = null;
    sendPreviewNow();
  }

  function loadRemoteValue(): void {
    if (remoteValue === null) return;
    text = remoteValue;
    lastSentText = remoteValue;
    remoteValue = null;
    syncTextareaHeight();
    void Promise.resolve().then(placeCaretAtEnd);
  }

  function placeCaretAtEnd(): void {
    const element = textareaEl;
    if (!element) return;
    const end = element.value.length;
    element.setSelectionRange(end, end);
  }

  function handleTextSync(event: TextSyncEvent): void {
    if (!liveId || event.liveId !== liveId) return;
    liveSync = event.state;
    liveDetail = event.detail;
    if (event.state === "syncing") remoteValue = null;
    if (event.state === "ended") {
      liveId = null;
      liveTarget = null;
      seedValue = null;
      remoteValue = null;
    }
  }

  function handleRemoteValue(value: TextTargetValue): void {
    if (!liveId || value.liveId !== liveId) return;
    // While the seed choice is open the draft is intentionally different from
    // the field; never overwrite it behind the user's back. Keep the choice
    // card pointing at the newest computer value.
    if (seedValue !== null) {
      seedValue = value.text;
      return;
    }
    const idle = canAdoptRemote({
      text,
      lastSent: lastSentText,
      composing,
      pending: previewTimer !== null,
    });
    if (idle) {
      text = value.text;
      lastSentText = value.text;
      remoteValue = null;
      syncTextareaHeight();
      void Promise.resolve().then(placeCaretAtEnd);
    } else {
      remoteValue = value.text;
    }
  }

  function openTargetSheet(): void {
    if (!client || !connected) return;
    composerPanel = null;
    targetSheetOpen = true;
    refreshFields();
  }

  function refreshFields(): void {
    if (!client || !connected) return;
    const current = client;
    fieldsBusy = true;
    current
      .requestTextFields()
      .then((list) => {
        fieldsBusy = false;
        fieldList = list;
      })
      .catch((cause) => {
        fieldsBusy = false;
        fieldList = {
          request: "",
          app: "",
          fields: [],
          detail: cause instanceof Error ? cause.message : String(cause),
        };
      });
  }

  async function submitDraft(force: boolean): Promise<void> {
    const body = text.trim();
    if (!body || !connected || !client || submitBusy) return;
    // The bind-time choice must be explicit; sending here would clear a field
    // the user has not decided about yet.
    if (seedValue !== null) return;
    if (previewTimer) {
      clearTimeout(previewTimer);
      previewTimer = null;
    }
    const id = draftId;
    const live = liveId;
    error = "";
    notice = "";
    submitBusy = true;
    try {
      const result = await client.commit(id, body, autoSend, {
        liveId: live,
        force,
      });
      if (result.status !== "failed") {
        text = "";
        previewActive = false;
        lastSentText = "";
        counters.commits += 1;
        syncTextareaHeight();
        draftId = newId();
        clearLiveLocal();
        if (result.entryId !== undefined && result.at !== undefined) {
          historyEntries = mergeEntries(historyEntries, [
            {
              id: result.entryId,
              app: result.app ?? "",
              text: body,
              status: result.status,
              at: result.at,
            },
          ]);
        }
      }
      // A failed commit keeps the draft id and the live session: the user can
      // rebind or force-overwrite and retry the same id without a double insert.
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause);
    } finally {
      submitBusy = false;
    }
  }

  function showToast(message: string): void {
    toastText = message;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toastText = "";
    }, 1600);
  }

  function feedback(message: string): void {
    padFb = message;
    if (fbTimer) clearTimeout(fbTimer);
    fbTimer = setTimeout(() => {
      padFb = "";
    }, 560);
  }

  function spawnRipple(x: number, y: number, kind: "left" | "right" | "middle"): void {
    const id = ++rippleSeq;
    ripples = [...ripples.slice(-4), { id, x, y, kind }];
    setTimeout(() => {
      ripples = ripples.filter((r) => r.id !== id);
    }, 450);
  }

  function openSheet(kind: "error" | "session"): void {
    composerPanel = null;
    sheet = kind;
  }

  function closeSheet(): void {
    sheet = null;
  }

  async function toggleFullscreen(): Promise<void> {
    if (!fullscreenSupported) return;
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await document.documentElement.requestFullscreen();
    } catch {
      // Denied or unsupported.
    }
  }

  function handlePad(events: TouchpadEvent[], speed = 0, point?: { x: number; y: number }): void {
    for (const event of events) {
      // Drag mode owns the left button. A stray tap or tap-drag must not click
      // or silently release the latch while the other finger is moving.
      if (dragLocked && (event.kind === "click" || event.kind === "button")) continue;
      counters.pointer += 1;
      switch (event.kind) {
        case "move": {
          const step = motion.step(event.dx, event.dy, speed);
          if (step.dx !== 0 || step.dy !== 0) client?.move(step.dx, step.dy);
          break;
        }
        case "scroll":
          if (event.dx !== 0 || event.dy !== 0) client?.scroll(event.dy, event.dx);
          break;
        case "zoom":
          client?.zoom(event.delta);
          break;
        case "click": {
          client?.click(event.button);
          haptic(event.button === "left" ? 6 : 12);
          feedback(event.button === "right" ? "右键" : event.button === "middle" ? "中键" : "左键");
          if (point) spawnRipple(point.x, point.y, event.button);
          break;
        }
        case "button":
          client?.mouseButton(event.button, event.down);
          if (event.down) haptic(10);
          break;
        case "swipe":
          handleSwipe(event.fingers, event.direction);
          break;
      }
    }
  }

  function handleSwipe(fingers: 3 | 4, direction: "left" | "right" | "up" | "down"): void {
    if (!pointerConfig.gestures) return;
    haptic(12);
    if (fingers === 3) {
      client?.key("tab", { alt: true, shift: direction === "right" });
      feedback("切换窗口");
    } else if (direction === "left") {
      client?.key("left", { alt: true });
      feedback("后退");
    } else if (direction === "right") {
      client?.key("right", { alt: true });
      feedback("前进");
    }
  }

  function fingerAt(event: PointerEvent): { x: number; y: number } {
    const rect = padEl?.getBoundingClientRect();
    if (!rect) return { x: 0, y: 0 };
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  }

  function padDown(event: PointerEvent): void {
    if (!connected) return;
    if (event.pointerType === "touch" && Math.max(event.width, event.height) > 70) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    padTouched = true;
    if (document.activeElement instanceof HTMLTextAreaElement) {
      document.activeElement.blur();
    }
    composerPanel = null;
    lastPadAt = event.timeStamp;
    lastPadX = event.clientX;
    lastPadY = event.clientY;
    padSpeed = 0;
    motion.reset();
    activePointers.add(event.pointerId);
    const point = fingerAt(event);
    finger = { ...point, show: true, two: activePointers.size >= 2 };
    pad.down(event.pointerId, event.clientX, event.clientY, performance.now());
    if (padLongPressTimer) clearTimeout(padLongPressTimer);
    padLongPressTimer = setTimeout(() => {
      padLongPressTimer = null;
      handlePad(pad.longPress(performance.now()), 0, finger);
    }, 550);
  }

  function padMove(event: PointerEvent): void {
    if (!connected) return;
    const coalesced =
      typeof event.getCoalescedEvents === "function" ? event.getCoalescedEvents() : [];
    const points = coalesced.length > 0 ? coalesced : [event];
    for (const point of points) {
      const dt = Math.max(1, point.timeStamp - lastPadAt);
      const dx = point.clientX - lastPadX;
      const dy = point.clientY - lastPadY;
      const instant = Math.min(5, Math.hypot(dx, dy) / dt);
      padSpeed = padSpeed * 0.55 + instant * 0.45;
      lastPadAt = point.timeStamp;
      lastPadX = point.clientX;
      lastPadY = point.clientY;
      handlePad(
        pad.move(event.pointerId, point.clientX, point.clientY),
        padSpeed,
      );
    }
    const point = fingerAt(event);
    finger = { ...point, show: true, two: activePointers.size >= 2 };
  }

  function padUp(event: PointerEvent): void {
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    if (padLongPressTimer) {
      clearTimeout(padLongPressTimer);
      padLongPressTimer = null;
    }
    padSpeed = 0;
    const point = fingerAt(event);
    activePointers.delete(event.pointerId);
    if (activePointers.size === 0) finger = { ...finger, show: false, two: false };
    else finger = { ...finger, two: true };
    handlePad(pad.up(event.pointerId, performance.now()), 0, point);
  }

  function padCancel(): void {
    if (padLongPressTimer) {
      clearTimeout(padLongPressTimer);
      padLongPressTimer = null;
    }
    padSpeed = 0;
    activePointers.clear();
    finger = { ...finger, show: false, two: false };
    handlePad(pad.cancel());
  }

  /* ---------- 单手边缘滚动条 ---------- */

  function railDown(event: PointerEvent): void {
    if (!connected) return;
    event.stopPropagation();
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    railPointerId = event.pointerId;
    railLastY = event.clientY;
    railCarry = 0;
    railActive = true;
    padTouched = true;
    haptic(5);
  }

  function railMove(event: PointerEvent): void {
    if (railPointerId !== event.pointerId || !connected) return;
    event.stopPropagation();
    const dy = event.clientY - railLastY;
    railLastY = event.clientY;
    railCarry += dy * 0.45;
    const step = Math.trunc(railCarry);
    if (step !== 0) {
      railCarry -= step;
      counters.pointer += 1;
      client?.scroll(-step, 0);
    }
  }

  function railUp(event: PointerEvent): void {
    if (railPointerId !== event.pointerId) return;
    event.stopPropagation();
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    railPointerId = null;
    railCarry = 0;
    railActive = false;
  }

  /* ---------- 拖拽锁 ---------- */

  function toggleDrag(): void {
    if (!connected) return;
    if (dragLocked) {
      releaseDrag();
      return;
    }
    dragLocked = true;
    counters.pointer += 1;
    client?.mouseButton("left", true);
    haptic(12);
    feedback("拖拽中 · 再点结束");
  }

  function releaseDrag(quiet = false): void {
    if (!dragLocked) return;
    dragLocked = false;
    counters.pointer += 1;
    client?.mouseButton("left", false);
    if (!quiet) {
      haptic(7);
      feedback("拖拽结束");
    }
  }

  function press(key: string): void {
    haptic(6);
    counters.key += 1;
    client?.key(key, { ctrl, alt, shift });
  }

  function pressCombo(combo: ComboKey): void {
    haptic(9);
    counters.key += 1;
    client?.key(combo.key, { ctrl: combo.ctrl, alt: combo.alt, shift: combo.shift });
    feedback(`${combo.modLabel} + ${combo.keyLabel}`);
  }

  function resetPairing(): void {
    manualClose = true;
    clearReconnect();
    audio.detach();
    releaseDrag(true);
    client?.close();
    client = null;
    clearLiveLocal();
    if (previewTimer) {
      clearTimeout(previewTimer);
      previewTimer = null;
    }
    composerPanel = null;
    submitBusy = false;
    const pk = currentPk;
    if (pk) {
      audio.forgetServer(pk);
      // Forget one PC; the shared client identity keeps other pairings valid.
      knownServers = removeServer(pk);
    } else {
      forget();
      knownServers = [];
    }
    if (stored) {
      const legacyPk = stored.serverPublicKey ? toBase64Url(stored.serverPublicKey) : null;
      if (!pk || legacyPk === pk) {
        stored = { ...stored, deviceId: undefined, serverPublicKey: undefined };
        save(stored);
      } else {
        stored = loadState();
      }
    } else {
      stored = loadState();
    }
    if (knownServers.length > 0) {
      const latest = [...knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
      serverHost = formatAddress(latest.host, latest.port);
    } else {
      serverHost = readHost();
    }
    currentPk = null;
    foundServers = [];
    linkDown = false;
    pendingPairing = null;
    pairingRetries = 0;
    reconnectAttempts = 0;
    rebindTarget = null;
    phase = "idle";
    status = "未连接";
    sas = "";
    error = "";
    notice = "";
    token = "";
    manualToken = "";
    leaseBlocked = false;
    inputWarning = "";
    sheet = null;
  }

  function newId(): string {
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  }
</script>

<main
  class="app"
  style={`--composer-h:${composerH}px;--kb-inset:${kbInset}px`}
>
  {#if connected && hud.mode === "strip"}
    <div class="hud strip" style={`--hud-opacity:${Math.min(1, hud.opacity + 0.52)}`} aria-hidden="true">
      <p class="hud-main">{hudMain}</p>
      <p class="hud-vars">{hudVars}</p>
    </div>
  {/if}

  <header class="topbar">
    {#if sessionActive}
      <button
        type="button"
        class="top-pill"
        class:down={linkDown}
        onclick={() => openSheet("session")}
        aria-label={linkDown ? "连接已断开，正在重连" : "当前连接与偏好设置"}
      >
        <span class="dot" class:idle={linkDown}></span>
        <strong class="conn-name">{serverName}</strong>
        {#if linkDown}
          <span class="history-sub">重连中…</span>
        {/if}
        <svg class="conn-chev" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 9 6 6 6-6" />
        </svg>
      </button>
      <div class="top-actions">
        <button
          type="button"
          class="icon-btn audio-toggle"
          class:on={audioStatus !== "off"}
          class:busy={audioStatus === "starting"}
          onclick={toggleAudio}
          disabled={linkDown}
          aria-pressed={audioStatus !== "off"}
          aria-label={audioStatus !== "off" ? "关闭电脑声音" : "打开电脑声音"}
          title={audioStatus !== "off" ? "关闭电脑声音" : "打开电脑声音"}
        >
          {#if audioStatus !== "off"}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z" />
              <path d="M15.2 9.2a4 4 0 0 1 0 5.6M18 6.6a7.6 7.6 0 0 1 0 10.8" />
            </svg>
          {:else}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z" />
              <path d="m16 9.5 5 5M21 9.5l-5 5" />
            </svg>
          {/if}
        </button>
        {#if fullscreenSupported}
          <button
            type="button"
            class="icon-btn"
            onclick={() => void toggleFullscreen()}
            aria-label={isFullscreen ? "退出全屏" : "进入全屏"}
            title={isFullscreen ? "退出全屏" : "进入全屏"}
          >
            {#if isFullscreen}
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" />
              </svg>
            {:else}
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />
              </svg>
            {/if}
          </button>
        {/if}
        <button
          type="button"
          class="icon-btn"
          onclick={() => {
            haptic(6);
            composerPanel = null;
            appsOpen = true;
          }}
          aria-label="电脑上的应用"
          title="电脑上的应用"
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="4" y="4" width="5.4" height="5.4" rx="1.6" />
            <rect x="14.6" y="4" width="5.4" height="5.4" rx="1.6" />
            <rect x="4" y="14.6" width="5.4" height="5.4" rx="1.6" />
            <rect x="14.6" y="14.6" width="5.4" height="5.4" rx="1.6" />
          </svg>
        </button>
      </div>
    {:else}
      <div class="top-pill" style="pointer-events:none">
        <span class="dot idle"></span>
        <strong class="conn-name">PalmPad</strong>
        <span class="history-sub">{status}</span>
      </div>
    {/if}
  </header>

  {#if phase === "pairing"}
    <section class="setup">
      <div class="setup-card pairing-card">
        <div class="sas-shield" aria-hidden="true">
          <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z" />
            <path d="m9 12 2 2 4-4" />
          </svg>
        </div>
        <p class="sas-label">核对电脑端配对安全码</p>
        <p class="sas-code">{formattedSas}</p>
        <p class="sas-hint">请确认电脑屏幕上显示的数字与上方完全一致后再点允许；若数字不符请立即取消。</p>
        <button type="button" class="ghost-btn full" onclick={cancelPairing}>取消本次配对</button>
      </div>

      <div class="hud setup-hud" style={`--hud-opacity:${hud.opacity}`} aria-hidden="true">
        <p class="hud-main">{hudMain}</p>
        <p class="hud-vars">{hudVars}</p>
      </div>
    </section>
  {:else if !sessionActive}
    <section class="setup">
      <div class="setup-card">
        <div class="setup-head">
          <svg class="setup-logo" viewBox="0 0 1024 1024" aria-hidden="true">
            <rect class="tile" width="1024" height="1024" rx="224" />
            <rect class="outline" x="192" y="144" width="640" height="480" rx="112" fill="none" stroke-width="64" />
            <circle class="eye" cx="512" cy="384" r="92" />
            <rect class="bar" x="352" y="728" width="64" height="104" rx="32" />
            <rect class="bar-accent" x="480" y="664" width="64" height="168" rx="32" />
            <rect class="bar" x="608" y="728" width="64" height="104" rx="32" />
          </svg>
          <div>
            <h1>连接电脑</h1>
            <p class="setup-sub">触控板 · 语音上屏 · 系统音频</p>
          </div>
        </div>

        {#if phase === "connecting"}
          <div class="connecting-box">
            <span class="radar-dot"></span>
            <p class="lead">{connectingLabel ? `正在连接 ${connectingLabel}` : "正在建立加密通道…"}</p>
          </div>
        {:else if candidates.length === 0}
          <p class="lead">
            {nativeShell
              ? "正在搜寻同一局域网中运行 PalmPad 的电脑…"
              : "首次使用请用手机相机扫描电脑端二维码；或展开下方手动填写地址。"}
          </p>
        {:else}
          <p class="lead">选择下方电脑一键直连。首次连接需在电脑上确认 6 位验证码。</p>
        {/if}

        <div class="server-list">
          {#each candidates as candidate (candidate.pk || candidate.fp || candidate.addresses[0]?.host)}
            <button
              type="button"
              class="server-row"
              class:active={currentPk === candidate.pk && phase === "connecting"}
              disabled={phase === "connecting"}
              onclick={() => choose(candidate)}
            >
              <span class="server-ico" aria-hidden="true">
                <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                  <rect x="3" y="4" width="18" height="12" rx="2" />
                  <path d="M8 20h8M12 16v4" />
                </svg>
              </span>
              <span class="server-info">
                <span class="server-main">
                  <span class="server-name">{candidate.name || "PalmPad"}</span>
                  {#if candidate.paired}<span class="badge">已配对</span>{/if}
                  {#if candidate.reachable}<span class="badge online">在线</span>{/if}
                </span>
                <span class="server-addr">
                  {#if candidate.addresses[0]}
                    {formatAddress(candidate.addresses[0].host, candidate.addresses[0].port)}
                  {:else}
                    未广播地址
                  {/if}
                  {#if candidate.fp} · {candidate.fp}{/if}
                </span>
              </span>
              <svg class="server-go" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m9 18 6-6-6-6" />
              </svg>
            </button>
          {/each}
        </div>

        {#if nativeShell}
          <div class="scan-actions">
            <button type="button" class="ghost" disabled={scanning || deepScanning} onclick={() => void scanLan("broadcast")}>
              {scanning ? "扫描中…" : "扫描局域网"}
            </button>
            <button type="button" class="ghost" disabled={scanning || deepScanning} onclick={() => void scanLan("deep")}>
              {deepScanning ? "深度扫描中…" : "深度扫描"}
            </button>
          </div>
        {/if}
        {#if discoveryNotice}
          <p class="note">{discoveryNotice}</p>
        {/if}

        {#if error}
          <div class="setup-error">
            <p>{error}</p>
            <div class="error-actions">
              {#if leaseBlocked}
                <button type="button" class="primary" onclick={() => { client?.takeControl(); leaseBlocked = false; error = ""; }}>接管控制权</button>
              {/if}
              {#if currentPk || knownServers.length > 0}
                <button type="button" class="ghost-btn" onclick={resetPairing}>清除已存配对</button>
              {/if}
            </div>
          </div>
        {/if}

        {#if token}
          <button type="button" class="primary" onclick={() => void connectManual()}>立即连接</button>
        {/if}

        {#if !token}
          <details class="manual" open={candidates.length === 0 && !nativeShell}>
            <summary>手动输入电脑地址</summary>
            <div class="field-row">
              <label for="host">电脑 IP 与端口</label>
              <input id="host" bind:value={serverHost} placeholder="192.168.1.20:12000" inputmode="url" autocapitalize="off" autocorrect="off" spellcheck="false" />
            </div>
            <div class="field-row">
              <label for="token">配对令牌（可选）</label>
              <input id="token" bind:value={manualToken} placeholder="扫码自动填入，手动可留空" autocapitalize="off" autocorrect="off" spellcheck="false" />
            </div>
            <button type="button" class="primary" onclick={() => void connectManual()}>连接</button>
          </details>
        {/if}
      </div>

      <div class="hud setup-hud" style={`--hud-opacity:${hud.opacity}`} aria-hidden="true">
        <p class="hud-main">{hudMain}</p>
        <p class="hud-vars">{hudVars}</p>
      </div>
    </section>
  {:else}
    <section
      class="pad"
      class:touched={padTouched}
      class:drag-locked={dragLocked}
      class:has-rail={prefs.scrollRail}
      bind:this={padEl}
      onpointerdown={padDown}
      onpointermove={padMove}
      onpointerup={padUp}
      onpointercancel={padCancel}
      role="presentation"
    >
      <HistoryStrip
        entries={historyEntries}
        fontPx={historyFontPx}
        limit={historyRows}
      />

      {#if hud.mode === "watermark"}
        <div class="hud-panel" style={`--hud-opacity:${hud.opacity}`} aria-hidden="true">
          <dl>
            {#each hudFields as field (field.label)}
              <div class="hud-field">
                <dt>{field.label}</dt>
                <dd>{field.value}</dd>
              </div>
            {/each}
          </dl>
        </div>
      {/if}

      {#if coach}
        <div class="pad-coach">
          单指移动 · 轻点左键 · 长按右键<br />双指滚屏/缩放 · 三指横扫切窗
        </div>
      {/if}

            {#each ripples as ripple (ripple.id)}
              <div
                class="ripple"
                class:right={ripple.kind === "right"}
                class:middle={ripple.kind === "middle"}
                style={`left:${ripple.x}px;top:${ripple.y}px`}
              ></div>
            {/each}

            {#if finger.show}
              <div class="finger" class:two={finger.two} style={`left:${finger.x}px;top:${finger.y}px`}></div>
            {/if}

            {#if padFb}<div class="keyfb show">{padFb}</div>{/if}
            {#if toastText}<div class="toast show" role="status" aria-live="polite">{toastText}</div>{/if}

            {#if prefs.scrollRail}
              <div
                class="pad-scroll-rail"
                class:active={railActive}
                onpointerdown={railDown}
                onpointermove={railMove}
                onpointerup={railUp}
                onpointercancel={railUp}
                role="slider"
                aria-label="单手上下滚动条"
                aria-valuenow={0}
                tabindex="-1"
              >
                <span class="rail-grip" aria-hidden="true"></span>
              </div>
            {/if}
    </section>


    {#if linkDown || inputWarning || error}
      <div class="notice-stack">
        {#if linkDown}
          <div class="notice-bar warn reconnect" role="status">
            <span>
              {reconnectCountdown > 0
                ? `连接已断开，${reconnectCountdown}s 后重试`
                : "正在重新连接…"}
            </span>
            <button type="button" onclick={retryNow}>重试</button>
            <button type="button" onclick={switchComputer}>换电脑</button>
          </div>
        {/if}
        {#if inputWarning}
          <div class="notice-bar warn" role="status"><span>{inputWarning}</span></div>
        {/if}
        {#if error}
          <div class="notice-bar error" role="alert">
            <span>{error}</span>
            <button type="button" onclick={() => openSheet("error")}>处理</button>
          </div>
        {/if}
      </div>
    {/if}

    <div class="composer-shell" class:kb-open={kbInset > 0} bind:clientHeight={composerH}>
      {#if liveId && liveTarget}
        <div class="composer-status active">
          <span
            class="target-dot"
            class:ok={targetPhase(liveTarget, liveSync) === "live"}
            class:warn={targetPhase(liveTarget, liveSync) === "paused" ||
              targetPhase(liveTarget, liveSync) === "lost"}
            aria-hidden="true"
          ></span>
          <button
            type="button"
            class="target-main"
            onclick={openTargetSheet}
            title="重新选择电脑输入框"
          >
            <span class="target-name">{targetLabel(liveTarget)}</span>
            <span class="target-state">{targetStatus(liveTarget, liveSync, liveDetail)}</span>
          </button>
          <button type="button" class="target-end" onclick={() => endLive(false)}>
            结束
          </button>
        </div>
      {:else if bindBusy}
        <p class="composer-note" role="status">正在绑定电脑输入框…</p>
      {:else if rebindTarget && connected}
        <div class="composer-status">
          <span class="target-dot warn" aria-hidden="true"></span>
          <button
            type="button"
            class="target-main"
            onclick={rebindLive}
            title="重新绑定上次的电脑输入框"
          >
            <span class="target-name">{targetLabel(rebindTarget)}</span>
            <span class="target-state">连接已恢复，点此重新绑定</span>
          </button>
          <button type="button" class="target-end" onclick={() => (rebindTarget = null)}>
            忽略
          </button>
        </div>
      {:else if liveDetail}
        <p class="composer-note" role="status">{liveDetail}</p>
      {/if}

      {#if seedValue !== null}
        <div class="target-alert">
          <p class="target-alert-text">电脑输入框已有内容，请选择以哪边为准</p>
          <div class="target-alert-actions">
            <button type="button" class="alert-btn" onclick={loadSeedValue}>
              载入电脑内容
            </button>
            <button type="button" class="alert-btn primary" onclick={overwriteSeed}>
              用手机内容覆盖
            </button>
          </div>
        </div>
      {/if}

      {#if liveTarget && liveSync && liveSync !== "syncing" && liveSync !== "ended"}
        <div class="target-alert">
          <p class="target-alert-text">
            {targetStatus(liveTarget, liveSync, liveDetail)}
            {#if liveDetail && liveDetail !== targetStatus(liveTarget, liveSync, null)}
              · {liveDetail}
            {/if}
          </p>
          <div class="target-alert-actions">
            {#if remoteValue !== null}
              <button type="button" class="alert-btn" onclick={loadRemoteValue}>
                载入电脑内容
              </button>
            {/if}
            {#if canOverwrite(liveSync)}
              <button
                type="button"
                class="alert-btn primary"
                onclick={() => void submitDraft(true)}
              >
                用手机内容覆盖并发送
              </button>
            {/if}
            <button type="button" class="alert-btn" onclick={() => bindTarget()}>
              重新绑定
            </button>
            <button type="button" class="alert-btn" onclick={() => endLive(false)}>
              结束同步
            </button>
          </div>
        </div>
      {:else if remoteValue !== null && liveId}
        <div class="target-alert">
          <p class="target-alert-text">电脑端已修改输入框</p>
          <div class="target-alert-actions">
            <button type="button" class="alert-btn primary" onclick={loadRemoteValue}>
              载入电脑内容
            </button>
          </div>
        </div>
      {/if}

      <!-- The drag latch is its own control at the card's top-left; the two
           text keys mirror it at the top-right. The space between the groups
           stays live touchpad. -->
      <div class="pad-actions">
        <div class="pad-action-group" role="group" aria-label="拖拽锁">
          <button
            type="button"
            class="pad-action drag"
            class:on={dragLocked}
            aria-pressed={dragLocked}
            aria-label={dragLocked ? "结束拖拽" : "开启拖拽"}
            title={dragLocked ? "结束拖拽" : "开启拖拽"}
            onclick={toggleDrag}
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M18 11V6a2 2 0 0 0-4 0v5" />
              <path d="M14 10V4a2 2 0 0 0-4 0v7" />
              <path d="M10 10.5V6a2 2 0 0 0-4 0v8" />
              <path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" />
            </svg>
          </button>
        </div>

        <div class="pad-action-group" role="group" aria-label="编辑按键">
          <button
            type="button"
            class="pad-action"
            onclick={() => press("backspace")}
            aria-label="退格"
            title="退格"
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M20 6H9.8a2 2 0 0 0-1.5.7l-3.6 4.6a1 1 0 0 0 0 1.4l3.6 4.6a2 2 0 0 0 1.5.7H20a1.5 1.5 0 0 0 1.5-1.5v-9A1.5 1.5 0 0 0 20 6Z" />
              <path d="m12.6 9.8 4.4 4.4M17 9.8l-4.4 4.4" />
            </svg>
          </button>
          <button
            type="button"
            class="pad-action"
            onclick={() => press("enter")}
            aria-label="回车"
            title="回车"
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M20 5v7.5a3 3 0 0 1-3 3H5" />
              <path d="m9 11.5-4 4 4 4" />
            </svg>
          </button>
        </div>
      </div>

      <section class="composer-card" aria-label="输入文字">
        <div class="composer-input">
          {#if previewActive}
            <span class="preview-pulse" title="正在同步至电脑浮窗"></span>
          {/if}
          <textarea
            bind:this={textareaEl}
            bind:value={text}
            oninput={onInput}
            onfocus={onComposerFocus}
            onkeydown={onComposerKeydown}
            oncompositionstart={onCompositionStart}
            oncompositionend={onCompositionEnd}
            placeholder="随心输入"
            rows="1"
            enterkeyhint="send"
            aria-label="输入内容"
          ></textarea>
          {#if text.length > 0}
            <button type="button" class="clear-btn" onclick={clearDraft} aria-label="清空草稿">
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            </button>
          {/if}
        </div>

        <div class="composer-row">
          <button
            type="button"
            class="composer-circle plus"
            class:on={composerPanel === "tools"}
            aria-expanded={composerPanel === "tools"}
            aria-controls="composerTools"
            onclick={() => toggleComposerPanel("tools")}
            aria-label="更多工具"
            title="更多工具"
          >
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true">
              <path d="M12 5v14M5 12h14" />
            </svg>
          </button>

          <div class="composer-actions">
            {#if text.trim().length > 0}
              <button
                type="button"
                class="send-pill"
                disabled={submitBusy || seedValue !== null || !connected}
                onclick={sendFromComposer}
                aria-label="发送"
                title="发送"
              >
                <span>发送</span>
                <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M12 19V5M5.5 11.5 12 5l6.5 6.5" />
                </svg>
              </button>
            {/if}
            <button
              type="button"
              class="composer-circle kbd"
              class:on={composerPanel === "keyboard"}
              aria-expanded={composerPanel === "keyboard"}
              aria-controls="composerKeyboard"
              onclick={() => toggleComposerPanel("keyboard")}
              aria-label="屏幕键盘"
              title="屏幕键盘"
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2.5" y="6" width="19" height="12" rx="2.6" />
                <path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M6 13.5h.01M10 13.5h.01M14 13.5h.01M18 13.5h.01M8 16.4h8" />
              </svg>
            </button>
            <button
              type="button"
              class="composer-circle voice"
              disabled
              aria-label="语音输入（即将开放）"
              title="语音输入（即将开放）"
            >
              <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="9" y="3" width="6" height="11" rx="3" />
                <path d="M5 11a7 7 0 0 0 14 0M12 18v3" />
              </svg>
            </button>
          </div>
        </div>
      </section>

      {#if composerPanel === "tools"}
        <div class="composer-panel tools" id="composerTools">
          <button type="button" class="tool-tile" onclick={openHistoryFromComposer}>
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M3 12a9 9 0 1 0 3-6.7" />
              <path d="M3 4v5h5" />
              <path d="M12 8v4.5l3 1.8" />
            </svg>
            <span>发送记录</span>
          </button>
          <button
            type="button"
            class="tool-tile"
            disabled={!supportsLive || bindBusy}
            onclick={bindFromComposer}
          >
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="3" y="5" width="18" height="14" rx="2" />
              <path d="M7 9h10M7 13h6" />
            </svg>
            <span>{bindBusy ? "绑定中…" : liveId ? "重新绑定" : "电脑输入框"}</span>
          </button>
          <button
            type="button"
            class="tool-tile"
            class:on={autoSend}
            aria-pressed={autoSend}
            onclick={() => {
              haptic(5);
              autoSend = !autoSend;
            }}
          >
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M13 2 4 14h6l-1 8 9-12h-6l1-8Z" />
            </svg>
            <span>{autoSend ? "自动发送" : "手动发送"}</span>
          </button>
          {#if supportsLive}
            <button
              type="button"
              class="panel-link"
              onclick={() => {
                composerPanel = null;
                openTargetSheet();
              }}
            >
              选择电脑输入框…
            </button>
          {/if}
        </div>
      {:else if composerPanel === "keyboard"}
        <div class="composer-panel keyboard" id="composerKeyboard">
          <KeyboardDrawer
            {ctrl}
            {alt}
            {shift}
            onToggleMod={(key) => {
              haptic(5);
              if (key === "ctrl") ctrl = !ctrl;
              else if (key === "alt") alt = !alt;
              else shift = !shift;
            }}
            onPress={press}
            onCombo={pressCombo}
            onClose={() => {
              haptic(5);
              composerPanel = null;
            }}
          />
        </div>
      {/if}
    </div>

    <TextTargetSheet
      open={targetSheetOpen}
      app={fieldList?.app ?? liveTarget?.app ?? ""}
      title={fieldList?.title}
      fields={fieldList?.fields ?? []}
      busy={fieldsBusy}
      detail={fieldList?.detail ?? null}
      onRefresh={refreshFields}
      onSelect={(id) => {
        targetSheetOpen = false;
        bindTarget(id);
      }}
      onClose={() => (targetSheetOpen = false)}
    />

    {#if appsOpen}
      <AppsPanel
        {apps}
        busy={appBusy}
        error={error}
        onActivate={(id) => {
          haptic(7);
          appBusy = id;
          notice = "";
          error = "";
          appsOpen = false;
          client?.activateApp(id);
        }}
        onClose={() => (appsOpen = false)}
      />
    {/if}

    {#if historyOpen}
      <HistorySheet
        entries={historyEntries}
        onRefresh={() => client?.requestHistory(80)}
        onClose={() => (historyOpen = false)}
      />
    {/if}
  {/if}

  {#if sheet}
    <div class="scrim show" role="presentation" onclick={closeSheet}></div>
    <div
      class="sheet open"
      role="dialog"
      aria-modal="true"
      aria-label={sheet === "session" ? "连接与偏好" : "连接异常"}
      tabindex="-1"
    >
      <div class="grab" aria-hidden="true"></div>
      <header class="sheet-head">
        <h2>{sheet === "session" ? "连接与偏好" : "连接异常"}</h2>
        <button type="button" class="icon-btn" onclick={closeSheet} aria-label="关闭">
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
        </button>
      </header>
      <div class="sheet-body">
        {#if sheet === "session"}
          <div class="session-card">
            <div class="session-row">
              <span>当前电脑</span>
              <strong>{serverName}</strong>
            </div>
            <div class="session-row">
              <span>网络地址</span>
              <strong class="mono">{serverHost || "未知"}</strong>
            </div>
            <div class="session-row">
              <span>延迟 / 输入后端</span>
              <strong class="mono">{latency !== null ? `${Math.round(latency)}ms` : "—"} · {inputBackend || "未知"}</strong>
            </div>
          </div>

          <div class="pref-group">
            <div class="pref-row">
              <span>主题外观</span>
              <div class="pref-seg" role="group" aria-label="主题外观">
                <button type="button" class:active={prefs.theme === "auto"} onclick={() => savePrefs({ ...prefs, theme: "auto" })}>自动</button>
                <button type="button" class:active={prefs.theme === "dark"} onclick={() => savePrefs({ ...prefs, theme: "dark" })}>深色</button>
                <button type="button" class:active={prefs.theme === "light"} onclick={() => savePrefs({ ...prefs, theme: "light" })}>浅色</button>
              </div>
            </div>

            <div class="pref-row">
              <span>记录字号</span>
              <div class="pref-seg" role="group" aria-label="发送记录字号">
                <button type="button" class:active={prefs.historyFont === "s"} onclick={() => savePrefs({ ...prefs, historyFont: "s" })}>小</button>
                <button type="button" class:active={prefs.historyFont === "m"} onclick={() => savePrefs({ ...prefs, historyFont: "m" })}>标准</button>
                <button type="button" class:active={prefs.historyFont === "l"} onclick={() => savePrefs({ ...prefs, historyFont: "l" })}>大</button>
              </div>
            </div>

            <div class="pref-row">
              <span>发送记录</span>
              <button
                type="button"
                class="ghost-btn"
                onclick={() => {
                  closeSheet();
                  haptic(6);
                  historyOpen = true;
                  client?.requestHistory(80);
                }}
              >查看全部</button>
            </div>

            <label class="pref-switch">
              <div>
                <strong>单手边缘滚动条</strong>
                <span>在触控板右侧显示单指滚屏滑轨</span>
              </div>
              <input
                type="checkbox"
                checked={prefs.scrollRail}
                onchange={(e) => savePrefs({ ...prefs, scrollRail: e.currentTarget.checked })}
              />
            </label>

            <label class="pref-switch">
              <div>
                <strong>触觉震动反馈</strong>
                <span>轻点、右键和快捷键时触发轻微震动</span>
              </div>
              <input
                type="checkbox"
                checked={prefs.haptics}
                onchange={(e) => savePrefs({ ...prefs, haptics: e.currentTarget.checked })}
              />
            </label>
          </div>

          <div class="error-actions">
            <button type="button" class="ghost-btn" onclick={disconnectSession}>断开并切换其他电脑</button>
            <button type="button" class="danger-btn" onclick={resetPairing}>清除本机配对信息</button>
          </div>
        {:else}
          <p class="error-copy">{error || "连接异常，可以重试或清除配对。"}</p>
          <div class="error-actions">
            {#if leaseBlocked}
              <button type="button" class="primary" onclick={() => { client?.takeControl(); leaseBlocked = false; error = ""; closeSheet(); }}>接管控制权</button>
            {/if}
            <button type="button" class={leaseBlocked ? "ghost-btn" : "primary"} onclick={() => { closeSheet(); void reconnectNow(); }}>重新连接</button>
            <button type="button" class="danger-btn" onclick={() => { closeSheet(); resetPairing(); }}>清除配对</button>
          </div>
        {/if}
      </div>
    </div>
  {/if}
</main>
