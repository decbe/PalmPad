/**
 * Pure gesture recognizer for the PWA touchpad.
 *
 * `App.svelte` feeds pointer events in; this class decides whether they become
 * relative moves, wheel steps, a held drag, a pinch zoom, or a page/back
 * gesture. Keeping it DOM-free makes the rules unit-testable.
 */

export type TouchpadEvent =
  | { kind: "move"; dx: number; dy: number }
  | { kind: "scroll"; dx: number; dy: number }
  | { kind: "zoom"; delta: number }
  | { kind: "click"; button: "left" | "right" | "middle" }
  | { kind: "button"; button: "left"; down: boolean }
  | { kind: "swipe"; fingers: 3 | 4; direction: "left" | "right" | "up" | "down" };

const TAP_SLOP = 8;
const LONG_PRESS_MS = 550;
const MULTI_TAP_SLOP = 12;
const MULTI_TAP_MS = 300;
/** Second tap this soon after the first arms tap-drag. */
const DOUBLE_TAP_MS = 280;
const DOUBLE_TAP_SLOP = 24;
/** One pixel of two-finger travel becomes half a wheel step. */
const SCROLL_GAIN = 0.5;
/** Pinch travel per zoom step. */
const ZOOM_GAIN = 0.06;
/** Minimum travel for a three/four-finger swipe. */
const SWIPE_MIN = 40;

interface PointerState {
  x: number;
  y: number;
}

type GestureMode = "none" | "scroll" | "zoom";

export class TouchpadTracker {
  private pointers = new Map<number, PointerState>();
  private singleStarted = 0;
  private multiStarted = 0;
  private moved = 0;
  private multiMoved = 0;
  private maxPointers = 0;
  private multiUsed = false;
  private scrolled = false;
  private longPressSent = false;
  private scrollCarryX = 0;
  private scrollCarryY = 0;
  private zoomCarry = 0;
  private lastAverageX = 0;
  private lastAverageY = 0;
  private pinchDistance = 0;
  private gestureMode: GestureMode = "none";
  private dragArmed = false;
  private dragging = false;
  private lastTapAt = 0;
  private lastTapX = 0;
  private lastTapY = 0;
  private tapX = 0;
  private tapY = 0;
  private swipeX = 0;
  private swipeY = 0;
  private suspended = false;

  get pointerCount(): number {
    return this.pointers.size;
  }

  get isDragging(): boolean {
    return this.dragging;
  }

  /** True when the gesture that just ended involved exactly one finger. */
  get wasSingle(): boolean {
    return this.maxPointers === 1;
  }

  /** True while the loupe grip drag has suspended touchpad input. */
  get isSuspended(): boolean {
    return this.suspended;
  }

  /**
   * Suspend input for the duration of a loupe resize drag. Any in-progress
   * gesture is dropped; a held tap-drag button still gets its release event so
   * the desktop does not stay stuck. Returns events the caller must flush.
   */
  suspend(): TouchpadEvent[] {
    if (this.suspended) return [];
    this.suspended = true;
    const release = this.dragging
      ? [{ kind: "button", button: "left", down: false } as TouchpadEvent]
      : [];
    this.resetGesture();
    return release;
  }

  /** Re-enable input after a loupe resize; state was already cleared. */
  resume(): void {
    this.suspended = false;
  }

  down(id: number, x: number, y: number, now: number): void {
    if (this.suspended) return;
    this.pointers.set(id, { x, y });
    if (this.pointers.size === 1) {
      this.singleStarted = now;
      this.moved = 0;
      this.longPressSent = false;
      this.multiUsed = false;
      this.scrolled = false;
      this.maxPointers = 1;
      this.multiMoved = 0;
      this.scrollCarryX = 0;
      this.scrollCarryY = 0;
      this.zoomCarry = 0;
      this.gestureMode = "none";
      this.swipeX = 0;
      this.swipeY = 0;
      this.tapX = x;
      this.tapY = y;
      // A quick second touch after a tap turns the gesture into tap-drag.
      this.dragArmed =
        !this.dragging &&
        this.lastTapAt > 0 &&
        now - this.lastTapAt <= DOUBLE_TAP_MS &&
        Math.hypot(x - this.lastTapX, y - this.lastTapY) <= DOUBLE_TAP_SLOP;
      return;
    }
    if (!this.multiUsed) {
      this.multiUsed = true;
      this.multiStarted = now;
      this.multiMoved = 0;
    }
    this.maxPointers = Math.max(this.maxPointers, this.pointers.size);
    this.lastAverageX = this.averageX();
    this.lastAverageY = this.averageY();
    this.pinchDistance = this.spread();
    // A second finger means the single-finger long press is no longer possible.
    this.longPressSent = false;
  }

