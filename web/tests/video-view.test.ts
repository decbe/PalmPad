import { describe, expect, it } from "vitest";

import { TouchpadTracker } from "../src/lib/touchpad";
import {
  GRIP_DOUBLE_TAP_MS,
  MAX_VIDEO_ZOOM,
  MIN_MAGNIFIER_WIDTH,
  VideoViewController,
  clampLensWidth,
  clampView,
  fitContain,
  fromSourcePoint,
  isGripDoubleTap,
  legacyMagnifierWidthRatio,
  lensCenteredPlacement,
  lensMagnification,
  lensPlacement,
  lensSize,
  lensSourceRect,
  maxLensWidth,
  migrateMagnifierWidthRatio,
  panView,
  pinchView,
  resizeMagnifierWidth,
  sanitizeLegacyMagnifierScale,
  sanitizeMagnifierSize,
  sanitizeMagnifierWidthRatio,
  sanitizeVideoCursor,
  toSourcePoint,
  zoomView,
  type Rect,
  type Size,
} from "../src/lib/videoView";

function expectPoint(actual: { x: number; y: number } | null, x: number, y: number): void {
  expect(actual).not.toBeNull();
  expect(actual!.x).toBeCloseTo(x, 5);
  expect(actual!.y).toBeCloseTo(y, 5);
}

function expectView(
  actual: { tx: number; ty: number },
  tx: number,
  ty: number,
): void {
  expect(actual.tx).toBeCloseTo(tx, 5);
  expect(actual.ty).toBeCloseTo(ty, 5);
}

function makeController(viewport: Size = { width: 400, height: 300 }): VideoViewController {
  const controller = new VideoViewController();
  controller.setLayout(viewport, { width: viewport.width * 2, height: viewport.height * 2 });
  return controller;
}

describe("fitContain", () => {
  it("fits a wide video and centres the letterbox bars", () => {
    const rect = fitContain({ width: 360, height: 200 }, { width: 1280, height: 720 });
    const expectedWidth = 200 * (1280 / 720);
    expect(rect.height).toBeCloseTo(200, 5);
    expect(rect.width).toBeCloseTo(expectedWidth, 5);
    expect(rect.x).toBeCloseTo((360 - expectedWidth) / 2, 5);
    expect(rect.y).toBeCloseTo(0, 5);
  });

  it("fits a tall video with top and bottom bars", () => {
    const rect = fitContain({ width: 400, height: 400 }, { width: 800, height: 300 });
    expect(rect.width).toBeCloseTo(400, 5);
    expect(rect.height).toBeCloseTo(150, 5);
    expect(rect.x).toBeCloseTo(0, 5);
    expect(rect.y).toBeCloseTo(125, 5);
  });

  it("returns an empty rectangle before metadata is available", () => {
    expect(fitContain({ width: 400, height: 300 }, { width: 0, height: 0 })).toEqual({
      x: 0,
      y: 0,
      width: 0,
      height: 0,
    });
  });
});

