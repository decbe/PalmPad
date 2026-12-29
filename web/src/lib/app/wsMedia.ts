import { app } from "./state.svelte.js";
import { type WsVideoCandidate } from "./state.svelte.js";
import { PalmpadClient } from "../client";
import { isBusinessMediaMessage, isMicTransportError, mapWsVideoPhase } from "../mediaFallback";
import { MIC_UNAVAILABLE_MESSAGE } from "../micSession";
import { allowsWsVideo, allowsWsVideoRace, hasMseSupport, prefersWsMse } from "../platform";
import { WsMicController } from "../wsMic";
import { WsVideoController, type WsVideoStats, type WsVideoSurface } from "../wsVideo";
import { showToast } from "./shell.js";

import { MediaRace } from "../mediaRace";
export const WS_VIDEO_RETRY_DELAYS_MS = [1_000, 2_000, 4_000, 8_000] as const;
export const WS_MIC_RETRY_DELAYS_MS = [500, 1_000, 2_000, 4_000, 8_000, 10_000] as const;

export function wsVideoAllowed(): boolean {
  return allowsWsVideo(app.iosNoWsVideo);
}

export function wsVideoRaceAllowed(): boolean {
  return allowsWsVideoRace(app.iosNoWsVideo);
}

export function discardWsCandidate(reason: string): void {
  const candidate = app.wsCandidate;
  app.wsCandidate = null;
  if (!candidate) return;
  try {
    candidate.controller.stop(reason);
  } catch {
    // Already stopped.
  }
}

export function cancelRace(reason = "cancelled"): void {
  app.race.cancel();
  app.raceToken = 0;
  discardWsCandidate(reason);
}

export function endRaceKeepCandidate(): void {
  app.race.cancel();
  app.raceToken = 0;
}

export function supportsWsMedia(): boolean {
  return app.client?.supports("ws_media") === true;
}

export function canEnterMediaFallback(): boolean {
  return wsVideoAllowed() || app.audioRtcDesired || app.micWanted;
}

export function clearWsVideoRetry(reset = true): void {
  if (app.wsVideoRetryTimer) {
    clearTimeout(app.wsVideoRetryTimer);
    app.wsVideoRetryTimer = null;
  }
  if (reset) app.wsVideoRetryAttempts = 0;
}

export function maybeRetryWsVideo(current: PalmpadClient, reason: string): void {
  if (app.manualClose) return;
  if (!app.videoOpen || current !== app.client || !app.connected || !supportsWsMedia()) return;
  if (isBusinessMediaMessage(reason)) return;
  if (app.wsVideoRetryAttempts >= WS_VIDEO_RETRY_DELAYS_MS.length) {
    clearWsVideoRetry(true);
    stopWsVideo("retry_exhausted");
    if (app.videoOpen) {
      app.videoPhase = "failed";
      app.videoDetail = "屏幕连接已断开，请重试";
    }
    return;
  }
  if (app.wsVideoRetryTimer) return;
  const delay = WS_VIDEO_RETRY_DELAYS_MS[app.wsVideoRetryAttempts];
  app.wsVideoRetryAttempts += 1;
  app.wsVideoRetryTimer = setTimeout(() => {
    app.wsVideoRetryTimer = null;
    if (app.manualClose || !app.videoOpen || current !== app.client || !app.connected || !supportsWsMedia()) {
      return;
    }
    if (!app.videoFallback && app.rtc.currentPhase === "playing") return;
    const dead = app.wsVideo;
    app.wsVideo = null;
    app.wsVideoStats = null;
    app.videoFallback = false;
    if (dead) {
      try {
        dead.stop("retry");
      } catch {
        // Already stopped.
      }
    }
    discardWsCandidate("retry");
    app.videoPhase = "starting";
    app.videoDetail = "";
    void startWsFallback(current, true, app.micWanted).catch(() => {
      // startWsFallback reports per-capability failures.
    });
  }, delay);
}

