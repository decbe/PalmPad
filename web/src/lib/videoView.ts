/**
 * Geometry and gesture state for the phone-side screen viewer.
 *
 * The remote video is rendered with `object-fit: contain`; zoom and pan are
 * local CSS transforms around that fitted content rectangle. Everything here
 * is DOM-free so the focal-point math, edge clamping and magnifier sampling
 * can be unit-tested without a browser.
 */

export interface Size {
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** `screen = contentPoint * scale + translate` in viewport CSS pixels. */
export interface ViewTransform {
  scale: number;
  tx: number;
  ty: number;
}

export type MagnifierSize = "small" | "medium" | "large";

export interface VideoCursor {
  x: number;
  y: number;
  visible: boolean;
  available: boolean;
}

export const DEFAULT_MAGNIFIER_SIZE: MagnifierSize = "medium";

export const MIN_VIDEO_ZOOM = 1;
export const MAX_VIDEO_ZOOM = 4;
export const DOUBLE_TAP_ZOOM = 2;
export const PAN_SLOP = 4;
export const DOUBLE_TAP_MS = 300;
export const DOUBLE_TAP_DISTANCE = 28;

/** Space between the finger centre and the nearest edge of the magnifier PiP. */
export const LOUPE_GAP = 28;
export const LOUPE_MARGIN = 8;
export const LOUPE_ASPECT = 16 / 9;
/** Smallest magnifier width the client can drag down to. */
export const MIN_MAGNIFIER_WIDTH = 48;
/** Border around the lens inside the video frame, on every side. */
export const LOUPE_FRAME_MARGIN = 8;
export const GRIP_DOUBLE_TAP_MS = 320;
export const GRIP_TAP_SLOP = 10;
export const GRIP_DOUBLE_TAP_DISTANCE = 28;

// The old per-device multiplier only exists for migrating stored prefs.
const LEGACY_MIN_MAGNIFIER_SCALE = 0.6;
const LEGACY_MAX_MAGNIFIER_SCALE = 1.8;

const MAGNIFIER_FACTORS: Record<MagnifierSize, number> = {
  small: 0.72,
  medium: 1,
  large: 1.3,
};

const ZERO_VIEW: ViewTransform = { scale: 1, tx: 0, ty: 0 };

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function finite(value: number, fallback: number): number {
  return Number.isFinite(value) ? value : fallback;
}

/** Phone-local magnifier width as a fraction of the video frame width. */
export function sanitizeMagnifierWidthRatio(value: unknown): number | null {
  const raw = typeof value === "string" ? Number(value) : value;
  if (typeof raw !== "number" || !Number.isFinite(raw) || raw <= 0) return null;
  return clamp(raw, 0.001, 1);
}

/** Old per-device multiplier parser, kept only to migrate stored prefs. */
export function sanitizeLegacyMagnifierScale(value: unknown): number {
  const raw = typeof value === "string" ? Number(value) : value;
  return typeof raw === "number" && Number.isFinite(raw)
    ? clamp(raw, LEGACY_MIN_MAGNIFIER_SCALE, LEGACY_MAX_MAGNIFIER_SCALE)
    : 1;
}

export function sanitizeMagnifierSize(value: unknown): MagnifierSize {
  const raw =
    value && typeof value === "object"
      ? (value as { size?: unknown }).size
      : value;
  return raw === "small" || raw === "large" || raw === "medium"
    ? raw
    : DEFAULT_MAGNIFIER_SIZE;
}

/** Sanitize the host's cursor config object; `null` means unavailable. */
export function sanitizeVideoCursor(value: unknown): VideoCursor | null {
  if (!value || typeof value !== "object") return null;
  const record = value as Record<string, unknown>;
  if (record.available === false) return null;
  const x = Number(record.x);
  const y = Number(record.y);
  if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
  return {
    x: clamp(x, 0, 1),
    y: clamp(y, 0, 1),
    visible: record.visible === true,
    available: record.available !== false,
  };
}

/** Rectangle occupied by the video after `object-fit: contain`. */
export function fitContain(viewport: Size, video: Size): Rect {
  const viewportWidth = Math.max(0, finite(viewport.width, 0));
  const viewportHeight = Math.max(0, finite(viewport.height, 0));
  const videoWidth = Math.max(0, finite(video.width, 0));
  const videoHeight = Math.max(0, finite(video.height, 0));
  if (!viewportWidth || !viewportHeight || !videoWidth || !videoHeight) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  const scale = Math.min(viewportWidth / videoWidth, viewportHeight / videoHeight);
  const width = videoWidth * scale;
  const height = videoHeight * scale;
  return {
    x: (viewportWidth - width) / 2,
    y: (viewportHeight - height) / 2,
    width,
    height,
  };
}

/**
 * Clamp a transform so the zoomed content always covers the viewport. When a
 * dimension is smaller than the viewport (letterboxing at 1×), it is centred
 * instead of being panned.
 */
export function clampView(
  view: ViewTransform,
  content: Rect,
  viewport: Size,
): ViewTransform {
  const scale = clamp(
    finite(view.scale, MIN_VIDEO_ZOOM),
    MIN_VIDEO_ZOOM,
    MAX_VIDEO_ZOOM,
  );
  if (
    content.width <= 0 ||
    content.height <= 0 ||
    viewport.width <= 0 ||
    viewport.height <= 0
  ) {
    return { scale, tx: 0, ty: 0 };
  }

  const axis = (
    start: number,
    size: number,
    viewportSize: number,
    translate: number,
  ): number => {
    const scaled = size * scale;
    if (scaled <= viewportSize) {
      return (viewportSize - scaled) / 2 - start * scale;
    }
    const min = viewportSize - (start + size) * scale;
    const max = -start * scale;
    return clamp(finite(translate, 0), min, max);
  };

  return {
    scale,
    tx: axis(content.x, content.width, viewport.width, view.tx),
    ty: axis(content.y, content.height, viewport.height, view.ty),
  };
}

/** Zoom while keeping the content point under `anchor` fixed on screen. */
export function zoomView(
  view: ViewTransform,
  nextScale: number,
  anchor: Point,
  content: Rect,
  viewport: Size,
): ViewTransform {
  const scale = clamp(
    finite(nextScale, MIN_VIDEO_ZOOM),
    MIN_VIDEO_ZOOM,
    MAX_VIDEO_ZOOM,
  );
  const current = finite(view.scale, MIN_VIDEO_ZOOM) || MIN_VIDEO_ZOOM;
  const qx = (anchor.x - view.tx) / current;
  const qy = (anchor.y - view.ty) / current;
  return clampView(
    { scale, tx: anchor.x - qx * scale, ty: anchor.y - qy * scale },
    content,
    viewport,
  );
}

/**
 * Apply a pinch that started with midpoint `startAnchor` and now has midpoint
 * `currentAnchor`. Keeping the original content point under the moving
 * midpoint gives pinch zoom and two-finger pan in one step.
 */
export function pinchView(
  startView: ViewTransform,
  startAnchor: Point,
  currentAnchor: Point,
  nextScale: number,
  content: Rect,
  viewport: Size,
): ViewTransform {
  const scale = clamp(
    finite(nextScale, MIN_VIDEO_ZOOM),
    MIN_VIDEO_ZOOM,
    MAX_VIDEO_ZOOM,
  );
  const current = finite(startView.scale, MIN_VIDEO_ZOOM) || MIN_VIDEO_ZOOM;
  const qx = (startAnchor.x - startView.tx) / current;
  const qy = (startAnchor.y - startView.ty) / current;
  return clampView(
    {
      scale,
      tx: currentAnchor.x - qx * scale,
      ty: currentAnchor.y - qy * scale,
    },
    content,
    viewport,
  );
}

/** Translate the view by the finger movement, clamped to the content bounds. */
export function panView(
  startView: ViewTransform,
  startPoint: Point,
  currentPoint: Point,
  content: Rect,
  viewport: Size,
): ViewTransform {
  return clampView(
    {
      scale: startView.scale,
      tx: startView.tx + currentPoint.x - startPoint.x,
      ty: startView.ty + currentPoint.y - startPoint.y,
    },
    content,
    viewport,
  );
}

/**
 * Map a viewport point to video pixel coordinates. Returns `null` when the
 * point lies on the letterbox bars.
 */
export function toSourcePoint(
  view: ViewTransform,
  point: Point,
  content: Rect,
  video: Size,
): Point | null {
  if (
    content.width <= 0 ||
    content.height <= 0 ||
    video.width <= 0 ||
    video.height <= 0
  ) {
    return null;
  }
  const current = finite(view.scale, MIN_VIDEO_ZOOM) || MIN_VIDEO_ZOOM;
  const qx = (point.x - view.tx) / current;
  const qy = (point.y - view.ty) / current;
  const epsilon = 0.01;
  if (
    qx < content.x - epsilon ||
    qx > content.x + content.width + epsilon ||
    qy < content.y - epsilon ||
    qy > content.y + content.height + epsilon
  ) {
    return null;
  }
  const nx = clamp((qx - content.x) / content.width, 0, 1);
  const ny = clamp((qy - content.y) / content.height, 0, 1);
  return { x: nx * video.width, y: ny * video.height };
}

/** Map normalized video coordinates back to a viewport point. */
export function fromSourcePoint(
  view: ViewTransform,
  normalized: Point,
  content: Rect,
): Point {
  const qx = content.x + clamp(finite(normalized.x, 0), 0, 1) * content.width;
  const qy = content.y + clamp(finite(normalized.y, 0), 0, 1) * content.height;
  const scale = finite(view.scale, MIN_VIDEO_ZOOM) || MIN_VIDEO_ZOOM;
  return { x: qx * scale + view.tx, y: qy * scale + view.ty };
}

/** Magnification of the magnifier PiP relative to the 1× fitted view. */
export function lensMagnification(scale: number): number {
  const current = clamp(
    finite(scale, MIN_VIDEO_ZOOM),
    MIN_VIDEO_ZOOM,
    MAX_VIDEO_ZOOM,
  );
  return Math.min(6, Math.max(2.5, current * 1.5));
}

/**
 * Largest 16:9 rectangle that fits inside the video frame after an 8px margin
 * on every side. Expressed as its width; the height follows from 16:9.
 */
export function maxLensWidth(viewport: Size): number {
  const width = Math.max(0, finite(viewport.width, 0));
  const height = Math.max(0, finite(viewport.height, 0));
  if (!width || !height) return 0;
  return Math.max(
    0,
    Math.min(
      width - LOUPE_FRAME_MARGIN * 2,
      (height - LOUPE_FRAME_MARGIN * 2) * LOUPE_ASPECT,
    ),
  );
}

/** Clamp a lens width to the 48px minimum and the 8px-inset frame maximum. */
export function clampLensWidth(width: number, viewport: Size): number {
  const maxWidth = maxLensWidth(viewport);
  if (!(maxWidth > 0)) return 0;
  const minWidth = Math.min(MIN_MAGNIFIER_WIDTH, maxWidth);
  return clamp(finite(width, minWidth), minWidth, maxWidth);
}

/**
 * Drag deltas from the bottom-right grip. Both axes contribute so horizontal
 * and diagonal drags feel natural; the aspect ratio stays locked at 16:9
 * because only the width changes and the result is clamped to the frame.
 */
export function resizeMagnifierWidth(
  startWidth: number,
  dx: number,
  dy: number,
  viewport: Size,
): number {
  const width = finite(startWidth, 0);
  const deltaX = finite(dx, 0);
  const deltaY = finite(dy, 0);
  return clampLensWidth(
    width + (deltaX + deltaY * LOUPE_ASPECT) / 2,
    viewport,
  );
}

/**
 * Pixel size of the rectangular magnifier PiP. With `customWidthRatio` null
 * the PC-configured small/medium/large preset is the base size; otherwise the
 * phone-local width ratio overrides the preset (still clamped to the frame).
 */
export function lensSize(
  viewport: Size,
  size: MagnifierSize = DEFAULT_MAGNIFIER_SIZE,
  customWidthRatio: number | null = null,
): Size {
  const width = Math.max(0, finite(viewport.width, 0));
  const height = Math.max(0, finite(viewport.height, 0));
  const minDim = Math.min(width, height);
  if (!Number.isFinite(minDim) || minDim <= 0) return { width: 0, height: 0 };
  if (!(maxLensWidth({ width, height }) > 0)) return { width: 0, height: 0 };
  const ratio = sanitizeMagnifierWidthRatio(customWidthRatio);
  const wanted =
    ratio !== null
      ? ratio * width
      : Math.max(
          MIN_MAGNIFIER_WIDTH,
          minDim * 0.66 * (MAGNIFIER_FACTORS[size] ?? 1),
        );
  const resultWidth = clampLensWidth(wanted, { width, height });
  return { width: resultWidth, height: resultWidth / LOUPE_ASPECT };
}

/**
 * Convert the legacy per-device multiplier (0.6–1.8 on top of the PC preset)
 * into the new width ratio for the current viewport. Returns null when there
 * is no legacy override to migrate.
 */
export function legacyMagnifierWidthRatio(
  viewport: Size,
  size: MagnifierSize = DEFAULT_MAGNIFIER_SIZE,
  legacyScale: unknown = 1,
): number | null {
  const scale = sanitizeLegacyMagnifierScale(legacyScale);
  if (Math.abs(scale - 1) < 0.001) return null;
  const width = Math.max(0, finite(viewport.width, 0));
  const height = Math.max(0, finite(viewport.height, 0));
  const minDim = Math.min(width, height);
  if (!(width > 0) || !(height > 0) || !(minDim > 0)) return null;
  const factor = MAGNIFIER_FACTORS[size] ?? 1;
  const legacyMax = Math.min(
    width - LOUPE_MARGIN * 2,
    (height - LOUPE_MARGIN * 2) * LOUPE_ASPECT,
    minDim * 1.55,
  );
  if (!(legacyMax > 0)) return null;
  const preferred = Math.max(
    MIN_MAGNIFIER_WIDTH * scale,
    minDim * 0.66 * factor * scale,
  );
  const legacyWidth = clamp(
    preferred,
    Math.min(64 * scale, legacyMax),
    legacyMax,
  );
  return sanitizeMagnifierWidthRatio(legacyWidth / width);
}

/**
 * Pick the stored phone override, falling back to a legacy `magnifierScale`
 * migration only when no new width ratio is present.
 */
export function migrateMagnifierWidthRatio(
  viewport: Size,
  size: MagnifierSize,
  storedWidthRatio: unknown,
  storedLegacyScale: unknown,
): number | null {
  const ratio = sanitizeMagnifierWidthRatio(storedWidthRatio);
  if (ratio !== null) return ratio;
  return legacyMagnifierWidthRatio(viewport, size, storedLegacyScale);
}

export interface GripTap {
  point: Point;
  at: number;
}

/** Detect the second tap of a double-tap on the grip without native dblclick. */
export function isGripDoubleTap(
  previous: GripTap | null,
  point: Point,
  now: number,
): boolean {
  if (!previous) return false;
  if (!Number.isFinite(now) || !Number.isFinite(previous.at)) return false;
  const elapsed = now - previous.at;
  if (elapsed < 0 || elapsed > GRIP_DOUBLE_TAP_MS) return false;
  const dx = finite(point.x, 0) - finite(previous.point.x, 0);
  const dy = finite(point.y, 0) - finite(previous.point.y, 0);
  return Math.hypot(dx, dy) <= GRIP_DOUBLE_TAP_DISTANCE;
}

/**
 * Source-pixel rectangle drawn into the magnifier PiP. It keeps the PiP's
 * aspect ratio and slides inside the video near edges so it never shows empty
 * space.
 */
export function lensSourceRect(
  center: Point,
  lens: Size,
  magnification: number,
  baseScale: number,
  video: Size,
): Rect {
  if (
    !Number.isFinite(lens.width) ||
    !Number.isFinite(lens.height) ||
    lens.width <= 0 ||
    lens.height <= 0 ||
    !Number.isFinite(magnification) ||
    magnification <= 0 ||
    !Number.isFinite(baseScale) ||
    baseScale <= 0 ||
    video.width <= 0 ||
    video.height <= 0
  ) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  const requestedWidth = lens.width / (magnification * baseScale);
  const requestedHeight = lens.height / (magnification * baseScale);
  const fit = Math.min(
    1,
    video.width / requestedWidth,
    video.height / requestedHeight,
  );
  const width = requestedWidth * fit;
  const height = requestedHeight * fit;
  return {
    x: clamp(center.x - width / 2, 0, Math.max(0, video.width - width)),
    y: clamp(center.y - height / 2, 0, Math.max(0, video.height - height)),
    width,
    height,
  };
}

function clampCenter(
  value: number,
  radius: number,
  limit: number,
  margin: number,
): number {
  const min = margin + radius;
  const max = limit - margin - radius;
  if (max < min) return limit / 2;
  return clamp(value, min, max);
}

/**
 * Place the rectangular PiP next to the finger, preferring above/below then
 * left/right. It stays inside the viewport and avoids sitting under the
 * finger whenever one of the four sides has room.
 */
export function lensPlacement(
  finger: Point,
  lens: Size,
  viewport: Size,
  gap = LOUPE_GAP,
  margin = LOUPE_MARGIN,
): Point {
  if (
    lens.width <= 0 ||
    lens.height <= 0 ||
    viewport.width <= 0 ||
    viewport.height <= 0
  ) {
    return { x: finger.x, y: finger.y };
  }
  const halfWidth = lens.width / 2;
  const halfHeight = lens.height / 2;
  const clampX = (x: number) =>
    clampCenter(x, halfWidth, viewport.width, margin);
  const clampY = (y: number) =>
    clampCenter(y, halfHeight, viewport.height, margin);
  const canFitWidth = viewport.width - margin * 2 >= lens.width;
  const canFitHeight = viewport.height - margin * 2 >= lens.height;

  const above = finger.y - gap - halfHeight;
  if (canFitHeight && above - halfHeight >= margin) {
    return { x: clampX(finger.x), y: above };
  }
  const below = finger.y + gap + halfHeight;
  if (canFitHeight && below + halfHeight <= viewport.height - margin) {
    return { x: clampX(finger.x), y: below };
  }
  const right = finger.x + gap + halfWidth;
  if (canFitWidth && right + halfWidth <= viewport.width - margin) {
    return { x: right, y: clampY(finger.y) };
  }
  const left = finger.x - gap - halfWidth;
  if (canFitWidth && left - halfWidth >= margin) {
    return { x: left, y: clampY(finger.y) };
  }

  // No side has room (very small viewport): use the side with the most space
  // and clamp the result inside the viewport.
  const spaces: Array<{ side: "above" | "below" | "left" | "right"; room: number }> = [
    { side: "above", room: finger.y - margin },
    { side: "below", room: viewport.height - margin - finger.y },
    { side: "left", room: finger.x - margin },
    { side: "right", room: viewport.width - margin - finger.x },
  ];
  spaces.sort((a, b) => b.room - a.room);
  switch (spaces[0].side) {
    case "above":
      return {
        x: clampX(finger.x),
        y: clampY(finger.y - gap - halfHeight),
      };
    case "below":
      return {
        x: clampX(finger.x),
        y: clampY(finger.y + gap + halfHeight),
      };
    case "left":
      return {
        x: clampX(finger.x - gap - halfWidth),
        y: clampY(finger.y),
      };
    default:
      return {
        x: clampX(finger.x + gap + halfWidth),
        y: clampY(finger.y),
      };
  }
}

/**
 * Center the PiP on the pointer (PC cursor mode), shifting it inward only
 * when needed to keep the whole rectangle inside the viewport.
 */
export function lensCenteredPlacement(
  point: Point,
  lens: Size,
  viewport: Size,
  margin = LOUPE_MARGIN,
): Point {
  if (
    lens.width <= 0 ||
    lens.height <= 0 ||
    viewport.width <= 0 ||
    viewport.height <= 0
  ) {
    return { x: point.x, y: point.y };
  }
  return {
    x: clampCenter(point.x, lens.width / 2, viewport.width, margin),
    y: clampCenter(point.y, lens.height / 2, viewport.height, margin),
  };
}

export interface PointerResult {
  view: ViewTransform;
  /** True when the pointerup completed a double tap. */
  doubleTap: boolean;
}

/**
 * DOM-free pointer gesture state for the viewer. It owns the view transform
 * and the single-finger loupe point; the component only feeds pointer events
 * and layout dimensions in.
 */
export class VideoViewController {
  private viewport: Size = { width: 0, height: 0 };
  private video: Size = { width: 0, height: 0 };
  private contentRect: Rect = { x: 0, y: 0, width: 0, height: 0 };
  private transform: ViewTransform = { ...ZERO_VIEW };
  private pointers = new Map<number, Point>();
  private gesture: "idle" | "single" | "pinch" | "ignore" = "idle";
  private singleStart: Point | null = null;
  private singleStartView: ViewTransform | null = null;
  private singleMoved = 0;
  private pinchStartView: ViewTransform | null = null;
  private pinchStartDistance = 0;
  private pinchStartMid: Point = { x: 0, y: 0 };
  private lastTapAt = 0;
  private lastTapPoint: Point | null = null;
  private loupePoint: Point | null = null;

