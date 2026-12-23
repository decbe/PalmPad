<script lang="ts">
  import { onMount, tick, untrack } from "svelte";

  import type { RtcPhase } from "../lib/rtcSession";
  import { closeVideo, toggleVideo } from "../lib/app/rtcMedia.js";
  import {
    GRIP_TAP_SLOP,
    fitContain,
    fromSourcePoint,
    isGripDoubleTap,
    legacyMagnifierWidthRatio,
    lensCenteredPlacement,
    lensMagnification,
    lensPlacement,
    lensSize,
    lensSourceRect,
    resizeMagnifierWidth,
    sanitizeLegacyMagnifierScale,
    sanitizeMagnifierWidthRatio,
    toSourcePoint,
    type GripTap,
    type MagnifierSize,
    type Point,
    type Rect,
    type Size,
    type VideoCursor,
    type ViewTransform,
  } from "../lib/videoView";

  interface FingerPoint {
    x: number;
    y: number;
    show: boolean;
    two: boolean;
  }

  interface Props {
    stream: MediaStream | null;
    /** Direct-render WS surface (canvas or <video>). RTC keeps using `stream`. */
    surface?: HTMLCanvasElement | HTMLVideoElement | null;
    surfaceSize?: { width: number; height: number } | null;
    phase: RtcPhase;
    detail: string;
    magnifierSize: MagnifierSize;
    /** Phone-local custom width ratio; null means use the PC preset. */
    magnifierWidthRatio: number | null;
    /** Legacy phone-local multiplier, migrated once when no ratio is stored. */
    legacyMagnifierScale?: number;
    cursor: VideoCursor | null;
    cursorAvailable: boolean;
    mode: "off" | "finger" | "pointer";
    finger: FingerPoint;
    onFrameBottom: (bottom: number) => void;
    onMagnifierWidthRatio: (ratio: number | null) => void;
    /** Notifies the pad to suspend/resume while the grip is dragged. */
    onResizeStateChange?: (resizing: boolean) => void;
  }

  let {
    stream,
    surface = null,
    surfaceSize = null,
    phase,
    detail,
    magnifierSize,
    magnifierWidthRatio,
    legacyMagnifierScale = 1,
    cursor,
    cursorAvailable,
    mode,
    finger,
    onFrameBottom,
    onMagnifierWidthRatio,
    onResizeStateChange,
  }: Props = $props();

  type LoupeMode = "finger" | "pointer";

  interface VideoFrameCallbacks {
    requestVideoFrameCallback?: (callback: (now: number) => void) => number;
    cancelVideoFrameCallback?: (handle: number) => void;
  }

  const LOUPE_HOLD_MS = 140;
  // Keep the loupe on screen briefly after a resize so the user sees the
  // result even though the resizing finger was not the one holding the pad.
  const RESIZE_HOLD_MS = 900;
  // The video is fitted with `object-fit: contain` and never transformed, so
  // the viewport-to-source mapping uses the identity transform.
  const IDENTITY_VIEW: ViewTransform = { scale: 1, tx: 0, ty: 0 };

  let videoEl = $state<HTMLVideoElement | undefined>(undefined);
  let stageEl = $state<HTMLElement | undefined>(undefined);
  let frameEl = $state<HTMLElement | undefined>(undefined);
  let canvasEl = $state<HTMLCanvasElement | undefined>(undefined);
  let loupeShellEl = $state<HTMLElement | undefined>(undefined);

  let aspect = $state(16 / 9);

  let frameRect = { left: 0, top: 0, width: 0, height: 0 };
  let contentRect: Rect = { x: 0, y: 0, width: 0, height: 0 };
  let loupeSize: Size = { width: 0, height: 0 };
  let loupeVisible = $state(false);
  let loupePoint: Point | null = null;
  let loupeMode: LoupeMode | null = null;
  let drawRaf = 0;
  let frameCallback: number | null = null;
  let frameCallbackKind: "video" | "raf" | null = null;
  let loopRunning = false;
  let lastFallbackDraw = 0;
  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let releaseTimer: ReturnType<typeof setTimeout> | null = null;
  let lastReportedBottom = -1;

  // Device-local magnification width ratio, edited by the corner grip. It is
  // seeded from prefs and written back only when the drag ends.
  let currentRatio = $state<number | null>(null);
  let legacyMigrationDone = false;
  let resizing = $state(false);
  let resizePointerId: number | null = null;
  let resizeStartWidth = 0;
  let resizeStartX = 0;
  let resizeStartY = 0;
  let resizeMoved = 0;
  let resizeAnchor: Point | null = null;
  let loupeLeft = 0;
  let loupeTop = 0;
  let lastGripTap: GripTap | null = null;

  function clampValue(value: number, min: number, max: number): number {
    return Math.max(min, Math.min(max, value));
  }

  function viewportNow(): Size {
    return { width: frameRect.width, height: frameRect.height };
  }

  function surfaceSizeNow(): Size {
    if (surface) {
      const width =
        surface instanceof HTMLCanvasElement ? surface.width : surface.videoWidth;
      const height =
        surface instanceof HTMLCanvasElement ? surface.height : surface.videoHeight;
      if (width > 0 && height > 0) return { width, height };
    }
    return { width: 0, height: 0 };
  }

  function videoSize(): Size {
    if (surface) return surfaceSizeNow();
    const video = videoEl;
    if (!video || video.videoWidth <= 0 || video.videoHeight <= 0) {
      return { width: 0, height: 0 };
    }
    return { width: video.videoWidth, height: video.videoHeight };
  }

  function clearHoldTimer(): void {
    if (!holdTimer) return;
    clearTimeout(holdTimer);
    holdTimer = null;
  }

  function clearReleaseTimer(): void {
    if (!releaseTimer) return;
    clearTimeout(releaseTimer);
    releaseTimer = null;
  }

  function resolveLegacyRatio(): void {
    if (legacyMigrationDone) return;
    const incoming = sanitizeMagnifierWidthRatio(magnifierWidthRatio);
    if (incoming !== null) {
      currentRatio = incoming;
      legacyMigrationDone = true;
      return;
    }
    if (currentRatio !== null) {
      legacyMigrationDone = true;
      return;
    }
    const legacy = sanitizeLegacyMagnifierScale(legacyMagnifierScale);
    if (Math.abs(legacy - 1) < 0.001) {
      legacyMigrationDone = true;
      return;
    }
    if (!(frameRect.width > 0) || !(frameRect.height > 0)) return;
    const migrated = legacyMagnifierWidthRatio(
      viewportNow(),
      magnifierSize,
      legacy,
    );
    legacyMigrationDone = true;
    if (migrated === null) return;
    currentRatio = migrated;
    onMagnifierWidthRatio(migrated);
  }

  function prepareLoupe(viewport: Size): void {
    const size = lensSize(viewport, magnifierSize, currentRatio);
    loupeSize = size;
    const shell = loupeShellEl;
    if (!shell) return;
    if (size.width <= 0 || size.height <= 0) {
      shell.style.display = "none";
      return;
    }
    shell.style.display = "block";
    shell.style.width = `${size.width}px`;
    shell.style.height = `${size.height}px`;
    const canvas = canvasEl;
    if (!canvas) return;
    const dpr = Math.min(3, window.devicePixelRatio || 1);
    const backingWidth = Math.max(1, Math.round(size.width * dpr));
    const backingHeight = Math.max(1, Math.round(size.height * dpr));
    if (canvas.width !== backingWidth || canvas.height !== backingHeight) {
      canvas.width = backingWidth;
      canvas.height = backingHeight;
    }
    canvas.style.width = "100%";
    canvas.style.height = "100%";
  }

  function measure(): void {
    const frame = frameEl;
    if (!frame) return;
    const rect = frame.getBoundingClientRect();
    frameRect = {
      left: rect.left,
      top: rect.top,
      width: rect.width,
      height: rect.height,
    };
    const viewport = { width: rect.width, height: rect.height };
    contentRect = fitContain(viewport, videoSize());
    resolveLegacyRatio();
    prepareLoupe(viewport);
    // The pad paints a transparent band up to the frame bottom so the touch
    // surface can sit above the picture without dimming it.
    if (Math.abs(rect.bottom - lastReportedBottom) > 0.5) {
      lastReportedBottom = rect.bottom;
      onFrameBottom(rect.bottom);
    }
    if (loupeVisible) updateLoupePosition();
  }

  function hideLoupe(): void {
    if (resizing) return;
    clearReleaseTimer();
    loupeVisible = false;
    loupePoint = null;
    loupeMode = null;
    if (loupeShellEl) loupeShellEl.style.opacity = "0";
    stopLoupeLoop();
    if (drawRaf) {
      cancelAnimationFrame(drawRaf);
      drawRaf = 0;
    }
  }

  function showLoupe(point: Point, source: LoupeMode): void {
    if (
      phase !== "playing" ||
      !toSourcePoint(IDENTITY_VIEW, point, contentRect, videoSize())
    ) {
      if (loupeMode === source) hideLoupe();
      return;
    }
    loupePoint = point;
    loupeMode = source;
    clearReleaseTimer();
    updateLoupePosition();
  }

  function updateLoupePosition(): void {
    const shell = loupeShellEl;
    const point = loupePoint;
    if (
      !shell ||
      !point ||
      !loupeMode ||
      loupeSize.width <= 0 ||
      loupeSize.height <= 0
    ) {
      hideLoupe();
      return;
    }
    if (!toSourcePoint(IDENTITY_VIEW, point, contentRect, videoSize())) {
      hideLoupe();
      return;
    }
    const viewport = { width: frameRect.width, height: frameRect.height };
    let left: number;
    let top: number;
    if (resizing && resizeAnchor) {
      // Anchor the top-left corner while the bottom-right grip moves so the
      // lens grows/shrinks from the corner instead of jumping to a new side.
      left = clampValue(
        resizeAnchor.x,
        0,
        Math.max(0, viewport.width - loupeSize.width),
      );
      top = clampValue(
        resizeAnchor.y,
        0,
        Math.max(0, viewport.height - loupeSize.height),
      );
    } else {
      const center =
        loupeMode === "pointer"
          ? lensCenteredPlacement(point, loupeSize, viewport)
          : lensPlacement(point, loupeSize, viewport);
      left = center.x - loupeSize.width / 2;
      top = center.y - loupeSize.height / 2;
    }
    loupeLeft = left;
    loupeTop = top;
    shell.style.transform = `translate3d(${left.toFixed(2)}px, ${top.toFixed(2)}px, 0)`;
    if (!loupeVisible) {
      loupeVisible = true;
      shell.style.opacity = "1";
      startLoupeLoop();
    }
    requestDraw();
  }

  function gripDown(event: PointerEvent): void {
    if (event.pointerType === "mouse" && event.button !== 0) return;
    if (!loupeVisible) return;
    event.preventDefault();
    event.stopPropagation();
    const target = event.currentTarget as HTMLElement | null;
    target?.setPointerCapture?.(event.pointerId);
    resizePointerId = event.pointerId;
    clearHoldTimer();
    clearReleaseTimer();
    resizeStartWidth = loupeSize.width;
    resizeStartX = event.clientX;
    resizeStartY = event.clientY;
    resizeMoved = 0;
    resizeAnchor = { x: loupeLeft, y: loupeTop };
    resizing = true;
    // Suspend the whole touchpad as soon as the grip drag begins: any finger
    // already holding the pad and any other finger touching it stop sending
    // input to the computer until the grip is released.
    onResizeStateChange?.(true);
  }

  function gripMove(event: PointerEvent): void {
    if (!resizing || event.pointerId !== resizePointerId) return;
    event.preventDefault();
    event.stopPropagation();
    const dx = event.clientX - resizeStartX;
    const dy = event.clientY - resizeStartY;
    resizeMoved = Math.max(resizeMoved, Math.hypot(dx, dy));
    const viewport = viewportNow();
    if (!(viewport.width > 0) || !(viewport.height > 0)) return;
    const nextWidth = resizeMagnifierWidth(
      resizeStartWidth,
      dx,
      dy,
      viewport,
    );
    if (!(nextWidth > 0)) return;
    const nextRatio = sanitizeMagnifierWidthRatio(nextWidth / viewport.width);
    if (nextRatio === null) return;
    if (currentRatio !== null && Math.abs(nextRatio - currentRatio) < 0.0001) {
      return;
    }
    currentRatio = nextRatio;
    prepareLoupe(viewport);
    updateLoupePosition();
  }

  function applyResetMagnifier(): void {
    legacyMigrationDone = true;
    currentRatio = null;
    lastGripTap = null;
    prepareLoupe(viewportNow());
    onMagnifierWidthRatio(null);
  }

  function gripUp(event: PointerEvent): void {
    if (!resizing || event.pointerId !== resizePointerId) return;
    event.preventDefault();
    event.stopPropagation();
    const target = event.currentTarget as HTMLElement | null;
    target?.releasePointerCapture?.(event.pointerId);
    const wasTap =
      event.type === "pointerup" && resizeMoved <= GRIP_TAP_SLOP;
    let reset = false;
    if (wasTap) {
      const now = event.timeStamp;
      const point = { x: event.clientX, y: event.clientY };
      reset = isGripDoubleTap(lastGripTap, point, now);
      lastGripTap = reset ? null : { point, at: now };
    } else {
      lastGripTap = null;
    }
    resizing = false;
    resizePointerId = null;
    resizeAnchor = null;
    onResizeStateChange?.(false);
    if (reset) {
      applyResetMagnifier();
      if (loupeVisible) updateLoupePosition();
    } else {
      onMagnifierWidthRatio(currentRatio);
    }
    if (!loupeVisible) return;
    if (loupeMode === "pointer") {
      // Resume following the PC cursor after the frozen drag.
      updatePointerLoupe();
      return;
    }
    // The resizing finger is not the finger holding the pad; keep the lens
    // visible briefly so the new size can be judged before it disappears.
    clearReleaseTimer();
    releaseTimer = setTimeout(() => {
      releaseTimer = null;
      hideLoupe();
    }, RESIZE_HOLD_MS);
  }

  function resetMagnifier(event: Event): void {
    event.preventDefault();
    event.stopPropagation();
    clearHoldTimer();
    applyResetMagnifier();
    if (loupeVisible) updateLoupePosition();
  }

  function requestDraw(): void {
    if (!loupeVisible || drawRaf) return;
    drawRaf = requestAnimationFrame(() => {
      drawRaf = 0;
      drawLoupe();
    });
  }

  function drawLoupe(): void {
    if (!loupeVisible || !loupePoint) return;
    const canvas = canvasEl;
    const active = surface ?? videoEl;
    const size = videoSize();
    if (
      !canvas ||
      !active ||
      size.width <= 0 ||
      size.height <= 0 ||
      loupeSize.width <= 0 ||
      loupeSize.height <= 0
    ) {
      return;
    }
    if (!surface && videoEl && videoEl.readyState < 2) return;
    const sourcePoint = toSourcePoint(IDENTITY_VIEW, loupePoint, contentRect, size);
    if (!sourcePoint) {
      hideLoupe();
      return;
    }
    const baseScale = contentRect.width / size.width;
    if (!(baseScale > 0)) return;
    const src = lensSourceRect(
      sourcePoint,
      loupeSize,
      lensMagnification(IDENTITY_VIEW.scale),
      baseScale,
      size,
    );
    if (src.width <= 0 || src.height <= 0) return;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    context.imageSmoothingEnabled = true;
    context.imageSmoothingQuality = "high";
    try {
      context.drawImage(
        active as CanvasImageSource,
        src.x,
        src.y,
        src.width,
        src.height,
        0,
        0,
        canvas.width,
        canvas.height,
      );
    } catch {
      // The active source can briefly have no decodable frame during a
      // reconnect; the next frame callback will try again.
    }
  }

  function startLoupeLoop(): void {
    if (loopRunning || !loupeVisible) return;
    const active = surface ?? videoEl;
    if (!active) return;
    loopRunning = true;
    // requestVideoFrameCallback only applies to <video>; canvas sources use rAF.
    const withCallbacks = active as unknown as VideoFrameCallbacks;
    if (surface === null && videoEl && typeof withCallbacks.requestVideoFrameCallback === "function") {
      const tick = () => {
        if (!loopRunning) return;
        requestDraw();
        frameCallback = withCallbacks.requestVideoFrameCallback!(tick);
        frameCallbackKind = "video";
      };
      frameCallback = withCallbacks.requestVideoFrameCallback(tick);
      frameCallbackKind = "video";
      return;
    }
    const tick = (now: number) => {
      if (!loopRunning) return;
      if (now - lastFallbackDraw >= 33) {
        lastFallbackDraw = now;
        requestDraw();
      }
      frameCallback = requestAnimationFrame(tick);
      frameCallbackKind = "raf";
    };
    frameCallback = requestAnimationFrame(tick);
    frameCallbackKind = "raf";
  }

  function stopLoupeLoop(): void {
    loopRunning = false;
    if (frameCallback === null) return;
    if (frameCallbackKind === "video") {
      const withCallbacks = (surface ?? videoEl) as unknown as VideoFrameCallbacks | undefined;
      withCallbacks?.cancelVideoFrameCallback?.(frameCallback);
    } else {
      cancelAnimationFrame(frameCallback);
    }
    frameCallback = null;
    frameCallbackKind = null;
  }

  function localPoint(point: Point): Point {
    return { x: point.x - frameRect.left, y: point.y - frameRect.top };
  }

  function fingerLocalPoint(): Point | null {
    if (!finger.show || finger.two) return null;
    return localPoint({ x: finger.x, y: finger.y });
  }

  function syncFingerLoupe(): void {
    if (resizing) return;
    if (!finger.show || finger.two || mode !== "finger" || phase !== "playing") {
      clearHoldTimer();
      if (loupeMode === "finger") hideLoupe();
      return;
    }
    const point = fingerLocalPoint();
    if (!point) return;
    if (loupeVisible && loupeMode === "finger") {
      showLoupe(point, "finger");
      return;
    }
    if (!holdTimer) {
      holdTimer = setTimeout(() => {
        holdTimer = null;
        const current = fingerLocalPoint();
        if (current) showLoupe(current, "finger");
      }, LOUPE_HOLD_MS);
    }
  }

  function updatePointerLoupe(): void {
    if (resizing) return;
    if (
      mode !== "pointer" ||
      phase !== "playing" ||
      !cursorAvailable ||
      !cursor ||
      !cursor.visible
    ) {
      if (loupeMode === "pointer") hideLoupe();
      return;
    }
    if (contentRect.width <= 0 || contentRect.height <= 0) {
      if (loupeMode === "pointer") hideLoupe();
      return;
    }
    const point = fromSourcePoint(
      IDENTITY_VIEW,
      { x: cursor.x, y: cursor.y },
      contentRect,
    );
    if (
      point.x < 0 ||
      point.y < 0 ||
      point.x > frameRect.width ||
      point.y > frameRect.height
    ) {
      if (loupeMode === "pointer") hideLoupe();
      return;
    }
    showLoupe(point, "pointer");
  }

  async function updateVideoAspect(): Promise<void> {
    const size = videoSize();
    if (size.width <= 0 || size.height <= 0) return;
    aspect = size.width / size.height;
    await tick();
    measure();
  }

  $effect(() => {
    const stage = stageEl;
    const video = videoEl;
    const media = stream;
    const direct = surface;
    if (!stage) return;
    // Mount/move the direct surface into the visible stage. VideoViewer owns
    // placement; WsVideoController only creates and cleans up the element.
    if (direct && direct.parentNode !== stage) stage.appendChild(direct);
    for (const child of Array.from(stage.children)) {
      if (child !== direct && child !== video) stage.removeChild(child);
    }
    if (video) {
      video.style.display = direct ? "none" : "block";
      if (video.srcObject !== media) video.srcObject = media;
      if (!direct && media) {
        void video.play().catch(() => {
          // Muted autoplay should be allowed; a reconnect may retry on the
          // next loadedmetadata/play event.
        });
      }
    }
    if (direct instanceof HTMLVideoElement) {
      void direct.play().catch(() => {
        // Autoplay may need a user gesture; the WS controller retries too.
      });
    }
    untrack(() => {
      hideLoupe();
      void updateVideoAspect();
    });
  });

  $effect(() => {
    if (phase !== "playing") {
      untrack(() => hideLoupe());
    }
  });

  $effect(() => {
    const active =
      finger.show &&
      !finger.two &&
      finger.x >= 0 &&
      finger.y >= 0 &&
      mode === "finger" &&
      phase === "playing";
    untrack(() => {
      if (!active) {
        clearHoldTimer();
        if (!resizing && loupeMode === "finger") hideLoupe();
        return;
      }
      syncFingerLoupe();
    });
  });

  $effect(() => {
    const point = cursor;
    const available = cursorAvailable;
    const currentMode = mode;
    const currentPhase = phase;
    untrack(() => {
      if (currentMode !== "pointer") {
        if (!resizing && loupeMode === "pointer") hideLoupe();
        return;
      }
      if (!available || !point || !point.visible || currentPhase !== "playing") {
        if (!resizing && loupeMode === "pointer") hideLoupe();
        return;
      }
      updatePointerLoupe();
    });
  });

  $effect(() => {
    const size = surfaceSize;
    if (size) untrack(() => void updateVideoAspect());
  });

  $effect(() => {
    const size = magnifierSize;
    if (size) untrack(() => measure());
  });

  // Follow prefs changes made elsewhere (or restored from storage) without
  // fighting an in-progress drag.
  $effect(() => {
    const incoming = sanitizeMagnifierWidthRatio(magnifierWidthRatio);
    const legacy = sanitizeLegacyMagnifierScale(legacyMagnifierScale);
    untrack(() => {
      if (resizing) return;
      if (incoming !== null) {
        legacyMigrationDone = true;
        if (currentRatio === null || Math.abs(incoming - currentRatio) > 0.0001) {
          currentRatio = incoming;
          prepareLoupe(viewportNow());
          if (loupeVisible) updateLoupePosition();
        }
        return;
      }
      if (Math.abs(legacy - 1) > 0.001 && currentRatio === null) {
        legacyMigrationDone = false;
        resolveLegacyRatio();
        prepareLoupe(viewportNow());
        if (loupeVisible) updateLoupePosition();
        return;
      }
      if (currentRatio !== null && Math.abs(legacy - 1) < 0.001) {
        // Custom override cleared outside the grip (reset / migrated away).
        legacyMigrationDone = true;
        currentRatio = null;
        prepareLoupe(viewportNow());
        if (loupeVisible) updateLoupePosition();
      }
    });
  });

  $effect(() => {
    const frame = frameEl;
    if (!frame) return;
    const observer = new ResizeObserver(() => untrack(() => measure()));
    observer.observe(frame);
    untrack(() => measure());
    return () => observer.disconnect();
  });

  // The frame and canvas can bind in a later flush; apply the current layout
  // once both are present.
  $effect(() => {
    if (frameEl && canvasEl && loupeShellEl) untrack(() => measure());
  });

  onMount(() => {
    const onVisibility = () => {
      if (document.hidden) stopLoupeLoop();
      else if (loupeVisible) startLoupeLoop();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      clearHoldTimer();
      clearReleaseTimer();
      if (resizing) {
        resizing = false;
        resizePointerId = null;
        resizeAnchor = null;
        onResizeStateChange?.(false);
      }
      hideLoupe();
    };
  });

  async function retryVideo(): Promise<void> {
    closeVideo();
    await toggleVideo();
  }
