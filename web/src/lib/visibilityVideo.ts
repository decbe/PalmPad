/**
 * Background-tab policy for screen video.
 *
 * Hiding the page stops the 60 fps readiness probe immediately, then after a
 * short grace (so transient notification shade / IME switches do not thrash
 * the stream) suspends video decoding and unsubscribes while keeping an
 * active phone microphone untouched. Returning to the foreground restores the
 * video subscription automatically.
 */

export const VIDEO_BACKGROUND_GRACE_MS = 4000;

export interface VisibilityVideoHost {
  isVisible(): boolean;
  isVideoActive(): boolean;
  stopPlaybackCheck(): void;
  resumePlaybackCheck(): void;
  suspendVideo(): void | Promise<void>;
  resumeVideo(): void | Promise<void>;
}

export class VisibilityVideoController {
  private timer: ReturnType<typeof setTimeout> | null = null;
  private paused = false;

  constructor(
    private readonly host: VisibilityVideoHost,
    private readonly graceMs = VIDEO_BACKGROUND_GRACE_MS,
  ) {}

  get isPaused(): boolean {
    return this.paused;
  }

  onHidden(): void {
    this.clearTimer();
    this.host.stopPlaybackCheck();
    if (!this.host.isVideoActive()) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      if (this.host.isVisible() || !this.host.isVideoActive()) return;
      this.paused = true;
      void this.host.suspendVideo();
    }, this.graceMs);
  }

  onVisible(): void {
    this.clearTimer();
    this.host.resumePlaybackCheck();
    if (!this.paused) return;
    this.paused = false;
    void this.host.resumeVideo();
  }

  /** Cancel timers and forget paused intent (session teardown/pagehide). */
  reset(): void {
    this.clearTimer();
    this.paused = false;
  }

  private clearTimer(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