  move(id: number, x: number, y: number): TouchpadEvent[] {
    if (this.suspended) return [];
    const pointer = this.pointers.get(id);
    if (!pointer) return [];
    const dx = x - pointer.x;
    const dy = y - pointer.y;
    pointer.x = x;
    pointer.y = y;

    if (this.pointers.size === 1) {
      this.moved += Math.abs(dx) + Math.abs(dy);
      const events: TouchpadEvent[] = [];
      if (this.dragArmed && !this.dragging && this.moved > TAP_SLOP) {
        this.dragging = true;
        events.push({ kind: "button", button: "left", down: true });
      }
      if (this.dragging || !this.dragArmed) events.push({ kind: "move", dx, dy });
      return events;
    }
    if (this.pointers.size < 2) return [];

    const averageX = this.averageX();
    const averageY = this.averageY();
    const deltaX = averageX - this.lastAverageX;
    const deltaY = averageY - this.lastAverageY;
    this.lastAverageX = averageX;
    this.lastAverageY = averageY;
    const fingerTravel = Math.abs(deltaX) + Math.abs(deltaY);
    this.multiMoved += fingerTravel;

    const spread = this.spread();
    const spreadDelta = spread - this.pinchDistance;
    this.pinchDistance = spread;

    if (this.pointers.size >= 3) {
      // Three/four fingers are reserved for swipes; scrolling here would make
      // both gestures fire on every flick.
      this.swipeX += deltaX;
      this.swipeY += deltaY;
      return [];
    }

    if (this.gestureMode === "none") {
      // A clear pinch changes the distance much more than the fingers' centre
      // moves; anything else is scrolling. Deciding per event keeps scrolling
      // as responsive as it was before pinch support existed.
      this.gestureMode =
        Math.abs(spreadDelta) > 2 &&
        Math.abs(spreadDelta) > fingerTravel * 1.5
          ? "zoom"
          : "scroll";
    } else if (
      this.gestureMode === "scroll" &&
      Math.abs(spreadDelta) > 3 &&
      Math.abs(spreadDelta) > fingerTravel * 2
    ) {
      // A pinch that starts after a tiny scroll still becomes a zoom.
      this.gestureMode = "zoom";
    }

    if (this.gestureMode === "zoom") {
      this.zoomCarry += spreadDelta * ZOOM_GAIN;
      const steps = Math.trunc(this.zoomCarry);
      if (steps === 0) return [];
      this.zoomCarry -= steps;
      this.scrolled = true;
      return [{ kind: "zoom", delta: steps }];
    }

    // Natural scrolling: fingers moving up (negative dy) scroll down
    // (negative wheel steps); fingers moving right scroll right.
    this.scrollCarryY += deltaY * SCROLL_GAIN;
    this.scrollCarryX += deltaX * SCROLL_GAIN;
    return this.takeScroll();
  }

