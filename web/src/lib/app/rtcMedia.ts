import { app } from "./state.svelte.js";
import { PalmpadClient, RequestError } from "../client";
import { shouldFallbackFromRtc, videoFailureDetail } from "../mediaFallback";
import { shouldRaceVideo } from "../mediaRace";
import { MIC_INSECURE_MESSAGE, MIC_UNAVAILABLE_MESSAGE, MIC_UNSUPPORTED_MESSAGE, describeRtcMicError, micStandbyMessage, syncPreservedReconcileFailure } from "../micSession";
import { toBase64Url } from "../bytes";
import { RtcController, supportsRtc } from "../rtcSession";
import * as shell from "./shell.js";
import * as wsMedia from "./wsMedia.js";
import { setWsFallbackPromoter } from "./wsMedia.js";

import { AudioController } from "../audioSession";
import { rtcStopReasonText, videoFailureText } from "../mediaFallback";
import { MIC_PERMISSION_NEUTRAL_MESSAGE, MIC_WRITE_FAILED_MESSAGE } from "../micSession";
export function checkRtcVideoReady(): void {
  if (app.raceToken === 0 || app.videoFallback || app.enteringFallback) return;
  if (app.rtc.currentPhase !== "playing") return;
  if (!app.videoOpen || app.videoStream === null) return;
  const token = app.raceToken;
  app.raceToken = 0;
  app.race.rtcVideoReady(token);
}

export function enterMediaFallback(current: PalmpadClient, message: string): void {
  app.rtcFallbackClient = current;
  const wsVideoWanted = app.videoOpen && wsMedia.wsVideoAllowed();
  if (app.videoOpen && !wsVideoWanted) {
    app.videoPhase = "failed";
    app.videoDetail = message;
  }
  // `rtc.stop(true)` emits `closed` synchronously, and startWsFallback's
  // synchronous prefix sets the WS phase. Only that short window needs the
  // guard: holding it until the async start settles would swallow real RTC
  // phases after reconnect/device switch and outlive this session.
  app.enteringFallback = true;
  try {
    app.videoStream = null;
    app.rtc.stop(true);
    app.rtcReconcileEpoch += 1;
    app.rtcSessionKey = "";
    app.rtcActiveClient = null;
    app.videoCursor = null;
    // Tell the audio controller RTC is gone so it moves to the WS audio lane.
    app.audio.onRtcFailure(message);
    void wsMedia.startWsFallback(current, wsVideoWanted, app.micWanted).catch(() => {
      // startWsFallback reports per-capability failures.
    });
  } finally {
    app.enteringFallback = false;
  }
}

export function raceRtcFailure(code: string, message: string, current: PalmpadClient | null): boolean {
  if (app.raceToken === 0 || app.race.state !== "waiting") return false;
  const token = app.raceToken;
  app.raceToken = 0;
  const transport = shouldFallbackFromRtc(code, message);
  const canPromote =
    transport &&
    wsMedia.canEnterMediaFallback() &&
    current !== null &&
    app.connected &&
    wsMedia.supportsWsMedia() &&
    current !== app.rtcFallbackClient;
  if (!canPromote) {
    // promotion would be a no-op; cancel the race/candidate and let the
    // normal failure UI handle it.
    wsMedia.cancelRace("rtc_failed_no_fallback");
    return false;
  }
  app.race.rtcFailure(token, true, message);
  return true;
}

export function resetVideoView(): void {
  wsMedia.cancelRace("reset_view");
  app.videoOpen = false;
  app.videoStream = null;
  app.videoSurface = null;
  app.videoSurfaceSize = null;
  app.videoCursor = null;
  app.videoStats = null;
  app.videoPhase = "idle";
  app.videoDetail = "";
  app.magnifierOn = false;
  app.videoBottom = 0;
}

export function detachRtcMedia(): void {
  app.rtcReconcileEpoch += 1;
  wsMedia.resetFallbacks();
  app.audioRtcDesired = false;
  app.micWanted = false;
  app.micState = "off";
  app.micDetail = "";
  app.rtcSessionKey = "";
  app.rtcActiveClient = null;
  app.rtc.abort();
  resetVideoView();
}

