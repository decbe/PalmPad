<script lang="ts">
  import { onMount, tick, untrack } from "svelte";

  import type { RtcPhase } from "../lib/rtcSession";
  import {
    fitContain,
    fromSourcePoint,
    lensCenteredPlacement,
    lensMagnification,
    lensPlacement,
    lensSize,
    lensSourceRect,
    toSourcePoint,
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
    phase: RtcPhase;
    detail: string;
    magnifierSize: MagnifierSize;
    cursor: VideoCursor | null;
    cursorAvailable: boolean;
    mode: "off" | "finger" | "pointer";
    finger: FingerPoint;
    onFrameBottom: (bottom: number) => void;
  }

  let {
    stream,
    phase,
    detail,
    magnifierSize,
    cursor,
    cursorAvailable,
    mode,
    finger,
    onFrameBottom,
  }: Props = $props();

  type LoupeMode = "finger" | "pointer";

  interface VideoFrameCallbacks {
    requestVideoFrameCallback?: (callback: (now: number) => void) => number;
    cancelVideoFrameCallback?: (handle: number) => void;
  }

  const LOUPE_HOLD_MS = 140;
  // The video is fitted with `object-fit: contain` and never transformed, so
  // the viewport-to-source mapping uses the identity transform.
  const IDENTITY_VIEW: ViewTransform = { scale: 1, tx: 0, ty: 0 };

  let videoEl = $state<HTMLVideoElement | undefined>(undefined);
  let frameEl = $state<HTMLElement | undefined>(undefined);
  let canvasEl = $state<HTMLCanvasElement | undefined>(undefined);

  let aspect = $state(16 / 9);

  let frameRect = { left: 0, top: 0, width: 0, height: 0 };
  let contentRect: Rect = { x: 0, y: 0, width: 0, height: 0 };
  let loupeSize: Size = { width: 0, height: 0 };
  let loupeVisible = false;
  let loupePoint: Point | null = null;
  let loupeMode: LoupeMode | null = null;
  let drawRaf = 0;
  let frameCallback: number | null = null;
  let frameCallbackKind: "video" | "raf" | null = null;
  let loopRunning = false;
  let lastFallbackDraw = 0;
  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let lastReportedBottom = -1;

  function videoSize(): Size {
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

  function prepareLoupe(viewport: Size): void {
    const size = lensSize(viewport, magnifierSize, 1);
    loupeSize = size;
    const canvas = canvasEl;
    if (!canvas) return;
    if (size.width <= 0 || size.height <= 0) {
      canvas.style.display = "none";
      return;
    }
    canvas.style.display = "block";
    const dpr = Math.min(3, window.devicePixelRatio || 1);
    const backingWidth = Math.max(1, Math.round(size.width * dpr));
    const backingHeight = Math.max(1, Math.round(size.height * dpr));
    if (canvas.width !== backingWidth || canvas.height !== backingHeight) {
      canvas.width = backingWidth;
      canvas.height = backingHeight;
    }
    canvas.style.width = `${size.width}px`;
    canvas.style.height = `${size.height}px`;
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
    loupeVisible = false;
    loupePoint = null;
    loupeMode = null;
    if (canvasEl) canvasEl.style.opacity = "0";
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
    updateLoupePosition();
  }

  function updateLoupePosition(): void {
    const canvas = canvasEl;
    const point = loupePoint;
    if (
      !canvas ||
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
    const center =
      loupeMode === "pointer"
        ? lensCenteredPlacement(point, loupeSize, viewport)
        : lensPlacement(point, loupeSize, viewport);
    const left = center.x - loupeSize.width / 2;
    const top = center.y - loupeSize.height / 2;
    canvas.style.transform = `translate3d(${left.toFixed(2)}px, ${top.toFixed(2)}px, 0)`;
    if (!loupeVisible) {
      loupeVisible = true;
      canvas.style.opacity = "1";
      startLoupeLoop();
    }
    requestDraw();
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
    const video = videoEl;
    if (
      !canvas ||
      !video ||
      video.readyState < 2 ||
      video.videoWidth <= 0 ||
      video.videoHeight <= 0 ||
      loupeSize.width <= 0 ||
      loupeSize.height <= 0
    ) {
      return;
    }
    const source = toSourcePoint(
      IDENTITY_VIEW,
      loupePoint,
      contentRect,
      videoSize(),
    );
    if (!source) {
      hideLoupe();
      return;
    }
    const baseScale = contentRect.width / video.videoWidth;
    if (!(baseScale > 0)) return;
    const src = lensSourceRect(
      source,
      loupeSize,
      lensMagnification(IDENTITY_VIEW.scale),
      baseScale,
      { width: video.videoWidth, height: video.videoHeight },
    );
    if (src.width <= 0 || src.height <= 0) return;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.clearRect(0, 0, canvas.width, canvas.height);
    context.imageSmoothingEnabled = true;
    context.imageSmoothingQuality = "high";
    try {
      context.drawImage(
        video,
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
      // The video element can briefly have no decodable frame during a
      // reconnect; the next frame callback will try again.
    }
  }

  function startLoupeLoop(): void {
    if (loopRunning || !loupeVisible) return;
    const video = videoEl;
    if (!video) return;
    loopRunning = true;
    const withCallbacks = video as unknown as VideoFrameCallbacks;
    if (typeof withCallbacks.requestVideoFrameCallback === "function") {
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
      const withCallbacks = videoEl as unknown as VideoFrameCallbacks | undefined;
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
    const video = videoEl;
    if (!video || video.videoWidth <= 0 || video.videoHeight <= 0) return;
    aspect = video.videoWidth / video.videoHeight;
    await tick();
    measure();
  }

  $effect(() => {
    const video = videoEl;
    const media = stream;
    if (!video) return;
    if (video.srcObject !== media) video.srcObject = media;
    if (media) {
      void video.play().catch(() => {
        // Muted autoplay should be allowed; a reconnect may retry on the
        // next loadedmetadata/play event.
      });
    }
    untrack(() => hideLoupe());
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
        if (loupeMode === "finger") hideLoupe();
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
        if (loupeMode === "pointer") hideLoupe();
        return;
      }
      if (!available || !point || !point.visible || currentPhase !== "playing") {
        if (loupeMode === "pointer") hideLoupe();
        return;
      }
      updatePointerLoupe();
    });
  });

  $effect(() => {
    const size = magnifierSize;
    if (size) untrack(() => measure());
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
    if (frameEl && canvasEl) untrack(() => measure());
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
      hideLoupe();
    };
  });
</script>

<section class="video-backdrop" aria-label="屏幕画面">
  <div class="video-frame" bind:this={frameEl} style={`aspect-ratio:${aspect}`}>
    <div class="video-stage">
      <video
        bind:this={videoEl}
        autoplay
        playsinline
        muted
        onloadedmetadata={() => void updateVideoAspect()}
        onresize={() => void updateVideoAspect()}
      ></video>
    </div>
    <canvas class="video-loupe" bind:this={canvasEl} aria-hidden="true"></canvas>
    {#if phase !== "playing"}
      <div class="video-status" role="status">
        {phase === "failed" ? (detail || "屏幕连接失败") : "正在连接屏幕…"}
      </div>
    {/if}
  </div>
</section>
