import { describe, expect, it } from "vitest";
import { allowsWsVideo, allowsWsVideoRace, hasMseSupport, isIosWebKit, prefersWsMse } from "../src/lib/platform";

const IPHONE_UA =
  "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1";
const IPAD_LEGACY_UA =
  "Mozilla/5.0 (iPad; CPU OS 12_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/12.1.2 Mobile/15E148 Safari/604.1";
const IPAD_DESKTOP_UA =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";
const MAC_SAFARI_UA = IPAD_DESKTOP_UA;
const ANDROID_UA =
  "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Mobile Safari/537.36";

describe("isIosWebKit", () => {
  it("detects iPhone and legacy iPad user agents", () => {
    expect(isIosWebKit({ userAgent: IPHONE_UA })).toBe(true);
    expect(isIosWebKit({ userAgent: IPAD_LEGACY_UA })).toBe(true);
  });

  it("detects iPadOS desktop-mode Safari via touch points", () => {
    expect(isIosWebKit({ userAgent: IPAD_DESKTOP_UA, maxTouchPoints: 5 })).toBe(true);
    // A real Mac reports no (or one) touch point.
    expect(isIosWebKit({ userAgent: MAC_SAFARI_UA, maxTouchPoints: 0 })).toBe(false);
  });

  it("does not flag Android or a missing navigator", () => {
    expect(isIosWebKit({ userAgent: ANDROID_UA })).toBe(false);
    expect(isIosWebKit(null)).toBe(false);
    expect(isIosWebKit(undefined)).toBe(false);
  });
});

describe("allowsWsVideo", () => {
  it("allows the WS fallback on iOS as well as other platforms", () => {
    expect(allowsWsVideo(true)).toBe(true);
    expect(allowsWsVideo(false)).toBe(true);
  });

  it("keeps the speculative WS video race disabled on iOS", () => {
    expect(allowsWsVideoRace(true)).toBe(false);
    expect(allowsWsVideoRace(false)).toBe(true);
  });

  it("forces the MSE surface on iOS only when MSE is available", () => {
    expect(prefersWsMse(true, true)).toBe(true);
    expect(prefersWsMse(true, false)).toBe(false);
    expect(prefersWsMse(false, true)).toBe(false);
    expect(prefersWsMse(false, false)).toBe(false);
  });

  it("detects the accessible MSE constructors", () => {
    expect(hasMseSupport({ ManagedMediaSource: class {} })).toBe(true);
    expect(hasMseSupport({ MediaSource: class {} })).toBe(true);
    expect(hasMseSupport({ ManagedMediaSource: undefined, MediaSource: undefined })).toBe(false);
    expect(hasMseSupport(null)).toBe(false);
    expect(hasMseSupport(undefined)).toBe(false);
  });
});
