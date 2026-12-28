import { describe, expect, it } from "vitest";
import { DEFAULT_AUDIO_FX, sanitizeAudioFx } from "../src/lib/audioFx";

describe("sanitizeAudioFx", () => {
  it("parses a valid audio_fx config", () => {
    expect(sanitizeAudioFx({ enabled: true, denoise: true, latencyMs: 12.5 })).toEqual({
      enabled: true,
      denoise: true,
      latencyMs: 12.5,
    });
  });

  it("accepts snake_case latency_ms from the Rust wire payload", () => {
    expect(sanitizeAudioFx({ enabled: true, denoise: true, latency_ms: 10 })).toEqual({
      enabled: true,
      denoise: true,
      latencyMs: 10,
    });
  });

  it("falls back to defaults on missing fields or invalid types", () => {
    expect(sanitizeAudioFx(undefined)).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx(null)).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx("on")).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx([])).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx({})).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx({ enabled: "true", denoise: 1, latencyMs: "12" })).toEqual(
      DEFAULT_AUDIO_FX,
    );
  });

  it("rejects negative or non-finite latency and clears denoise when disabled", () => {
    expect(sanitizeAudioFx({ enabled: true, denoise: true, latencyMs: -5 })).toEqual({
      enabled: true,
      denoise: true,
      latencyMs: 0,
    });
    expect(sanitizeAudioFx({ enabled: true, denoise: true, latencyMs: Number.NaN })).toEqual({
      enabled: true,
      denoise: true,
      latencyMs: 0,
    });
    expect(sanitizeAudioFx({ enabled: true, denoise: true, latencyMs: Infinity })).toEqual({
      enabled: true,
      denoise: true,
      latencyMs: 0,
    });
    expect(sanitizeAudioFx({ enabled: false, denoise: true, latencyMs: 10 })).toEqual({
      enabled: false,
      denoise: false,
      latencyMs: 10,
    });
  });
});