export function clearWsMicRetry(reset = true): void {
  if (app.wsMicRetryTimer) {
    clearTimeout(app.wsMicRetryTimer);
    app.wsMicRetryTimer = null;
  }
  if (reset) app.wsMicRetryAttempts = 0;
}

export function maybeRetryWsMic(current: PalmpadClient, reason: unknown): void {
  if (app.manualClose) return;
  if (!app.micWanted || current !== app.client || !app.connected || !supportsWsMedia()) return;
  if (!isMicTransportError(reason)) return;
  if (app.wsMicRetryAttempts >= WS_MIC_RETRY_DELAYS_MS.length) {
    clearWsMicRetry(true);
    stopWsMic();
    app.micWanted = false;
    app.micState = "error";
    app.micDetail = "麦克风连接已断开，请重试";
    showToast(app.micDetail);
    return;
  }
  if (app.wsMicRetryTimer) return;
  const delay = WS_MIC_RETRY_DELAYS_MS[app.wsMicRetryAttempts];
  app.wsMicRetryAttempts += 1;
  app.micState = "starting";
  app.micDetail = "";
  app.error = "";
  app.wsMicRetryTimer = setTimeout(() => {
    app.wsMicRetryTimer = null;
    if (app.manualClose || !app.micWanted || current !== app.client || !app.connected || !supportsWsMedia()) {
      return;
    }
    if (typeof window !== "undefined" && window.isSecureContext === false) return;
    const dead = app.wsMic;
    app.wsMic = null;
    app.micFallback = false;
    if (dead) {
      try {
        dead.stop();
      } catch {
        // Already stopped.
      }
    }
    app.micState = "starting";
    app.micDetail = "";
    void startWsFallback(current, false, true).catch(() => {
      // startWsFallback reports per-capability failures.
    });
  }, delay);
}

export function stopWsVideoPlaybackCheck(): void {
  app.wsVideo?.stopPlaybackCheck();
  app.wsCandidate?.controller.stopPlaybackCheck();
}

export function resumeWsVideoPlaybackCheck(): void {
  app.wsVideo?.resumePlaybackCheck();
}

export function stopWsVideo(reason = "stopped"): void {
  // A candidate may exist without a promoted wsVideo; stop it too.
  discardWsCandidate(reason);
  const controller = app.wsVideo;
  app.wsVideo = null;
  app.wsVideoStats = null;
  app.videoFallback = false;
  if (controller) controller.stop(reason);
}