  up(id: number, now: number): TouchpadEvent[] {
    if (this.suspended) return [];
    if (!this.pointers.has(id)) return [];
    this.pointers.delete(id);

    if (this.pointers.size === 1) {
      // One finger remains after a multi-finger gesture: re-baseline it so the
      // next move does not jump, and never turn its release into a left click.
      const remaining = [...this.pointers.values()][0];
      this.lastAverageX = remaining.x;
      this.lastAverageY = remaining.y;
      this.moved = 0;
      this.singleStarted = now;
      this.dragArmed = false;
      this.gestureMode = "none";
      return [];
    }
    if (this.pointers.size > 1) {
      this.lastAverageX = this.averageX();
      this.lastAverageY = this.averageY();
      this.pinchDistance = this.spread();
      return [];
    }

    if (this.dragging) {
      this.dragging = false;
      this.dragArmed = false;
      this.lastTapAt = 0;
      return [{ kind: "button", button: "left", down: false }];
    }

    if (this.maxPointers >= 3) {
      const swipe = this.swipeFor();
      if (swipe) return [swipe];
      if (
        this.maxPointers === 3 &&
        now - this.multiStarted < MULTI_TAP_MS &&
        this.multiMoved < MULTI_TAP_SLOP
      ) {
        return [{ kind: "click", button: "middle" }];
      }
      return [];
    }

    if (this.multiUsed) {
      const duration = now - this.multiStarted;
      if (
        !this.scrolled &&
        this.gestureMode === "none" &&
        this.maxPointers === 2 &&
        duration < MULTI_TAP_MS &&
        this.multiMoved < MULTI_TAP_SLOP
      ) {
        return [{ kind: "click", button: "right" }];
      }
      return [];
    }
    if (this.longPressSent) return [];
    if (now - this.singleStarted >= LONG_PRESS_MS && this.moved < TAP_SLOP) {
      return [{ kind: "click", button: "right" }];
    }
    if (this.moved < TAP_SLOP) {
      this.lastTapAt = now;
      this.lastTapX = this.tapX;
      this.lastTapY = this.tapY;
      return [{ kind: "click", button: "left" }];
    }
    return [];
  }

  /** Called by the long-press timer while a single finger is still down. */
  longPress(now: number): TouchpadEvent[] {
    if (this.suspended) return [];
    if (this.pointers.size !== 1 || this.longPressSent || this.multiUsed) return [];
    if (now - this.singleStarted < LONG_PRESS_MS || this.moved >= TAP_SLOP) return [];
    this.longPressSent = true;
    return [{ kind: "click", button: "right" }];
  }

  /**
   * Drop all state without emitting a click (pointercancel). A tap-drag that
   * had already pressed the button still needs its release.
   */
  cancel(): TouchpadEvent[] {
    if (this.suspended) return [];
    const release: TouchpadEvent[] = this.dragging
      ? [{ kind: "button", button: "left", down: false }]
      : [];
    this.resetGesture();
    return release;
  }

  private resetGesture(): void {
    this.dragging = false;
    this.pointers.clear();
    this.moved = 0;
    this.multiMoved = 0;
    this.multiUsed = false;
    this.maxPointers = 0;
    this.scrolled = false;
    this.longPressSent = false;
    this.scrollCarryX = 0;
    this.scrollCarryY = 0;
    this.zoomCarry = 0;
    this.gestureMode = "none";
    this.dragArmed = false;
    this.lastTapAt = 0;
    this.lastTapX = 0;
    this.lastTapY = 0;
    this.swipeX = 0;
    this.swipeY = 0;
  }

  private takeScroll(): TouchpadEvent[] {
    const stepsY = Math.trunc(this.scrollCarryY);
    const stepsX = Math.trunc(this.scrollCarryX);
    if (stepsX === 0 && stepsY === 0) return [];
    this.scrollCarryY -= stepsY;
    this.scrollCarryX -= stepsX;
    this.scrolled = true;
    return [{ kind: "scroll", dx: stepsX, dy: stepsY }];
  }

  private swipeFor(): TouchpadEvent | null {
    if (Math.abs(this.swipeX) < SWIPE_MIN && Math.abs(this.swipeY) < SWIPE_MIN) {
      return null;
    }
    const fingers: 3 | 4 = this.maxPointers >= 4 ? 4 : 3;
    if (Math.abs(this.swipeX) >= Math.abs(this.swipeY)) {
      return {
        kind: "swipe",
        fingers,
        direction: this.swipeX >= 0 ? "right" : "left",
      };
    }
    return {
      kind: "swipe",
      fingers,
      direction: this.swipeY >= 0 ? "down" : "up",
    };
  }

  private averageX(): number {
    let total = 0;
    for (const pointer of this.pointers.values()) total += pointer.x;
    return this.pointers.size === 0 ? 0 : total / this.pointers.size;
  }

  private averageY(): number {
    let total = 0;
    for (const pointer of this.pointers.values()) total += pointer.y;
    return this.pointers.size === 0 ? 0 : total / this.pointers.size;
  }

  private spread(): number {
    if (this.pointers.size < 2) return 0;
    const [first, second] = [...this.pointers.values()];
    return Math.hypot(second.x - first.x, second.y - first.y);
  }
}