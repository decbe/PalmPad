import { app, navConnection, readHost, readNetworkSignature } from "./state.svelte.js";
import { DEFAULT_ATTACHMENT_LIMITS } from "../attachments";
import { toBase64Url } from "../bytes";
import { pickAutoTarget } from "../connection";
import { mergeFound, probeKnown, startNativeDiscovery } from "../discovery";
import { isDuplicateVisibilityResume, shouldForceFreshSession, shouldWakeOnDiscovery, visibilityResumeAction } from "../reconnect";
import { formatAddress, removeServer } from "../servers";
import { forget, loadState, save } from "../storage";
import * as shell from "./shell.js";
import * as network from "./network.js";
import * as connect from "./connect.js";
import * as wsMedia from "./wsMedia.js";
import * as rtcMedia from "./rtcMedia.js";
import { VisibilityVideoController } from "../visibilityVideo";
import * as composer from "./composer.js";
import * as input from "./input.js";
import { setReconnectRunner } from "./network.js";

import { loadServers, migrateLegacy } from "../servers";
const visibilityVideo = new VisibilityVideoController({
  isVisible: () =>
    typeof document === "undefined" || document.visibilityState === "visible",
  isVideoActive: () => app.videoOpen,
  stopPlaybackCheck: () => wsMedia.stopWsVideoPlaybackCheck(),
  resumePlaybackCheck: () => wsMedia.resumeWsVideoPlaybackCheck(),
  suspendVideo: () => rtcMedia.suspendVideoForBackground(),
  resumeVideo: () => rtcMedia.resumeVideoAfterBackground(),
});

/** Forget background-video pause state after deliberate session teardown. */
export function resetVideoVisibilityPause(): void {
  visibilityVideo.reset();
}

export async function startDiscovery(): Promise<void> {
  if (!app.nativeShell) {
    await probeSaved();
    return;
  }
  app.discoveryHandle = await startNativeDiscovery((list) => {
    app.foundServers = list;
    onDiscoveryUpdate();
  });
  if (!app.discoveryHandle) await probeSaved();
}

export async function probeSaved(): Promise<void> {
  if (app.knownServers.length === 0) return;
  const found = await probeKnown(app.knownServers);
  if (found.length === 0) return;
  app.foundServers = mergeFound(app.foundServers, found);
  onDiscoveryUpdate();
}

export function onDiscoveryUpdate(): void {
  if (
    !shouldWakeOnDiscovery({
      manualClose: app.manualClose,
      connecting: app.connecting,
      phase: app.phase,
      linkDown: app.linkDown,
      pairedCount: app.knownServers.length,
      hasPendingPairing: app.pendingPairing !== null,
      lastAttemptAt: app.lastAttemptAt,
      now: Date.now(),
      offline:
        app.networkOffline ||
        (typeof navigator !== "undefined" && navigator.onLine === false),
    })
  ) {
    return;
  }
  const auto = pickAutoTarget(app.candidates);
  if (!auto) return;
  network.clearReconnect();
  void connect.connectTo(auto, { silent: true, background: app.linkDown });
}

export async function bootstrap(): Promise<void> {
  if (!app.stored) return;
  void startDiscovery();
  const host = readHost();
  const parsedHost = network.parseTarget(host);
  const supplied = app.token || app.manualToken || parsedHost.token || "";
  if (supplied && parsedHost.host) {
    await connect.connectTo(connect.candidateForAddress(host, supplied), { token: supplied });
    return;
  }
  const auto = pickAutoTarget(app.candidates);
  if (auto) await connect.connectTo(auto, { silent: true });
}

export function onNetworkOnline(): void {
  app.networkOffline = false;
  app.reconnectAttempts = 0;
  network.clearReconnect();
  void probeSaved();
  if (app.manualClose) return;
  const wasOffline = app.sawOfflineTransition;
  const changed = app.networkChanged;
  const media = network.mediaNeedsRebuild();
  app.sawOfflineTransition = false;
  app.networkChanged = false;
  if (app.phase === "connected" && !app.linkDown && app.client) {
    if (
      shouldForceFreshSession({
        phase: app.phase,
        linkDown: app.linkDown,
        offline: false,
        sawOffline: wasOffline,
        connectionChanged: changed,
        mediaFallback: media,
      })
    ) {
      network.rebuildControlSession("network changed");
      return;
    }
    const current = app.client;
    void current.probeAlive(1500).then((alive) => {
      if (alive || app.manualClose) return;
      if (app.client !== current || app.phase !== "connected" || app.linkDown) return;
      network.rebuildControlSession("network probe failed");
    });
    app.audio.onVisible();
    return;
  }
  if (app.phase === "connecting" || app.phase === "pairing") {
    if (wasOffline || changed) {
      network.abortPendingConnect("network online");
      app.phase = "closed";
      app.linkDown = false;
      app.sas = "";
      app.status = app.pendingPairing ? "配对连接中断，正在重试…" : "连接已断开，正在重试…";
      network.scheduleReconnect(true);
    }
    return;
  }
  if (app.linkDown || app.phase === "closed") {
    network.scheduleReconnect(true);
  }
}

