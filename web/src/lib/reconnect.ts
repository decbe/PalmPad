/**
 * Reconnect policy.
 *
 * Kept free of Svelte and timers so the rules can be unit-tested: the app
 * decides *when* to call `scheduleReconnect`, this module decides *whether*
 * and *how long* to wait.
 */

export type ConnectionPhase =
  | "idle"
  | "connecting"
  | "pairing"
  | "connected"
  | "closed";

export const RECONNECT_BASE_MS = 500;
export const RECONNECT_MAX_MS = 10_000;
/** Jitter keeps several phones from retrying in lockstep. */
export const RECONNECT_JITTER_MS = 250;
/** First pairing is bounded: three quick tries, then the user decides. */
export const PAIRING_RETRY_DELAYS_MS = [500, 2_000, 5_000] as const;

/** Delay before the next paired-PC attempt (0-based attempt index). */
export function nextDelay(attempts: number, random: () => number = Math.random): number {
  const exponent = Math.max(0, Math.min(attempts, 16));
  const capped = Math.min(RECONNECT_BASE_MS * 2 ** exponent, RECONNECT_MAX_MS);
  return capped + Math.floor(random() * RECONNECT_JITTER_MS);
}

/** Delay before a first-pairing retry; `attempts` is 0-based. */
export function pairingDelay(attempts: number): number {
  const index = Math.max(0, Math.min(attempts, PAIRING_RETRY_DELAYS_MS.length - 1));
  return PAIRING_RETRY_DELAYS_MS[index];
}

export interface ReconnectGate {
  /** The user disconnected or cancelled: never retry. */
  manualClose: boolean;
  /** A connection attempt is already running. */
  connecting: boolean;
  phase: ConnectionPhase;
  /** The session is alive but the transport dropped. */
  linkDown: boolean;
  /** Number of saved PCs. */
  pairedCount: number;
  /** A first pairing the user started and we may retry. */
  hasPendingPairing: boolean;
  /** The page is hidden; the visibility handler wakes us instead. */
  hidden: boolean;
  /** The browser is offline; online wakes us instead of burning backoff. */
  offline?: boolean;
}

/**
 * Whether a retry is allowed at all. Note that a live session with a dropped
 * transport (`phase === "connected" && linkDown`) *is* retryable, while a
 * healthy connected session is not.
 */
export function shouldReconnect(gate: ReconnectGate): boolean {
  if (gate.manualClose || gate.connecting || gate.offline) return false;
  if (gate.phase === "pairing") return false;
  if (gate.phase === "connected" && !gate.linkDown) return false;
  if (gate.hidden) return false;
  return gate.pairedCount > 0 || gate.hasPendingPairing;
}

/** A first pairing may retry only the bounded number of quick delays. */
export function pairingRetriesLeft(attempts: number): number {
  return Math.max(0, PAIRING_RETRY_DELAYS_MS.length - attempts);
}

/**
 * Discovery is allowed to wake a sleeping retry immediately, but not to turn
 * a failed attempt into a tight loop.
 */
export function shouldWakeOnDiscovery(input: {
  manualClose: boolean;
  connecting: boolean;
  phase: ConnectionPhase;
  linkDown: boolean;
  pairedCount: number;
  hasPendingPairing: boolean;
  lastAttemptAt: number;
  now: number;
  guardMs?: number;
  offline?: boolean;
}): boolean {
  if (!shouldReconnect({ ...input, hidden: false })) return false;
  return input.now - input.lastAttemptAt >= (input.guardMs ?? 1_500);
}

/**
 * Network-change / lifecycle rules, kept pure so the app triggers and the
 * tests share one definition.
 */

/** A transport-level failure that a fresh control session should rebuild. */
export interface FreshSessionInput {
  phase: ConnectionPhase;
  linkDown: boolean;
  offline?: boolean;
  /** The browser fired `offline` since the last successful probe. */
  sawOffline: boolean;
  /** `navigator.connection` type/effectiveType changed. */
  connectionChanged: boolean;
  /** Media is currently on the WS fallback or failed/falling back. */
  mediaFallback: boolean;
}