describe("view transform", () => {
  const content: Rect = { x: 0, y: 0, width: 400, height: 300 };
  const viewport: Size = { width: 400, height: 300 };

  it("centres and clamps at 1× so letterboxed content cannot be dragged", () => {
    const view = clampView({ scale: 1, tx: 50, ty: -30 }, content, viewport);
    expect(view).toEqual({ scale: 1, tx: 0, ty: 0 });
  });

  it("keeps the zoomed content covering the viewport", () => {
    const topLeft = clampView({ scale: 2, tx: 999, ty: 999 }, content, viewport);
    expectView(topLeft, 0, 0);
    const bottomRight = clampView({ scale: 2, tx: -999, ty: -999 }, content, viewport);
    expectView(bottomRight, -400, -300);
  });

  it("clamps the zoom range", () => {
    expect(clampView({ scale: 0.2, tx: 0, ty: 0 }, content, viewport).scale).toBe(1);
    expect(clampView({ scale: 99, tx: 0, ty: 0 }, content, viewport).scale).toBe(
      MAX_VIDEO_ZOOM,
    );
  });

  it("keeps the content point under the anchor while zooming", () => {
    const before = { scale: 1, tx: 0, ty: 0 };
    const anchor = { x: 100, y: 120 };
    const video = { width: 800, height: 600 };
    const after = zoomView(before, 2, anchor, content, viewport);
    const sourceBefore = toSourcePoint(before, anchor, content, video);
    const sourceAfter = toSourcePoint(after, anchor, content, video);
    expectPoint(sourceAfter, sourceBefore!.x, sourceBefore!.y);
    expectView(after, -100, -120);
  });

  it("combines pinch zoom and two-finger pan around the moving midpoint", () => {
    const before = { scale: 1, tx: 0, ty: 0 };
    const video = { width: 800, height: 600 };
    const startMid = { x: 200, y: 150 };
    const currentMid = { x: 220, y: 170 };
    const after = pinchView(before, startMid, currentMid, 2, content, viewport);
    const sourceBefore = toSourcePoint(before, startMid, content, video);
    const sourceAfter = toSourcePoint(after, currentMid, content, video);
    expectPoint(sourceAfter, sourceBefore!.x, sourceBefore!.y);
    expect(after.scale).toBe(2);
  });

  it("pans by the finger delta and stops at the edges", () => {
    const start = { scale: 2, tx: -100, ty: -100 };
    expectView(
      panView(start, { x: 0, y: 0 }, { x: 500, y: 500 }, content, viewport),
      0,
      0,
    );
    expectView(
      panView(start, { x: 0, y: 0 }, { x: -500, y: -500 }, content, viewport),
      -400,
      -300,
    );
  });

  it("maps viewport points to source pixels and rejects letterbox bars", () => {
    const letterbox = fitContain({ width: 400, height: 400 }, { width: 800, height: 300 });
    const video = { width: 800, height: 300 };
    expect(toSourcePoint({ scale: 1, tx: 0, ty: 0 }, { x: 200, y: 100 }, letterbox, video)).toBeNull();
    expectPoint(
      toSourcePoint({ scale: 1, tx: 0, ty: 0 }, { x: 200, y: 125 }, letterbox, video),
      400,
      0,
    );
    expectPoint(
      toSourcePoint({ scale: 1, tx: 0, ty: 0 }, { x: 200, y: 275 }, letterbox, video),
      400,
      300,
    );
  });
});

