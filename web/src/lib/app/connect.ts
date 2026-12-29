import { app } from "./state.svelte.js";
import { sanitizeAudioFx } from "../audioFx";
import { sanitizeAsrStatus } from "../asr";
import { sanitizeAttachmentLimits } from "../attachments";
import { fromBase64Url, toBase64Url } from "../bytes";
import { PalmpadClient, type ConnectOptions } from "../client";
import { INVALID_TOKEN_MESSAGE, attemptAddresses, candidateFromKnown, describeConnectError, pickAutoTarget, type Candidate } from "../connection";
import { legacyControlAck } from "../control";
import { mergeEntries } from "../history";
import { mediaUrl } from "../media";
import { videoFailureDetail } from "../mediaFallback";
import { sanitizePointer } from "../pointer";
import { isFatalConnectError, isIdentityMismatch, isInvalidTokenError, pairingRetriesLeft } from "../reconnect";
import { formatAddress, shortFingerprint, splitHostPort, upsertServer } from "../servers";
import { sanitizeShortcutConfig } from "../shortcuts";
import { save } from "../storage";
import { sanitizeHud } from "../telemetry";
import { sanitizeMagnifierSize, sanitizeVideoCursor } from "../videoView";
import { probeMicPermission } from "../micSession";
import * as shell from "./shell.js";
import * as network from "./network.js";
import * as wsMedia from "./wsMedia.js";
import * as rtcMedia from "./rtcMedia.js";
import * as input from "./input.js";