export function createWsVideoController(
  current: PalmpadClient,
  candidate: WsVideoCandidate | null,
): WsVideoController {
  // Candidate callbacks stay valid after promotion: the controller is now
  // the active wsVideo. Reject only stale/failed/replaced candidates.
  const live = () => app.wsCandidate === candidate && candidate !== null && !candidate.failed;
  const promoted = () =>
    candidate !== null &&
    candidate.promoted &&
    !candidate.failed &&
    app.wsVideo === candidate.controller &&
    app.videoFallback;
  const candidateLive = () => live() || promoted();
  const isLive = () =>
    candidate ? candidateLive() : app.videoFallback && app.wsVideo !== null;
  const applySurface = (next: WsVideoSurface | null) => {
    const element = next?.element ?? null;
    const size = next ? { width: next.width, height: next.height } : null;
    const changed =
      element !== app.videoSurface ||
      !!size !== !!app.videoSurfaceSize ||
      (size && app.videoSurfaceSize &&
        (size.width !== app.videoSurfaceSize.width || size.height !== app.videoSurfaceSize.height));
    if (!changed) return;
    app.videoSurface = element;
    app.videoSurfaceSize = size;
    // Only clear pointer telemetry when the render surface itself or its
    // resolution changes, not on every deduped frame notification.
    if (element && changed) app.videoCursor = null;
  };
  const applyPhase = (phase: string, detail: string | undefined) => {
    const mapped = mapWsVideoPhase(phase, detail);
    if (mapped.failed) app.videoPhase = "failed";
    else app.videoPhase = phase as typeof app.videoPhase;
    if (mapped.detail !== undefined) app.videoDetail = mapped.detail;
    else if (detail !== undefined) app.videoDetail = detail;
  };
  const applyStats = (stats: WsVideoStats) => {
    app.wsVideoStats = stats;
    app.videoStats = stats as unknown as typeof app.videoStats;
  };
  const applyError = (message: string) => {
    if (app.videoPhase !== "playing" && app.videoPhase !== "failed") app.videoPhase = "failed";
    app.videoDetail = message;
    showToast(message);
  };
  let controllerRef: WsVideoController | null = null;
  const active = () => app.wsVideo !== null && app.wsVideo === controllerRef;
  const maybeRetry = (phase: string, detail?: string) => {
    if (phase === "playing") {
      app.wsVideoRetryAttempts = 0;
      return;
    }
    if (phase === "error") {
      if (active() || (candidate?.promoted && candidate.controller === controllerRef)) {
        maybeRetryWsVideo(current, detail ?? "视频传输中断");
      }
      return;
    }
    if (phase === "closed") {
      const reason = detail ?? "closed";
      if (
        reason === "server_closed" ||
        reason === "transport_error" ||
        reason === "connection_failed"
      ) {
        if (active() || (candidate?.promoted && candidate.controller === controllerRef)) {
          maybeRetryWsVideo(current, reason);
        }
      }
    }
  };
  controllerRef = new WsVideoController({
    controlUrl: current.url ?? "",
    handshakeHash: current.handshakeHash() ?? new Uint8Array(),
    client: current,
    preferMse: prefersWsMse(app.iosNoWsVideo, hasMseSupport(globalThis)),
    onSurface: (next) => {
      if (candidate) {
        if (!candidateLive()) return;
        candidate.surface = next?.element ?? null;
        candidate.surfaceSize = next ? { width: next.width, height: next.height } : null;
        if (candidate.promoted) applySurface(next);
        return;
      }
      if (!isLive()) return;
      applySurface(next);
    },
    createMediaSource: () => {
      const globals = globalThis as unknown as {
        ManagedMediaSource?: new () => MediaSource;
        MediaSource?: new () => MediaSource;
      };
      const Source = globals.ManagedMediaSource ?? globals.MediaSource;
      return Source ? (new Source() as unknown as import("../wsVideo").MediaSourceLike) : null;
    },
    onPhase: (phase, detail) => {
      if (candidate) {
        if (!candidateLive()) return;
        candidate.phase = phase;
        candidate.detail = detail ?? "";
        if (candidate.promoted) {
          applyPhase(phase, detail);
          maybeRetry(phase, detail);
        }
        return;
      }
      if (!isLive()) return;
      applyPhase(phase, detail);
      if (active()) maybeRetry(phase, detail);
    },
    onStats: (stats) => {
      if (candidate) {
        if (!candidateLive()) return;
        candidate.stats = stats;
        if (candidate.promoted) applyStats(stats);
        return;
      }
      if (!isLive()) return;
      applyStats(stats);
    },
    onError: (message) => {
      if (candidate) {
        if (!candidateLive()) return;
        candidate.error = message;
        candidate.failed = true;
        if (candidate.promoted) {
          applyError(message);
          maybeRetryWsVideo(current, message);
        }
        // A failed pre-warm candidate is never promoted later; clear it.
        if (!candidate.promoted && app.wsCandidate === candidate) {
          app.race.markCandidateFailed(app.raceToken);
          discardWsCandidate("candidate_error");
        }
        return;
      }
      if (!isLive()) return;
      applyError(message);
      if (active()) maybeRetryWsVideo(current, message);
    },
  });
  return controllerRef;
}

