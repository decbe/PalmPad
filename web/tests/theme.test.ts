import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  ACCENT_IDS,
  DEFAULT_PREFS,
  loadPrefs,
  persistPrefs,
  type LocalPrefs,
} from "../src/lib/storage";

class MemoryStorage {
  private data = new Map<string, string>();
  getItem(key: string): string | null {
    return this.data.has(key) ? (this.data.get(key) as string) : null;
  }
  setItem(key: string, value: string): void {
    this.data.set(key, String(value));
  }
  removeItem(key: string): void {
    this.data.delete(key);
  }
  clear(): void {
    this.data.clear();
  }
}

describe("appearance prefs", () => {
  beforeEach(() => {
    vi.stubGlobal("localStorage", new MemoryStorage());
  });

  it("defaults to the quiet Cupertino accent and follows the PC", () => {
    expect(DEFAULT_PREFS.accent).toBe("cupertino");
    expect(DEFAULT_PREFS.followPcAccent).toBe(true);
    expect(DEFAULT_PREFS.detailedTelemetry).toBe(false);
    expect(ACCENT_IDS).toEqual([
      "cupertino",
      "google",
      "graphite",
      "iris",
      "sage",
      "teal",
    ]);
    expect(loadPrefs().accent).toBe("cupertino");
  });

  it("round-trips accent and telemetry preferences", () => {
    const next: LocalPrefs = {
      ...DEFAULT_PREFS,
      theme: "dark",
      accent: "iris",
      followPcAccent: false,
      detailedTelemetry: true,
      historyFont: "l",
    };
    persistPrefs(next);
    expect(loadPrefs()).toEqual(next);
  });

  it("drops unknown accents and non-boolean switches", () => {
    localStorage.setItem(
      "palmpad.prefs",
      JSON.stringify({
        theme: "sepia",
        accent: "neon",
        followPcAccent: "yes",
        detailedTelemetry: 1,
      }),
    );
    const prefs = loadPrefs();
    expect(prefs.theme).toBe("auto");
    expect(prefs.accent).toBe("cupertino");
    expect(prefs.followPcAccent).toBe(true);
    expect(prefs.detailedTelemetry).toBe(false);
  });
});
