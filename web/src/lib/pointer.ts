/**
 * Pointer feel for the phone touchpad: sensitivity, gentle speed-based
 * acceleration and sub-pixel carry. Pure arithmetic so it can be unit-tested
 * and so the PC only ever receives whole-pixel deltas.
 *
 * Pointer motion deliberately has no inertia: a physical trackpad's cursor
 * stops when the finger lifts. `decayVelocity` remains for kinetic scrolling,
 * which is a separate (currently unused) path.
 */

export interface PointerConfig {
  /** Base gain: PC pixels per CSS pixel of finger travel. */
  sensitivity: number;
  /** Extra gain proportional to speed. */
  acceleration: number;
  /** Reserved for kinetic scrolling; pointer motion does not coast. */
  inertia: number;
  /** Three/four-finger swipes map to Alt+Tab / Alt+arrows. */
  gestures: boolean;
}

export const DEFAULT_POINTER: PointerConfig = {
  sensitivity: 1.6,
  acceleration: 0.35,
  inertia: 0,
  gestures: true,
};

export function sanitizePointer(value: unknown): PointerConfig {
  const record =
    value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  const number = (key: keyof PointerConfig, fallback: number, min: number, max: number) => {
    const raw = Number(record[key]);
    return Number.isFinite(raw) ? Math.min(max, Math.max(min, raw)) : fallback;
  };
  return {
    sensitivity: number("sensitivity", DEFAULT_POINTER.sensitivity, 0.5, 3),
    acceleration: number("acceleration", DEFAULT_POINTER.acceleration, 0, 2),
    inertia: number("inertia", DEFAULT_POINTER.inertia, 0, 1.5),
    gestures: typeof record.gestures === "boolean" ? record.gestures : true,
  };
}

const MAX_DELTA = 32767;

/** Gain for one move: slow fingers stay precise, fast swipes accelerate. */
export function pointerGain(speedPxPerMs: number, config: PointerConfig): number {
  const speed = Number.isFinite(speedPxPerMs) ? Math.max(0, speedPxPerMs) : 0;
  return (
    config.sensitivity *
    (1 + config.acceleration * Math.min(speed / 1.5, 1.5))
  );
}

export class PointerMotion {
  private carryX = 0;
  private carryY = 0;
  private config: PointerConfig;

  constructor(config: PointerConfig = DEFAULT_POINTER) {
    this.config = config;
  }

  setConfig(config: PointerConfig): void {
    this.config = config;
  }

  reset(): void {
    this.carryX = 0;
    this.carryY = 0;
  }

  /** Convert one finger delta into integer pointer deltas, keeping the rest. */
  step(
    dx: number,
    dy: number,
    speedPxPerMs: number,
  ): { dx: number; dy: number } {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) {
      return { dx: 0, dy: 0 };
    }
    const gain = pointerGain(speedPxPerMs, this.config);
    const totalX = this.carryX + dx * gain;
    const totalY = this.carryY + dy * gain;
    const outX = clamp(Math.trunc(totalX));
    const outY = clamp(Math.trunc(totalY));
    // Keep the sub-pixel remainder for the next event: slow motions accumulate
    // instead of rounding to zero forever.
    this.carryX = totalX - outX;
    this.carryY = totalY - outY;
    return { dx: outX, dy: outY };
  }
}

/** Exponential velocity decay for the inertia tail. */
export function decayVelocity(
  vx: number,
  vy: number,
  dtMs: number,
  inertia: number,
): { vx: number; vy: number } {
  if (inertia <= 0 || dtMs <= 0) return { vx: 0, vy: 0 };
  const tau = 80 + inertia * 220;
  const factor = Math.exp(-dtMs / tau);
  return { vx: vx * factor, vy: vy * factor };
}

function clamp(value: number): number {
  return Math.max(-MAX_DELTA, Math.min(MAX_DELTA, value));
}