import { describe, expect, it } from "vitest";
import {
  displayApp,
  fullTime,
  historyLabel,
  mergeEntries,
  parseHistoryList,
  relativeTime,
  statusLabel,
  toHistoryItem,
  visibleRows,
  HISTORY_FONT_PX,
} from "../src/lib/history";

describe("history app names", () => {
  it("turns executable stems into readable names", () => {
    expect(displayApp("chrome.exe")).toBe("Chrome");
    expect(displayApp("firefox")).toBe("Firefox");
    expect(displayApp("gnome-terminal-server")).toBe("Gnome Terminal Server");
    expect(displayApp("Code")).toBe("Code");
    expect(displayApp("google_chrome")).toBe("Google Chrome");
  });

  it("keeps only the last segment of reverse-DNS ids", () => {
    expect(displayApp("org.gnome.Nautilus")).toBe("Nautilus");
    expect(displayApp("com.apple.Safari")).toBe("Safari");
  });

  it("leaves an unidentified app empty instead of inventing a label", () => {
    expect(displayApp("")).toBe("");
    expect(displayApp("   ")).toBe("");
    expect(
      historyLabel({
        id: 1,
        app: "",
        text: "hello",
        status: "inserted",
        at: 1,
      }),
    ).toBe("");
    expect(
      historyLabel({
        id: 2,
        app: "chrome.exe",
        text: "hello",
        status: "inserted",
        at: 1,
      }),
    ).toBe("Chrome");
  });
});

describe("history times", () => {
  const now = new Date(2026, 11, 12, 15, 30, 0).getTime();

  it("describes recent sends in words", () => {
    expect(relativeTime(now - 10_000, now)).toBe("刚刚");
    expect(relativeTime(now - 3 * 60_000, now)).toBe("3 分钟前");
    expect(relativeTime(now - 59 * 60_000, now)).toBe("59 分钟前");
  });

  it("uses a clock for today, a word for yesterday, a date for older", () => {
    expect(relativeTime(new Date(2026, 11, 12, 9, 5).getTime(), now)).toBe("09:05");
    expect(relativeTime(new Date(2026, 11, 11, 9, 5).getTime(), now)).toBe("昨天");
    expect(relativeTime(new Date(2026, 11, 1, 9, 5).getTime(), now)).toBe("12月1日");
    expect(relativeTime(new Date(2025, 0, 3, 9, 5).getTime(), now)).toBe("2025/1/3");
  });

  it("formats the detail timestamp and status labels", () => {
    expect(fullTime(new Date(2026, 11, 12, 9, 5).getTime())).toBe("2026/12/12 09:05");
    expect(statusLabel("inserted")).toBe("已上屏");
    expect(statusLabel("command")).toBe("已执行指令");
    expect(statusLabel("failed")).toBe("未送达");
  });
});

describe("history payloads", () => {
  it("drops rows without an id or body", () => {
    expect(toHistoryItem(null)).toBeNull();
    expect(toHistoryItem({ id: 1 })).toBeNull();
    expect(toHistoryItem({ text: "hi" })).toBeNull();
  });

  it("normalizes the wire shape", () => {
    const item = toHistoryItem({
      id: 7,
      app: "kitty",
      title: "",
      text: "你好",
      status: "command",
      at: 1_700_000_000_000,
      device: "Pixel",
    });
    expect(item).toEqual({
      id: 7,
      app: "kitty",
      title: undefined,
      text: "你好",
      status: "command",
      at: 1_700_000_000_000,
      device: "Pixel",
    });
  });

  it("parses lists and ignores malformed entries", () => {
    const list = parseHistoryList([
      { id: 2, app: "", text: "b", status: "inserted", at: 2 },
      "nope",
      { id: 1, app: "", text: "a", status: "inserted", at: 1 },
    ]);
    expect(list.map((entry) => entry.id)).toEqual([2, 1]);
  });

  it("merges newest first without duplicates and caps the list", () => {
    const current = [
      { id: 2, app: "", text: "two", status: "inserted" as const, at: 2 },
      { id: 1, app: "", text: "one", status: "inserted" as const, at: 1 },
    ];
    const incoming = [
      { id: 3, app: "", text: "three", status: "inserted" as const, at: 3 },
      { id: 2, app: "kitty", text: "two", status: "inserted" as const, at: 2 },
    ];
    const merged = mergeEntries(current, incoming, 10);
    expect(merged.map((entry) => entry.id)).toEqual([3, 2, 1]);
    // The incoming copy wins over the stale local one.
    expect(merged[1].app).toBe("kitty");
    expect(mergeEntries(current, incoming, 2).map((entry) => entry.id)).toEqual([3, 2]);
  });
});

describe("ambient row budget", () => {
  it("fits more rows at a smaller font", () => {
    expect(visibleRows(300, HISTORY_FONT_PX.s)).toBeGreaterThan(
      visibleRows(300, HISTORY_FONT_PX.l),
    );
    expect(visibleRows(300, HISTORY_FONT_PX.m)).toBeGreaterThanOrEqual(2);
    expect(visibleRows(2000, HISTORY_FONT_PX.s)).toBe(8);
  });
});
