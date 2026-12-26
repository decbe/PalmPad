import { afterEach, describe, expect, it, vi } from "vitest";

import {
  VIDEO_BACKGROUND_GRACE_MS,
  VisibilityVideoController,
  type VisibilityVideoHost,
} from "../src/lib/visibilityVideo";

afterEach(() => {
  vi.useRealTimers();
});

function fakeHost() {
  const model = {
    visible: true,
    videoActive: true,
    micActive: true,
    stopChecks: 0,
    resumeChecks: 0,
    suspends: 0,
    resumes: 0,
  };
  const host: VisibilityVideoHost = {
    isVisible: () => model.visible,
    isVideoActive: () => model.videoActive,
    stopPlaybackCheck: () => {
      model.stopChecks += 1;
    },
    resumePlaybackCheck: () => {
      model.resumeChecks += 1;
    },
    suspendVideo: () => {
      model.suspends += 1;
      model.videoActive = false;
      // Preemption/suspend only touches video; an active mic keeps running.
      model.micActive = model.micActive;
    },
    resumeVideo: () => {
      model.resumes += 1;
      model.videoActive = true;
    },
  };
  return { model, host };
}

describe("background video pause policy", () => {
  it("stops the rAF probe immediately and suspends decoding only after the grace", async () => {
    vi.useFakeTimers();
    const { model, host } = fakeHost();
    const controller = new VisibilityVideoController(host);

    model.visible = false;
    controller.onHidden();
    expect(model.stopChecks).toBe(1);
    expect(model.suspends).toBe(0);
    expect(model.videoActive).toBe(true);

    await vi.advanceTimersByTimeAsync(VIDEO_BACKGROUND_GRACE_MS - 1);
    expect(model.suspends).toBe(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(model.suspends).toBe(1);
    expect(model.videoActive).toBe(false);
    expect(model.micActive).toBe(true);
    expect(controller.isPaused).toBe(true);

    model.visible = true;
    controller.onVisible();
    expect(model.resumeChecks).toBe(1);
    expect(model.resumes).toBe(1);
    expect(model.videoActive).toBe(true);
    expect(model.micActive).toBe(true);
    expect(controller.isPaused).toBe(false);
  });

  it("does not suspend on a short transient hide", async () => {
    vi.useFakeTimers();
    const { model, host } = fakeHost();
    const controller = new VisibilityVideoController(host);
    model.visible = false;
    controller.onHidden();
    await vi.advanceTimersByTimeAsync(VIDEO_BACKGROUND_GRACE_MS - 100);
    model.visible = true;
    controller.onVisible();
    await vi.advanceTimersByTimeAsync(VIDEO_BACKGROUND_GRACE_MS * 2);
    expect(model.suspends).toBe(0);
    expect(model.resumes).toBe(0);
    expect(model.resumeChecks).toBe(1);
    expect(model.videoActive).toBe(true);
    expect(controller.isPaused).toBe(false);
  });

  it("never starts a timer when no video is open, and mic stays untouched", async () => {
    vi.useFakeTimers();
    const { model, host } = fakeHost();
    model.videoActive = false;
    model.micActive = true;
    const controller = new VisibilityVideoController(host);
    model.visible = false;
    controller.onHidden();
    expect(model.stopChecks).toBe(1);
    await vi.advanceTimersByTimeAsync(VIDEO_BACKGROUND_GRACE_MS * 2);
    expect(model.suspends).toBe(0);
    expect(model.micActive).toBe(true);
  });

  it("reset clears a pending timer and paused intent", async () => {
    vi.useFakeTimers();
    const { model, host } = fakeHost();
    const controller = new VisibilityVideoController(host);
    model.visible = false;
    controller.onHidden();
    await vi.advanceTimersByTimeAsync(VIDEO_BACKGROUND_GRACE_MS);
    expect(controller.isPaused).toBe(true);
    controller.reset();
    expect(controller.isPaused).toBe(false);
    model.visible = true;
    controller.onVisible();
    expect(model.resumes).toBe(0);
  });
});
