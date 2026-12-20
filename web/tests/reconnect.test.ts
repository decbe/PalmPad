import { describe, expect, it } from "vitest";

import {
  ATTEMPT_STALL_MS,
  PAIRING_WAIT_ABORT_MS,
  VISIBILITY_RESUME_DEDUPE_MS,
  connectionChangeAction,
  connectionSignatureKey,
  isDuplicateVisibilityResume,
  isFatalConnectError,
  isInvalidTokenError,
  isRetryableConnectError,
  networkInterruptionAction,
  nextDelay,
  pairingDelay,
  pairingRetriesLeft,
  parseConnectionSignature,
  shouldAbortHungAttempt,
  shouldForceFreshSession,
  shouldReconnect,
  shouldWakeOnDiscovery,
  visibilityResumeAction,
} from "../src/lib/reconnect";

const gate = {
  manualClose: false,
  connecting: false,
  phase: "closed" as const,
  linkDown: false,
  pairedCount: 1,
  hasPendingPairing: false,
  hidden: false,
};

describe("nextDelay", () => {
  it("backs off exponentially up to ten seconds", () => {
    expect(nextDelay(0, () => 0)).toBe(500);
    expect(nextDelay(1, () => 0)).toBe(1_000);
    expect(nextDelay(2, () => 0)).toBe(2_000);
    expect(nextDelay(3, () => 0)).toBe(4_000);
    expect(nextDelay(4, () => 0)).toBe(8_000);
    expect(nextDelay(5, () => 0)).toBe(10_000);
    expect(nextDelay(50, () => 0)).toBe(10_000);
  });

  it("adds bounded jitter", () => {
    expect(nextDelay(0, () => 0.999)).toBe(749);
    expect(nextDelay(0, () => 1)).toBe(750);
  });
});

describe("pairingDelay", () => {
  it("tries quickly and then settles", () => {
    expect(pairingDelay(0)).toBe(500);
    expect(pairingDelay(1)).toBe(2_000);
    expect(pairingDelay(2)).toBe(5_000);
    expect(pairingDelay(9)).toBe(5_000);
    expect(pairingRetriesLeft(0)).toBe(3);
    expect(pairingRetriesLeft(2)).toBe(1);
    expect(pairingRetriesLeft(3)).toBe(0);
  });
});

describe("shouldReconnect", () => {
  it("retries a closed paired session", () => {
    expect(shouldReconnect(gate)).toBe(true);
  });

  it("retries a live session whose transport dropped", () => {
    expect(
      shouldReconnect({ ...gate, phase: "connected", linkDown: true }),
    ).toBe(true);
  });

  it("never retries a healthy session", () => {
    expect(
      shouldReconnect({ ...gate, phase: "connected", linkDown: false }),
    ).toBe(false);
  });

  it("stops after a manual close or during pairing", () => {
    expect(shouldReconnect({ ...gate, manualClose: true })).toBe(false);
    expect(shouldReconnect({ ...gate, phase: "pairing" })).toBe(false);
    expect(shouldReconnect({ ...gate, connecting: true })).toBe(false);
  });

  it("waits for visibility instead of retrying in the background", () => {
    expect(shouldReconnect({ ...gate, hidden: true })).toBe(false);
  });

  it("retries a pending first pairing even without saved PCs", () => {
    expect(
      shouldReconnect({ ...gate, pairedCount: 0, hasPendingPairing: true }),
    ).toBe(true);
    expect(
      shouldReconnect({ ...gate, pairedCount: 0, hasPendingPairing: false }),
    ).toBe(false);
  });
});

describe("shouldWakeOnDiscovery", () => {
  const wake = {
    manualClose: false,
    connecting: false,
    phase: "closed" as const,
    linkDown: false,
    pairedCount: 1,
    hasPendingPairing: false,
    lastAttemptAt: 1_000,
    now: 3_000,
  };

  it("wakes a sleeping retry after the guard", () => {
    expect(shouldWakeOnDiscovery(wake)).toBe(true);
  });

  it("does not wake during the 1.5s guard", () => {
    expect(shouldWakeOnDiscovery({ ...wake, now: 2_000 })).toBe(false);
  });

  it("never wakes a healthy or manually closed session", () => {
    expect(
      shouldWakeOnDiscovery({
        ...wake,
        phase: "connected",
        linkDown: false,
      }),
    ).toBe(false);
    expect(shouldWakeOnDiscovery({ ...wake, manualClose: true })).toBe(false);
  });
});