export function promoteWsCandidate(current: PalmpadClient, message: string): boolean {
  const candidate = app.wsCandidate;
  if (
    !candidate ||
    candidate.client !== current ||
    candidate.failed ||
    candidate.promoted ||
    app.videoFallback
  ) {
    return false;
  }
  candidate.promoted = true;
  app.wsCandidate = null;
  app.wsVideo = candidate.controller;
  app.wsVideoStats = candidate.stats;
  app.videoFallback = true;
  app.videoCursor = null;
  app.videoStream = null;
  if (candidate.surface !== null || candidate.surfaceSize !== null) {
    app.videoSurface = candidate.surface;
    app.videoSurfaceSize = candidate.surfaceSize;
  }
  // Do not write a transient idle/closed candidate phase back to the UI;
  // those are pre-start states, not a real playback status.
  if (candidate.phase && candidate.phase !== "idle" && candidate.phase !== "closed") {
    const mapped = mapWsVideoPhase(candidate.phase, candidate.detail);
    if (mapped.failed) app.videoPhase = "failed";
    else app.videoPhase = candidate.phase as typeof app.videoPhase;
    if (mapped.detail !== undefined) app.videoDetail = mapped.detail;
    else if (candidate.detail) app.videoDetail = candidate.detail;
  }
  if (candidate.stats) app.videoStats = candidate.stats as unknown as typeof app.videoStats;
  // Keep the candidate's own detail/error; the race timeout message is only
  // diagnostic and must not overwrite a more specific phase detail.
  if (message && !app.videoDetail) app.videoDetail = message;
  // The controller's start promise may still reject after promotion; handle
  // it here so late failures do not become unhandled rejections.
  void candidate.startPromise.catch(() => {
    if (app.wsVideo === candidate.controller) stopWsVideo();
    if (app.videoOpen) {
      app.videoPhase = "failed";
      app.videoDetail = "WebSocket 视频连接失败，请重试";
    }
  });
  return true;
}

export function stopWsMic(): void {
  app.wsMic?.stop();
  app.wsMic = null;
  app.micFallback = false;
}

export function resetFallbacks(): void {
  app.enteringFallback = false;
  clearWsVideoRetry();
  clearWsMicRetry();
  cancelRace("reset");
  stopWsVideo();
  stopWsMic();
  app.videoFallback = false;
  app.micFallback = false;
  app.rtcFallbackClient = null;
}

