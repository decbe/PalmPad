import { describe, expect, it } from "vitest";
import { TouchpadTracker, type TouchpadEvent } from "../src/lib/touchpad";
import {
  ACTION_KEYS,
  COMBOS,
  EDGE_KEYS,
  MOD_KEYS,
  PROTOCOL_KEYS,
  isModifier,
  keyLabel,
} from "../src/lib/keyboard";

describe("touchpad gestures", () => {
  it("turns a tap into a left click", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 10, 10, 0);
    expect(pad.up(1, 120)).toEqual([{ kind: "click", button: "left" }]);
  });

  it("moves the pointer while dragging and does not click", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 10, 10, 0);
    expect(pad.move(1, 30, 25)).toEqual([{ kind: "move", dx: 20, dy: 15 }]);
    expect(pad.up(1, 90)).toEqual([]);
  });

  it("right-clicks on a long press and not again on release", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 10, 10, 0);
    expect(pad.longPress(600)).toEqual([{ kind: "click", button: "right" }]);
    expect(pad.up(1, 700)).toEqual([]);
  });

  it("right-clicks when a long press is released before the timer fires", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 10, 10, 0);
    expect(pad.up(1, 700)).toEqual([{ kind: "click", button: "right" }]);
  });

  it("scrolls with two fingers and never clicks afterwards", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 120, 100, 20);
    const events: TouchpadEvent[] = [
      ...pad.move(1, 100, 80),
      ...pad.move(2, 120, 80),
    ];
    expect(events).toEqual([
      { kind: "scroll", dx: 0, dy: -5 },
      { kind: "scroll", dx: 0, dy: -5 },
    ]);
    expect(pad.up(1, 300)).toEqual([]);
    expect(pad.up(2, 320)).toEqual([]);
  });

  it("right-clicks on a two-finger tap", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 120, 100, 40);
    expect(pad.up(1, 150)).toEqual([]);
    expect(pad.up(2, 180)).toEqual([{ kind: "click", button: "right" }]);
  });

  it("middle-clicks on a three-finger tap", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 120, 100, 30);
    pad.down(3, 140, 100, 60);
    pad.up(1, 120);
    pad.up(2, 140);
    expect(pad.up(3, 160)).toEqual([{ kind: "click", button: "middle" }]);
  });

  it("drops all state on cancel", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 10, 10, 0);
    pad.move(1, 40, 40);
    expect(pad.cancel()).toEqual([]);
    expect(pad.up(1, 100)).toEqual([]);
  });

  it("scrolls horizontally with two fingers", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 100, 160, 10);
    // Move both fingers right together; the spread does not change.
    const first = pad.move(1, 120, 100);
    const second = pad.move(2, 120, 160);
    expect(first).toEqual([{ kind: "scroll", dx: 5, dy: 0 }]);
    expect(second).toEqual([{ kind: "scroll", dx: 5, dy: 0 }]);
  });

  it("holds the left button while dragging after a double tap", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    expect(pad.up(1, 50)).toEqual([{ kind: "click", button: "left" }]);
    pad.down(1, 104, 100, 150);
    expect(pad.move(1, 124, 100)).toEqual([
      { kind: "button", button: "left", down: true },
      { kind: "move", dx: 20, dy: 0 },
    ]);
    expect(pad.up(1, 400)).toEqual([
      { kind: "button", button: "left", down: false },
    ]);
  });

  it("releases a drag that is cancelled", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.up(1, 50);
    pad.down(1, 100, 100, 150);
    pad.move(1, 130, 100);
    expect(pad.cancel()).toEqual([
      { kind: "button", button: "left", down: false },
    ]);
  });

  it("zooms when two fingers spread apart", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 200, 100, 10);
    expect(pad.move(1, 50, 100)).toEqual([{ kind: "zoom", delta: 3 }]);
    expect(pad.move(2, 250, 100)).toEqual([{ kind: "zoom", delta: 3 }]);
    pad.up(1, 300);
    expect(pad.up(2, 320)).toEqual([]);
  });

  it("maps a three-finger swipe to a page gesture", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    pad.down(2, 150, 100, 10);
    pad.down(3, 200, 100, 20);
    pad.move(1, 40, 100);
    pad.move(2, 90, 100);
    pad.move(3, 140, 100);
    pad.up(1, 200);
    pad.up(2, 210);
    expect(pad.up(3, 220)).toEqual([
      { kind: "swipe", fingers: 3, direction: "left" },
    ]);
  });
});

describe("on-screen keyboard", () => {
  const allKeys = [
    ...MOD_KEYS.map((mod) => mod.key),
    ...EDGE_KEYS,
    ...ACTION_KEYS,
    ...COMBOS.map((combo) => combo.key),
  ];

  it("only uses protocol key names and never repeats a key", () => {
    expect(new Set(allKeys).size).toBe(allKeys.length);
    // Modifiers are latches carried in `mods`, not injectable key names.
    for (const key of [...EDGE_KEYS, ...ACTION_KEYS, ...COMBOS.map((combo) => combo.key)]) {
      expect(PROTOCOL_KEYS.has(key), `${key} is not a protocol key`).toBe(true);
    }
  });

  it("fits the whole keyboard in 17 keys", () => {
    expect(allKeys).toHaveLength(17);
    // Function keys and the navigation cluster are gone on purpose: the PC's
    // own keyboard still has them.
    expect(allKeys).not.toContain("f1");
    expect(allKeys).not.toContain("pagedown");
    expect(allKeys).toContain("escape");
  });

  it("uses the Rust Key serde names for protocol keys", () => {
    for (const key of [
      "escape",
      "digit0",
      "digit9",
      "page_up",
      "page_down",
      "volume_up",
      "volume_down",
      "volume_mute",
      "print_screen",
      "left_bracket",
      "right_bracket",
      "backslash",
      "minus",
      "equal",
      "backtick",
    ]) {
      expect(PROTOCOL_KEYS.has(key), `${key} is a serde Key name`).toBe(true);
    }
    for (const key of ["esc", "0", "9", "pageup", "pagedown"]) {
      expect(PROTOCOL_KEYS.has(key), `${key} is a wire name`).toBe(false);
    }
  });

  it("offers only the five shortcuts a phone IME cannot produce", () => {
    expect(COMBOS.map((combo) => combo.key)).toEqual(["c", "v", "x", "z", "a"]);
    expect(COMBOS.every((combo) => combo.ctrl === true)).toBe(true);
  });

  it("labels shifted digits and letters", () => {
    expect(keyLabel("a")).toBe("a");
    expect(keyLabel("a", true)).toBe("A");
    expect(keyLabel("1", true)).toBe("!");
    expect(keyLabel("0", true)).toBe(")");
    expect(keyLabel("space")).toBe("空格");
    expect(keyLabel("enter", true)).toBe("Enter");
    expect(keyLabel("escape")).toBe("Esc");
    expect(keyLabel("page_up")).toBe("PgUp");
    expect(keyLabel("page_down")).toBe("PgDn");
  });

  it("recognizes the three modifier latches", () => {
    expect(isModifier("ctrl")).toBe(true);
    expect(isModifier("alt")).toBe(true);
    expect(isModifier("shift")).toBe(true);
    expect(isModifier("a")).toBe(false);
  });
});
