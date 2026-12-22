import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { PalmpadClient } from "../src/lib/client";
import { PROTOCOL_KEYS } from "../src/lib/keyboard";
import {
  MAX_SHORTCUTS,
  SHORTCUT_STORAGE_KEY,
  SHORTCUT_KEYS,
  formatShortcut,
  isShortcutKey,
  loadShortcuts,
  sanitizeShortcutConfig,
  sanitizeShortcutLabel,
  sanitizeShortcuts,
  saveShortcuts,
  sendShortcut,
  type ShortcutBinding,
} from "../src/lib/shortcuts";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

function installStorage(initial: Record<string, string> = {}): Map<string, string> {
  const map = new Map<string, string>(Object.entries(initial));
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

function binding(overrides: Partial<ShortcutBinding> = {}): ShortcutBinding {
  return {
    id: "s1",
    key: "e",
    mods: { ctrl: true, alt: false, shift: false, meta: false },
    ...overrides,
  };
}

function serdeSnake(name: string): string {
  return name.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase();
}

describe("shortcut keys", () => {
  it("uses every Rust Key serde name, not the platform wire names", () => {
    const cratesDir = join(REPO, "crates");
    const coreDir = readdirSync(cratesDir).find((name) => name.endsWith("core"));
    expect(coreDir).toBeTruthy();
    const source = readFileSync(
      join(cratesDir, coreDir!, "src", "protocol.rs"),
      "utf8",
    );
    const block = /pub enum Key \{([\s\S]*?)\n\}/.exec(source);
    expect(block, "Key enum in protocol.rs").toBeTruthy();
    const rustKeys = block![1]
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => /^\w+,$/.test(line))
      .map((line) => serdeSnake(line.replace(/,$/, "")))
      .sort();
    const webKeys = SHORTCUT_KEYS.map((option) => option.key).sort();
    expect(webKeys).toEqual(rustKeys);
    for (const option of SHORTCUT_KEYS) {
      expect(PROTOCOL_KEYS.has(option.key), option.key).toBe(true);
    }
  });

  it("accepts snake_case serde names and rejects wire-name aliases", () => {
    for (const key of [
      "a",
      "e",
      "digit0",
      "digit9",
      "f1",
      "f12",
      "escape",
      "page_up",
      "page_down",
      "volume_up",
      "volume_mute",
      "print_screen",
      "left_bracket",
      "backtick",
    ]) {
      expect(isShortcutKey(key), key).toBe(true);
    }
    for (const key of ["esc", "0", "9", "pageup", "pagedown", "Escape", "", 1]) {
      expect(isShortcutKey(key), String(key)).toBe(false);
    }
  });
});