export function onVisibility(): void {
  if (document.visibilityState !== "visible") {
    // Leaving the page must not leave the PC's left button held down. Media
    // streams stay alive like the RTC/audio paths; pagehide/beforeunload
    // tears them down when the page is actually going away.
    app.visibilityResumeAt = 0;
    input.releaseDrag(true);
    visibilityVideo.onHidden();
    return;
  }
  visibilityVideo.onVisible();
  const now = Date.now();
  const duplicate = isDuplicateVisibilityResume({
    now,
    lastAt: app.visibilityResumeAt,
  });
  const offline =
    app.networkOffline ||
    (typeof navigator !== "undefined" && navigator.onLine === false);
  const elapsed = app.attemptStartedAt > 0 ? now - app.attemptStartedAt : 0;
  const action = visibilityResumeAction({
    visible: true,
    manualClose: app.manualClose,
    offline,
    phase: app.phase,
    elapsedMs: elapsed,
    duplicate,
  });
  if (action === "none") return;
  app.visibilityResumeAt = now;
  if (action === "offline") {
    app.notice = "网络已断开，等待网络恢复";
    return;
  }
  if (action === "abort") {
    // A pairing wait is never probed over the control lane: the server is
    // blocked in approval and will not answer frames until `auth_ok`, so a
    // foreground resume must only abort after the approval budget expires.
    network.abortPendingConnect(
      app.phase === "pairing" ? "visibility approval timeout" : "visibility stalled",
    );
    app.phase = "closed";
    app.linkDown = false;
    app.sas = "";
    app.status = app.pendingPairing ? "配对连接中断，正在重试…" : "连接已断开，正在重试…";
    network.scheduleReconnect(true);
    return;
  }
  if (action === "wait") return;
  // A long background can leave the WebSocket half-open. Close it first so
  // the normal reconnect path builds a fresh session; the attach handler
  // then restores audio/video without any prompt.
  const dropped = app.phase === "connected" && !app.linkDown && app.client?.ensureAlive();
  if (app.linkDown || app.phase === "closed") {
    // Visibility is a fresh wake signal: skip any remaining backoff delay,
    // but do not re-arm a timer that is already due.
    if (!app.reconnectTimer || app.reconnectNextAt > now) {
      network.clearReconnect();
      network.scheduleReconnect(true);
    }
  }
  if (!dropped) app.audio.onVisible();
  void probeSaved();
}

export function cancelPairing(): void {
  resetVideoVisibilityPause();
  connect.stopMicPermissionWatch();
  app.manualClose = true;
  app.connectAttempt += 1;
  app.attemptStartedAt = 0;
  network.clearReconnect();
  wsMedia.clearWsVideoRetry();
  wsMedia.clearWsMicRetry();
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  input.releaseDrag(true);
  rtcMedia.detachRtcMedia();
  app.dictation.reset();
  app.audio.detach();
  app.client?.close();
  app.client = null;
  app.pcShortcuts = [];
  app.connecting = false;
  app.linkDown = false;
  app.pendingPairing = null;
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  app.phase = "idle";
  app.status = "未连接";
  app.sas = "";
  app.error = "";
}

export function disconnectSession(): void {
  resetVideoVisibilityPause();
  connect.stopMicPermissionWatch();
  app.manualClose = true;
  app.connectAttempt += 1;
  app.attemptStartedAt = 0;
  network.clearReconnect();
  wsMedia.clearWsVideoRetry();
  wsMedia.clearWsMicRetry();
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  rtcMedia.detachRtcMedia();
    app.dictation.reset();
    app.audio.detach();
  input.releaseDrag(true);
  app.pendingPairing = null;
  app.client?.close();
  app.client = null;
  app.connecting = false;
  if (app.previewTimer) {
    clearTimeout(app.previewTimer);
    app.previewTimer = null;
  }
  app.composerPanel = null;
  app.submitBusy = false;
  app.pcShortcuts = [];
  app.linkDown = false;
  app.pendingPairing = null;
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  app.phase = "idle";
  app.status = "未连接";
  app.latency = null;
  app.leaseBlocked = false;
  app.desktopControlling = false;
  app.controlLabel = "";
  app.inputWarning = "";
  app.sheet = null;
}