  get view(): ViewTransform {
    return this.transform;
  }

  get content(): Rect {
    return this.contentRect;
  }

  get viewportSize(): Size {
    return this.viewport;
  }

  get videoSize(): Size {
    return this.video;
  }

  get loupe(): Point | null {
    return this.loupePoint;
  }

  get hasPointers(): boolean {
    return this.pointers.size > 0;
  }

  isTracking(id: number): boolean {
    return this.pointers.has(id);
  }

  get hasSinglePointer(): boolean {
    return this.gesture === "single" && this.pointers.size === 1;
  }

  setLayout(viewport: Size, video: Size): void {
    this.viewport = {
      width: Math.max(0, finite(viewport.width, 0)),
      height: Math.max(0, finite(viewport.height, 0)),
    };
    this.video = {
      width: Math.max(0, finite(video.width, 0)),
      height: Math.max(0, finite(video.height, 0)),
    };
    this.contentRect = fitContain(this.viewport, this.video);
    this.transform = clampView(this.transform, this.contentRect, this.viewport);
    if (this.loupePoint) {
      const point = this.loupePoint;
      if (!this.sourcePoint(point)) this.loupePoint = null;
    }
  }

  reset(): void {
    this.pointers.clear();
    this.gesture = "idle";
    this.singleStart = null;
    this.singleStartView = null;
    this.singleMoved = 0;
    this.pinchStartView = null;
    this.pinchStartDistance = 0;
    this.lastTapAt = 0;
    this.lastTapPoint = null;
    this.loupePoint = null;
    this.transform = clampView(
      { ...ZERO_VIEW },
      this.contentRect,
      this.viewport,
    );
  }

