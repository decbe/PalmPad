import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { mergeFound, probeKnown, type FoundServer } from "../src/lib/discovery";
import type { KnownServer } from "../src/lib/servers";

function saved(overrides: Partial<KnownServer> = {}): KnownServer {
  return {
    pk: "SAVED",
    fp: "0123456789ABCDEF",
    name: "Saved PC",
    host: "192.168.1.5",
    port: 12000,
    deviceId: "0123456789abcdef",
    lastOk: 1,
    ...overrides,
  };
}

describe("probeKnown", () => {
  beforeEach(() => {
    Object.defineProperty(globalThis, "location", {
      configurable: true,
      value: { host: "192.168.1.5:12000", hostname: "192.168.1.5" },
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("reads /health from the page origin and keeps the saved key for other PCs", async () => {
    const calls: Array<{ url: string; init?: RequestInit }> = [];
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      calls.push({ url: String(url), init });
      if (String(url) === "/health") {
        return {
          ok: true,
          json: async () => ({
            service: "palmpad",
            fp: "aabbccddeeff0011",
            pk: "REAL_PK",
            name: "Desk",
          }),
        };
      }
      return { ok: true };
    });

    const found = await probeKnown([
      saved(),
      saved({
        pk: "OTHER",
        fp: "FEDCBA9876543210",
        name: "Other PC",
        host: "192.168.1.6",
        port: 12007,
      }),
    ]);

    expect(found).toHaveLength(2);
    const sameOrigin = found.find((item) => item.address.host === "192.168.1.5");
    expect(sameOrigin?.pk).toBe("REAL_PK");
    expect(sameOrigin?.fp).toBe("AABBCCDDEEFF0011");
    expect(sameOrigin?.name).toBe("Desk");

    const crossOrigin = found.find((item) => item.address.host === "192.168.1.6");
    expect(crossOrigin?.pk).toBe("OTHER");
    expect(crossOrigin?.source).toBe("probe");

    expect(calls.some((call) => call.url === "/health")).toBe(true);
    expect(calls.find((call) => call.url.startsWith("http://"))?.init?.mode).toBe("no-cors");
  });

  it("uses https for a TLS server and avoids mixed content on an HTTPS page", async () => {
    Object.defineProperty(globalThis, "location", {
      configurable: true,
      value: { host: "192.168.1.5:12443", hostname: "192.168.1.5", protocol: "https:" },
    });
    const calls: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      calls.push(String(url));
      if (String(url) === "/health") {
        return {
          ok: true,
          json: async () => ({
            service: "palmpad",
            fp: "aabbccddeeff0011",
            pk: "REAL_PK",
            name: "Desk",
          }),
        };
      }
      return { ok: true };
    });
    const found = await probeKnown([
      saved({ port: 12443, tls: true }),
      saved({ pk: "PLAIN", fp: "FEDCBA9876543210", port: 12000 }),
      saved({
        pk: "OTHER_TLS",
        fp: "0011223344556677",
        host: "192.168.1.6",
        port: 12443,
        tls: true,
      }),
    ]);
    // TLS same-origin uses /health; TLS cross-origin probes https; the plain
    // HTTP entry is skipped because an HTTPS page cannot fetch it.
    expect(found.find((item) => item.address.host === "192.168.1.5")?.pk).toBe("REAL_PK");
    expect(found.find((item) => item.address.host === "192.168.1.6")?.address.tls).toBe(true);
    expect(found.some((item) => item.address.port === 12000)).toBe(false);
    expect(calls.every((url) => !url.startsWith("http://"))).toBe(true);
    expect(calls).toContain("https://192.168.1.6:12443/health");
  });

  it("skips a saved PC that is not reachable", async () => {
    vi.stubGlobal("fetch", async () => {
      throw new TypeError("connection refused");
    });
    const found = await probeKnown([
      saved({ host: "192.168.1.6", port: 12007 }),
    ]);
    expect(found).toEqual([]);
  });
});

describe("mergeFound", () => {
  it("dedupes an address and keeps the best observation", () => {
    const base: FoundServer = {
      pk: "PK",
      fp: "FP",
      name: "Desk",
      address: { host: "192.168.1.5", port: 12000 },
      source: "mdns",
    };
    const merged = mergeFound(
      [base],
      [
        { ...base, source: "beacon", rttMs: 12 },
        { ...base, source: "beacon", rttMs: 40 },
      ],
    );
    expect(merged).toHaveLength(1);
    expect(merged[0].rttMs).toBe(12);
  });

  it("keeps different addresses of the same PC", () => {
    const base: FoundServer = {
      pk: "PK",
      fp: "FP",
      name: "Desk",
      address: { host: "192.168.1.5", port: 12000 },
      source: "mdns",
    };
    const merged = mergeFound([
      base,
      { ...base, address: { host: "192.168.122.1", port: 12000 } },
    ]);
    expect(merged).toHaveLength(2);
  });
});