export function retryNow(): void {
  network.clearReconnect();
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  void connect.reconnectNow();
}

export function retryFromErrorSheet(): void {
  shell.closeSheet();
  app.manualClose = false;
  network.clearReconnect();
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  if (app.pendingPairing || app.knownServers.length > 0) {
    void connect.reconnectNow();
  }
}

export function switchComputer(): void {
  resetVideoVisibilityPause();
  connect.stopMicPermissionWatch();
  app.manualClose = true;
  app.connectAttempt += 1;
  app.attemptStartedAt = 0;
  network.clearReconnect();
  wsMedia.clearWsVideoRetry();
  wsMedia.clearWsMicRetry();
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  app.connecting = false;
  rtcMedia.detachRtcMedia();
    app.dictation.reset();
    app.audio.detach();
  input.releaseDrag(true);
  input.padCancel();
  // Paths belong to the old PC's download root; never carry them across.
  composer.clearUploads();
  app.attachLimits = { ...DEFAULT_ATTACHMENT_LIMITS };
  app.asrHost = null;
  app.pcShortcuts = [];
  app.client?.close();
  app.client = null;
  app.linkDown = false;
  app.pendingPairing = null;
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  app.phase = "closed";
  app.status = "已断开";
  app.latency = null;
  app.leaseBlocked = false;
  app.desktopControlling = false;
  app.controlLabel = "";
  app.inputWarning = "";
  app.error = "";
}

