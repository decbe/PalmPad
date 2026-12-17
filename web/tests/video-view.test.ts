import { describe, expect, it } from "vitest";

import {
  MAX_MAGNIFIER_SCALE,
  MAX_VIDEO_ZOOM,
  MIN_MAGNIFIER_SCALE,
  VideoViewController,
  clampView,
  fitContain,
  fromSourcePoint,
  lensCenteredPlacement,
  lensMagnification,
  lensPlacement,
  lensSize,
  lensSourceRect,
  panView,
  pinchView,
  resizeMagnifierScale,
  sanitizeMagnifierScale,
  sanitizeMagnifierSize,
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
    const medium = lensSize({ width: 350, height: 197 });
    expect(medium.width).toBeCloseTo(130.02, 2);
    expect(medium.height).toBeCloseTo(73.14, 2);
    expect(medium.width / medium.height).toBeCloseTo(16 / 9, 5);

    const small = lensSize({ width: 350, height: 197 }, "small");
    expect(small.width).toBeCloseTo(93.61, 2);
    expect(small.height).toBeCloseTo(52.66, 2);

    const large = lensSize({ width: 350, height: 197 }, "large");
    expect(large.width).toBeCloseTo(169.03, 2);
    expect(large.height).toBeCloseTo(95.08, 2);

    const custom = lensSize({ width: 350, height: 197 }, "medium", 1.5);
    expect(custom.width).toBeCloseTo(195.03, 2);
    expect(custom.height).toBeCloseTo(109.7, 2);

    const short = lensSize({ width: 350, height: 120 });
    expect(short.width).toBeCloseTo(79.2, 2);
    expect(short.height).toBeCloseTo(44.55, 2);

    const tiny = lensSize({ width: 40, height: 40 });
    expect(tiny.width).toBe(24);
    expect(tiny.height).toBeCloseTo(13.5, 5);
  });

  it("resizes from the grip with a two-axis drag and clamps the result", () => {
    const lens = lensSize({ width: 350, height: 197 }, "medium");
    const bigger = resizeMagnifierScale(1, lens.width / 2, lens.height / 2, lens);
    expect(bigger).toBeCloseTo(1.5, 5);
    const smaller = resizeMagnifierScale(1, -lens.width / 4, -lens.height / 4, lens);
    expect(smaller).toBeCloseTo(0.75, 5);
    expect(resizeMagnifierScale(1, -10000, -10000, lens)).toBe(
      MIN_MAGNIFIER_SCALE,
    );
    expect(resizeMagnifierScale(1, 10000, 10000, lens)).toBe(
      MAX_MAGNIFIER_SCALE,
    );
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

describe("config sanitizers", () => {
  it("clamps the per-device magnifier scale", () => {
    expect(sanitizeMagnifierScale(1)).toBe(1);
    expect(sanitizeMagnifierScale(0.2)).toBe(MIN_MAGNIFIER_SCALE);
    expect(sanitizeMagnifierScale(9)).toBe(MAX_MAGNIFIER_SCALE);
    expect(sanitizeMagnifierScale("1.25")).toBe(1.25);
    expect(sanitizeMagnifierScale("bad")).toBe(1);
  });

  it("accepts only small/medium/large magnifier sizes", () => {
    expect(sanitizeMagnifierSize({ size: "small" })).toBe("small");
    expect(sanitizeMagnifierSize({ size: "large" })).toBe("large");
    expect(sanitizeMagnifierSize({ size: "medium" })).toBe("medium");
    expect(sanitizeMagnifierSize({ size: "huge" })).toBe("medium");
    expect(sanitizeMagnifierSize(null)).toBe("medium");
  });

  it("sanitizes cursor telemetry and treats unavailable as null", () => {
    expect(
      sanitizeVideoCursor({ available: true, x: 0.25, y: 1.4, visible: true }),
    ).toEqual({ available: true, x: 0.25, y: 1, visible: true });
    expect(sanitizeVideoCursor({ available: false })).toBeNull();
    expect(sanitizeVideoCursor({ available: true, x: "bad", y: 0.5 })).toBeNull();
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