describe("offline gating", () => {
  it("does not retry or burn backoff while offline", () => {
    expect(shouldReconnect({ ...gate, offline: true })).toBe(false);
    expect(
      shouldWakeOnDiscovery({
        manualClose: false,
        connecting: false,
        phase: "closed",
        linkDown: false,
        pairedCount: 1,
        hasPendingPairing: false,
        lastAttemptAt: 1_000,
        now: 5_000,
        offline: true,
      }),
    ).toBe(false);
  });
});

describe("shouldForceFreshSession", () => {
  const fresh = {
    phase: "connected" as const,
    linkDown: false,
    offline: false,
    sawOffline: false,
    connectionChanged: false,
    mediaFallback: false,
  };

  it("stays put on a healthy session without a network event", () => {
    expect(shouldForceFreshSession(fresh)).toBe(false);
  });

  it("rebuilds after offline→online, connection change or media fallback", () => {
    expect(shouldForceFreshSession({ ...fresh, sawOffline: true })).toBe(true);
    expect(shouldForceFreshSession({ ...fresh, connectionChanged: true })).toBe(true);
    expect(shouldForceFreshSession({ ...fresh, mediaFallback: true })).toBe(true);
  });

  it("never rebuilds while offline, link-down or during pairing", () => {
    expect(shouldForceFreshSession({ ...fresh, offline: true, sawOffline: true })).toBe(false);
    expect(shouldForceFreshSession({ ...fresh, linkDown: true, mediaFallback: true })).toBe(false);
    expect(shouldForceFreshSession({ ...fresh, phase: "pairing", sawOffline: true })).toBe(false);
  });
});

describe("shouldAbortHungAttempt", () => {
  it("aborts a stalled connecting handshake after the budget", () => {
    expect(
      shouldAbortHungAttempt({ phase: "connecting", elapsedMs: ATTEMPT_STALL_MS - 1 }),
    ).toBe(false);
    expect(
      shouldAbortHungAttempt({ phase: "connecting", elapsedMs: ATTEMPT_STALL_MS }),
    ).toBe(true);
  });

  it("aborts a SAS wait only after the approval budget (no control-lane probe)", () => {
    expect(shouldAbortHungAttempt({ phase: "pairing", elapsedMs: 10_000 })).toBe(false);
    expect(
      shouldAbortHungAttempt({ phase: "pairing", elapsedMs: PAIRING_WAIT_ABORT_MS - 1 }),
    ).toBe(false);
    expect(
      shouldAbortHungAttempt({ phase: "pairing", elapsedMs: PAIRING_WAIT_ABORT_MS }),
    ).toBe(true);
  });

  it("does nothing while offline", () => {
    expect(
      shouldAbortHungAttempt({ phase: "connecting", elapsedMs: 60_000, offline: true }),
    ).toBe(false);
  });
});

describe("visibility resume policy", () => {
  const pairing = {
    visible: true,
    manualClose: false,
    offline: false,
    phase: "pairing" as const,
    elapsedMs: 10_000,
  };

  it("never aborts a healthy SAS wait when returning to foreground", () => {
    // The server is blocked in approval and sends no control frames until
    // auth_ok; a silent control lane must not look like a dead pairing.
    expect(visibilityResumeAction(pairing)).toBe("wait");
  });

  it("aborts a pairing wait only after the approval timeout", () => {
    expect(
      visibilityResumeAction({ ...pairing, elapsedMs: PAIRING_WAIT_ABORT_MS - 1 }),
    ).toBe("wait");
    expect(
      visibilityResumeAction({ ...pairing, elapsedMs: PAIRING_WAIT_ABORT_MS }),
    ).toBe("abort");
  });

  it("still aborts a stalled connecting handshake", () => {
    expect(
      visibilityResumeAction({ ...pairing, phase: "connecting", elapsedMs: ATTEMPT_STALL_MS }),
    ).toBe("abort");
  });

  it("reports offline without aborting and resumes connected/closed sessions", () => {
    expect(visibilityResumeAction({ ...pairing, offline: true })).toBe("offline");
    expect(visibilityResumeAction({ ...pairing, phase: "connected" })).toBe("resume");
    expect(visibilityResumeAction({ ...pairing, phase: "closed" })).toBe("resume");
  });

  it("coalesces duplicate pageshow/visibilitychange resumes", () => {
    expect(isDuplicateVisibilityResume({ now: 1_000, lastAt: 0 })).toBe(false);
    expect(isDuplicateVisibilityResume({ now: 1_100, lastAt: 1_000 })).toBe(true);
    expect(
      isDuplicateVisibilityResume({
        now: 1_000 + VISIBILITY_RESUME_DEDUPE_MS,
        lastAt: 1_000,
      }),
    ).toBe(false);
    expect(visibilityResumeAction({ ...pairing, duplicate: true })).toBe("none");
  });
});

