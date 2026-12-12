import { describe, expect, it } from "vitest";

import { appendQuery } from "../src/lib/client";
import { loadServers, saveServers, upsertServer, type KnownServer } from "../src/lib/servers";
import { loadState } from "../src/lib/storage";
import type { StorageLike } from "../src/lib/storageLike";

function memoryStorage(): StorageLike & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => void map.set(key, value),
    removeItem: (key) => void map.delete(key),
  };
}

function server(index: number): KnownServer {
  return {
    pk: `pk-${index}`,
    fp: `FP${index.toString().padStart(14, "0")}`,
    name: `PC ${index}`,
    host: `192.168.1.${index + 10}`,
    port: 12000,
    deviceId: `device-${index}`,
    lastOk: index,
  };
}

describe("appendQuery", () => {
  it("adds the first parameter", () => {
    expect(appendQuery("ws://192.168.1.2:12000/ws/control", "token", "a-b_c")).toBe(
      "ws://192.168.1.2:12000/ws/control?token=a-b_c",
    );
  });

  it("appends to an existing query and keeps the fragment last", () => {
    expect(appendQuery("ws://host/ws/control?x=1#frag", "token", "abc")).toBe(
      "ws://host/ws/control?x=1&token=abc#frag",
    );
  });

  it("encodes reserved characters", () => {
    expect(appendQuery("ws://host/ws", "token", "a b&c")).toBe(
      `ws://host/ws?token=${encodeURIComponent("a b&c")}`,
    );
  });
});

describe("StorageLike injection", () => {
  it("round-trips saved servers through an injected storage", () => {
    const storage = memoryStorage();
    expect(loadServers(storage)).toEqual([]);
    saveServers([server(1)], storage);
    expect(loadServers(storage).map((item) => item.pk)).toEqual(["pk-1"]);
    expect(upsertServer(server(2), storage).map((item) => item.pk)).toEqual(["pk-2", "pk-1"]);
  });

  it("keeps the same identity across loads", () => {
    const storage = memoryStorage();
    const first = loadState(storage);
    const second = loadState(storage);
    expect(first.identity.publicKey).toEqual(second.identity.publicKey);
    expect(first.identity.secretKey).toHaveLength(32);
  });
});
