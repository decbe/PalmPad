import { afterEach, describe, expect, it, vi } from "vitest";

import {
  candidateFromKnown,
  pickAutoTarget,
  rankTargets,
  sameSubnet,
  tryAddresses,
  withTimeout,
} from "../src/lib/connection";
import type { FoundServer } from "../src/lib/discovery";
import type { KnownServer } from "../src/lib/servers";

const known: KnownServer = {
  pk: "PK-A",
  fp: "AAAAAAAAAAAAAAAA",
  name: "Desk",
  host: "192.168.1.5",
  port: 12000,
  deviceId: "0123456789abcdef",
  lastOk: 100,
};

function found(overrides: Partial<FoundServer> & { pk?: string } = {}): FoundServer {
  return {
    pk: "PK-A",
    fp: "AAAAAAAAAAAAAAAA",
    name: "Desk",
    address: { host: "192.168.1.5", port: 12000 },
    source: "mdns",
    ...overrides,
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("rankTargets", () => {
  it("puts a saved PC ahead of a closer stranger", () => {
    const ranked = rankTargets(
      [
        found({ pk: "PK-B", fp: "BBBBBBBBBBBBBBBB", name: "Stranger", source: "beacon", rttMs: 1 }),
        found(),
      ],
      [known],
      "192.168.1.5",
    );
    expect(ranked[0].name).toBe("Desk");
    expect(ranked[0].paired).toBe(true);
    expect(ranked[1].paired).toBe(false);
  });

  it("prefers a same-subnet PC over a routed one", () => {
    const ranked = rankTargets(
      [
        found({ pk: "PK-R", fp: "RRRRRRRRRRRRRRRR", name: "Routed", address: { host: "10.0.0.8", port: 12000 } }),
        found({ pk: "PK-L", fp: "LLLLLLLLLLLLLLLL", name: "Local", address: { host: "192.168.1.7", port: 12000 } }),
      ],
      [],
      "192.168.1.5",
    );
    expect(ranked[0].name).toBe("Local");
    expect(ranked[0].inSubnet).toBe(true);
  });

  it("merges repeated addresses and keeps the live source", () => {
    const ranked = rankTargets(
      [
        found({ source: "history" }),
        found({ source: "mdns", rttMs: 8 }),
        found({ source: "beacon", rttMs: 20 }),
      ],
      [known],
    );
    expect(ranked).toHaveLength(1);
    expect(ranked[0].addresses).toHaveLength(1);
    expect(ranked[0].reachable).toBe(true);
    expect(ranked[0].rttMs).toBe(8);
    expect(ranked[0].sources).toEqual(["beacon", "history", "mdns"]);
  });
});

describe("tls addresses", () => {
  it("keeps the tls flag on a saved server and discovered addresses", () => {
    const savedTls: KnownServer = { ...known, port: 12443, tls: true };
    expect(candidateFromKnown(savedTls).addresses).toEqual([
      { host: "192.168.1.5", port: 12443, tls: true },
    ]);
    expect(candidateFromKnown(known).addresses).toEqual([
      { host: "192.168.1.5", port: 12000 },
    ]);

    const ranked = rankTargets(
      [
        found({ source: "history", address: { host: "192.168.1.5", port: 12000 } }),
        found({
          source: "history",
          address: { host: "192.168.1.5", port: 12443, tls: true },
        }),
      ],
      [savedTls],
      "192.168.1.5",
      "http:",
    );
    expect(ranked[0].addresses).toHaveLength(2);
    expect(ranked[0].addresses.some((address) => address.tls === true)).toBe(true);
  });

  it("prefers TLS addresses when the page itself is HTTPS", () => {
    const savedTls: KnownServer = { ...known, port: 12443, tls: true };
    const ranked = rankTargets(
      [
        found({ source: "history", address: { host: "192.168.1.5", port: 12000 } }),
        found({
          source: "history",
          address: { host: "192.168.1.5", port: 12443, tls: true },
        }),
      ],
      [savedTls],
      "192.168.1.5",
      "https:",
    );
    expect(ranked[0].addresses[0]).toEqual({
      host: "192.168.1.5",
      port: 12443,
      tls: true,
    });
  });
});

describe("pickAutoTarget", () => {
  it("auto-connects when exactly one saved PC is present", () => {
    const ranked = rankTargets(
      [found(), found({ pk: "PK-B", fp: "BBBBBBBBBBBBBBBB", name: "Other" })],
      [known],
    );
    expect(pickAutoTarget(ranked)?.name).toBe("Desk");
  });

  it("asks the user when two saved PCs are present", () => {
    const second: KnownServer = {
      ...known,
      pk: "PK-B",
      fp: "BBBBBBBBBBBBBBBB",
      name: "Other",
      host: "192.168.1.6",
    };
    const ranked = rankTargets(
      [found(), found({ pk: "PK-B", fp: "BBBBBBBBBBBBBBBB", name: "Other", address: { host: "192.168.1.6", port: 12000 } })],
      [known, second],
    );
    expect(pickAutoTarget(ranked)).toBeNull();
  });

  it("retries one remembered PC even when it is not in the live set", () => {
    const ranked = rankTargets([found({ source: "history" })], [known]);
    expect(ranked[0].reachable).toBe(false);
    expect(pickAutoTarget(ranked)?.name).toBe("Desk");
  });

  it("never auto-connects to an unpaired PC", () => {
    const ranked = rankTargets(
      [found({ pk: "PK-B", fp: "BBBBBBBBBBBBBBBB", name: "Stranger" })],
      [known],
    );
    expect(pickAutoTarget(ranked)).toBeNull();
  });
});

describe("address helpers", () => {
  it("compares /24 subnets only for IPv4 literals", () => {
    expect(sameSubnet("192.168.1.7", "192.168.1.5")).toBe(true);
    expect(sameSubnet("192.168.2.7", "192.168.1.5")).toBe(false);
    expect(sameSubnet("palm.local", "192.168.1.5")).toBe(false);
  });

  it("tries addresses in order and reports the last error", async () => {
    const seen: string[] = [];
    const result = await tryAddresses(
      [
        { host: "192.168.1.5", port: 12000 },
        { host: "192.168.1.6", port: 12000 },
      ],
      async (address) => {
        seen.push(address.host);
        if (address.host === "192.168.1.5") throw new Error("refused");
        return "connected";
      },
    );
    expect(result).toBe("connected");
    expect(seen).toEqual(["192.168.1.5", "192.168.1.6"]);

    await expect(
      tryAddresses([{ host: "192.168.1.5", port: 12000 }], async () => {
        throw new Error("refused");
      }),
    ).rejects.toThrow("refused");
  });

  it("stopOn abandons the remaining addresses for a dead candidate", async () => {
    const seen: string[] = [];
    await expect(
      tryAddresses(
        [
          { host: "192.168.1.5", port: 12000 },
          { host: "192.168.1.6", port: 12000 },
        ],
        async (address) => {
          seen.push(address.host);
          throw new Error("server identity mismatch");
        },
        { stopOn: () => true },
      ),
    ).rejects.toThrow("server identity mismatch");
    expect(seen).toEqual(["192.168.1.5"]);
  });

  it("stopOn can continue past a stale address", async () => {
    const seen: string[] = [];
    const result = await tryAddresses(
      [
        { host: "192.168.1.5", port: 12000 },
        { host: "192.168.1.6", port: 12000 },
      ],
      async (address) => {
        seen.push(address.host);
        if (address.host === "192.168.1.5") throw new Error("server identity mismatch");
        return "connected";
      },
      { stopOn: (error) => !/identity mismatch/.test(String(error)) },
    );
    expect(result).toBe("connected");
    expect(seen).toEqual(["192.168.1.5", "192.168.1.6"]);
  });
});

describe("withTimeout", () => {
  it("rejects and calls the cancel hook", async () => {
    vi.useFakeTimers();
    const cancel = vi.fn();
    const pending = withTimeout(new Promise<string>(() => {}), 1000, cancel);
    const assertion = expect(pending).rejects.toThrow("连接超时");
    await vi.advanceTimersByTimeAsync(1000);
    await assertion;
    expect(cancel).toHaveBeenCalledOnce();
  });

  it("passes a fast result through and clears the timer", async () => {
    vi.useFakeTimers();
    const result = await withTimeout(Promise.resolve("ok"), 1000, () => {
      throw new Error("should not cancel");
    });
    expect(result).toBe("ok");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("treats a non-positive timeout as no limit", async () => {
    const result = await withTimeout(Promise.resolve("ok"), 0);
    expect(result).toBe("ok");
  });
});