</script>

<section class="video-backdrop" aria-label="屏幕画面">
  <div class="video-frame" class:waiting={phase !== "playing"} bind:this={frameEl} style={`aspect-ratio:${aspect}`}>
    {#if phase !== "playing"}
      <div class="video-skeleton" aria-hidden="true"><span></span></div>
    {/if}
    <div class="video-stage" bind:this={stageEl}>
      <video
        bind:this={videoEl}
        autoplay
        playsinline
        muted
        onloadedmetadata={() => void updateVideoAspect()}
        onresize={() => void updateVideoAspect()}
      ></video>
    </div>
    <div class="video-loupe-shell" bind:this={loupeShellEl} aria-hidden="true">
      <canvas class="video-loupe" bind:this={canvasEl}></canvas>
      {#if loupeVisible}
        <button
          type="button"
          class="video-loupe-grip"
          class:resizing
          aria-label="拖动调整放大镜大小，双击恢复默认"
          title="拖动调整大小 · 双击恢复默认"
          onpointerdown={gripDown}
          onpointermove={gripMove}
          onpointerup={gripUp}
          onpointercancel={gripUp}
          ondblclick={resetMagnifier}
          onclick={(event) => {
            event.preventDefault();
            event.stopPropagation();
          }}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M10 4 4 10M4 4v6h6" />
            <path d="m14 20 6-6M20 14v6h-6" />
          </svg>
        </button>
      {/if}
    </div>
    {#if phase !== "playing"}
      <div class="video-status" class:failed={phase === "failed"} role="status">
        {#if phase === "failed"}
          <span class="video-status-text">{detail || "屏幕连接失败"}</span>
          <span class="video-status-hint">请确认电脑端已开启屏幕共享，然后重试</span>
          <button type="button" class="video-retry-btn" onclick={() => void retryVideo()}>重试</button>
        {:else}
          <span class="video-status-text">正在连接屏幕…</span>
        {/if}
      </div>
    {/if}
  </div>
</section>
