import { describe, expect, it } from "vitest";
import {
  DEFAULT_POINTER,
  PointerMotion,
  decayVelocity,
  pointerGain,
  sanitizePointer,
} from "../src/lib/pointer";

describe("pointer acceleration", () => {
  it("keeps slow motion precise and accelerates fast swipes", () => {
    const slow = pointerGain(0.1, DEFAULT_POINTER);
    const fast = pointerGain(3, DEFAULT_POINTER);
    expect(slow).toBeCloseTo(1.6 * (1 + 0.35 * (0.1 / 1.5)), 5);
    expect(fast).toBeCloseTo(1.6 * (1 + 0.35 * 1.5), 5);
    expect(fast).toBeGreaterThan(slow * 1.4);
  });

  it("caps acceleration at 1.5x the base speed", () => {
    const maxed = pointerGain(1000, DEFAULT_POINTER);
    expect(maxed).toBeCloseTo(DEFAULT_POINTER.sensitivity * 1.525, 5);
  });

  it("sanitizes PC-provided values", () => {
    expect(sanitizePointer({ sensitivity: 99, acceleration: -4, inertia: 9 }).sensitivity).toBe(3);
    expect(sanitizePointer({ acceleration: -4 }).acceleration).toBe(0);
    expect(sanitizePointer({ inertia: 9 }).inertia).toBe(1.5);
    expect(sanitizePointer({ gestures: false }).gestures).toBe(false);
    expect(sanitizePointer(null)).toEqual(DEFAULT_POINTER);
  });
});

describe("sub-pixel carry", () => {
  it("does not lose slow movement to rounding", () => {
    const motion = new PointerMotion({ ...DEFAULT_POINTER, acceleration: 0 });
    let total = 0;
    for (let index = 0; index < 10; index += 1) total += motion.step(0.3, 0, 0).dx;
    // 3 CSS px at 1.6 gain is 4.8 PC px; the carry keeps the 0.8 for later.
    expect(total).toBe(4);
    expect(motion.step(0.2, 0, 0).dx).toBe(1);
  });

  it("keeps negative remainders and clamps huge deltas", () => {
    const motion = new PointerMotion(DEFAULT_POINTER);
    let total = 0;
    for (let index = 0; index < 10; index += 1) total += motion.step(-0.3, 0, 0).dx;
    expect(total).toBe(-4);
    expect(motion.step(100_000, 0, 0).dx).toBe(32767);
  });

  it("resets the remainder when the pad is left", () => {
    const motion = new PointerMotion(DEFAULT_POINTER);
    motion.step(0.2, 0.2, 0);
    motion.reset();
    expect(motion.step(0.1, 0, 0)).toEqual({ dx: 0, dy: 0 });
  });
});

describe("inertia", () => {
  it("decays velocity over time and can be disabled", () => {
    const next = decayVelocity(1, 0, 16, 0.8);
    expect(next.vx).toBeGreaterThan(0.8);
    expect(next.vx).toBeLessThan(1);
    expect(decayVelocity(1, 0, 16, 0)).toEqual({ vx: 0, vy: 0 });
  });

  it("coasts longer with a larger inertia value", () => {
    expect(decayVelocity(1, 0, 100, 1.2).vx).toBeGreaterThan(
      decayVelocity(1, 0, 100, 0.2).vx,
    );
  });
});
