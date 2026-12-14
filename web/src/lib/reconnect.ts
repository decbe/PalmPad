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
}

/**
 * Whether a retry is allowed at all. Note that a live session with a dropped
 * transport (`phase === "connected" && linkDown`) *is* retryable, while a
 * healthy connected session is not.
 */
export function shouldReconnect(gate: ReconnectGate): boolean {
  if (gate.manualClose || gate.connecting) return false;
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
}): boolean {
  if (!shouldReconnect({ ...input, hidden: false })) return false;
  return input.now - input.lastAttemptAt >= (input.guardMs ?? 1_500);
}
