<script lang="ts">
  import { onMount } from "svelte";
  import { AudioStream } from "./lib/audio";
  import { PalmpadClient, type AppShortcut, type ConnectOptions } from "./lib/client";
  import { mediaUrl } from "./lib/media";
  import {
    ARROW_KEYS,
    COMBOS,
    NAV_KEYS,
    keyLabel,
    nextPage,
    pageLabel,
    rowsFor,
    type ComboKey,
    type KeyboardPage,
  } from "./lib/keyboard";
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
    DEFAULT_HUD,
    formatMain,
    formatVars,
    sanitizeHud,
    type HudConfig,
  } from "./lib/telemetry";

  type Phase = "idle" | "connecting" | "pairing" | "connected" | "closed";
  type ThemeMode = "auto" | "dark" | "light";

  interface LocalPrefs {
    theme: ThemeMode;
    scrollRail: boolean;
    mouseButtons: boolean;
    haptics: boolean;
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
    mouseButtons: false,
    haptics: true,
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
  let padSpeed = $state(0);
  let padTouched = $state(false);
  let padEl = $state<HTMLDivElement | undefined>(undefined);
  const activePointers = new Set<number>();
  let finger = $state({ x: 0, y: 0, show: false, two: false });
  let ripples = $state<RippleItem[]>([]);
  let rippleSeq = 0;

  // Single-hand right-edge scroll rail state
  let railPointerId: number | null = null;
  let railLastY = 0;
  let railCarry = 0;
  let railActive = $state(false);

  // Physical mouse button bar hold state
  let heldLeft = $state(false);
  let heldRight = $state(false);

  // Touchpad drag latch: keeps the left button down until the button is
  // tapped again, so one hand can drag without holding a second control.
  let dragLocked = $state(false);

  let keyboardOpen = $state(true);
  let keyboardPage = $state<KeyboardPage>("nav");
  let padLongPressTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectAttempts = 0;
  let manualClose = false;

  let leaseBlocked = $state(false);
  let inputWarning = $state("");
  let apps = $state<AppShortcut[]>([]);
  let appBusy = $state("");

  let audioStream: AudioStream | null = $state(null);
  let audioState = $state<"idle" | "starting" | "playing" | "paused" | "closed">("idle");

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

  let sheet = $state<"error" | "session" | null>(null);
  let toastText = $state("");
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let padFb = $state("");
  let fbTimer: ReturnType<typeof setTimeout> | null = null;

  let fullscreenSupported = $state(false);
  let isFullscreen = $state(false);

  const connected = $derived(phase === "connected");
  const paired = $derived(knownServers.length > 0);
  const formattedSas = $derived(sas.length === 6 ? `${sas.slice(0, 3)} ${sas.slice(3)}` : sas);

  const candidates = $derived.by(() => {
    const latest = [...knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
    const history: FoundServer[] = latest
      ? [
          {
            pk: latest.pk,
            fp: latest.fp,
            name: latest.name,
            address: { host: latest.host, port: latest.port },
            source: "history",
          },
        ]
      : [];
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

  const hudMain = $derived.by(() => {
    hudTick;
    return formatMain({
      connected,
      latencyMs: latency,
      audioFrames: audioStream?.frameCount ?? 0,
      audioBytes: audioStream?.byteCount ?? 0,
      audioUnderruns: audioStream?.underrunCount ?? 0,
      audioCoverage: audioStream?.coverage ?? null,
      autoSend,
      inputBackend,
      inputDetail,
      audioBackend,
      pointerEvents: counters.pointer,
      keyEvents: counters.key,
      commits: counters.commits,
      host: serverHost,
      paired,
    });
  });

  const hudVars = $derived.by(() => {
    hudTick;
    return formatVars({
      connected,
      latencyMs: latency,
      audioFrames: audioStream?.frameCount ?? 0,
      audioBytes: audioStream?.byteCount ?? 0,
      audioUnderruns: audioStream?.underrunCount ?? 0,
      audioCoverage: audioStream?.coverage ?? null,
      autoSend,
      inputBackend,
      inputDetail,
      audioBackend,
      pointerEvents: counters.pointer,
      keyEvents: counters.key,
      commits: counters.commits,
      host: serverHost,
      paired,
    });
  });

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
        mouseButtons: typeof parsed.mouseButtons === "boolean" ? parsed.mouseButtons : false,
        haptics: typeof parsed.haptics === "boolean" ? parsed.haptics : true,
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

    const orientation = window.matchMedia("(orientation: landscape)");
    const applyOrientation = () => {
      keyboardOpen = !orientation.matches;
    };
    applyOrientation();
    orientation.addEventListener("change", applyOrientation);

    fullscreenSupported = Boolean(
      document.fullscreenEnabled &&
        typeof document.documentElement.requestFullscreen === "function",
    );
    const onFullscreenChange = () => {
      isFullscreen = Boolean(document.fullscreenElement);
    };
    document.addEventListener("fullscreenchange", onFullscreenChange);
    document.addEventListener("visibilitychange", onVisibility);

    void bootstrap();
    return () => {
      if (hudTimer) clearInterval(hudTimer);
      if (padLongPressTimer) clearTimeout(padLongPressTimer);
      if (toastTimer) clearTimeout(toastTimer);
      if (fbTimer) clearTimeout(fbTimer);
      clearReconnect();
      orientation.removeEventListener("change", applyOrientation);
      document.removeEventListener("fullscreenchange", onFullscreenChange);
      document.removeEventListener("visibilitychange", onVisibility);
      discoveryHandle?.stop();
      releaseDrag(true);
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
  }

  function scheduleReconnect(immediate = false): void {
    if (manualClose || knownServers.length === 0 || reconnectTimer) return;
    const delay = immediate
      ? 0
      : Math.min(500 * 2 ** reconnectAttempts, 10_000) + Math.floor(Math.random() * 250);
    reconnectAttempts = Math.min(reconnectAttempts + 1, 6);
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      if (!manualClose) void reconnectNow();
    }, delay);
  }

  async function reconnectNow(): Promise<void> {
    if (connecting || phase === "connecting" || phase === "pairing" || phase === "connected") {
      return;
    }
    const auto = pickAutoTarget(candidates);
    if (auto) {
      await connectTo(auto, { silent: true });
      return;
    }
    const latest = [...knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
    if (latest) await connectTo(candidateFromKnown(latest), { silent: true });
  }

  function onVisibility(): void {
    if (document.visibilityState !== "visible") {
      // Leaving the page must not leave the PC's left button held down.
      releaseDrag(true);
      return;
    }
    if (manualClose) return;
    if (phase === "closed") scheduleReconnect(true);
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
    if (manualClose || connecting || phase === "pairing" || phase === "connected") return;
    if (knownServers.length === 0) return;
    if (Date.now() - lastAttemptAt < 1500) return;
    const auto = pickAutoTarget(candidates);
    if (!auto) return;
    clearReconnect();
    void connectTo(auto, { silent: true });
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
    options: { token?: string; silent?: boolean } = {},
  ): Promise<void> {
    if (!stored || connecting || phase === "pairing") return;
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
    const suppliedToken = options.token ?? (manualToken || token);
    const connectToken = isPaired ? undefined : suppliedToken || undefined;
    const addresses =
      candidate.addresses.length > 0 ? candidate.addresses : addressFrom(serverHost);
    // First pairing tries one address only: a wrong address could be another
    // PC, and XX would pair with it.
    const attempts = isPaired ? addresses : addresses.slice(0, 1);
    if (attempts.length === 0 || !attempts[0].host) {
      error = "请先填写电脑地址，例如 192.168.1.20:12000";
      return;
    }

    connecting = true;
    manualClose = false;
    lastAttemptAt = Date.now();
    clearReconnect();
    releaseDrag(true);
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
    phase = "connecting";
    status = isPaired ? "连接中…" : "等待电脑确认…";
    connectingLabel = `${candidate.name || "电脑"} · ${formatAddress(attempts[0].host, attempts[0].port)}`;
    const started = performance.now();

    try {
      const info = await tryAddresses(attempts, async (address) => {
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
          deviceName: deviceName(),
          openTimeoutMs: 3000,
          handlers: {
            onSas: (code) => {
              sas = code;
              phase = "pairing";
              status = "等待电脑确认";
            },
            onState: (state) => {
              if (state === "connected") {
                established = true;
                phase = "connected";
                status = "已连接";
                error = "";
                leaseBlocked = false;
                reconnectAttempts = 0;
                clearReconnect();
              } else if (state === "closed" && established) {
                phase = "closed";
                status = "已断开";
                releaseDrag(true);
                padCancel();
                scheduleReconnect();
              }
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
      });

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
      notice = options.silent ? "已连接" : `已连接（${connectMs}ms）`;
      console.info(
        `[palmpad] connected in ${connectMs}ms src=${candidate.sources.join("+")} addr=${serverHost}`,
      );
    } catch (cause) {
      phase = "closed";
      status = "连接失败";
      error = describeConnectError(cause, isPaired);
      scheduleReconnect();
    } finally {
      connecting = false;
    }
  }

  function addressFrom(value: string): Array<{ host: string; port: number }> {
    const { host, port } = splitHostPort(value || location.host);
    return host ? [{ host, port }] : [];
  }

  function describeConnectError(cause: unknown, isPaired: boolean): string {
    const text = cause instanceof Error ? cause.message : String(cause);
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
    phase = "idle";
    status = "未连接";
    sas = "";
    error = "";
  }

  function disconnectSession(): void {
    manualClose = true;
    clearReconnect();
    stopAudio();
    releaseDrag(true);
    padCancel();
    client?.close();
    client = null;
    phase = "idle";
    status = "未连接";
    latency = null;
    leaseBlocked = false;
    inputWarning = "";
    sheet = null;
  }

  async function startAudio(): Promise<void> {
    if (!client || !connected || audioStream || audioState === "starting") return;
    const hash = client.handshakeHash();
    if (!hash) {
      error = "连接尚未完成握手";
      return;
    }
    error = "";
    audioState = "starting";
    let unlocked: AudioContext | undefined;
    if (typeof AudioContext !== "undefined") {
      try {
        unlocked = new AudioContext({ sampleRate: 48_000, latencyHint: "interactive" });
        if (unlocked.state === "suspended") void unlocked.resume();
      } catch {
        unlocked = undefined;
      }
    }
    try {
      const ticket = await client.requestAudio(48_000);
      const next = new AudioStream({
        url: mediaUrl(wsUrl()),
        ticket: ticket.ticket,
        handshakeHash: hash,
        audioContext: unlocked,
        onState: (state) => {
          if (state === "closed") {
            audioState = "idle";
            audioStream = null;
            return;
          }
          if (state === "connecting") {
            audioState = "starting";
            return;
          }
          audioState = state;
        },
        onError: (message) => {
          error = message;
        },
      });
      audioStream = next;
      await next.start();
    } catch (cause) {
      audioStream?.stop();
      audioStream = null;
      if (unlocked) void unlocked.close().catch(() => {});
      error = cause instanceof Error ? cause.message : String(cause);
      audioState = "idle";
    }
  }

  function stopAudio(): void {
    audioStream?.stop();
    audioStream = null;
    audioState = "idle";
    client?.stopAudio();
  }

  /** One button, two states: system audio on or off. */
  function toggleAudio(): void {
    if (audioState === "starting") return;
    if (audioStream) stopAudio();
    else void startAudio();
  }

  function syncTextareaHeight(): void {
    if (!textareaEl) return;
    textareaEl.style.height = "auto";
    textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 96)}px`;
  }

  function onInput(): void {
    syncTextareaHeight();
    if (!connected) return;
    previewActive = text.trim().length > 0;
    if (previewTimer) clearTimeout(previewTimer);
    previewTimer = setTimeout(() => {
      client?.preview(draftId, text);
    }, 150);
  }

  function clearDraft(): void {
    text = "";
    previewActive = false;
    if (previewTimer) clearTimeout(previewTimer);
    client?.preview(draftId, "");
    syncTextareaHeight();
    textareaEl?.focus();
  }

  async function send(): Promise<void> {
    const body = text.trim();
    if (!body || !connected || !client) return;
    const id = draftId;
    notice = "";
    error = "";
    try {
      const result = await client.commit(id, body, autoSend);
      if (result.status !== "failed") {
        text = "";
        previewActive = false;
        counters.commits += 1;
        syncTextareaHeight();
      }
      draftId = newId();
    } catch (cause) {
      error = cause instanceof Error ? cause.message : String(cause);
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

  /* ---------- 拖拽锁 / 实体左右键 ---------- */

  function toggleDrag(): void {
    if (!connected) return;
    if (dragLocked) {
      releaseDrag();
      return;
    }
    // The bar's left button may already be down; the latch takes ownership
    // instead of sending a second press that would need its own release.
    const alreadyDown = heldLeft;
    heldLeft = false;
    dragLocked = true;
    counters.pointer += 1;
    if (!alreadyDown) client?.mouseButton("left", true);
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

  function mouseBtnDown(button: "left" | "right", event: PointerEvent): void {
    if (!connected) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    // Pressing the bar's left button takes over from the drag latch, so its
    // release still ends with exactly one button-up.
    const wasLocked = button === "left" && dragLocked;
    if (button === "left") {
      dragLocked = false;
      heldLeft = true;
    } else {
      heldRight = true;
    }
    haptic(8);
    counters.pointer += 1;
    if (!wasLocked) client?.mouseButton(button, true);
  }

  function mouseBtnUp(button: "left" | "right", event: PointerEvent): void {
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    if (button === "left" && heldLeft) {
      heldLeft = false;
      client?.mouseButton("left", false);
    } else if (button === "right" && heldRight) {
      heldRight = false;
      client?.mouseButton("right", false);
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
    stopAudio();
    releaseDrag(true);
    client?.close();
    client = null;
    const pk = currentPk;
    if (pk) {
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
  class:kb-open={keyboardOpen}
  class:hud-strip={connected && hud.mode === "strip"}
>
  {#if connected && hud.mode === "strip"}
    <div class="hud strip" style={`--hud-opacity:${Math.min(1, hud.opacity + 0.52)}`} aria-hidden="true">
      <p class="hud-main">{hudMain}</p>
      <p class="hud-vars">{hudVars}</p>
    </div>
  {/if}

  <header class="bar">
    {#if connected}
      <button
        type="button"
        class="conn-pill"
        onclick={() => openSheet("session")}
        aria-label="当前连接与偏好设置"
      >
        <span class="dot"></span>
        <strong class="conn-name">{serverName}</strong>
        {#if latency !== null}
          <span class="lat-chip">{Math.max(0, Math.round(latency))}ms</span>
        {/if}
        <svg class="conn-chev" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 9 6 6 6-6" />
        </svg>
      </button>
    {:else}
      <div class="conn">
        <span class="dot idle"></span>
        <strong>PalmPad</strong>
        <span class="state">{status}</span>
      </div>
    {/if}

    <div class="bar-actions">
      {#if connected}
        <button
          type="button"
          class="icon-btn audio-toggle"
          class:on={!!audioStream}
          class:busy={audioState === "starting"}
          onclick={toggleAudio}
          aria-pressed={!!audioStream}
          aria-label={audioStream ? "关闭电脑声音" : "打开电脑声音"}
          title={audioStream ? "关闭电脑声音" : "打开电脑声音"}
        >
          {#if audioStream}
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
      {/if}
    </div>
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
  {:else if !connected}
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
    <div class="apps" hidden={apps.length === 0} role="group" aria-label="切换电脑应用">
      {#each apps as app (app.id)}
        <button
          type="button"
          class="app-chip"
          class:busy={appBusy !== ""}
          disabled={appBusy !== ""}
          onclick={() => {
            haptic(7);
            appBusy = app.id;
            notice = "";
            error = "";
            client?.activateApp(app.id);
          }}
        >
          {#if app.icon}
            <img class="app-icon" src={app.icon} alt="" decoding="async" />
          {:else}
            <span class="app-dot" aria-hidden="true">{(app.name.trim()[0] || "A").toUpperCase()}</span>
          {/if}
          <span class="app-label">{appBusy === app.id ? "切换中…" : app.name}</span>
        </button>
      {/each}
    </div>

    <section class="console">
      {#if inputWarning}
        <div class="notice-bar warn" role="status"><span>{inputWarning}</span></div>
      {/if}
      {#if error}
        <div class="notice-bar error" role="alert">
          <span>{error}</span>
          <button type="button" onclick={() => openSheet("error")}>处理</button>
        </div>
      {/if}

      <div class="content">
        <div class="pad-area">
          <div
            class="pad"
            class:touched={padTouched}
            class:has-rail={prefs.scrollRail}
            class:drag-locked={dragLocked}
            bind:this={padEl}
            onpointerdown={padDown}
            onpointermove={padMove}
            onpointerup={padUp}
            onpointercancel={padCancel}
            role="presentation"
          >
            <div class="pad-tip">
              <b>触控区</b>
              单指移动 · 轻点左键 · 长按右键<br />
              双指滚屏/缩放 · 三指横扫切窗
            </div>

            {#if hud.mode === "watermark"}
              <div class="hud watermark" style={`--hud-opacity:${hud.opacity}`} aria-hidden="true">
                <p class="hud-main">{hudMain}</p>
                <p class="hud-vars">{hudVars}</p>
              </div>
            {/if}

            <div class="pad-hud" class:live={padSpeed > 0}>
              {Math.round(padSpeed)}<em> px/s</em>
            </div>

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

            <div
              class="pad-keys"
              class:shifted={prefs.scrollRail}
              role="group"
              aria-label="触控区拖拽控制"
              onpointerdown={(e) => e.stopPropagation()}
            >
              <button
                type="button"
                class="pad-key pad-drag"
                class:on={dragLocked}
                aria-pressed={dragLocked}
                aria-label={dragLocked ? "结束拖拽" : "开启拖拽"}
                disabled={!connected}
                onclick={toggleDrag}
              >
                <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <path d="M18 11V6a2 2 0 0 0-4 0v5" />
                  <path d="M14 10V4a2 2 0 0 0-4 0v7" />
                  <path d="M10 10.5V6a2 2 0 0 0-4 0v8" />
                  <path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" />
                </svg>
                <span>{dragLocked ? "拖拽中" : "拖拽"}</span>
              </button>
            </div>
          </div>

          {#if prefs.mouseButtons}
            <div class="mouse-bar" role="group" aria-label="鼠标实体按键">
              <button
                type="button"
                class="mouse-btn"
                class:held={heldLeft}
                onpointerdown={(e) => mouseBtnDown("left", e)}
                onpointerup={(e) => mouseBtnUp("left", e)}
                onpointercancel={(e) => mouseBtnUp("left", e)}
              >
                左键（可按住拖拽）
              </button>
              <button
                type="button"
                class="mouse-btn mid"
                onclick={() => {
                  haptic(8);
                  counters.pointer += 1;
                  client?.click("middle");
                  feedback("中键");
                }}
              >
                中键
              </button>
              <button
                type="button"
                class="mouse-btn"
                class:held={heldRight}
                onpointerdown={(e) => mouseBtnDown("right", e)}
                onpointerup={(e) => mouseBtnUp("right", e)}
                onpointercancel={(e) => mouseBtnUp("right", e)}
              >
                右键
              </button>
            </div>
          {/if}
        </div>

        <div class="dock">
          <form class="composer" onsubmit={(event) => { event.preventDefault(); void send(); }}>
            <div class="field">
              {#if previewActive}
                <span class="preview-pulse" title="正在同步至电脑浮窗"></span>
              {/if}
              <textarea
                bind:this={textareaEl}
                bind:value={text}
                oninput={onInput}
                placeholder="输入或语音输入文字上屏…"
                rows="1"
                enterkeyhint="send"
                aria-label="输入内容"
              ></textarea>
              {#if text.length > 0}
                <button type="button" class="clear-btn" onclick={clearDraft} aria-label="清空草稿">
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M18 6 6 18M6 6l12 12" />
                  </svg>
                </button>
              {/if}
              <button
                type="button"
                class="mode"
                aria-pressed={!autoSend}
                onclick={() => {
                  haptic(5);
                  autoSend = !autoSend;
                }}
              >
                {autoSend ? "自动" : "手动"}
              </button>
            </div>
            <button type="submit" class="send" disabled={!text.trim() || !connected} aria-label="发送" title="发送">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 19V5M5.5 11.5 12 5l6.5 6.5" />
              </svg>
            </button>
          </form>
        </div>

        <section class="keyboard" class:open={keyboardOpen} aria-label="屏幕键盘">
          <div class="kb-head">
            <button
              type="button"
              class="kb-title"
              aria-expanded={keyboardOpen}
              aria-controls="kbBody"
              onclick={() => {
                haptic(5);
                keyboardOpen = !keyboardOpen;
              }}
            >
              <svg class="kb-ico" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2.5" y="6" width="19" height="12" rx="2.6" />
                <path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M6 13.5h.01M10 13.5h.01M14 13.5h.01M18 13.5h.01M8 16.4h8" />
              </svg>
              <span class="kb-name">键盘</span>
              <svg class="chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m6 9 6 6 6-6" />
              </svg>
            </button>
            <button
              type="button"
              class="kb-page"
              onclick={() => {
                haptic(5);
                keyboardPage = nextPage(keyboardPage);
              }}
              aria-label={`当前 ${pageLabel(keyboardPage)}，点击切换页面`}
            >
              {pageLabel(keyboardPage)}
            </button>
          </div>
          {#if keyboardOpen}
            <div class="kb-body" id="kbBody">
              <div class="kb-mods">
                <button type="button" class="kb-mod" aria-pressed={ctrl} onclick={() => { haptic(5); ctrl = !ctrl; }}>Ctrl</button>
                <button type="button" class="kb-mod" aria-pressed={alt} onclick={() => { haptic(5); alt = !alt; }}>Alt</button>
                <button type="button" class="kb-mod" aria-pressed={shift} onclick={() => { haptic(5); shift = !shift; }}>Shift</button>
              </div>
              <div class="kb-edge">
                <button type="button" onclick={() => press("esc")}>Esc</button>
                <button type="button" onclick={() => press("tab")}>Tab</button>
                <button type="button" onclick={() => press("space")}>Space</button>
                <button type="button" onclick={() => press("backspace")} aria-label="退格">
                  <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                    <path d="M20 6H9.8a2 2 0 0 0-1.5.7l-3.6 4.6a1 1 0 0 0 0 1.4l3.6 4.6a2 2 0 0 0 1.5.7H20a1.5 1.5 0 0 0 1.5-1.5v-9A1.5 1.5 0 0 0 20 6Z" />
                    <path d="m12.6 9.8 4.4 4.4M17 9.8l-4.4 4.4" />
                  </svg>
                </button>
                <button type="button" class="enter" onclick={() => press("enter")}>Enter</button>
              </div>
              {#if keyboardPage === "fn"}
                <div class="kb-grid is-fn">
                  {#each rowsFor("fn") as row}
                    {#each row as key}
                      <button type="button" onclick={() => press(key)}>{keyLabel(key, shift)}</button>
                    {/each}
                  {/each}
                </div>
                <div class="kb-arrows">
                  {#each ARROW_KEYS as key}
                    <button type="button" onclick={() => press(key)}>{keyLabel(key)}</button>
                  {/each}
                </div>
              {:else}
                <div class="kb-grid is-nav">
                  <div class="kb-combos">
                    {#each COMBOS as combo}
                      <button
                        type="button"
                        aria-label={`${combo.modLabel} + ${combo.keyLabel}`}
                        onclick={() => pressCombo(combo)}
                      >
                        <span>{combo.modLabel}</span><b>+ {combo.keyLabel}</b>
                      </button>
                    {/each}
                  </div>
                  <div class="kb-arrows">
                    {#each ARROW_KEYS as key}
                      <button type="button" class="arrow-key" onclick={() => press(key)}>{keyLabel(key)}</button>
                    {/each}
                  </div>
                  <div class="kb-nav">
                    {#each NAV_KEYS as key}
                      <button type="button" onclick={() => press(key)}>{keyLabel(key)}</button>
                    {/each}
                  </div>
                </div>
              {/if}
            </div>
          {/if}
        </section>
      </div>
    </section>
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

            {#if fullscreenSupported}
              <div class="pref-row">
                <span>全屏</span>
                <button type="button" class="ghost-btn" onclick={() => void toggleFullscreen()}>
                  {isFullscreen ? "退出全屏" : "进入全屏"}
                </button>
              </div>
            {/if}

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
                <strong>实体鼠标左/右键栏</strong>
                <span>在触控板下方显示独立左右中键（方便拖拽）</span>
              </div>
              <input
                type="checkbox"
                checked={prefs.mouseButtons}
                onchange={(e) => savePrefs({ ...prefs, mouseButtons: e.currentTarget.checked })}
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