export function resetPairing(): void {
  resetVideoVisibilityPause();
  connect.stopMicPermissionWatch();
  app.manualClose = true;
  app.connectAttempt += 1;
  app.attemptStartedAt = 0;
  network.clearReconnect();
  wsMedia.clearWsVideoRetry();
  wsMedia.clearWsMicRetry();
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  app.connecting = false;
  rtcMedia.detachRtcMedia();
    app.dictation.reset();
    app.audio.detach();
  input.releaseDrag(true);
  app.pcShortcuts = [];
  app.client?.close();
  app.client = null;
  if (app.previewTimer) {
    clearTimeout(app.previewTimer);
    app.previewTimer = null;
  }
  app.composerPanel = null;
  app.submitBusy = false;
  const pk = app.currentPk;
  if (pk) {
    app.audio.forgetServer(pk);
    // Forget one PC; the shared client identity keeps other pairings valid.
    app.knownServers = removeServer(pk);
  } else {
    forget();
    app.knownServers = [];
  }
  if (app.stored) {
    const legacyPk = app.stored.serverPublicKey ? toBase64Url(app.stored.serverPublicKey) : null;
    if (!pk || legacyPk === pk) {
      app.stored = { ...app.stored, deviceId: undefined, serverPublicKey: undefined };
      save(app.stored);
    } else {
      app.stored = loadState();
    }
  } else {
    app.stored = loadState();
  }
  if (app.knownServers.length > 0) {
    const latest = [...app.knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
    app.serverHost = formatAddress(latest.host, latest.port);
    app.serverTls = latest.tls === true;
  } else {
    app.serverHost = readHost();
    app.serverTls = network.parseTarget(app.serverHost || location.host).tls;
  }
  app.currentPk = null;
  app.foundServers = [];
  app.linkDown = false;
  app.pendingPairing = null;
  app.pairingRetries = 0;
  app.reconnectAttempts = 0;
  app.phase = "idle";
  app.status = "未连接";
  app.sas = "";
  app.error = "";
  app.notice = "";
  app.token = "";
  app.manualToken = "";
  app.leaseBlocked = false;
  app.desktopControlling = false;
  app.controlLabel = "";
  app.inputWarning = "";
  app.sheet = null;
}

export function init(): () => void {
  setReconnectRunner(() => { void connect.reconnectNow(); });
  shell.applyTheme(app.prefs.theme, app.prefs.accent);
  app.stored = loadState();
  app.knownServers = loadServers();
  if (app.knownServers.length === 0 && app.stored.deviceId && app.stored.serverPublicKey) {
    const legacyHost = readHost();
    app.knownServers = migrateLegacy({
      host: legacyHost,
      tls: network.parseTarget(legacyHost).tls,
      deviceId: app.stored.deviceId,
      serverPublicKey: app.stored.serverPublicKey,
    });
  }
  app.token = network.readToken();
  if (location.hostname.endsWith("tauri.localhost") && app.knownServers.length > 0) {
    const latest = [...app.knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
    app.serverHost = formatAddress(latest.host, latest.port);
    app.serverTls = latest.tls === true;
    app.serverName = latest.name || "PalmPad";
  } else {
    app.serverTls = network.parseTarget(app.serverHost || location.host).tls;
  }

  app.hudTimer = setInterval(() => {
    app.hudTick += 1;
  }, 250);

  // Chrome honours `interactive-widget=resizes-content` and shrinks the
  // layout viewport for the IME; iOS and older WebViews overlay it instead.
  // Track the visual viewport so the composer card never hides under the
  // keyboard on those browsers.
  let viewportRaf = 0;
  const updateViewport = () => {
    app.viewportH = window.innerHeight;
    const vv = window.visualViewport;
    const inset = vv
      ? Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop))
      : 0;
    app.kbInset = inset > 40 ? inset : 0;
    // A rotation or IME resize changes the available height; re-clamp the
    // inline textarea height so the card never keeps a stale tall size.
    composer.syncTextareaHeight();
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
    app.coach = true;
    setTimeout(() => {
      app.coach = false;
      try {
        localStorage.setItem("palmpad.coach", "1");
      } catch {
        // Nothing to persist.
      }
    }, 4000);
  }

  app.fullscreenSupported = Boolean(
    document.fullscreenEnabled &&
      typeof document.documentElement.requestFullscreen === "function",
  );
  const onFullscreenChange = () => {
    app.isFullscreen = Boolean(document.fullscreenElement);
  };
  document.addEventListener("fullscreenchange", onFullscreenChange);
  document.addEventListener("visibilitychange", onVisibility);
  window.addEventListener("pageshow", onVisibility);
  window.addEventListener("online", onNetworkOnline);
  window.addEventListener("offline", network.onNetworkOffline);
  const connection = navConnection();
  connection?.addEventListener?.("change", network.onConnectionChange);
  app.networkSignature = readNetworkSignature();
  // Closing or navigating away must release the phone microphone track.
  const onPageHide = () => {
    resetVideoVisibilityPause();
    connect.stopMicPermissionWatch();
    app.videoReconnectIntent = false;
    app.videoReconnectPk = "";
    wsMedia.clearWsVideoRetry();
    wsMedia.clearWsMicRetry();
    rtcMedia.detachRtcMedia();
  };
  window.addEventListener("pagehide", onPageHide);
  window.addEventListener("beforeunload", onPageHide);

  void bootstrap();
  return () => {
    if (app.hudTimer) clearInterval(app.hudTimer);
    if (app.padLongPressTimer) clearTimeout(app.padLongPressTimer);
    if (app.toastTimer) clearTimeout(app.toastTimer);
    if (app.fbTimer) clearTimeout(app.fbTimer);
    if (app.connectionChangeTimer) {
      clearTimeout(app.connectionChangeTimer);
      app.connectionChangeTimer = null;
    }
    network.clearReconnect();
    resetVideoVisibilityPause();
    connect.stopMicPermissionWatch();
    if (viewportRaf) cancelAnimationFrame(viewportRaf);
    window.removeEventListener("resize", scheduleViewport);
    window.visualViewport?.removeEventListener("resize", scheduleViewport);
    window.visualViewport?.removeEventListener("scroll", scheduleViewport);
    document.removeEventListener("fullscreenchange", onFullscreenChange);
    document.removeEventListener("visibilitychange", onVisibility);
    window.removeEventListener("pageshow", onVisibility);
    window.removeEventListener("online", onNetworkOnline);
    window.removeEventListener("offline", network.onNetworkOffline);
    connection?.removeEventListener?.("change", network.onConnectionChange);
    window.removeEventListener("pagehide", onPageHide);
    window.removeEventListener("beforeunload", onPageHide);
    app.discoveryHandle?.stop();
    input.releaseDrag(true);
    rtcMedia.detachRtcMedia();
    composer.clearUploads();
    app.dictation.reset();
    app.audio.dispose();
    app.client?.close();
  };
}

export async function scanLan(mode: "broadcast" | "deep"): Promise<void> {
  if (!app.discoveryHandle) return;
  if (mode === "broadcast") app.scanning = true;
  else app.deepScanning = true;
  app.discoveryNotice = "";
  try {
    const ports = [
      ...new Set([...app.knownServers.map((server) => server.port), 12000, 12001, 12002]),
    ];
    const found = await app.discoveryHandle.scan(mode, ports);
    app.foundServers = mergeFound(app.foundServers, found);
    if (found.length === 0) {
      app.discoveryNotice =
        mode === "deep"
          ? "深度扫描没有找到电脑：确认在同一网络，且电脑端已启动。"
          : "广播没有收到回应；路由器可能隔离了广播，可以试深度扫描。";
    } else {
      onDiscoveryUpdate();
    }
  } catch (cause) {
    app.discoveryNotice = `扫描失败：${cause instanceof Error ? cause.message : String(cause)}`;
  } finally {
    app.scanning = false;
    app.deepScanning = false;
  }
}
