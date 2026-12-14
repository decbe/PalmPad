import { describe, expect, it } from "vitest";

import {
  nextDelay,
  pairingDelay,
  pairingRetriesLeft,
  shouldReconnect,
  shouldWakeOnDiscovery,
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
