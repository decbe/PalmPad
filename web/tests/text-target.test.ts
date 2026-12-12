import { describe, expect, it } from "vitest";
import {
  canAdoptRemote,
  canOverwrite,
  parseTextFieldList,
  parseTextSync,
  parseTextTarget,
  parseTextTargetValue,
  seedChoice,
  targetLabel,
  targetPhase,
  targetStatus,
} from "../src/lib/textTarget";
import type { TextTargetInfo } from "../src/lib/client";

const target = (overrides: Partial<TextTargetInfo> = {}): TextTargetInfo => ({
  app: "Chrome",
  role: "entry",
  secure: false,
  live: true,
  readable: true,
  caretAtEnd: true,
  hasSelection: false,
  ...overrides,
});

describe("live target seeding", () => {
  it("seeds only an empty draft with a non-empty field value", () => {
    expect(seedChoice("", "")).toBe("none");
    expect(seedChoice("", null)).toBe("none");
    expect(seedChoice("", "电脑上已有")).toBe("seed");
    expect(seedChoice("   ", "电脑上已有")).toBe("seed");
  });

  it("asks before merging two different drafts", () => {
    expect(seedChoice("手机草稿", "电脑内容")).toBe("ask");
    expect(seedChoice("一样", "一样")).toBe("none");
    expect(seedChoice("手机草稿", "")).toBe("none");
  });
});

describe("remote values", () => {
  it("replaces the textarea only while the phone is idle", () => {
    const idle = { text: "abc", lastSent: "abc", composing: false, pending: false };
    expect(canAdoptRemote(idle)).toBe(true);
    expect(canAdoptRemote({ ...idle, text: "abcd" })).toBe(false);
    expect(canAdoptRemote({ ...idle, pending: true })).toBe(false);
    expect(canAdoptRemote({ ...idle, composing: true })).toBe(false);
  });
});

describe("target copy", () => {
  it("names the app and the field label", () => {
    expect(targetLabel(target())).toBe("Chrome · entry");
    expect(targetLabel(target({ label: "地址和搜索栏" }))).toBe("Chrome · 地址和搜索栏");
    expect(targetLabel(target({ app: "", role: "" }))).toBe("输入框");
  });

  it("reports the live state only when the host is syncing", () => {
    expect(targetStatus(target(), null, null)).toBe("实时同步中");
    expect(targetStatus(target(), "syncing", null)).toBe("实时同步中");
    expect(targetStatus(target(), "paused_focus", null)).toBe("电脑焦点已离开");
    expect(targetStatus(target(), "paused_caret", null)).toBe("光标已移动");
    expect(targetStatus(target(), "paused_conflict", null)).toBe("电脑端已修改");
    expect(targetStatus(target(), "target_lost", null)).toBe("输入框已失效");
    expect(targetStatus(target(), "ended", null)).toBe("同步已结束");
  });

  it("explains why a bound field is monitor-only", () => {
    expect(targetStatus(target({ live: false }), null, null)).toBe("仅发送时插入");
    expect(targetStatus(target({ live: false, readable: false }), null, null)).toBe(
      "仅发送时插入（值不可读）",
    );
    expect(targetStatus(target({ live: false, hasSelection: true }), null, null)).toBe(
      "仅发送时插入（有选区）",
    );
    expect(targetStatus(target({ live: false, caretAtEnd: false }), null, null)).toBe(
      "仅发送时插入（光标不在末尾）",
    );
  });

  it("classifies phases and the force-send affordance", () => {
    expect(targetPhase(target(), null)).toBe("live");
    expect(targetPhase(target({ live: false }), null)).toBe("monitor");
    expect(targetPhase(target(), "paused_caret")).toBe("paused");
    expect(targetPhase(target(), "target_lost")).toBe("lost");
    expect(targetPhase(target(), "ended")).toBe("ended");
    expect(canOverwrite("paused_conflict")).toBe(true);
    expect(canOverwrite("paused_focus")).toBe(false);
    expect(canOverwrite(null)).toBe(false);
  });
});

describe("wire parsing", () => {
  it("maps the bind result including the seed value", () => {
    const parsed = parseTextTarget({
      type: "text_target",
      request: "B1",
      draft: "hi",
      status: "bound",
      live_id: "L1",
      target: {
        app: "zenity",
        title: "Question",
        role: "entry",
        label: "Answer",
        value: "",
        secure: false,
        live: true,
        readable: true,
        caret_at_end: true,
        has_selection: false,
      },
      detail: null,
    });
    expect(parsed.status).toBe("bound");
    expect(parsed.liveId).toBe("L1");
    expect(parsed.target?.value).toBe("");
    expect(parsed.target?.caretAtEnd).toBe(true);
    expect(parsed.target?.hasSelection).toBe(false);
  });

  it("keeps password fields readable as secure but without a value", () => {
    const parsed = parseTextTarget({
      type: "text_target",
      request: "B2",
      draft: "",
      status: "unsupported",
      target: { app: "Chrome", secure: true, live: false, readable: false },
      detail: "password fields are not mirrored live",
    });
    expect(parsed.target?.secure).toBe(true);
    expect(parsed.target?.value).toBeUndefined();
    expect(parsed.detail).toContain("password");
  });

  it("parses a field list and hides missing values", () => {
    const list = parseTextFieldList({
      type: "text_field_list_result",
      request: "F1",
      app: "Chrome",
      title: "Inbox",
      fields: [
        { id: "f1", role: "entry", label: "Search", value: "hello", focused: true },
        { id: "f2", role: "password text", secure: true },
      ],
    });
    expect(list.app).toBe("Chrome");
    expect(list.fields).toHaveLength(2);
    expect(list.fields[0].focused).toBe(true);
    expect(list.fields[1].value).toBeUndefined();
    expect(list.fields[1].secure).toBe(true);
  });

  it("normalizes sync transitions and target values", () => {
    expect(parseTextSync({ type: "text_sync", live_id: "L1", state: "paused_conflict" }))
      .toEqual({ liveId: "L1", state: "paused_conflict", detail: null });
    expect(parseTextSync({ type: "text_sync", live_id: "L1", state: "bogus" }).state).toBe(
      "ended",
    );
    expect(
      parseTextTargetValue({ type: "text_target_value", live_id: "L1", text: "hi", at: 5 }),
    ).toEqual({ liveId: "L1", text: "hi", at: 5 });
  });
});