describe("sanitizeShortcuts", () => {
  it("returns an empty list for non-array values", () => {
    expect(sanitizeShortcuts(null)).toEqual([]);
    expect(sanitizeShortcuts(undefined)).toEqual([]);
    expect(sanitizeShortcuts("nope")).toEqual([]);
    expect(sanitizeShortcuts({ shortcuts: [] })).toEqual([]);
  });

  it("drops entries with invalid keys or malformed shapes", () => {
    const result = sanitizeShortcuts([
      null,
      "a",
      [],
      { key: "esc" },
      { key: "0" },
      { key: "pageup", mods: { ctrl: true } },
      { id: "ok", key: "e", mods: { ctrl: true } },
      { id: 42, key: "f5", mods: null },
    ]);
    expect(result).toEqual([
      {
        id: "ok",
        key: "e",
        mods: { ctrl: true, alt: false, shift: false, meta: false },
      },
      {
        id: "shortcut-1",
        key: "f5",
        mods: { ctrl: false, alt: false, shift: false, meta: false },
      },
    ]);
  });

  it("regenerates missing and duplicate ids without collisions", () => {
    const result = sanitizeShortcuts([
      { id: "dup", key: "e", mods: { ctrl: true } },
      { id: "dup", key: "e", mods: { alt: true } },
      { key: "r", mods: { meta: true } },
      { id: "  ", key: "t", mods: { shift: true } },
    ]);
    const ids = result.map((item) => item.id);
    expect(new Set(ids).size).toBe(result.length);
    expect(ids[0]).toBe("dup");
    for (const id of ids) expect(id.length).toBeGreaterThan(0);

    // Generated ids do not steal an explicit id that appears later.
    const reserved = sanitizeShortcuts([
      { key: "e", mods: {} },
      { id: "shortcut-1", key: "r", mods: {} },
    ]);
    expect(reserved.map((item) => item.id)).toEqual(["shortcut-2", "shortcut-1"]);
  });

  it("normalises modifier booleans and labels", () => {
    const result = sanitizeShortcuts([
      {
        id: " s1 ",
        label: "  Orca 语音  ",
        key: "e",
        mods: { ctrl: 1, alt: "yes", shift: null, meta: true },
      },
      { id: "s2", label: "   ", key: "a", mods: {} },
      { id: "s3", label: "12345678901234567890", key: "b", mods: {} },
      { id: "s4", label: 7, key: "c", mods: {} },
      { id: "s5", label: "a\u0000b", key: "d", mods: {} },
    ]);
    expect(result[0]).toEqual({
      id: "s1",
      label: "Orca 语音",
      key: "e",
      mods: { ctrl: false, alt: false, shift: false, meta: true },
    });
    expect(result[1].label).toBeUndefined();
    expect(result[2].label).toBe("123456789012");
    expect(result[3].label).toBeUndefined();
    expect(result[4].label).toBe("ab");
    expect(sanitizeShortcutLabel("   ")).toBeUndefined();
  });

  it("caps the list at 12 valid shortcuts", () => {
    const raw = Array.from({ length: 20 }, (_, index) => ({
      id: `id-${index}`,
      key: "e",
      mods: { ctrl: true },
    }));
    const result = sanitizeShortcuts(raw);
    expect(result).toHaveLength(MAX_SHORTCUTS);
    expect(result.map((item) => item.id)).toEqual(
      Array.from({ length: 12 }, (_, index) => `id-${index}`),
    );
  });
});

describe("sanitizeShortcutConfig", () => {
  it("parses the PC config payload and clears on bad payloads", () => {
    expect(
      sanitizeShortcutConfig({
        shortcuts: [
          { id: "orca", label: "Orca 语音", key: "e", mods: { ctrl: true } },
          { id: "bad", key: "esc", mods: {} },
        ],
      }),
    ).toEqual([
      {
        id: "orca",
        label: "Orca 语音",
        key: "e",
        mods: { ctrl: true, alt: false, shift: false, meta: false },
      },
    ]);
    expect(sanitizeShortcutConfig({ shortcuts: [] })).toEqual([]);
    expect(sanitizeShortcutConfig(null)).toEqual([]);
    expect(sanitizeShortcutConfig("on")).toEqual([]);
    expect(sanitizeShortcutConfig({})).toEqual([]);
    expect(sanitizeShortcutConfig({ shortcuts: "nope" })).toEqual([]);
    expect(
      sanitizeShortcutConfig([{ id: "direct", key: "f11", mods: {} }]),
    ).toEqual([
      {
        id: "direct",
        key: "f11",
        mods: { ctrl: false, alt: false, shift: false, meta: false },
      },
    ]);
  });
});

describe("formatShortcut", () => {
  it("prints modifiers in Ctrl/Alt/Shift/Meta order followed by the key", () => {
    expect(formatShortcut(binding())).toBe("Ctrl + E");
    expect(
      formatShortcut({
        key: "n",
        mods: { ctrl: true, alt: true, shift: true, meta: true },
      }),
    ).toBe("Ctrl + Alt + Shift + Meta + N");
    expect(
      formatShortcut({
        key: "f4",
        mods: { ctrl: false, alt: true, shift: false, meta: false },
      }),
    ).toBe("Alt + F4");
    expect(formatShortcut({ key: "page_up", mods: binding().mods })).toBe(
      "Ctrl + PgUp",
    );
    expect(
      formatShortcut({
        key: "comma",
        mods: { ctrl: true, alt: false, shift: false, meta: false },
      }),
    ).toBe("Ctrl + ,");
    expect(
      formatShortcut({
        key: "space",
        mods: { ctrl: true, alt: false, shift: false, meta: false },
      }),
    ).toBe("Ctrl + 空格");
    expect(
      formatShortcut({
        key: "digit1",
        mods: { ctrl: false, alt: false, shift: false, meta: false },
      }),
    ).toBe("1");
  });
});

