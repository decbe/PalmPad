import { describe, expect, it } from "vitest";

import {
  AUDIO_INTENT_KEY,
  MAX_AUDIO_SERVERS,
  forgetAudioIntent,
  loadAudioIntent,
  saveAudioIntent,
  type StorageLike,
} from "../src/lib/audioIntent";

class MemoryStorage implements StorageLike {
  readonly values = new Map<string, string>();

  getItem(key: string): string | null {
    return this.values.get(key) ?? null;
  }

  setItem(key: string, value: string): void {
    this.values.set(key, value);
  }

  removeItem(key: string): void {
    this.values.delete(key);
  }
}

describe("audio intent storage", () => {
  it("defaults to off and round-trips per computer", () => {
    const storage = new MemoryStorage();
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
    saveAudioIntent("pc-a", true, storage, 10);
    saveAudioIntent("pc-b", false, storage, 11);
    expect(loadAudioIntent("pc-a", storage)).toBe(true);
    expect(loadAudioIntent("pc-b", storage)).toBe(false);
    expect(loadAudioIntent("pc-c", storage)).toBe(false);
  });

  it("ignores corrupt or foreign-version payloads", () => {
    const storage = new MemoryStorage();
    storage.setItem(AUDIO_INTENT_KEY, "{not json");
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
    storage.setItem(AUDIO_INTENT_KEY, JSON.stringify({ v: 99, servers: { "pc-a": { on: true } } }));
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
    storage.setItem(
      AUDIO_INTENT_KEY,
      JSON.stringify({ v: 1, servers: { "pc-a": { on: "yes", updatedAt: 1 } } }),
    );
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
  });

  it("overwrites and forgets one computer without touching the others", () => {
    const storage = new MemoryStorage();
    saveAudioIntent("pc-a", true, storage, 1);
    saveAudioIntent("pc-b", true, storage, 2);
    saveAudioIntent("pc-a", false, storage, 3);
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
    forgetAudioIntent("pc-a", storage);
    expect(loadAudioIntent("pc-a", storage)).toBe(false);
    expect(loadAudioIntent("pc-b", storage)).toBe(true);
  });

  it("prunes to the most recently touched computers", () => {
    const storage = new MemoryStorage();
    for (let i = 0; i < MAX_AUDIO_SERVERS + 5; i += 1) {
      saveAudioIntent(`pc-${i}`, true, storage, i);
    }
    // The five oldest entries were pruned; the newest cap remains.
    for (let i = 0; i < 5; i += 1) {
      expect(loadAudioIntent(`pc-${i}`, storage)).toBe(false);
    }
    for (let i = 5; i < MAX_AUDIO_SERVERS + 5; i += 1) {
      expect(loadAudioIntent(`pc-${i}`, storage)).toBe(true);
    }
  });
});