export async function reconcileRtc(): Promise<void> {
  const attempt = ++app.rtcReconcileEpoch;
  const videoWanted = app.videoOpen;
  const audioWanted = app.audioRtcDesired;
  const micDesired = app.micWanted;
  if (!videoWanted && !audioWanted && !micDesired) {
    wsMedia.cancelRace("no_media");
    app.rtc.stop(true);
    app.rtcSessionKey = "";
    app.rtcActiveClient = null;
    return;
  }
  const current = app.client;
  if (!current || !app.connected) {
    throw new Error("控制连接未就绪");
  }
  // A session that already fell back stays on WS: never race a fresh RTC
  // attempt against running WS streams.
  if (current === app.rtcFallbackClient) {
    return wsMedia.startWsFallback(current, videoWanted, micDesired);
  }
  // Browsers without WebRTC go straight to WS when the host supports it.
  // With WebRTC available, keep trying RTC even on an old host that does
  // not advertise `ws_media`; only a transport failure switches to WS.
  if (!supportsRtc() && wsMedia.supportsWsMedia()) {
    wsMedia.cancelRace("no_rtc");
    return wsMedia.startWsFallback(current, videoWanted, micDesired);
  }
  if (!supportsRtc() && !wsMedia.supportsWsMedia()) {
    if (videoWanted) {
      app.videoPhase = "failed";
      app.videoDetail = "当前浏览器不支持 WebRTC，电脑端也不支持 WebSocket 媒体兜底";
    }
    if (micDesired) {
      app.micWanted = false;
      app.micState = "error";
      app.micDetail = MIC_UNAVAILABLE_MESSAGE;
      shell.showToast(app.micDetail);
    }
    return;
  }
  const key = `${videoWanted ? "v" : ""}${audioWanted ? "a" : ""}${micDesired ? "m" : ""}`;
  if (
    app.rtcSessionKey === key &&
    app.rtcActiveClient === current &&
    app.rtc.currentPhase !== "idle" &&
    app.rtc.currentPhase !== "closed" &&
    app.rtc.currentPhase !== "failed"
  ) {
    // Retrying with the active session already satisfying the request must
    // not leave the button stuck in "starting".
    if (micDesired && app.rtc.hasMic && app.micState === "starting") {
      app.micWanted = true;
      app.micState = "on";
      app.micDetail = "";
    }
    return;
  }
  // Compute this before overwriting rtcSessionKey: a renegotiation of an
  // existing RTC session (mic/audio toggle) must never start a second race.
  const hadActiveSession =
    app.rtcSessionKey !== "" &&
    app.rtcActiveClient === current &&
    app.rtc.currentPhase !== "idle" &&
    app.rtc.currentPhase !== "closed" &&
    app.rtc.currentPhase !== "failed";
  const shouldRace = shouldRaceVideo(
    videoWanted,
    hadActiveSession,
    supportsRtc(),
    wsMedia.supportsWsMedia(),
    app.videoFallback,
    current === app.rtcFallbackClient,
    wsMedia.wsVideoRaceAllowed(),
  );
  app.rtcSessionKey = key;
  app.rtcActiveClient = current;
  if (videoWanted) {
    app.videoPhase = "starting";
    app.videoDetail = "";
    if (shouldRace) {
      // Only a brand-new RTC video session races a short WS pre-warm.
      wsMedia.cancelRace("new_session");
      app.raceToken = app.race.start();
    }
  }
  try {
    await app.rtc.start(current, {
      video: videoWanted,
      audio: audioWanted,
      mic: micDesired,
      options: videoWanted ? { max_fps: 30 } : undefined,
    });
  } catch (failure) {
    if (attempt !== app.rtcReconcileEpoch) throw failure;
    const code = failure instanceof RequestError ? failure.code : "";
    const message = failure instanceof Error ? failure.message : String(failure);
    // A staged switch failure can leave the previous session running; sync
    // UI to the tracks that session actually retains, not the failed target.
    const preserved =
      app.rtc.currentPhase !== "failed" &&
      app.rtc.currentPhase !== "closed" &&
      app.rtc.currentPhase !== "idle";
    if (preserved) {
      const synced = syncPreservedReconcileFailure({
        targetVideo: videoWanted,
        targetMic: micDesired,
        hasVideo: app.rtc.hasVideo,
        hasAudio: app.rtc.hasAudio,
        hasMic: app.rtc.hasMic,
        phase: app.rtc.currentPhase,
        code,
        message,
        videoFailure: videoFailureDetail(failure),
      });
      app.rtcSessionKey = synced.activeKey;
      app.rtcActiveClient = synced.activeKey ? current : null;
      if (synced.videoPhase !== null) {
        app.videoPhase = synced.videoPhase;
        app.videoDetail = synced.videoDetail;
      }
      app.micWanted = synced.micWanted;
      app.micState = synced.micState;
      app.micDetail = synced.micDetail;
      if (synced.micError) shell.showToast(synced.micError);
    } else {
      if (app.rtcActiveClient === current && app.rtcSessionKey === key) {
        app.rtcSessionKey = "";
        app.rtcActiveClient = null;
      }
      if (micDesired && app.micWanted) {
        app.micWanted = false;
        app.micState = "error";
        app.micDetail = describeRtcMicError(code, message);
        shell.showToast(app.micDetail);
      }
      if (videoWanted) {
        app.videoPhase = "failed";
        app.videoDetail = videoFailureDetail(failure);
      }
    }
    if (
      shouldFallbackFromRtc(code, message) &&
      wsMedia.canEnterMediaFallback() &&
      wsMedia.supportsWsMedia() &&
      app.connected &&
      current === app.client
    ) {
      // Transport-level RTC failure: restore the desired state and move the
      // still-wanted capabilities to the WebSocket media lane.
      app.micWanted = micDesired;
      // `RtcController.fail()` already invoked `onFailure` synchronously,
      // which may have promoted the race and entered the fallback before
      // `rtc.start()` rejected. Never enter it a second time for the same
      // client: a duplicate call starts the mic/controller twice.
      if (current !== app.rtcFallbackClient) {
        // Keep a valid pre-warmed candidate for startWsFallback to promote.
        wsMedia.endRaceKeepCandidate();
        enterMediaFallback(current, message);
      }
      return;
    }
    wsMedia.cancelRace("rtc_business_error");
    throw failure;
  }
}