describe("network interruption policy", () => {
  it("still aborts pairing/connecting attempts on offline or a transport switch", () => {
    expect(
      networkInterruptionAction({ kind: "offline", phase: "pairing", offline: true }),
    ).toBe("abort");
    expect(
      networkInterruptionAction({ kind: "offline", phase: "connecting", offline: true }),
    ).toBe("abort");
    expect(
      networkInterruptionAction({ kind: "connection-change", phase: "pairing", offline: false }),
    ).toBe("abort");
  });

  it("does not interrupt a connected session directly", () => {
    expect(
      networkInterruptionAction({ kind: "offline", phase: "connected", offline: true }),
    ).toBe("ignore");
    expect(
      networkInterruptionAction({ kind: "connection-change", phase: "pairing", offline: true }),
    ).toBe("ignore");
  });
});

describe("connectionChangeAction", () => {
  const wifi4g = { type: "wifi", effectiveType: "4g" };
  const wifi3g = { type: "wifi", effectiveType: "3g" };
  const cellular4g = { type: "cellular", effectiveType: "4g" };
  const base = {
    offline: false,
    phase: "connected" as const,
    linkDown: false,
    mediaFallback: false,
  };

  it("parses navigator.connection into a stable signature", () => {
    const parsed = parseConnectionSignature({ type: "wifi", effectiveType: "4g" });
    expect(parsed).toEqual(wifi4g);
    expect(connectionSignatureKey(parsed)).toBe("wifi|4g");
    expect(parseConnectionSignature(undefined)).toEqual({ type: "", effectiveType: "" });
  });

  it("ignores effectiveType jitter during a pending pairing/connecting attempt", () => {
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: wifi3g, phase: "pairing" }),
    ).toBe("ignore");
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: wifi3g, phase: "connecting" }),
    ).toBe("ignore");
  });

  it("aborts a pending attempt only on a real transport switch", () => {
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: cellular4g, phase: "pairing" }),
    ).toBe("abort-attempt");
  });

  it("probes a healthy live session instead of force-rebuilding on jitter", () => {
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: wifi3g }),
    ).toBe("probe");
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: cellular4g }),
    ).toBe("probe");
  });

  it("rebuilds immediately only when media is already on fallback/failed", () => {
    expect(
      connectionChangeAction({
        ...base,
        previous: wifi4g,
        next: wifi3g,
        mediaFallback: true,
      }),
    ).toBe("rebuild");
  });

  it("ignores unchanged signatures, offline events and jitter while link-down", () => {
    expect(connectionChangeAction({ ...base, previous: wifi4g, next: wifi4g })).toBe(
      "ignore",
    );
    expect(
      connectionChangeAction({ ...base, previous: wifi4g, next: cellular4g, offline: true }),
    ).toBe("ignore");
    expect(
      connectionChangeAction({
        ...base,
        previous: wifi4g,
        next: wifi3g,
        phase: "closed",
      }),
    ).toBe("ignore");
    expect(
      connectionChangeAction({
        ...base,
        previous: wifi4g,
        next: cellular4g,
        phase: "connected",
        linkDown: true,
      }),
    ).toBe("reconnect");
  });
});

describe("connect error classification", () => {
  it("treats pairing/token/protocol errors as fatal", () => {
    for (const code of [
      "unknown_device",
      "device_revoked",
      "device_mismatch",
      "pairing_rejected",
      "invalid_token",
      "unsupported",
      "identity_mismatch",
    ]) {
      expect(isFatalConnectError({ code, message: "x" })).toBe(true);
    }
    expect(isFatalConnectError(new Error("server protocol 5 is not supported"))).toBe(true);
    expect(isInvalidTokenError({ code: "invalid_token", message: "invalid token" })).toBe(true);
  });

  it("treats transport errors as retryable so pairing can resume", () => {
    for (const error of [
      new Error("WebSocket error"),
      new Error("connection closed"),
      new Error("client closed"),
      new Error("连接超时"),
      new Error("heartbeat timeout"),
      new Error("配对等待超时，请重试"),
      { code: "timeout", message: "ticket timed out" },
    ]) {
      expect(isFatalConnectError(error)).toBe(false);
      expect(isRetryableConnectError(error)).toBe(true);
      expect(isInvalidTokenError(error)).toBe(false);
    }
  });
});
