import { describe, expect, it } from "vitest";
import {
  DEFAULT_HUD,
  formatMain,
  formatVars,
  sanitizeHud,
  type TelemetrySnapshot,
} from "../src/lib/telemetry";

const base: TelemetrySnapshot = {
  connected: true,
  latencyMs: 18,
  audioFrames: 1200,
  audioBytes: 900 * 1024,
  audioUnderruns: 2,
  audioCoverage: 0.987,
  autoSend: true,
  inputBackend: "linux-uinput",
  inputDetail: null,
  audioBackend: "pipewire",
  pointerEvents: 320,
  keyEvents: 12,
  commits: 5,
  host: "192.168.1.20:12000",
  paired: true,
};

describe("hud config", () => {
  it("is off by default so the pad owns the screen", () => {
    expect(DEFAULT_HUD).toEqual({ mode: "off", opacity: 0.22 });
  });

  it("clamps opacity and only accepts known modes", () => {
    expect(sanitizeHud({ mode: "strip", opacity: 5 })).toEqual({
      mode: "strip",
      opacity: 0.6,
    });
    expect(sanitizeHud({ mode: "weird", opacity: 0.01 })).toEqual({
      mode: "off",
      opacity: 0.1,
    });
    expect(sanitizeHud(null)).toEqual(DEFAULT_HUD);
  });
});

describe("hud lines", () => {
  it("summarises the live session in one readable line", () => {
    const line = formatMain(base);
    expect(line).toContain("已连接");
    expect(line).toContain("18ms");
    expect(line).toContain("音频 1200帧/900 KB");
    expect(line).toContain("覆盖99%");
    expect(line).toContain("欠载2");
    expect(line).toContain("上屏 自动");
    expect(line).toContain("输入 linux-uinput");
    expect(line).toContain("指针 320");
    expect(line).toContain("上屏 5");
  });

  it("keeps the PALMPAD variable names on the second line", () => {
    const line = formatVars(base);
    expect(line).toContain("PALMPAD_TEXT_MODE=auto");
    expect(line).toContain("PALMPAD_AUDIO_FRAMES=1200");
    expect(line).toContain("PALMPAD_AUDIO_COVERAGE=0.987");
    expect(line).toContain("PALMPAD_INPUT=linux-uinput");
    expect(line).toContain("PALMPAD_LATENCY_MS=18");
  });

  it("shows how to reconnect while disconnected", () => {
    const line = formatVars({
      ...base,
      connected: false,
      paired: false,
      host: "192.168.1.20:12000",
    });
    expect(line).toContain("扫码");
    expect(line).toContain("令牌");
    expect(line).toContain("192.168.1.20:12000");
  });

  it("omits audio numbers before the stream starts", () => {
    const line = formatMain({
      ...base,
      audioFrames: 0,
      audioBytes: 0,
      audioCoverage: null,
    });
    expect(line).not.toContain("音频");
    expect(formatVars({ ...base, audioCoverage: null })).not.toContain(
      "COVERAGE",
    );
  });
});