export async function toggleVideo(): Promise<void> {
  if (app.videoOpen) {
    closeVideo();
    return;
  }
  if (!app.client || !app.connected) return;
  if (!supportsRtc() && !wsMedia.supportsWsMedia()) {
    shell.showToast("当前浏览器不支持屏幕视频通道");
    return;
  }
  app.error = "";
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  wsMedia.clearWsVideoRetry(true);
  app.videoOpen = true;
  app.videoDetail = "";
  app.videoStats = null;
  app.videoStream = null;
  app.videoSurface = null;
  app.videoSurfaceSize = null;
  app.videoCursor = null;
  app.videoPhase = "starting";
  app.videoBottom = 0;
  try {
    await reconcileRtc();
  } catch (failure) {
    if (app.videoOpen && !app.videoFallback) {
      app.videoPhase = "failed";
      app.videoDetail = videoFailureDetail(failure);
    }
  }
}

export function closeVideo(): void {
  app.videoReconnectIntent = false;
  app.videoReconnectPk = "";
  wsMedia.clearWsVideoRetry(true);
  wsMedia.stopWsVideo();
  resetVideoView();
  app.videoStats = null;
  void reconcileRtc().catch(() => {
    // Audio fallback remains unaffected if the video-only teardown fails.
  });
}

export function toggleMic(): void {
  if (!app.client || !app.connected) {
    app.notice = "未连接电脑";
    return;
  }
  if (app.rtcStatus?.mic !== true && !wsMedia.supportsWsMedia()) return;
  shell.haptic(6);
  if (app.micWanted || app.micState === "starting" || app.micState === "on") {
    app.micWanted = false;
    app.micState = "off";
    app.micDetail = "";
    app.error = "";
    wsMedia.clearWsMicRetry(true);
    wsMedia.stopWsMic();
    void reconcileRtc().catch(() => {
      // The remaining tracks (if any) surface their own failures.
    });
    return;
  }
  app.error = "";
  app.micDetail = "";
  if (typeof window !== "undefined" && window.isSecureContext === false) {
    app.micWanted = false;
    app.micState = "error";
    app.micDetail = MIC_INSECURE_MESSAGE;
    shell.showToast(app.micDetail);
    return;
  }
  if (
    typeof navigator === "undefined" ||
    typeof navigator.mediaDevices?.getUserMedia !== "function"
  ) {
    app.micWanted = false;
    app.micState = "error";
    app.micDetail = MIC_UNSUPPORTED_MESSAGE;
    shell.showToast(app.micDetail);
    return;
  }
  wsMedia.clearWsMicRetry(true);
  app.micWanted = true;
  app.micState = "starting";
  const pending = reconcileRtc();
  const attempt = app.rtcReconcileEpoch;
  void pending.catch((failure) => {
    // The user may have turned the mic off (or a newer reconcile started)
    // while the permission prompt / negotiation was still pending.
    if (attempt !== app.rtcReconcileEpoch || !app.micWanted || app.micState !== "starting") {
      return;
    }
    app.micWanted = false;
    app.micState = "error";
    app.micDetail = describeRtcMicError(
      failure instanceof RequestError ? failure.code : "",
      failure instanceof Error ? failure.message : String(failure),
    );
    shell.showToast(app.micDetail);
  });
}

