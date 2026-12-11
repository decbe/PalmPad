import { beforeEach, describe, expect, it } from "vitest";

import { sha256 } from "@noble/hashes/sha256";

import { hex, toBase64Url } from "../src/lib/bytes";
import {
  formatAddress,
  loadServers,
  migrateLegacy,
  removeServer,
  shortFingerprint,
  splitHostPort,
  upsertServer,
  type KnownServer,
} from "../src/lib/servers";

function installStorage(): Map<string, string> {
  const map = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => map.get(key) ?? null,
      setItem: (key: string, value: string) => void map.set(key, value),
      removeItem: (key: string) => void map.delete(key),
      clear: () => map.clear(),
    },
  });
  return map;
}

function saved(index: number): KnownServer {
  return {
    pk: `pk-${index}`,
    fp: `FP${index.toString().padStart(14, "0")}`,
    name: `PC ${index}`,
    host: `192.168.1.${index + 10}`,
    port: 12000,
    deviceId: `device-${index}`,
    lastOk: Date.now() + index,
  };
}

describe("host:port parsing", () => {
  it("keeps an explicit port and defaults a bare host", () => {
    expect(splitHostPort("192.168.1.20:12007")).toEqual({ host: "192.168.1.20", port: 12007 });
    expect(splitHostPort("192.168.1.20")).toEqual({ host: "192.168.1.20", port: 12000 });
    expect(splitHostPort("")).toEqual({ host: "", port: 12000 });
  });

  it("handles a QR URL, an IPv6 literal, and invalid ports", () => {
    expect(splitHostPort("http://192.168.1.20:12000/#token=x")).toEqual({
      host: "192.168.1.20",
      port: 12000,
    });
    expect(splitHostPort("[fe80::1]:12002")).toEqual({ host: "fe80::1", port: 12002 });
    expect(splitHostPort("host:notaport")).toEqual({ host: "host:notaport", port: 12000 });
  });

  it("brackets IPv6 when formatting an address", () => {
    expect(formatAddress("192.168.1.20", 12000)).toBe("192.168.1.20:12000");
    expect(formatAddress("fe80::1", 12000)).toBe("[fe80::1]:12000");
    expect(formatAddress("[fe80::1]", 12000)).toBe("[fe80::1]:12000");
  });
});

describe("saved servers", () => {
  let storage = new Map<string, string>();

  beforeEach(() => {
    storage = installStorage();
  });

  it("computes the same short fingerprint as the Rust side", () => {
    const key = new Uint8Array(32).fill(7);
    const expected = hex(sha256(key)).slice(0, 16).toUpperCase();
    expect(shortFingerprint(key)).toBe(expected);
    expect(shortFingerprint(key)).toHaveLength(16);
  });

  it("migrates the legacy single pairing once", () => {
    const key = new Uint8Array(32).fill(3);
    const migrated = migrateLegacy({
      host: "192.168.1.20:12000",
      deviceId: "0123456789abcdef",
      serverPublicKey: key,
    });
    expect(migrated).toHaveLength(1);
    expect(migrated[0].pk).toBe(toBase64Url(key));
    expect(migrated[0].fp).toBe(shortFingerprint(key));
    expect(loadServers()).toHaveLength(1);

    // A second call must not duplicate the entry.
    expect(migrateLegacy({ host: "192.168.1.20:12000", deviceId: "x", serverPublicKey: key }))
      .toHaveLength(1);
  });

  it("upserts by public key, removes, and caps the list", () => {
    for (let index = 0; index < 25; index += 1) upsertServer(saved(index));
    expect(loadServers()).toHaveLength(20);
    const latest = saved(3);
    upsertServer({ ...latest, name: "Renamed" });
    const found = loadServers().find((server) => server.pk === latest.pk);
    expect(found?.name).toBe("Renamed");
    expect(loadServers().filter((server) => server.pk === latest.pk)).toHaveLength(1);

    expect(removeServer(latest.pk).some((server) => server.pk === latest.pk)).toBe(false);
  });

  it("drops corrupt entries instead of throwing", () => {
    upsertServer(saved(1));
    const key = [...storage.keys()][0] ?? "";
    expect(key).not.toBe("");
    storage.set(
      key,
      JSON.stringify({ version: 1, servers: [{ pk: "", fp: 1 }, saved(2)] }),
    );
    expect(loadServers()).toHaveLength(1);
    storage.set(key, "not json");
    expect(loadServers()).toEqual([]);
  });
});