describe("magnifier PiP geometry", () => {
  const video = { width: 1280, height: 720 };
  const content = fitContain({ width: 350, height: 197 }, video);

  it("scales magnification with the current view and caps it", () => {
    expect(lensMagnification(1)).toBe(2.5);
    expect(lensMagnification(2)).toBe(3);
    expect(lensMagnification(4)).toBe(6);
  });

  it("sizes the rectangular PiP to the viewport and PC-configured size", () => {
    const viewport = { width: 350, height: 197 };
    const medium = lensSize(viewport);
    expect(medium.width).toBeCloseTo(130.02, 2);
    expect(medium.height).toBeCloseTo(73.14, 2);
    expect(medium.width / medium.height).toBeCloseTo(16 / 9, 5);

    const small = lensSize(viewport, "small");
    expect(small.width).toBeCloseTo(93.61, 2);
    expect(small.height).toBeCloseTo(52.66, 2);
    expect(small.width / small.height).toBeCloseTo(16 / 9, 5);

    const large = lensSize(viewport, "large");
    expect(large.width).toBeCloseTo(169.03, 2);
    expect(large.height).toBeCloseTo(95.08, 2);
    expect(large.width / large.height).toBeCloseTo(16 / 9, 5);

    const short = lensSize({ width: 350, height: 120 });
    expect(short.width).toBeCloseTo(79.2, 2);
    expect(short.height).toBeCloseTo(44.55, 2);

    const tiny = lensSize({ width: 40, height: 40 });
    expect(tiny.width).toBe(24);
    expect(tiny.height).toBeCloseTo(13.5, 5);
  });

  it("fits the largest 16:9 lens inside the frame after an 8px margin", () => {
    const viewport = { width: 350, height: 197 };
    const max = maxLensWidth(viewport);
    expect(max).toBeCloseTo((197 - 16) * (16 / 9), 5);
    // The old minDim * 1.55 cap is gone: the height-bound max is larger.
    expect(max).toBeGreaterThan(197 * 1.55);
    expect(clampLensWidth(9999, viewport)).toBeCloseTo(max, 5);
    expect(clampLensWidth(0, viewport)).toBe(MIN_MAGNIFIER_WIDTH);
    const largest = lensSize(viewport, "medium", 1);
    expect(largest.width).toBeCloseTo(max, 5);
    expect(largest.height).toBeCloseTo(197 - 16, 5);
    expect(largest.width / largest.height).toBeCloseTo(16 / 9, 5);

    const widthBound = { width: 500, height: 500 };
    expect(maxLensWidth(widthBound)).toBeCloseTo(500 - 16, 5);
  });

  it("uses a custom width ratio instead of the PC preset with a 48px minimum", () => {
    const viewport = { width: 350, height: 197 };
    const custom = lensSize(viewport, "medium", 0.5);
    expect(custom.width).toBeCloseTo(175, 5);
    expect(custom.height).toBeCloseTo(175 / (16 / 9), 5);

    const tinyRatio = lensSize(viewport, "medium", 0.01);
    expect(tinyRatio.width).toBe(MIN_MAGNIFIER_WIDTH);
    expect(tinyRatio.height).toBeCloseTo(MIN_MAGNIFIER_WIDTH / (16 / 9), 5);

    // Custom width overrides every PC preset identically.
    const small = lensSize(viewport, "small", 0.5);
    const medium = lensSize(viewport, "medium", 0.5);
    const large = lensSize(viewport, "large", 0.5);
    expect(small).toEqual(medium);
    expect(medium).toEqual(large);

    // No 0.6–1.8 multiplier cap: the same viewport can be shrunk to 48px and
    // grown all the way to the frame maximum.
    const minimum = lensSize(viewport, "medium", MIN_MAGNIFIER_WIDTH / viewport.width);
    expect(minimum.width).toBe(MIN_MAGNIFIER_WIDTH);
    expect(minimum.width).toBeLessThan(130.02 * 0.6);
    expect(lensSize(viewport, "medium", 1).width).toBeGreaterThan(130.02 * 1.8);
  });

  it("re-clamps a stored ratio when the viewport rotates or changes size", () => {
    const landscape = { width: 500, height: 200 };
    const ratio = 0.8;
    const clamped = lensSize(landscape, "medium", ratio);
    expect(clamped.width).toBeCloseTo(maxLensWidth(landscape), 5);
    expect(clamped.height).toBeCloseTo(200 - 16, 5);
    expect(clamped.width).toBeLessThan(ratio * landscape.width);

    const portrait = { width: 350, height: 197 };
    const reclamped = lensSize(portrait, "medium", ratio);
    expect(reclamped.width).toBeCloseTo(ratio * portrait.width, 5);
    expect(reclamped.width).toBeLessThanOrEqual(maxLensWidth(portrait) + 0.001);
    expect(reclamped.width / reclamped.height).toBeCloseTo(16 / 9, 5);

    const veryShort = { width: 500, height: 60 };
    const tiny = lensSize(veryShort, "medium", 0.05);
    expect(tiny.width).toBe(MIN_MAGNIFIER_WIDTH);
    expect(tiny.width).toBeLessThanOrEqual(maxLensWidth(veryShort) + 0.001);
  });

  it("resizes continuously from the grip for both axes and clamps at the bounds", () => {
    const viewport = { width: 350, height: 197 };
    const max = maxLensWidth(viewport);

    expect(resizeMagnifierWidth(100, 10, 0, viewport)).toBeCloseTo(105, 5);
    expect(resizeMagnifierWidth(100, 0, 10, viewport)).toBeCloseTo(
      100 + (10 * (16 / 9)) / 2,
      5,
    );
    expect(resizeMagnifierWidth(100, 10, 10, viewport)).toBeCloseTo(
      100 + (10 + 10 * (16 / 9)) / 2,
      5,
    );

    // A continuous drag grows smoothly step by step and matches one combined
    // delta (starting from the drag origin each time, as the grip does).
    for (let step = 1; step <= 5; step += 1) {
      const dragged = resizeMagnifierWidth(100, 4 * step, 0, viewport);
      expect(dragged).toBeCloseTo(100 + (4 * step) / 2, 5);
      expect(dragged).toBeGreaterThan(99.9);
    }

    expect(resizeMagnifierWidth(100, -10000, -10000, viewport)).toBe(
      MIN_MAGNIFIER_WIDTH,
    );
    expect(resizeMagnifierWidth(100, 10000, 10000, viewport)).toBeCloseTo(max, 5);

    const tinyViewport = { width: 40, height: 40 };
    expect(resizeMagnifierWidth(100, 10000, 10000, tinyViewport)).toBeCloseTo(
      maxLensWidth(tinyViewport),
      5,
    );
  });

  it("computes the saved width ratio from a resized pixel width", () => {
    const viewport = { width: 350, height: 197 };
    const next = resizeMagnifierWidth(130, 35, 0, viewport);
    expect(next).toBeCloseTo(147.5, 5);
    const ratio = sanitizeMagnifierWidthRatio(next / viewport.width);
    expect(ratio).not.toBeNull();
    expect(lensSize(viewport, "medium", ratio).width).toBeCloseTo(next, 5);
  });

  it("samples a matching rectangular source region and shifts it inside the video", () => {
    const baseScale = content.width / video.width;
    const lens = lensSize({ width: 350, height: 197 }, "medium");
    const middle = lensSourceRect({ x: 640, y: 360 }, lens, 2.5, baseScale, video);
    const expectedWidth = lens.width / (2.5 * baseScale);
    const expectedHeight = lens.height / (2.5 * baseScale);
    expect(middle.width).toBeCloseTo(expectedWidth, 5);
    expect(middle.height).toBeCloseTo(expectedHeight, 5);
    expect(middle.width / middle.height).toBeCloseTo(16 / 9, 5);
    expect(middle.x + middle.width / 2).toBeCloseTo(640, 5);
    expect(middle.y + middle.height / 2).toBeCloseTo(360, 5);

    const edge = lensSourceRect({ x: 10, y: 10 }, lens, 2.5, baseScale, video);
    expect(edge.x).toBe(0);
    expect(edge.y).toBe(0);
    expect(edge.width).toBeCloseTo(expectedWidth, 5);
    expect(edge.height).toBeCloseTo(expectedHeight, 5);

    // A lens resized to the frame maximum still samples a 16:9 region fully
    // inside the video (no blank area outside the picture).
    const huge = lensSize({ width: 350, height: 197 }, "medium", 1);
    const hugeSrc = lensSourceRect({ x: 10, y: 10 }, huge, 2.5, baseScale, video);
    expect(hugeSrc.x).toBeGreaterThanOrEqual(0);
    expect(hugeSrc.y).toBeGreaterThanOrEqual(0);
    expect(hugeSrc.x + hugeSrc.width).toBeLessThanOrEqual(video.width + 1e-6);
    expect(hugeSrc.y + hugeSrc.height).toBeLessThanOrEqual(video.height + 1e-6);
    expect(hugeSrc.width / hugeSrc.height).toBeCloseTo(16 / 9, 5);
  });

  it("maps normalized source coordinates back through zoom and pan", () => {
    const view = { scale: 2, tx: -100, ty: -60 };
    const rect: Rect = { x: 0, y: 0, width: 400, height: 300 };
    const point = fromSourcePoint(view, { x: 0.25, y: 0.5 }, rect);
    expectPoint(point, 100, 240);
    expectPoint(toSourcePoint(view, point, rect, { width: 800, height: 600 }), 200, 300);
  });

  it("centres the pointer PiP while keeping the whole rectangle inside the viewport", () => {
    const viewport = { width: 350, height: 197 };
    const lens = lensSize(viewport, "medium");
    const centre = lensCenteredPlacement({ x: 175, y: 100 }, lens, viewport);
    expectPoint(centre, 175, 100);

    const edge = lensCenteredPlacement({ x: 5, y: 5 }, lens, viewport);
    expect(edge.x).toBeCloseTo(8 + lens.width / 2, 5);
    expect(edge.y).toBeCloseTo(8 + lens.height / 2, 5);
    expect(edge.x - lens.width / 2).toBeGreaterThanOrEqual(8 - 0.01);
    expect(edge.y - lens.height / 2).toBeGreaterThanOrEqual(8 - 0.01);
  });

  it("places the PiP beside the finger and keeps it inside the viewport", () => {
    const viewport = { width: 350, height: 197 };
    const lens = lensSize(viewport, "medium");

    const side = lensPlacement({ x: 175, y: 100 }, lens, viewport);
    expect(side.x).toBeCloseTo(175 + 28 + lens.width / 2, 5);
    expect(side.y).toBeCloseTo(100, 5);
    expect(side.x + lens.width / 2).toBeLessThanOrEqual(viewport.width - 8 + 0.01);

    const above = lensPlacement({ x: 175, y: 160 }, lens, viewport);
    expect(above.y).toBeCloseTo(160 - 28 - lens.height / 2, 5);
    expect(above.y - lens.height / 2).toBeGreaterThanOrEqual(8 - 0.01);

    const corner = lensPlacement({ x: 10, y: 10 }, lens, viewport);
    expect(corner.x - lens.width / 2).toBeGreaterThanOrEqual(8 - 0.01);
    expect(corner.y - lens.height / 2).toBeGreaterThanOrEqual(8 - 0.01);
    expect(corner.x + lens.width / 2).toBeLessThanOrEqual(viewport.width - 8 + 0.01);
    expect(corner.y + lens.height / 2).toBeLessThanOrEqual(viewport.height - 8 + 0.01);
  });
});