export async function startWsFallback(
  current: PalmpadClient,
  videoWanted: boolean,
  micDesired: boolean,
): Promise<void> {
  if (videoWanted && !wsVideoAllowed()) {
    // iOS: never open the WS video lane; keep the normal failed UI and let
    // the audio/mic fallback below proceed unchanged.
    app.videoPhase = "failed";
    app.videoDetail = "此设备不支持屏幕画面备用通道";
    videoWanted = false;
  }
  if (!supportsWsMedia()) {
    if (videoWanted) {
      app.videoPhase = "failed";
      app.videoDetail = "电脑端不支持 WebSocket 媒体兜底";
    }
    if (micDesired) {
      app.micWanted = false;
      app.micState = "error";
      app.micDetail = MIC_UNAVAILABLE_MESSAGE;
      showToast(app.micDetail);
    }
    return;
  }
  if (videoWanted && !app.videoFallback) {
    // Reuse a pre-warmed candidate when it belongs to this client and has
    // not failed; never create a second WsVideoController for the same lane.
    if (promoteWsCandidate(current, "")) {
      // The candidate's start promise is already handled.
    } else {
      discardWsCandidate("stale_candidate");
      app.videoFallback = true;
      app.videoPhase = "starting";
      app.videoDetail = "";
      const controller = createWsVideoController(current, null);
      app.wsVideo = controller;
      try {
        // Opening the socket is not success: only a decoded frame resets the
        // retry budget (onPhase "playing"). Resetting here would make every
        // reconnect retry forever at the shortest delay.
        await controller.start();
      } catch (failure) {
        // A late rejection from a controller that has been reset/replaced
        // must not overwrite a new session's video state.
        if (app.videoFallback && app.wsVideo === controller) {
          const failureMessage =
            failure instanceof Error ? failure.message : String(failure);
          const failureCode =
            (failure as { code?: unknown } | null)?.code;
          stopWsVideo();
          if (app.videoOpen) {
            app.videoPhase = "failed";
            app.videoDetail = failureMessage;
            maybeRetryWsVideo(
              current,
              `${failureMessage} ${typeof failureCode === "string" ? failureCode : ""}`,
            );
          }
        }
      }
    }
    // The session may have been detached or replaced while the video
    // ticket/socket was starting; never start the mic for a stale session.
    if (current !== app.client || !app.connected) return;
    if (!app.videoFallback || app.wsVideo === null) return;
  }
  if (micDesired && !app.micFallback) {
    if (current !== app.client || !app.connected) return;
    app.micFallback = true;
    app.micState = "starting";
    const controller = new WsMicController({
      controlUrl: current.url ?? "",
      handshakeHash: current.handshakeHash() ?? new Uint8Array(),
      client: current,
      onState: (state) => {
        if (!app.micFallback || app.wsMic !== controller) return;
        if (state === "capturing") {
          app.wsMicRetryAttempts = 0;
          app.micState = "on";
          app.micDetail = "";
        } else if (state === "error") {
          app.micState = "error";
        }
      },
      onError: (message) => {
        if (!app.micFallback || app.wsMic !== controller) return;
        if (app.micWanted && isMicTransportError(message)) {
          app.micDetail = "";
          app.error = "";
          maybeRetryWsMic(current, message);
          return;
        }
        app.micState = "error";
        app.micDetail = message;
        showToast(message);
      },
    });
    app.wsMic = controller;
    try {
      await controller.start();
    } catch (failure) {
      // Ignore late failures from a controller no longer owned by this
      // session: reset/device switch may have started a new mic lane.
      if (!app.micFallback || app.wsMic !== controller) return;
      const failureMessage =
        failure instanceof Error ? failure.message : String(failure);
      const transport = isMicTransportError(failure);
      stopWsMic();
      if (transport && app.micWanted && current === app.client && app.connected) {
        app.micState = "starting";
        app.micDetail = "";
        app.error = "";
        maybeRetryWsMic(current, failure);
      } else {
        app.micWanted = false;
        app.micState = "error";
        app.micDetail = failureMessage;
        showToast(failureMessage);
      }
    }
  }
}

app.race = new MediaRace({
  onStartCandidate: () => {
    const current = app.client;
    if (
      !current ||
      !app.connected ||
      !app.videoOpen ||
      app.videoFallback ||
      !wsVideoRaceAllowed() ||
      !supportsWsMedia() ||
      current === app.rtcFallbackClient ||
      app.wsCandidate
    ) return;
    const candidate: WsVideoCandidate = {
      client: current,
      controller: null as unknown as WsVideoController,
      promoted: false,
      failed: false,
      surface: null,
      surfaceSize: null,
      phase: "idle",
      detail: "",
      stats: null,
      startPromise: Promise.resolve(),
    };
    candidate.controller = createWsVideoController(current, candidate);
    app.wsCandidate = candidate;
    candidate.startPromise = candidate.controller.start();
    void candidate.startPromise.catch(() => {
      if (app.wsCandidate === candidate && !candidate.promoted) {
        candidate.failed = true;
        app.race.markCandidateFailed(app.raceToken);
        discardWsCandidate("candidate_failed");
      }
    });
  },
  onPromoteFallback: (reason) => {
    const current = app.client;
    if (
      !current ||
      !app.connected ||
      !app.videoOpen ||
      app.videoFallback ||
      !wsVideoRaceAllowed() ||
      !supportsWsMedia() ||
      current === app.rtcFallbackClient
    ) return;
    // The race is over; clear its token without discarding the candidate we
    // are about to promote.
    endRaceKeepCandidate();
    promoteFallbackImpl(current, reason);
  },
  onCancelCandidate: (reason) => {
    discardWsCandidate(reason);
  },
});

/** Injected by rtcMedia so the race can promote without a module cycle. */
let promoteFallbackImpl: (current: PalmpadClient, message: string) => void = () => {};
export function setWsFallbackPromoter(fn: (current: PalmpadClient, message: string) => void): void {
  promoteFallbackImpl = fn;
}