  sourcePoint(point: Point): Point | null {
    return toSourcePoint(this.transform, point, this.contentRect, this.video);
  }

  pointerDown(id: number, point: Point, _now: number): ViewTransform {
    this.pointers.set(id, point);
    if (this.pointers.size === 1) {
      this.gesture = "single";
      this.singleStart = point;
      this.singleStartView = this.transform;
      this.singleMoved = 0;
      this.loupePoint = null;
    } else if (this.pointers.size === 2) {
      this.lastTapAt = 0;
      this.lastTapPoint = null;
      const pair = this.firstTwoPointers();
      if (pair) {
        this.gesture = "pinch";
        this.pinchStartView = this.transform;
        this.pinchStartDistance = distance(pair[0], pair[1]);
        this.pinchStartMid = midpoint(pair[0], pair[1]);
        this.loupePoint = null;
      }
    } else {
      this.gesture = "ignore";
      this.loupePoint = null;
    }
    return this.transform;
  }

  pointerMove(id: number, point: Point, _now: number): ViewTransform {
    if (!this.pointers.has(id)) return this.transform;
    this.pointers.set(id, point);

    if (this.gesture === "single" && this.pointers.size === 1 && this.singleStart) {
      const moved = distance(this.singleStart, point);
      this.singleMoved = Math.max(this.singleMoved, moved);
      if (this.singleMoved > PAN_SLOP) {
        if (this.singleStartView && this.transform.scale > 1.0001) {
          this.transform = panView(
            this.singleStartView,
            this.singleStart,
            point,
            this.contentRect,
            this.viewport,
          );
        }
        this.setLoupe(point);
      }
      return this.transform;
    }

    if (this.gesture === "pinch" && this.pointers.size >= 2) {
      const pair = this.firstTwoPointers();
      if (pair && this.pinchStartView) {
        const currentDistance = distance(pair[0], pair[1]);
        const currentMid = midpoint(pair[0], pair[1]);
        if (this.pinchStartDistance > 0) {
          const scale =
            this.pinchStartView.scale * (currentDistance / this.pinchStartDistance);
          this.transform = pinchView(
            this.pinchStartView,
            this.pinchStartMid,
            currentMid,
            scale,
            this.contentRect,
            this.viewport,
          );
        }
      }
      this.loupePoint = null;
    }
    return this.transform;
  }

