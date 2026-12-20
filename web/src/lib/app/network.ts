import { app, readNetworkSignature } from "./state.svelte.js";
import { connectionChangeAction, connectionSignatureKey, isTransportSwitch, networkInterruptionAction, nextDelay, pairingDelay, pairingRetriesLeft, shouldReconnect, type NetworkSignature } from "../reconnect";
import { controlUrlFor, parsePairingLink, splitHostPort } from "../servers";

/** Injected by session so network never imports connect (avoids a cycle). */
let reconnectRunner: () => void = () => {};
export function setReconnectRunner(runner: () => void): void {
  reconnectRunner = runner;
}

export const CONNECTION_CHANGE_DEBOUNCE_MS = 300;

export function readToken(): string {
  const hash = new URLSearchParams(location.hash.replace(/^#/, ""));
  if (hash.get("token")) return hash.get("token")!;
  return new URLSearchParams(location.search).get("token") ?? "";
}

export function parseTarget(value: string) {
  return parsePairingLink(
    value || (typeof location !== "undefined" ? location.host : ""),
    typeof location !== "undefined" && location.protocol === "https:",
  );
}

export function wsUrl(): string {
  const { host, port } = splitHostPort(app.serverHost || location.host);
  return wsUrlFor(host, port, app.serverTls);
}

export function wsUrlFor(host: string, port: number, tls = false): string {
  const protocol = typeof location !== "undefined" ? location.protocol : "";
  return controlUrlFor(host, port, tls, protocol);
}

export function deviceName(): string {
  const native = location.hostname.endsWith("tauri.localhost");
  const platform = /Android/i.test(navigator.userAgent)
    ? "Android"
    : /iPhone|iPad/i.test(navigator.userAgent)
      ? "iOS"
      : navigator.platform || "browser";
  return `${native ? "PalmPad" : "PWA"} · ${platform}`.slice(0, 48);
}

export function mediaNeedsRebuild(): boolean {
  return (
    app.rtcFallbackClient !== null ||
    app.videoFallback ||
    app.micFallback ||
    app.videoPhase === "failed" ||
    app.audioStatus === "error" ||
    app.audioStatus === "interrupted"
  );
}

export function abortPendingConnect(_reason = "aborted"): void {
  app.connectAttempt += 1;
  const current = app.client;
  app.client = null;
  app.connecting = false;
  app.attemptStartedAt = 0;
  if (!current) return;
  try {
    current.forceDrop(new Error("connection aborted"));
  } catch {
    try {
      current.close();
    } catch {
      // Already closed.
    }
  }
}

export function rebuildControlSession(reason: string): void {
  const current = app.client;
  if (current && app.phase === "connected" && !app.linkDown) {
    current.forceDrop(new Error(reason));
  }
  clearReconnect();
  if (!app.manualClose) scheduleReconnect(true);
}

export function handleNetworkSwitch(
  previous: NetworkSignature,
  next: NetworkSignature,
): void {
  if (app.manualClose) return;
  const offline =
    app.networkOffline ||
    (typeof navigator !== "undefined" && navigator.onLine === false);
  const action = connectionChangeAction({
    previous,
    next,
    offline,
    phase: app.phase,
    linkDown: app.linkDown,
    mediaFallback: mediaNeedsRebuild(),
  });
  if (action === "ignore") return;
  const switched = isTransportSwitch(previous, next);
  app.reconnectAttempts = 0;
  clearReconnect();
  if (action === "abort-attempt") {
    abortPendingConnect("connection changed");
    app.phase = "closed";
    app.linkDown = false;
    app.sas = "";
    app.sawOfflineTransition = false;
    app.networkChanged = false;
    app.status = app.pendingPairing ? "配对连接中断，正在重试…" : "连接中断，正在重试…";
    scheduleReconnect(true);
    return;
  }
  if (action === "rebuild") {
    app.sawOfflineTransition = false;
    app.networkChanged = false;
    rebuildControlSession("connection changed");
    return;
  }
  if (action === "probe") {
    const current = app.client;
    if (!current) return;
    app.networkChanged = switched;
    void current.probeAlive(1500).then((alive) => {
      if (alive || app.manualClose) {
        if (alive) app.networkChanged = false;
        return;
      }
      if (app.client !== current || app.phase !== "connected" || app.linkDown) {
        app.networkChanged = false;
        return;
      }
      app.networkChanged = false;
      app.sawOfflineTransition = false;
      rebuildControlSession("network probe failed");
    });
    return;
  }
  // reconnect: a real transport switch while the session is already down.
  app.sawOfflineTransition = false;
  app.networkChanged = false;
  scheduleReconnect(true);
}

export function onNetworkOffline(): void {
  if (app.manualClose) return;
  app.networkOffline = true;
  app.sawOfflineTransition = true;
  app.reconnectAttempts = 0;
  clearReconnect();
  if (app.phase === "connected" && !app.linkDown && app.client) {
    const current = app.client;
    current.forceDrop(new Error("network offline"));
  } else if (
    networkInterruptionAction({
      kind: "offline",
      phase: app.phase,
      offline: true,
    }) === "abort"
  ) {
    abortPendingConnect("network offline");
    app.phase = "closed";
    app.linkDown = false;
    app.sas = "";
  }
  app.status = "网络已断开，等待网络恢复";
  app.notice = "网络已断开，等待网络恢复";
}

export function onConnectionChange(): void {
  if (app.connectionChangeTimer) clearTimeout(app.connectionChangeTimer);
  app.connectionChangeTimer = setTimeout(() => {
    app.connectionChangeTimer = null;
    const next = readNetworkSignature();
    const previous = app.networkSignature;
    if (connectionSignatureKey(previous) === connectionSignatureKey(next)) return;
    app.networkSignature = next;
    if (app.manualClose) return;
    const offline =
      app.networkOffline ||
      (typeof navigator !== "undefined" && navigator.onLine === false);
    if (offline) return;
    handleNetworkSwitch(previous, next);
  }, CONNECTION_CHANGE_DEBOUNCE_MS);
}

export function clearReconnect(): void {
  if (app.reconnectTimer) {
    clearTimeout(app.reconnectTimer);
    app.reconnectTimer = null;
  }
  app.reconnectNextAt = 0;
}

export function canReconnect(): boolean {
  return shouldReconnect({
    manualClose: app.manualClose,
    connecting: app.connecting,
    phase: app.phase,
    linkDown: app.linkDown,
    pairedCount: app.knownServers.length,
    hasPendingPairing: app.pendingPairing !== null,
    hidden: typeof document !== "undefined" && document.visibilityState !== "visible",
    offline: app.networkOffline || (typeof navigator !== "undefined" && navigator.onLine === false),
  });
}

export function scheduleReconnect(immediate = false): void {
  if (!canReconnect() || app.reconnectTimer) return;
  const pairing = app.pendingPairing !== null;
  if (pairing && pairingRetriesLeft(app.pairingRetries) <= 0) return;
  const delay = immediate
    ? 0
    : pairing
      ? pairingDelay(app.pairingRetries)
      : nextDelay(app.reconnectAttempts);
  if (pairing) app.pairingRetries += 1;
  else app.reconnectAttempts += 1;
  app.reconnectNextAt = Date.now() + delay;
  app.reconnectTimer = setTimeout(() => {
    app.reconnectTimer = null;
    app.reconnectNextAt = 0;
    if (!app.manualClose) reconnectRunner();
  }, delay);
}