describe("config sanitizers and preference migration", () => {
  it("validates width ratios and rejects unusable values", () => {
    expect(sanitizeMagnifierWidthRatio(0.5)).toBe(0.5);
    expect(sanitizeMagnifierWidthRatio("0.25")).toBe(0.25);
    expect(sanitizeMagnifierWidthRatio(0)).toBeNull();
    expect(sanitizeMagnifierWidthRatio(-1)).toBeNull();
    expect(sanitizeMagnifierWidthRatio("bad")).toBeNull();
    expect(sanitizeMagnifierWidthRatio(null)).toBeNull();
    expect(sanitizeMagnifierWidthRatio(Number.NaN)).toBeNull();
    expect(sanitizeMagnifierWidthRatio(5)).toBe(1);
  });

  it("accepts only small/medium/large magnifier sizes", () => {
    expect(sanitizeMagnifierSize({ size: "small" })).toBe("small");
    expect(sanitizeMagnifierSize({ size: "large" })).toBe("large");
    expect(sanitizeMagnifierSize({ size: "medium" })).toBe("medium");
    expect(sanitizeMagnifierSize({ size: "huge" })).toBe("medium");
    expect(sanitizeMagnifierSize(null)).toBe("medium");
  });

  it("migrates the legacy 0.6–1.8 multiplier into a width ratio", () => {
    const viewport = { width: 350, height: 197 };
    expect(sanitizeLegacyMagnifierScale(1.5)).toBe(1.5);
    expect(sanitizeLegacyMagnifierScale(0.1)).toBe(0.6);
    expect(sanitizeLegacyMagnifierScale(9)).toBe(1.8);
    expect(sanitizeLegacyMagnifierScale("bad")).toBe(1);

    // Scale 1 is the default preset: nothing to migrate.
    expect(legacyMagnifierWidthRatio(viewport, "medium", 1)).toBeNull();

    const migrated = legacyMagnifierWidthRatio(viewport, "medium", 1.5);
    expect(migrated).not.toBeNull();
    expect(lensSize(viewport, "medium", migrated).width).toBeCloseTo(195.03, 2);

    const smaller = legacyMagnifierWidthRatio(viewport, "medium", 0.6);
    expect(lensSize(viewport, "medium", smaller).width).toBeCloseTo(78.01, 2);

    const bigger = legacyMagnifierWidthRatio(viewport, "medium", 9);
    expect(sanitizeLegacyMagnifierScale(9)).toBe(1.8);
    expect(lensSize(viewport, "medium", bigger).width).toBeCloseTo(234.04, 2);

    // A stored new ratio always wins over the legacy multiplier.
    expect(migrateMagnifierWidthRatio(viewport, "medium", 0.5, 1.5)).toBe(0.5);
    expect(migrateMagnifierWidthRatio(viewport, "medium", null, 1.5)).toBeCloseTo(
      migrated!,
      6,
    );
    expect(migrateMagnifierWidthRatio(viewport, "medium", null, 1)).toBeNull();
  });

  it("detects a grip double-tap so it can reset the custom override", () => {
    const previous = { point: { x: 20, y: 20 }, at: 1000 };
    expect(isGripDoubleTap(null, { x: 20, y: 20 }, 1100)).toBe(false);
    expect(isGripDoubleTap(previous, { x: 22, y: 21 }, 1000 + GRIP_DOUBLE_TAP_MS - 1)).toBe(true);
    expect(isGripDoubleTap(previous, { x: 40, y: 40 }, 1200)).toBe(false);
    expect(isGripDoubleTap(previous, { x: 22, y: 21 }, 1000 + GRIP_DOUBLE_TAP_MS + 1)).toBe(false);
    expect(isGripDoubleTap(previous, { x: 22, y: 21 }, 999)).toBe(false);

    const viewport = { width: 350, height: 197 };
    // Simulate the reset: clearing the custom ratio returns to the PC preset
    // and must not resurrect the migrated legacy multiplier.
    const afterReset = migrateMagnifierWidthRatio(viewport, "large", null, null);
    expect(afterReset).toBeNull();
    expect(lensSize(viewport, "large", afterReset)).toEqual(lensSize(viewport, "large"));
  });

  it("sanitizes cursor telemetry and treats unavailable as null", () => {
    expect(
      sanitizeVideoCursor({ available: true, x: 0.25, y: 1.4, visible: true }),
    ).toEqual({ available: true, x: 0.25, y: 1, visible: true });
    expect(sanitizeVideoCursor({ available: false })).toBeNull();
    expect(sanitizeVideoCursor({ available: true, x: "bad", y: 0.5 })).toBeNull();
  });
});