  pointerUp(id: number, point: Point, now: number): PointerResult {
    const wasSingle = this.gesture === "single" && this.pointers.size === 1;
    this.pointers.delete(id);
    this.loupePoint = null;

    let doubleTap = false;
    if (wasSingle) {
      if (this.singleMoved <= PAN_SLOP) {
        if (
          this.lastTapPoint &&
          now - this.lastTapAt <= DOUBLE_TAP_MS &&
          distance(point, this.lastTapPoint) <= DOUBLE_TAP_DISTANCE
        ) {
          doubleTap = true;
          this.lastTapPoint = null;
          this.lastTapAt = 0;
          if (this.transform.scale > 1.01) {
            this.transform = clampView(
              { ...ZERO_VIEW },
              this.contentRect,
              this.viewport,
            );
          } else {
            this.transform = zoomView(
              this.transform,
              DOUBLE_TAP_ZOOM,
              point,
              this.contentRect,
              this.viewport,
            );
          }
        } else {
          this.lastTapAt = now;
          this.lastTapPoint = point;
        }
      } else {
        this.lastTapPoint = null;
        this.lastTapAt = 0;
      }
    }

    if (this.pointers.size === 0) {
      this.gesture = "idle";
      this.singleStart = null;
      this.singleStartView = null;
      this.singleMoved = 0;
      this.pinchStartView = null;
      this.pinchStartDistance = 0;
    } else if (this.gesture === "pinch" || this.gesture === "ignore") {
      // A remaining finger after a pinch must not jump into a pan.
      this.gesture = "ignore";
    }
    return { view: this.transform, doubleTap };
  }

