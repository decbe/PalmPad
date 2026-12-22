import { afterEach, describe, expect, it, vi } from "vitest";

import {
  AttemptAbortedError,
  attemptAddresses,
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
interface FakeClient {
  id: number;
  closed: boolean;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("attemptAddresses", () => {
  const first = { host: "192.168.1.5", port: 12000 };
  const second = { host: "192.168.1.6", port: 12000 };

  it("stops walking after abort and leaves shared state untouched", async () => {
    let currentAttempt = 1;
    let shared: FakeClient | null = null;
    let nextId = 0;
    const started: string[] = [];
    const prepared: string[] = [];
    const created: FakeClient[] = [];
    const pending = deferred<string>();

    const running = attemptAddresses([first, second], {
      attempt: 1,
      currentAttempt: () => currentAttempt,
      createClient: () => {
        const client = { id: ++nextId, closed: false };
        created.push(client);
        return client;
      },
      prepare: (address) => {
        prepared.push(address.host);
      },
      installClient: (client) => {
        shared = client;
      },
      connect: (address) => {
        started.push(address.host);
        return pending.promise;
      },
      close: (client) => {
        client.closed = true;
      },
    });
    await Promise.resolve();
    expect(started).toEqual([first.host]);
    expect(shared).not.toBeNull();

    // Abort: bump token, clear the shared slot, forceDrop rejects the socket.
    currentAttempt = 2;
    shared = null;
    pending.reject(new Error("connection aborted"));

    await expect(running).rejects.toThrow("connection aborted");
    expect(started).toEqual([first.host]);
    expect(prepared).toEqual([first.host]);
    expect(created).toHaveLength(1);
    expect(created[0].closed).toBe(true);
    expect(shared).toBeNull();
  });

  it("does not overwrite or close the client of an immediately started new attempt", async () => {
    let currentAttempt = 1;
    let shared: FakeClient | null = null;
    let nextId = 0;
    const started: string[] = [];
    const oldPending = deferred<string>();
    const newPending = deferred<string>();
    const create = () => {
      const client = { id: ++nextId, closed: false };
      return client;
    };

    const oldAttempt = attemptAddresses([first, second], {
      attempt: 1,
      currentAttempt: () => currentAttempt,
      createClient: create,
      installClient: (client) => {
        shared = client;
      },
      connect: (address) => {
        started.push(`old:${address.host}`);
        return oldPending.promise;
      },
      close: (client) => {
        client.closed = true;
      },
    });
    await Promise.resolve();
    const oldClient = shared as FakeClient | null;
    expect(oldClient).not.toBeNull();

    // Abort attempt 1, then immediately start attempt 2 before attempt 1's
    // rejection callback has had a chance to run.
    currentAttempt = 2;
    shared = null;
    const newAttempt = attemptAddresses([second], {
      attempt: 2,
      currentAttempt: () => currentAttempt,
      createClient: create,
      installClient: (client) => {
        shared = client;
      },
      connect: (address) => {
        started.push(`new:${address.host}`);
        return newPending.promise;
      },
      close: (client) => {
        client.closed = true;
      },
    });
    await Promise.resolve();
    const newClient = shared as FakeClient | null;
    expect(newClient).not.toBeNull();
    expect(newClient).not.toBe(oldClient);

    oldPending.reject(new Error("connection aborted"));
    await expect(oldAttempt).rejects.toThrow("connection aborted");

    // The stale attempt must not try the second address, close the new
    // client, or overwrite the shared slot.
    expect(started).toEqual([`old:${first.host}`, `new:${second.host}`]);
    expect(shared).toBe(newClient);
    expect((newClient as FakeClient).closed).toBe(false);
    expect((oldClient as FakeClient).closed).toBe(true);

    newPending.resolve("connected");
    await expect(newAttempt).resolves.toBe("connected");
    expect(shared).toBe(newClient);
    expect((newClient as FakeClient).closed).toBe(false);
  });

  it("allows a new attempt to succeed after an abort", async () => {
    let currentAttempt = 1;
    let shared: FakeClient | null = null;
    let nextId = 0;
    const started: string[] = [];
    const aborted = deferred<string>();
    const create = () => ({ id: ++nextId, closed: false });

    const stale = attemptAddresses([first, second], {
      attempt: 1,
      currentAttempt: () => currentAttempt,
      createClient: create,
      installClient: (client) => {
        shared = client;
      },
      connect: (address) => {
        started.push(address.host);
        return aborted.promise;
      },
      close: (client) => {
        client.closed = true;
      },
    });
    await Promise.resolve();
    currentAttempt = 2;
    shared = null;
    aborted.reject(new Error("connection aborted"));
    await expect(stale).rejects.toThrow("connection aborted");

    const fresh = await attemptAddresses([second], {
      attempt: 2,
      currentAttempt: () => currentAttempt,
      createClient: create,
      installClient: (client) => {
        shared = client;
      },
      connect: async () => "connected",
      close: (client) => {
        client.closed = true;
      },
    });
    expect(fresh).toBe("connected");
    expect(started).toEqual([first.host]);
    expect(shared).not.toBeNull();
    expect((shared as FakeClient | null)?.closed).toBe(false);
  });

  it("refuses to touch shared state when already superseded", async () => {
    let created = 0;
    let prepared = 0;
    let installed = 0;
    await expect(
      attemptAddresses([first], {
        attempt: 1,
        currentAttempt: () => 2,
        createClient: () => {
          created += 1;
          return { id: 1, closed: false };
        },
        prepare: () => {
          prepared += 1;
        },
        installClient: () => {
          installed += 1;
        },
        connect: async () => "connected",
        close: () => {
          throw new Error("must not close");
        },
      }),
    ).rejects.toBeInstanceOf(AttemptAbortedError);
    expect({ created, prepared, installed }).toEqual({
      created: 0,
      prepared: 0,
      installed: 0,
    });
  });

  it("continues to the next address on a recoverable failure", async () => {
    const prepared: string[] = [];
    const closed: number[] = [];
    let nextId = 0;
    const result = await attemptAddresses([first, second], {
      attempt: 1,
      currentAttempt: () => 1,
      createClient: () => ({ id: ++nextId, closed: false }),
      prepare: (address) => {
        prepared.push(address.host);
      },
      installClient: () => {},
      connect: async (address) => {
        if (address.host === first.host) throw new Error("server identity mismatch");
        return "connected";
      },
      close: (client) => {
        closed.push(client.id);
      },
      stopOn: (error) => !/identity mismatch/.test(String(error)),
    });
    expect(result).toBe("connected");
    expect(prepared).toEqual([first.host, second.host]);
    expect(closed).toEqual([1]);
  });
});