describe("touchpad suspension during grip drag", () => {
  it("produces no input while suspended and resumes cleanly", () => {
    const pad = new TouchpadTracker();
    pad.down(1, 100, 100, 0);
    expect(pad.move(1, 110, 105)).toEqual([{ kind: "move", dx: 10, dy: 5 }]);

    // Grip drag starts: the active pad pointer is dropped immediately.
    expect(pad.suspend()).toEqual([]);
    expect(pad.isSuspended).toBe(true);
    expect(pad.pointerCount).toBe(0);
    expect(pad.isDragging).toBe(false);

    // Other fingers touching / moving / lifting / long-pressing the pad while
    // the grip is held must not produce any event.
    pad.down(2, 200, 200, 10);
    expect(pad.move(2, 240, 230)).toEqual([]);
    expect(pad.longPress(1000)).toEqual([]);
    expect(pad.up(2, 1010)).toEqual([]);
    expect(pad.pointerCount).toBe(0);

    // Grip release restores the touchpad for a fresh gesture.
    pad.resume();
    expect(pad.isSuspended).toBe(false);
    pad.down(3, 100, 100, 2000);
    expect(pad.move(3, 102, 102)).toEqual([{ kind: "move", dx: 2, dy: 2 }]);
    expect(pad.up(3, 2010)).toEqual([{ kind: "click", button: "left" }]);
  });

  it("releases a held tap-drag button on suspend so the desktop is not stuck", () => {
    const pad = new TouchpadTracker();
    // First quick tap arms tap-drag, second touch + move holds the left button.
    pad.down(1, 100, 100, 0);
    expect(pad.up(1, 10)).toEqual([{ kind: "click", button: "left" }]);
    pad.down(1, 100, 100, 100);
    const dragging = pad.move(1, 130, 100);
    expect(dragging).toEqual([
      { kind: "button", button: "left", down: true },
      { kind: "move", dx: 30, dy: 0 },
    ]);
    expect(pad.isDragging).toBe(true);

    // Suspending flushes the held button release and clears the gesture.
    expect(pad.suspend()).toEqual([{ kind: "button", button: "left", down: false }]);
    expect(pad.isSuspended).toBe(true);
    expect(pad.isDragging).toBe(false);
    expect(pad.pointerCount).toBe(0);

    // No stray move/click while suspended; after resume a new move is a move.
    pad.down(2, 50, 50, 200);
    expect(pad.move(2, 80, 80)).toEqual([]);
    expect(pad.up(2, 210)).toEqual([]);
    pad.resume();
    pad.down(3, 50, 50, 2000);
    expect(pad.move(3, 60, 50)).toEqual([{ kind: "move", dx: 10, dy: 0 }]);
  });
});