  pointerCancel(id: number): ViewTransform {
    this.pointers.delete(id);
    this.loupePoint = null;
    if (this.pointers.size === 0) {
      this.gesture = "idle";
      this.singleStart = null;
      this.singleStartView = null;
      this.singleMoved = 0;
      this.pinchStartView = null;
      this.pinchStartDistance = 0;
    } else {
      this.gesture = "ignore";
    }
    return this.transform;
  }

  /** Show the loupe at the current single finger after a short hold. */
  showLoupe(): Point | null {
    if (this.gesture !== "single" || this.pointers.size !== 1) return null;
    const first = this.pointers.values().next();
    if (first.done) return null;
    this.setLoupe(first.value);
    return this.loupePoint;
  }

  hideLoupe(): void {
    this.loupePoint = null;
  }

  zoomByWheel(deltaY: number, anchor: Point): ViewTransform {
    const factor = Math.exp(-finite(deltaY, 0) * 0.002);
    this.transform = zoomView(
      this.transform,
      this.transform.scale * factor,
      anchor,
      this.contentRect,
      this.viewport,
    );
    return this.transform;
  }

  private setLoupe(point: Point): void {
    this.loupePoint = this.sourcePoint(point) ? point : null;
  }

  private firstTwoPointers(): [Point, Point] | null {
    const iterator = this.pointers.values();
    const first = iterator.next();
    const second = iterator.next();
    if (first.done || second.done) return null;
    return [first.value, second.value];
  }
}

function distance(a: Point, b: Point): number {
  return Math.hypot(a.x - b.x, a.y - b.y);
}

function midpoint(a: Point, b: Point): Point {
  return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
}