/** Hide-timeout action: keep audio/mic sessions alive, drop video decoding. */
export function suspendVideoForBackground(): void {
  if (!app.videoOpen) return;
  app.videoOpen = false;
  wsMedia.clearWsVideoRetry(true);
  wsMedia.stopWsVideo("visibility_hidden");
  app.videoStream = null;
  app.videoSurface = null;
  app.videoSurfaceSize = null;
  app.videoCursor = null;
  app.videoStats = null;
  app.videoPhase = "idle";
  app.videoDetail = "";
  // Reconcile negotiates the remaining media without video; a mic or audio
  // track keeps running and is reused by the staged RTC switch.
  void reconcileRtc().catch(() => {
    // Video will retry automatically when the page becomes visible again.
  });
}

/** Foreground recovery: restore the video subscription without touching mic. */
export function resumeVideoAfterBackground(): void {
  app.videoOpen = true;
  app.videoPhase = "starting";
  app.videoDetail = "";
  app.videoStats = null;
  app.videoStream = null;
  app.videoCursor = null;
  wsMedia.clearWsVideoRetry(true);
  if (!app.client || !app.connected) {
    app.videoReconnectIntent = true;
    app.videoReconnectPk =
      app.currentPk ||
      (app.client?.serverPublicKey ? toBase64Url(app.client.serverPublicKey) : "");
    return;
  }
  app.videoSurface = null;
  app.videoSurfaceSize = null;
  void reconcileRtc().catch((failure) => {
    if (app.videoOpen && !app.videoFallback) {
      app.videoPhase = "failed";
      app.videoDetail = videoFailureDetail(failure);
    }
  });
}

/**
 * Another device explicitly took the microphone lease. Stop our local
 * getUserMedia tracks immediately (dark recording indicator), stay in standby
 * without auto-retrying, and let the tap on the mic button take over again.
 */
export function handleMicPreempted(byDeviceId: string, byDeviceName: string): void {
  const hadMic =
    app.micWanted ||
    app.micState === "on" ||
    app.micState === "starting" ||
    app.wsMic !== null;
  if (!hadMic) return;
  app.micWanted = false;
  app.micState = "standby";
  app.micDetail = micStandbyMessage(byDeviceName);
  app.error = "";
  app.rtc.dropMicCapture();
  wsMedia.clearWsMicRetry(true);
  wsMedia.stopWsMic();
  app.client?.releaseMic();
  void reconcileRtc().catch(() => {
    // The standby UI stays; taking over again is an explicit user action.
  });
}

export function toggleAudio(): void {
  app.audio.toggleFromGesture();
}

app.audioRtcBridge = {
  available: () =>
    app.connected &&
    app.client !== null &&
    app.client !== app.rtcFallbackClient &&
    supportsRtc() &&
    app.rtcStatus?.audio === true,
  start: async () => {
    app.audioRtcDesired = true;
    try {
      await reconcileRtc();
    } catch (failure) {
      app.audioRtcDesired = false;
      throw failure;
    }
  },
  stop: () => {
    if (!app.audioRtcDesired) return;
    app.audioRtcDesired = false;
    void reconcileRtc().catch(() => {
      // Best-effort teardown/restart; the video panel surfaces failures.
    });
  },
  connected: () => app.rtc.hasAudio && app.rtc.currentPhase === "playing",
};

app.audio = new AudioController({
  rtc: app.audioRtcBridge,
  onState: (state) => {
    app.audioStatus = state;
  },
  onTransport: (transport) => {
    app.audioTransport = transport;
  },
  onError: (message, automatic) => {
    if (automatic) {
      // Restore attempts stay silent; keep a diagnostic breadcrumb only.
      console.info("palmpad audio:", message);
    } else {
      shell.showToast(message);
    }
  },
});