describe("shortcut storage", () => {
  beforeEach(() => {
    installStorage();
  });

  afterEach(() => {
    delete (globalThis as { localStorage?: unknown }).localStorage;
  });

  it("uses the palmpad.shortcuts storage key", () => {
    expect(SHORTCUT_STORAGE_KEY).toBe("palmpad.shortcuts");
  });

  it("round-trips sanitized shortcuts through palmpad.shortcuts", () => {
    const map = installStorage();
    saveShortcuts([
      binding({ id: "orca", label: "Orca 语音" }),
      { id: "bad", key: "esc", mods: { ctrl: true, alt: false, shift: false, meta: false } },
    ]);
    const stored = JSON.parse(map.get(SHORTCUT_STORAGE_KEY)!);
    expect(stored).toHaveLength(1);
    expect(stored[0].key).toBe("e");
    expect(loadShortcuts()).toEqual([binding({ id: "orca", label: "Orca 语音" })]);
  });

  it("returns an empty list for missing or corrupt storage", () => {
    installStorage();
    expect(loadShortcuts()).toEqual([]);

    installStorage({ [SHORTCUT_STORAGE_KEY]: "{not json" });
    expect(loadShortcuts()).toEqual([]);

    installStorage({ [SHORTCUT_STORAGE_KEY]: JSON.stringify({ key: "e" }) });
    expect(loadShortcuts()).toEqual([]);
  });

  it("does not throw when storage is unavailable", () => {
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: {
        getItem: () => {
          throw new Error("denied");
        },
        setItem: () => {
          throw new Error("denied");
        },
      },
    });
    expect(loadShortcuts()).toEqual([]);
    expect(() => saveShortcuts([binding()])).not.toThrow();
  });
});

describe("sending shortcuts", () => {
  it("sends Ctrl+E as a plain key press with all four modifier booleans", () => {
    const sent: unknown[] = [];
    const client = new PalmpadClient();
    const internal = client as unknown as {
      tx: unknown;
      sendLane: (message: unknown) => void;
    };
    internal.tx = {};
    internal.sendLane = (message) => sent.push(message);

    const shortcut = sanitizeShortcuts([
      { id: "orca", label: "Orca 语音", key: "e", mods: { ctrl: true } },
    ])[0];
    sendShortcut(client, shortcut);

    expect(sent).toEqual([
      {
        type: "key",
        key: "e",
        mods: { ctrl: true, alt: false, shift: false, meta: false },
        action: "press",
      },
    ]);
  });

  it("sends no modifiers for a bare key without reading any latch", () => {
    const calls: unknown[][] = [];
    const sender = {
      key: (key: string, mods: unknown, action?: string) => {
        calls.push([key, mods, action]);
      },
    };
    sendShortcut(sender, {
      id: "bare",
      key: "f11",
      mods: {},
    } as unknown as ShortcutBinding);
    expect(calls).toEqual([
      ["f11", { ctrl: false, alt: false, shift: false, meta: false }, "press"],
    ]);
  });

  it("keeps Meta and does not invent modifiers the binding lacks", () => {
    const calls: unknown[][] = [];
    const sender = {
      key: (key: string, mods: unknown, action?: string) => {
        calls.push([key, mods, action]);
      },
    };
    sendShortcut(sender, {
      id: "m",
      key: "digit1",
      mods: { ctrl: false, alt: false, shift: true, meta: true },
    });
    expect(calls).toEqual([
      ["digit1", { ctrl: false, alt: false, shift: true, meta: true }, "press"],
    ]);
  });

  it("refuses to send an unknown key name", () => {
    const calls: unknown[][] = [];
    const sender = {
      key: (...args: unknown[]) => {
        calls.push(args);
      },
    };
    sendShortcut(sender, binding({ key: "esc" }));
    expect(calls).toEqual([]);
  });
});
