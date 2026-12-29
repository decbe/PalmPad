import { describe, expect, it } from "vitest";
import { voiceKeyMode } from "../src/lib/voiceKey";

describe("voiceKeyMode", () => {
  it("morphs one key through mic → busy → 完成 → 回车", () => {
    expect(voiceKeyMode("idle", false)).toBe("mic");
    expect(voiceKeyMode("starting", false)).toBe("busy");
    expect(voiceKeyMode("recording", false)).toBe("done");
    expect(voiceKeyMode("transcribing", false)).toBe("busy");
    expect(voiceKeyMode("idle", true)).toBe("enter");
  });

  it("keeps dictation states ahead of a stale enter flag", () => {
    expect(voiceKeyMode("recording", true)).toBe("done");
    expect(voiceKeyMode("starting", true)).toBe("busy");
    expect(voiceKeyMode("transcribing", true)).toBe("busy");
  });
});
