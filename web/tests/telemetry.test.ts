import { describe, expect, it } from "vitest";
import {
  DEFAULT_HUD,
  formatFields,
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
  pointerSpeed: 24,
  host: "192.168.1.20:12000",
  paired: true,
};

describe("hud config", () => {
  it("shows the corner panel by default", () => {
    expect(DEFAULT_HUD).toEqual({ mode: "watermark", opacity: 0.22 });
  });

  it("clamps opacity and only accepts known modes", () => {
    expect(sanitizeHud({ mode: "strip", opacity: 5 })).toEqual({
      mode: "strip",
      opacity: 0.6,
    });
    expect(sanitizeHud({ mode: "weird", opacity: 0.01 })).toEqual({
      mode: "watermark",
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

  it("folds the video stats into the HUD only while playing", () => {
    const withVideo: TelemetrySnapshot = {
      ...base,
      video: { width: 1280, height: 720, fps: 29.97, bitrateKbps: 1199.6 },
    };
    expect(formatMain(withVideo)).toContain("画面 1280×720 30fps 1200kbps");
    expect(formatVars(withVideo)).toContain(
      "PALMPAD_VIDEO=1280x720@30fps/1200kbps",
    );
    expect(formatFields(withVideo)).toContainEqual({
      label: "画面",
      value: "1280×720 · 30fps · 1200kbps",
    });
    expect(formatMain(base)).not.toContain("画面");
    expect(formatVars(base)).not.toContain("PALMPAD_VIDEO");
    expect(formatFields(base).some((field) => field.label === "画面")).toBe(false);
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

describe("hud field panel", () => {
  it("gives every fact its own row, right-aligned by the DOM", () => {
    const fields = formatFields(base);
    expect(fields[0]).toEqual({ label: "连接", value: "已连接" });
    expect(fields).toContainEqual({ label: "延迟", value: "18 ms" });
    expect(fields).toContainEqual({ label: "音频", value: "1200 帧 · 900 KB" });
    expect(fields).toContainEqual({ label: "覆盖", value: "99%" });
    expect(fields).toContainEqual({ label: "欠载", value: "2" });
    expect(fields).toContainEqual({ label: "发送", value: "自动" });
    expect(fields).toContainEqual({ label: "指针", value: "320" });
    expect(fields[fields.length - 1]).toEqual({
      label: "速度",
      value: "24 px/s",
    });
  });

  it("keeps the panel quiet instead of printing zeroes", () => {
    const idle = formatFields({
      ...base,
      audioFrames: 0,
      audioBytes: 0,
      audioCoverage: null,
      audioUnderruns: 0,
    });
    expect(idle.some((field) => field.label === "音频")).toBe(false);
    expect(idle.some((field) => field.label === "覆盖")).toBe(false);
    expect(idle.some((field) => field.label === "欠载")).toBe(false);
    expect(idle[idle.length - 1]?.label).toBe("速度");
  });

  it("stays visible but minimal while disconnected", () => {
    expect(formatFields({ ...base, connected: false })).toEqual([
      { label: "连接", value: "未连接" },
    ]);
  });
});