app.rtc = new RtcController({
  onPhase: (phase, detail) => {
    if (app.videoOpen && !app.videoFallback && !app.enteringFallback) {
      app.videoPhase = phase;
      if (detail !== undefined) app.videoDetail = detail;
    }
    if ((phase === "starting" || phase === "connecting") && app.micWanted && app.micState !== "error") {
      app.micState = "starting";
    }
    if (phase === "playing") {
      app.audio.onRtcConnected();
      if (app.micWanted) {
        app.micState = "on";
        app.micDetail = "";
      }
      checkRtcVideoReady();
    }
  },
  onVideoTrack: (track) => {
    if (app.videoOpen && !app.videoFallback && !app.enteringFallback) {
      app.videoCursor = null;
      app.videoStream = new MediaStream([track]);
    }
    checkRtcVideoReady();
  },
  onAudioTrack: (track) => {
    app.audio.attachRtcTrack(new MediaStream([track]));
  },
  onStats: (stats) => {
    if (app.videoOpen && !app.videoFallback && !app.enteringFallback) app.videoStats = stats;
  },
  onStopped: (reason) => {
    const current = app.client;
    const hadVideo = app.videoOpen;
    const hadMic = app.micWanted || app.micState === "starting" || app.micState === "on";
    const message = rtcStopReasonText(reason, hadMic, hadVideo);
    const transportFailure = shouldFallbackFromRtc(reason, message);
    // A host-reported transport failure must take the same WS fallback path.
    if (
      transportFailure &&
      wsMedia.canEnterMediaFallback() &&
      current &&
      app.connected &&
      wsMedia.supportsWsMedia() &&
      current !== app.rtcFallbackClient
    ) {
      const handled = raceRtcFailure(reason, message, current);
      if (handled) return;
      wsMedia.cancelRace("rtc_stopped");
      enterMediaFallback(current, message);
      return;
    }
    if (transportFailure && hadVideo && !wsMedia.wsVideoAllowed()) {
      // No WS video lane on this platform: keep the failed video UI instead
      // of silently closing the panel.
      wsMedia.cancelRace("rtc_stopped_no_ws_video");
      app.audioRtcDesired = false;
      app.micWanted = false;
      app.micState = "off";
      app.micDetail = "";
      app.rtcReconcileEpoch += 1;
      app.rtcSessionKey = "";
      app.rtcActiveClient = null;
      app.videoStream = null;
      app.videoCursor = null;
      app.videoStats = null;
      app.videoPhase = "failed";
      app.videoDetail = message;
      app.notice = message;
      app.audio.onRtcFailure(message);
      return;
    }
    wsMedia.cancelRace("rtc_stopped_business");
    app.audioRtcDesired = false;
    app.micWanted = false;
    if (reason === "mic_failed" || reason === "mic_unavailable") {
      app.micState = "error";
      app.micDetail =
        reason === "mic_failed" ? MIC_WRITE_FAILED_MESSAGE : MIC_UNAVAILABLE_MESSAGE;
      shell.showToast(app.micDetail);
    } else if (hadMic) {
      if (reason === "permission" || reason === "revoked") {
        app.micState = "error";
        app.micDetail =
          reason === "permission" ? MIC_PERMISSION_NEUTRAL_MESSAGE : "设备已被撤销";
        shell.showToast(app.micDetail);
      } else {
        app.micState = "off";
        app.micDetail = "";
      }
    }
    app.rtcReconcileEpoch += 1;
    app.rtcSessionKey = "";
    app.rtcActiveClient = null;
    resetVideoView();
    const failureMessage = rtcStopReasonText(reason, hadMic, hadVideo);
    app.notice = failureMessage;
    app.audio.onRtcFailure(failureMessage);
  },
  onFailure: (code, message) => {
    const current = app.client;
    // Let the race promote a pre-warmed candidate (transport) or cancel it
    // (business error); if no race is active, fall back synchronously.
    const handled = raceRtcFailure(code, message, current);
    if (handled) return;
    if (
      shouldFallbackFromRtc(code, message) &&
      wsMedia.canEnterMediaFallback() &&
      current &&
      app.connected &&
      wsMedia.supportsWsMedia() &&
      current !== app.rtcFallbackClient
    ) {
      // No live race to promote; clear any leftover candidate before starting
      // a fresh WS controller.
      wsMedia.cancelRace("rtc_failure");
      enterMediaFallback(current, message);
      return;
    }
    app.videoCursor = null;
    if (app.videoOpen) {
      app.videoPhase = "failed";
      app.videoDetail = videoFailureText(code, message);
    }
    if (app.micWanted) {
      app.micWanted = false;
      app.micState = "error";
      app.micDetail = describeRtcMicError(code, message);
      shell.showToast(app.micDetail);
    }
    app.rtcSessionKey = "";
    app.rtcActiveClient = null;
    app.audio.onRtcFailure(message);
  },
});

// The WS race promotes through this injected entry point (avoids a cycle).
setWsFallbackPromoter(enterMediaFallback);