export function candidateForAddress(value: string, suppliedToken?: string): Candidate {
  const parsed = network.parseTarget(value);
  const { host, port, tls } = parsed;
  const tokenSupplied = Boolean(suppliedToken || parsed.token);
  const known = app.knownServers.find(
    (server) =>
      server.host === host &&
      server.port === port &&
      (server.tls === true) === tls,
  );
  if (known) return candidateFromKnown(known);
  const address = { host, port, ...(tls ? { tls: true } : {}) };
  // A legacy pairing at a new address: IK against the saved key is safe,
  // because a different PC fails the handshake instead of pairing silently.
  // With a QR token and no known PC, the user means a new first pairing.
  if (!tokenSupplied && app.stored?.deviceId && app.stored.serverPublicKey) {
    return {
      pk: toBase64Url(app.stored.serverPublicKey),
      fp: shortFingerprint(app.stored.serverPublicKey),
      name: "已配对的电脑",
      addresses: [address],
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
    addresses: [address],
    paired: false,
    reachable: true,
    inSubnet: false,
    rttMs: null,
    lastOk: 0,
    sources: ["manual"],
  };
}

let micPermissionDispose: (() => void) | null = null;

export function stopMicPermissionWatch(): void {
  micPermissionDispose?.();
  micPermissionDispose = null;
}

async function syncMicPermission(current: PalmpadClient): Promise<void> {
  stopMicPermissionWatch();
  const watch = await probeMicPermission((state) => {
    if (app.client === current) current.reportMicPermission(state);
  });
  if (app.client !== current) {
    watch.dispose();
    return;
  }
  current.reportMicPermission(watch.state);
  micPermissionDispose = watch.dispose;
}

export function clearExpiredToken(): void {
  app.token = "";
  app.manualToken = "";
  try {
    if (typeof location !== "undefined" && location.hash) {
      history.replaceState(null, "", location.pathname + location.search);
    }
  } catch {
    // History API may be unavailable in embedded webviews.
  }
}

export async function connectTo(
  candidate: Candidate,
  options: { token?: string; silent?: boolean; background?: boolean } = {},
): Promise<void> {
  if (!app.stored || app.connecting || app.phase === "pairing") return;
  // A background retry keeps the pad on screen: the session stays
  // `connected` and only the transport is re-established.
  const background = options.background === true && app.phase === "connected";
  const known = app.knownServers.find((server) => server.pk && server.pk === candidate.pk);
  const legacyMatches = Boolean(
    !known &&
      candidate.pk &&
      app.stored.serverPublicKey &&
      toBase64Url(app.stored.serverPublicKey) === candidate.pk,
  );
  const deviceId = known?.deviceId ?? (legacyMatches ? app.stored.deviceId : undefined);
  const serverPublicKey = known
    ? fromBase64Url(known.pk)
    : legacyMatches
      ? app.stored.serverPublicKey
      : undefined;
  const isPaired = Boolean(deviceId && serverPublicKey);
  if (!background) {
    // Remember a first pairing so a failed attempt can be retried without
    // making the user tap again; a paired target needs no such memory.
    // Only a fresh user choice resets the bounded retry count: automatic
    // retries call connectTo again with pendingPairing already set.
    if (isPaired) {
      app.pendingPairing = null;
    } else {
      if (!app.pendingPairing) app.pairingRetries = 0;
      app.pendingPairing = candidate;
    }
  }
  const suppliedToken = options.token ?? (app.manualToken || app.token);
  const connectToken = isPaired ? undefined : suppliedToken || undefined;
  const addresses =
    candidate.addresses.length > 0 ? candidate.addresses : addressFrom(app.serverHost);
  // A discovered candidate carries one pk for all of its addresses. First
  // pairing may walk them because XX verifies that key before revealing the
  // phone's static key; a stale address that now belongs to another PC is
  // abandoned instead of pairing with it. A hand-typed address has no
  // identity to check, so it stays a single attempt.
  const expectedKey =
    !isPaired && candidate.pk ? fromBase64Url(candidate.pk) : undefined;
  const attempts = isPaired || expectedKey ? addresses : addresses.slice(0, 1);
  if (attempts.length === 0 || !attempts[0].host) {
    app.error = "请先填写电脑地址，例如 192.168.1.20:12000";
    return;
  }

  const attempt = ++app.connectAttempt;
  app.attemptStartedAt = Date.now();
  app.connecting = true;
  app.manualClose = false;
  app.lastAttemptAt = Date.now();
  network.clearReconnect();
  if (!background) {
    rtcMedia.detachRtcMedia();
    app.dictation.reset();
    app.audio.detach();
    input.releaseDrag(true);
    app.currentPk = candidate.pk || null;
    app.connectMs = null;
    app.error = "";
    app.notice = "";
    app.sas = "";
    app.latency = null;
    app.leaseBlocked = false;
    app.desktopControlling = false;
    app.controlLabel = "";
    app.inputWarning = "";
    app.apps = [];
    app.pcShortcuts = [];
    app.asrHost = null;
    app.serverName = candidate.name && candidate.name !== "电脑" ? candidate.name : "PalmPad";
    app.linkDown = false;
    app.phase = "connecting";
    app.status = isPaired ? "连接中…" : "等待电脑确认…";
    app.connectingLabel = `${candidate.name || "电脑"} · ${formatAddress(attempts[0].host, attempts[0].port)}`;
  } else {
    app.status = "正在重新连接…";
  }
  const started = performance.now();
  // Seeing a SAS means the PC already showed an approval prompt; retrying
  // automatically would pop it again, so this attempt forbids that.
  let sawSasThisAttempt = false;

  try {
    const info = await attemptAddresses(
      attempts,
      {
        attempt,
        currentAttempt: () => app.connectAttempt,
        createClient: () => new PalmpadClient(),
        prepare: (address) => {
          app.serverHost = formatAddress(address.host, address.port);
          app.serverTls = address.tls === true;
        },
        installClient: (current) => {
          app.client = current;
        },
        close: (current) => current.close(),
        connect: async (address, current) => {
          let established = false;
          const connectOptions: ConnectOptions = {
        url: network.wsUrlFor(address.host, address.port, address.tls === true),
        token: connectToken,
        identity: app.stored!.identity,
        deviceId,
        serverPublicKey,
        expectServerKey: expectedKey,
        deviceName: network.deviceName(),
        openTimeoutMs: 3000,
        handshakeTimeoutMs: 8000,
        approvalTimeoutMs: 125_000,
        handlers: {
          onSas: (code) => {
            // XX only (client.ts no longer reports SAS on IK reconnects).
            if (app.client !== current || attempt !== app.connectAttempt) return;
            sawSasThisAttempt = true;
            app.sas = code;
            app.phase = "pairing";
            app.status = "等待电脑确认";
          },
          onState: (state) => {
            // A replaced client may still deliver its close; it must not
            // touch the session the app has already moved on to.
            if (app.client !== current || attempt !== app.connectAttempt) return;
            if (state === "connected") {
              wsMedia.resetFallbacks();
              established = true;
              app.phase = "connected";
              app.linkDown = false;
              app.status = "已连接";
              app.error = "";
              app.leaseBlocked = false;
              app.desktopControlling = false;
              app.controlLabel = "";
              app.reconnectAttempts = 0;
              app.pairingRetries = 0;
              app.pendingPairing = null;
              network.clearReconnect();
              app.audio.attach(current, mediaUrl(network.wsUrl()));
              void syncMicPermission(current);
              if (app.videoReconnectIntent) {
                const nextPk = current.serverPublicKey
                  ? toBase64Url(current.serverPublicKey)
                  : candidate.pk;
                const samePc =
                  !app.videoReconnectPk || !nextPk || nextPk === app.videoReconnectPk;
                app.videoReconnectIntent = false;
                app.videoReconnectPk = "";
                if (
                  samePc &&
                  (app.rtcStatus?.video === true || wsMedia.supportsWsMedia())
                ) {
                  app.videoOpen = true;
                  app.videoPhase = "starting";
                  app.videoDetail = "";
                  app.videoStats = null;
                  app.videoStream = null;
                  app.videoSurface = null;
                  app.videoSurfaceSize = null;
                  app.videoCursor = null;
                  app.videoBottom = 0;
                  wsMedia.clearWsVideoRetry(true);
                  void rtcMedia.reconcileRtc().catch((failure) => {
                    if (app.videoOpen && !app.videoFallback) {
                      app.videoPhase = "failed";
                      app.videoDetail = videoFailureDetail(failure);
                    }
                  });
                }
              }
            } else if (state === "closed" && established) {
              if (app.videoOpen && !app.videoReconnectIntent) {
                app.videoReconnectIntent = true;
                app.videoReconnectPk =
                  app.currentPk ||
                  (current.serverPublicKey
                    ? toBase64Url(current.serverPublicKey)
                    : "");
              }
              stopMicPermissionWatch();
              wsMedia.resetFallbacks();
              // Keep the session on screen; inputs stay disabled through
              // `connected` until the transport is back.
              app.phase = "connected";
              app.linkDown = true;
              app.status = "已断开，正在重连…";
              app.notice = "";
              rtcMedia.detachRtcMedia();
              app.dictation.reset();
              app.audio.detach();
              // The socket is gone; dropping the client keeps every guarded
              // input from touching a closed lane (releaseDrag included).
              app.client = null;
              app.pcShortcuts = [];
              input.releaseDrag(true);
              input.padCancel();
              app.submitBusy = false;
              if (app.previewTimer) {
                clearTimeout(app.previewTimer);
                app.previewTimer = null;
              }
              network.scheduleReconnect();
            }
          },
          onSuperseded: (message) => {
            // A stale client can deliver this after the app already moved
            // on; only the current control session may change global state.
            if (app.client !== current || attempt !== app.connectAttempt) return;
            stopMicPermissionWatch();
            app.manualClose = true;
            app.videoReconnectIntent = false;
            app.videoReconnectPk = "";
            network.clearReconnect();
            wsMedia.clearWsVideoRetry();
            wsMedia.clearWsMicRetry();
            rtcMedia.detachRtcMedia();
            app.dictation.reset();
            app.audio.detach();
            input.releaseDrag(true);
            app.pcShortcuts = [];
            app.linkDown = false;
            app.phase = "closed";
            app.status = "已在另一页面使用";
            app.error = message || "已在另一页面使用";
            shell.openSheet("error");
          },
          onTextResult: (result) => {
            app.previewActive = false;
            if (result.status === "failed") {
              // Action-level feedback: never occupy the sticky app.error slot.
              app.notice = `上屏失败：${result.detail ?? "未知原因"}`;
            } else {
              shell.haptic(10);
              app.notice = result.status === "command" ? "已执行命令" : "已上屏";
            }
          },
          onError: (message) => {
            if (app.dictation.handleHostError(message)) return;
            // Action-level lane errors (ASR scope missing, one-shot rejections)
            // go to the toast channel so they cannot stick and blank other UI.
            app.notice = /scope:\s*asr/i.test(message)
              ? "电脑未授予语音识别权限，请在电脑端「设备」页开启「语音识别」"
              : message;
          },
          onAsrError: (failure) => {
            if (app.client !== current) return;
            app.dictation.handleRemoteError(failure.id, failure.code, failure.message);
          },
          onWarning: (message) => {
            if (app.client !== current) return;
            app.inputWarning = message;
          },
          onRtcStop: (reason) => {
            if (app.client !== current) return;
            // RtcController invokes onStopped, which resets the video view
            // and lets AudioController fall back to the WebSocket lane.
            app.rtc.handleHostStop(reason);
          },
          onMicPreempted: (byDeviceId, byDeviceName) => {
            if (app.client !== current) return;
            rtcMedia.handleMicPreempted(byDeviceId, byDeviceName);
          },
          onLease: () => {
            if (app.client !== current) return;
            app.leaseBlocked = true;
          },
          onLatency: (ms) => {
            app.latency = ms;
          },
          onApps: (list) => {
            app.apps = list;
          },
          onHistory: (list) => {
            app.historyEntries = mergeEntries(app.historyEntries, list);
          },
          onAppResult: (result) => {
            app.appBusy = "";
            // Toast-only: a failed app launch must not stick in app.error and
            // blank out the apps panel the next time it opens.
            app.notice =
              result.status === "launched"
                ? "已切换到电脑上的应用"
                : `切换失败：${result.status}`;
          },
          onConfig: (key, value) => {
            if (app.client !== current) return;
            if (key === "control") {
              input.applyDesktopControl(value);
              // Legacy ack: "taken" is sent to the device that just took
              // control, so *we* own it now — clear both the desktop hint
              // and any stale lease block.
              const ack = legacyControlAck(value);
              if (ack === "owned") {
                app.desktopControlling = false;
                app.leaseBlocked = false;
                app.controlLabel = "";
              } else if (ack === "free") {
                app.desktopControlling = false;
                app.leaseBlocked = false;
              }
            } else if (key === "hud") {
              app.hud = sanitizeHud(value);
            } else if (key === "input" && value && typeof value === "object") {
              const record = value as Record<string, unknown>;
              app.inputBackend = String(record.backend ?? "");
              app.inputDetail =
                typeof record.detail === "string" && record.detail
                  ? record.detail
                  : null;
            } else if (key === "audio" && typeof value === "string") {
              app.audioBackend = value;
            } else if (key === "audio_fx") {
              app.audioFx = sanitizeAudioFx(value);
            } else if (key === "pointer") {
              app.pointerConfig = sanitizePointer(value);
              app.motion.setConfig(app.pointerConfig);
            } else if (key === "rtc" && value && typeof value === "object") {
              app.rtcStatus = value as Record<string, unknown>;
              if (
                app.rtcStatus.mic !== true &&
                (app.micWanted ||
                  app.micState === "starting" ||
                  app.micState === "on" ||
                  app.micState === "standby")
              ) {
                app.micWanted = false;
                app.micState = "off";
                app.micDetail = "";
                void rtcMedia.reconcileRtc().catch(() => {});
              }
            } else if (key === "attachments") {
              app.attachLimits = sanitizeAttachmentLimits(value);
            } else if (key === "asr") {
              app.asrHost = sanitizeAsrStatus(value);
            } else if (key === "magnifier") {
              app.magnifierSize = sanitizeMagnifierSize(value);
            } else if (key === "cursor") {
              app.videoCursor = sanitizeVideoCursor(value);
            } else if (key === "shortcuts") {
              app.pcShortcuts = sanitizeShortcutConfig(value);
            } else if (key === "theme" && value && typeof value === "object") {
              if (app.prefs.followPcAccent) {
                const record = value as Record<string, unknown>;
                const accent =
                  typeof record.accent === "string" &&
                  (["cupertino", "graphite", "sage"] as string[]).includes(
                    record.accent,
                  )
                    ? (record.accent as typeof app.prefs.accent)
                    : app.prefs.accent;
                const mode =
                  record.mode === "light" || record.mode === "dark" || record.mode === "auto"
                    ? record.mode
                    : app.prefs.theme;
                if (accent !== app.prefs.accent || mode !== app.prefs.theme) {
                  shell.savePrefs({ ...app.prefs, accent, theme: mode });
                }
              }
            }
          },
        },
      };
          return await current.connect(connectOptions);
        },
        // A wrong identity is just a stale address: try the next one.
        // A rejected pairing or a dead protocol is final for this candidate.
        stopOn: (failure) =>
          sawSasThisAttempt ||
          (isFatalConnectError(failure) && !isIdentityMismatch(failure)),
      },
    );

    if (attempt !== app.connectAttempt) return;
    app.connectMs = Math.round(performance.now() - started);
    const actualPk = toBase64Url(info.serverPublicKey);
    const actualFp = shortFingerprint(info.serverPublicKey);
    const parsed = splitHostPort(app.serverHost);
    const resolvedName =
      candidate.name && candidate.name !== "电脑" && candidate.name !== "手动地址"
        ? candidate.name
        : "PalmPad";
    app.serverName = resolvedName;
    app.knownServers = upsertServer({
      pk: actualPk,
      fp: actualFp,
      name: resolvedName,
      host: parsed.host,
      port: parsed.port,
      tls: app.serverTls,
      deviceId: info.deviceId,
      lastOk: Date.now(),
    });
    app.stored = {
      ...app.stored,
      deviceId: info.deviceId,
      serverPublicKey: info.serverPublicKey,
      deviceName: network.deviceName(),
    };
    save(app.stored);
    try {
      localStorage.setItem("palmpad.host", app.serverHost);
    } catch {
      // Host will be re-entered next time.
    }
    if (history.replaceState) {
      history.replaceState(null, "", location.pathname);
    }
    app.token = "";
    app.manualToken = "";
    app.currentPk = actualPk;
    app.pendingPairing = null;
    app.linkDown = false;
    app.notice = background
      ? "已恢复连接"
      : options.silent
        ? "已连接"
        : `已连接（${app.connectMs}ms）`;
    console.info(
      `[palmpad] connected in ${app.connectMs}ms src=${candidate.sources.join("+")} addr=${app.serverHost}`,
    );
  } catch (cause) {
    // A superseded attempt (network switch/visibility abort) must not touch
    // the state of the attempt that replaced it.
    if (attempt !== app.connectAttempt) return;
    const fatal = isFatalConnectError(cause);
    const invalidToken = isInvalidTokenError(cause);
    if (fatal) {
      app.videoReconnectIntent = false;
      app.videoReconnectPk = "";
      app.pendingPairing = null;
      if (invalidToken) clearExpiredToken();
    }
    if (background) {
      // Stay on the pad and keep retrying unless the pairing itself is gone.
      app.status = fatal ? "连接已失效" : "已断开，正在重连…";
      if (fatal) {
        app.linkDown = false;
        app.phase = "closed";
        app.error = invalidToken
          ? INVALID_TOKEN_MESSAGE
          : describeConnectError(cause, isPaired);
        wsMedia.clearWsVideoRetry();
        wsMedia.clearWsMicRetry();
        rtcMedia.detachRtcMedia();
        app.dictation.reset();
        app.audio.detach();
      } else {
        network.scheduleReconnect();
      }
    } else {
      app.phase = "closed";
      app.linkDown = false;
      wsMedia.clearWsVideoRetry();
      wsMedia.clearWsMicRetry();
      rtcMedia.detachRtcMedia();
      app.dictation.reset();
      app.audio.detach();
      if (fatal) {
        app.status = "连接失败";
        app.error = invalidToken
          ? INVALID_TOKEN_MESSAGE
          : describeConnectError(cause, isPaired);
      } else if (app.pendingPairing !== null) {
        // A first pairing interrupted while waiting for the PC (or during
        // the transport handshake) keeps the same token: the server only
        // burns it after AuthOk, so retry within the bounded budget.
        if (pairingRetriesLeft(app.pairingRetries) > 0) {
          app.status = "配对连接中断，正在重试…";
          app.error = "";
          network.scheduleReconnect();
        } else {
          app.status = "配对连接中断";
          app.error = "配对连接中断，请点击重试或重新扫码";
        }
      } else {
        app.status = "连接失败";
        app.error = describeConnectError(cause, isPaired);
        network.scheduleReconnect();
      }
    }
  } finally {
    if (attempt === app.connectAttempt) {
      app.connecting = false;
      app.attemptStartedAt = 0;
    }
  }
}

export function addressFrom(
  value: string,
): Array<{ host: string; port: number; tls?: boolean }> {
  const parsed = network.parseTarget(value);
  return parsed.host
    ? [
        {
          host: parsed.host,
          port: parsed.port,
          ...(parsed.tls ? { tls: true } : {}),
        },
      ]
    : [];
}


export function choose(candidate: Candidate): void {
  shell.haptic(6);
  // A tap is a fresh user intent: reset the bounded pairing retry counter.
  app.pairingRetries = 0;
  app.pendingPairing = null;
  if (candidate.paired) {
    void connectTo(candidate);
  } else {
    void connectTo(candidate, { token: app.manualToken || undefined });
  }
}

export async function connectManual(): Promise<void> {
  if (!app.serverHost.trim()) {
    app.error = "请先填写电脑地址，例如 192.168.1.20:12000";
    return;
  }
  if (!network.parseTarget(app.serverHost).host) {
    app.error = "无法解析电脑地址，请检查 IP、端口或配对链接";
    return;
  }
  const supplied = app.manualToken || app.token || network.parseTarget(app.serverHost).token || undefined;
  app.pairingRetries = 0;
  app.pendingPairing = null;
  await connectTo(candidateForAddress(app.serverHost, supplied), { token: supplied });
}

export async function reconnectNow(): Promise<void> {
  if (!network.canReconnect()) return;
  // A first pairing retries the exact target the user picked; a paired
  // session prefers a live candidate and falls back to the latest success.
  if (app.pendingPairing) {
    await connectTo(app.pendingPairing, { silent: true, background: true });
    return;
  }
  const auto = pickAutoTarget(app.candidates);
  if (auto) {
    await connectTo(auto, { silent: true, background: true });
    return;
  }
  const latest = [...app.knownServers].sort((left, right) => right.lastOk - left.lastOk)[0];
  if (latest) await connectTo(candidateFromKnown(latest), { silent: true, background: true });
}