describe("VideoViewController", () => {
  it("pinches around the midpoint and follows a two-finger pan", () => {
    const controller = makeController();
    controller.pointerDown(1, { x: 100, y: 100 }, 0);
    controller.pointerDown(2, { x: 300, y: 300 }, 0);
    controller.pointerMove(1, { x: 50, y: 50 }, 10);
    controller.pointerMove(2, { x: 350, y: 350 }, 20);
    expect(controller.view.scale).toBeCloseTo(1.5, 5);
    expect(controller.view.tx).toBeCloseTo(-100, 5);
    expect(controller.view.ty).toBeCloseTo(-100, 5);

    controller.pointerMove(1, { x: 70, y: 70 }, 30);
    controller.pointerMove(2, { x: 370, y: 370 }, 40);
    expect(controller.view.tx).toBeCloseTo(-80, 5);
    expect(controller.view.ty).toBeCloseTo(-80, 5);
  });

  it("double-taps to zoom at the tapped point and back to 1×", () => {
    const controller = makeController();
    controller.pointerDown(1, { x: 200, y: 150 }, 0);
    expect(controller.pointerUp(1, { x: 200, y: 150 }, 10).doubleTap).toBe(false);
    controller.pointerDown(1, { x: 200, y: 150 }, 100);
    const zoomed = controller.pointerUp(1, { x: 200, y: 150 }, 110);
    expect(zoomed.doubleTap).toBe(true);
    expect(controller.view.scale).toBe(2);
    expectView(controller.view, -200, -150);

    controller.pointerDown(1, { x: 100, y: 100 }, 200);
    controller.pointerUp(1, { x: 100, y: 100 }, 210);
    controller.pointerDown(1, { x: 100, y: 100 }, 250);
    const reset = controller.pointerUp(1, { x: 100, y: 100 }, 260);
    expect(reset.doubleTap).toBe(true);
    expect(controller.view).toEqual({ scale: 1, tx: 0, ty: 0 });
  });

  it("pans with one finger only while zoomed", () => {
    const controller = makeController();
    controller.pointerDown(1, { x: 200, y: 150 }, 0);
    controller.pointerUp(1, { x: 200, y: 150 }, 10);
    controller.pointerDown(1, { x: 200, y: 150 }, 50);
    controller.pointerUp(1, { x: 200, y: 150 }, 60);

    controller.pointerDown(2, { x: 200, y: 150 }, 100);
    controller.pointerMove(2, { x: 250, y: 180 }, 110);
    expectView(controller.view, -150, -120);

    const atOne = makeController();
    atOne.pointerDown(1, { x: 100, y: 100 }, 0);
    atOne.pointerMove(1, { x: 200, y: 200 }, 10);
    expect(atOne.view).toEqual({ scale: 1, tx: 0, ty: 0 });
  });

  it("shows the loupe for a held or moved finger and hides it during a pinch", () => {
    const controller = makeController();
    controller.pointerDown(1, { x: 100, y: 100 }, 0);
    expectPoint(controller.showLoupe(), 100, 100);
    controller.pointerMove(1, { x: 120, y: 110 }, 10);
    expectPoint(controller.loupe, 120, 110);
    controller.pointerDown(2, { x: 300, y: 300 }, 20);
    expect(controller.loupe).toBeNull();
  });

  it("does not show a loupe on a letterbox bar", () => {
    const controller = new VideoViewController();
    controller.setLayout({ width: 400, height: 400 }, { width: 800, height: 300 });
    controller.pointerDown(1, { x: 200, y: 50 }, 0);
    expect(controller.showLoupe()).toBeNull();
    controller.pointerMove(1, { x: 200, y: 60 }, 10);
    expect(controller.loupe).toBeNull();
    controller.pointerMove(1, { x: 200, y: 200 }, 20);
    expectPoint(controller.loupe, 200, 200);
  });

  it("resets to 1× and clears pointers", () => {
    const controller = makeController();
    controller.pointerDown(1, { x: 100, y: 100 }, 0);
    controller.pointerDown(2, { x: 300, y: 300 }, 0);
    controller.pointerMove(1, { x: 50, y: 50 }, 10);
    controller.pointerMove(2, { x: 350, y: 350 }, 20);
    controller.reset();
    expect(controller.view).toEqual({ scale: 1, tx: 0, ty: 0 });
    expect(controller.loupe).toBeNull();
    expect(controller.hasPointers).toBe(false);
  });

  it("clamps wheel zoom to the allowed range", () => {
    const controller = makeController();
    controller.zoomByWheel(-10000, { x: 200, y: 150 });
    expect(controller.view.scale).toBe(MAX_VIDEO_ZOOM);
    controller.zoomByWheel(10000, { x: 200, y: 150 });
    expect(controller.view.scale).toBe(1);
  });
});
