/**
 * Coordinate the short WebRTC-vs-WebSocket video race.
 *
 * WebRTC stays preferred, but a WS video candidate is started after a short
 * delay so a host with blocked UDP can show a picture sooner. This class only
 * owns timers and state; the App decides how to start/stop the actual
 * controllers.
 *
 * A slow RTC session is never treated as a failure: only a real transport
 * failure promotes the WS fallback. A timeout must not stop RTC.
 */

/** Start the WS video candidate this long after race start, still waiting. */
export const WS_VIDEO_CANDIDATE_DELAY_MS = 250;

export type MediaRaceState = "idle" | "waiting" | "rtc" | "ws";

export interface MediaRaceCallbacks {
  /** Create and start the WS video candidate controller. */
  onStartCandidate?: () => void;
  /** Stop RTC and enter the WS fallback (reason is shown in the UI). */
  onPromoteFallback?: (reason: string) => void;
  /** Discard a candidate that is no longer needed ("rtc_ready" / business error). */
  onCancelCandidate?: (reason: string) => void;
}

/**
 * Pure predicate: race only a brand-new RTC video session when both transports
 * are available and we are not already on WS. Renegotiating an active RTC
 * session (mic/audio toggles) must never start a second WS candidate.
 * `platformAllowsRace` lets the caller opt out entirely (iOS).
 */
export function shouldRaceVideo(
  videoWanted: boolean,
  hadActiveSession: boolean,
  rtcAvailable: boolean,
  wsAvailable: boolean,
  fallbackActive: boolean,
  alreadyFallbackClient: boolean,
  platformAllowsRace = true,
): boolean {
  return (
    videoWanted &&
    !hadActiveSession &&
    rtcAvailable &&
    wsAvailable &&
    !fallbackActive &&
    !alreadyFallbackClient &&
    platformAllowsRace
  );
}

/** Pure timer/state machine; safe against late callbacks and repeated starts. */
export class MediaRace {
  private stateValue: MediaRaceState = "idle";
  private generation = 0;
  private candidateTimer: ReturnType<typeof setTimeout> | null = null;
  private candidateStartedValue = false;
  private candidateFailedValue = false;

  constructor(private readonly callbacks: MediaRaceCallbacks = {}) {}

  get state(): MediaRaceState {
    return this.stateValue;
  }

  get token(): number {
    return this.generation;
  }

  /** True once `onStartCandidate` fired and the candidate has not failed. */
  get candidateActive(): boolean {
    return this.candidateStartedValue && !this.candidateFailedValue;
  }

  get candidateFailed(): boolean {
    return this.candidateFailedValue;
  }

  private clearTimers(): void {
    if (this.candidateTimer !== null) {
      clearTimeout(this.candidateTimer);
      this.candidateTimer = null;
    }
  }

  /** Begin a new race; returns the token all later callbacks must carry. */
  start(): number {
    this.clearTimers();
    this.generation++;
    const token = this.generation;
    this.stateValue = "waiting";
    this.candidateStartedValue = false;
    this.candidateFailedValue = false;
    this.candidateTimer = setTimeout(() => {
      if (this.generation !== token || this.stateValue !== "waiting") return;
      this.candidateTimer = null;
      this.candidateStartedValue = true;
      this.callbacks.onStartCandidate?.();
    }, WS_VIDEO_CANDIDATE_DELAY_MS);
    // No fallback timer: a slow RTC session stays "waiting" until it either
    // delivers a frame or fails for real. Promoting on a timeout would stop a
    // working RTC session (the iOS freeze this race caused).
    return token;
  }

  /** RTC delivered a real video frame: keep RTC, cancel any started candidate. */
  rtcVideoReady(token: number): void {
    if (this.generation !== token || this.stateValue !== "waiting") return;
    this.clearTimers();
    this.stateValue = "rtc";
    // A failed candidate must be cleaned up too: otherwise App keeps a stale
    // wsCandidate that later sessions might accidentally promote.
    if (this.candidateStartedValue) {
      this.callbacks.onCancelCandidate?.("rtc_ready");
    }
  }

  /**
   * RTC failed. Transport failures promote WS immediately; business errors
   * (permission denied, unsupported, ...) never start the WS fallback.
   */
  rtcFailure(token: number, transport: boolean, message: string): void {
    if (this.generation !== token || this.stateValue !== "waiting") return;
    this.clearTimers();
    if (!transport) {
      if (this.candidateActive) this.callbacks.onCancelCandidate?.("rtc_business_error");
      this.stateValue = "idle";
      return;
    }
    this.stateValue = "ws";
    this.callbacks.onPromoteFallback?.(message);
  }

  /** Mark the candidate as failed so it is never promoted by a later failure. */
  markCandidateFailed(token: number): void {
    if (this.generation !== token) return;
    this.candidateFailedValue = true;
  }

  /** Abandon the race and all its callbacks. */
  cancel(): void {
    this.clearTimers();
    this.generation++;
    this.stateValue = "idle";
    this.candidateStartedValue = false;
    this.candidateFailedValue = false;
  }
}
