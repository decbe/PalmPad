import { describe, expect, it } from "vitest";
import { DEFAULT_AUDIO_FX, sanitizeAudioFx } from "../src/lib/audioFx";

describe("sanitizeAudioFx", () => {
  it("parses a valid audio_fx config", () => {
    expect(sanitizeAudioFx({ enabled: true, denoise: true })).toEqual({
      enabled: true,
      denoise: true,
    });
  });

  it("falls back to defaults on missing fields or invalid types", () => {
    expect(sanitizeAudioFx(undefined)).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx(null)).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx("on")).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx([])).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx({})).toEqual(DEFAULT_AUDIO_FX);
    expect(sanitizeAudioFx({ enabled: "true", denoise: 1 })).toEqual(
      DEFAULT_AUDIO_FX,
    );
  });

  it("clears denoise when disabled", () => {
    expect(sanitizeAudioFx({ enabled: false, denoise: true })).toEqual({
      enabled: false,
      denoise: false,
    });
  });
});