/**
 * Whether a live, healthy control socket should be torn down and rebuilt
 * after the network came back / switched. A plain online blip on an otherwise
 * healthy LAN socket only needs `probeAlive`, not a new handshake.
 */
export function shouldForceFreshSession(input: FreshSessionInput): boolean {
  if (input.offline) return false;
  if (input.phase !== "connected" || input.linkDown) return false;
  return input.sawOffline || input.connectionChanged || input.mediaFallback;
}

/** How long a normal connecting attempt may stall before visibility aborts it. */
export const ATTEMPT_STALL_MS = 8_000;

/**
 * How long a first-pairing SAS wait may last before visibility gives up.
 * Covers the server's 120 s approval prompt plus the client's 125 s
 * `approvalTimeoutMs`; the real socket close/offline/switch paths remain
 * immediate.
 */
export const PAIRING_WAIT_ABORT_MS = 130_000;

export function shouldAbortHungAttempt(input: {
  phase: ConnectionPhase;
  elapsedMs: number;
  offline?: boolean;
}): boolean {
  if (input.offline) return false;
  if (input.phase === "connecting") return input.elapsedMs >= ATTEMPT_STALL_MS;
  if (input.phase === "pairing") {
    // While the server waits for the desktop user's approval it is blocked
    // and does not answer control frames; never use a control-lane liveness
    // probe here. Only the approval budget (plus real socket close/network
    // loss handled elsewhere) may end a healthy SAS wait.
    return input.elapsedMs >= PAIRING_WAIT_ABORT_MS;
  }
  return false;
}

/** Coalesces `visibilitychange`/`pageshow` bursts into one resume handling. */
export const VISIBILITY_RESUME_DEDUPE_MS = 300;

export function isDuplicateVisibilityResume(input: {
  now: number;
  lastAt: number;
  dedupeMs?: number;
}): boolean {
  if (input.lastAt <= 0) return false;
  const delta = input.now - input.lastAt;
  return delta >= 0 && delta < (input.dedupeMs ?? VISIBILITY_RESUME_DEDUPE_MS);
}

export type VisibilityResumeAction =
  | "none"
  | "offline"
  | "abort"
  | "wait"
  | "resume";

/**
 * What a foreground resume should do. A `pairing` wait never probes the
 * control lane: the server is blocked in approval until `auth_ok`, so a
 * silent control lane is normal and a probe timeout would falsely kill a
 * healthy pairing (and prompt the desktop user again).
 */
export function visibilityResumeAction(input: {
  visible: boolean;
  manualClose: boolean;
  offline: boolean;
  phase: ConnectionPhase;
  elapsedMs: number;
  duplicate?: boolean;
}): VisibilityResumeAction {
  if (!input.visible || input.duplicate) return "none";
  if (input.manualClose) return "none";
  if (input.offline) return "offline";
  if (input.phase === "connecting" || input.phase === "pairing") {
    return shouldAbortHungAttempt({
      phase: input.phase,
      elapsedMs: input.elapsedMs,
    })
      ? "abort"
      : "wait";
  }
  return "resume";
}

/**
 * Whether an offline event / connection change should abort an in-flight
 * connect attempt. Offline and transport changes still interrupt attempts
 * (including a SAS wait); an offline connection-change event is a no-op.
 */
export type NetworkInterruptionAction = "ignore" | "abort";

export function networkInterruptionAction(input: {
  kind: "offline" | "connection-change";
  phase: ConnectionPhase;
  offline: boolean;
}): NetworkInterruptionAction {
  if (input.kind === "connection-change" && input.offline) return "ignore";
  return input.phase === "connecting" || input.phase === "pairing"
    ? "abort"
    : "ignore";
}

