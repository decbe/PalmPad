import { describe, expect, it } from "vitest";
import { voiceKeyMode } from "../src/lib/voiceKey";

describe("voiceKeyMode", () => {
  it("morphs only through mic → busy → 完成", () => {
    expect(voiceKeyMode("idle")).toBe("mic");
    expect(voiceKeyMode("starting")).toBe("busy");
    expect(voiceKeyMode("recording")).toBe("done");
    expect(voiceKeyMode("transcribing")).toBe("busy");
  });
});