export interface NetworkSignature {
  /** Browser-exposed transport type (`wifi`, `cellular`, ...), if any. */
  type: string;
  /** Coarse throughput bucket; can flap without a real interface switch. */
  effectiveType: string;
}

export function parseConnectionSignature(
  input: { type?: unknown; effectiveType?: unknown } | null | undefined,
): NetworkSignature {
  return {
    type: typeof input?.type === "string" ? input.type : "",
    effectiveType:
      typeof input?.effectiveType === "string" ? input.effectiveType : "",
  };
}

export function connectionSignatureKey(signature: NetworkSignature): string {
  return `${signature.type}|${signature.effectiveType}`;
}

/** A real transport switch (wifi↔cellular↔ethernet), not effectiveType jitter. */
export function isTransportSwitch(
  previous: NetworkSignature,
  next: NetworkSignature,
): boolean {
  return previous.type !== next.type;
}

export type ConnectionChangeAction =
  | "ignore"
  | "abort-attempt"
  | "probe"
  | "rebuild"
  | "reconnect";

/**
 * Decide how a debounced `navigator.connection.change` affects the app.
 * `effectiveType` flaps (4g↔3g) are not a reason to tear down a healthy
 * handshake/approval wait or a live control session; a real interface switch
 * aborts a pending attempt, and live sessions are probed before rebuilding
 * (immediate rebuild only when media is already on fallback/failed).
 */
export function connectionChangeAction(input: {
  previous: NetworkSignature;
  next: NetworkSignature;
  offline: boolean;
  phase: ConnectionPhase;
  linkDown: boolean;
  mediaFallback: boolean;
}): ConnectionChangeAction {
  if (
    connectionSignatureKey(input.previous) ===
    connectionSignatureKey(input.next)
  ) {
    return "ignore";
  }
  if (input.offline) return "ignore";
  const switched = isTransportSwitch(input.previous, input.next);
  if (input.phase === "connecting" || input.phase === "pairing") {
    return switched ? "abort-attempt" : "ignore";
  }
  if (input.phase === "connected" && !input.linkDown) {
    if (input.mediaFallback) return "rebuild";
    return "probe";
  }
  return switched ? "reconnect" : "ignore";
}

export const FATAL_CONNECT_CODES: ReadonlySet<string> = new Set([
  "unknown_device",
  "device_revoked",
  "device_mismatch",
  "pairing_rejected",
  "invalid_token",
  "unsupported",
  "protocol_unsupported",
  "identity_mismatch",
]);

function errorCode(cause: unknown): string {
  if (!cause || typeof cause !== "object") return "";
  const code = (cause as { code?: unknown }).code;
  return typeof code === "string" ? code : "";
}

function errorMessage(cause: unknown): string {
  if (cause instanceof Error) return cause.message;
  if (typeof cause === "string") return cause;
  if (cause && typeof cause === "object") {
    const message = (cause as { message?: unknown }).message;
    if (typeof message === "string") return message;
  }
  return cause === undefined || cause === null ? "" : String(cause);
}

/** Errors that retrying cannot fix; the user must re-pair or update. */
export function isFatalConnectError(cause: unknown): boolean {
  if (FATAL_CONNECT_CODES.has(errorCode(cause))) return true;
  return /unknown device|protocol|device revoked|device mismatch|pairing rejected|invalid token|expired token|identity mismatch|not supported|unsupported/i.test(
    errorMessage(cause),
  );
}

/** Transport errors (closed socket, timeout, heartbeat, WS error) retry. */
export function isRetryableConnectError(cause: unknown): boolean {
  return !isFatalConnectError(cause);
}

export function isIdentityMismatch(cause: unknown): boolean {
  return (
    errorCode(cause) === "identity_mismatch" ||
    /identity mismatch/i.test(errorMessage(cause))
  );
}

export function isInvalidTokenError(cause: unknown): boolean {
  return (
    errorCode(cause) === "invalid_token" ||
    /invalid token|expired token/i.test(errorMessage(cause))
  );
}
