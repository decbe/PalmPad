import { describe, expect, it, vi } from "vitest";
import {
  MediaRace,
  WS_VIDEO_CANDIDATE_DELAY_MS,
  shouldRaceVideo,
} from "../src/lib/mediaRace";

/** Comfortably longer than the removed 1.5 s grace, to prove nothing promotes. */
const LONG_WAIT_MS = 10_000;

describe("shouldRaceVideo", () => {
  it("only races a brand-new RTC video session", () => {
    // Fresh session with both transports available → race.
    expect(shouldRaceVideo(true, false, true, true, false, false)).toBe(true);
    // Renegotiating an active RTC session (mic/audio toggle): no race.
    expect(shouldRaceVideo(true, true, true, true, false, false)).toBe(false);
    // Host without ws_media, already on WS, or no video: no race.
    expect(shouldRaceVideo(true, false, true, false, false, false)).toBe(false);
    expect(shouldRaceVideo(true, false, true, true, true, false)).toBe(false);
    expect(shouldRaceVideo(true, false, true, true, false, true)).toBe(false);
    expect(shouldRaceVideo(false, false, true, true, false, false)).toBe(false);
  });

  it("never races when the platform gate is false (iOS)", () => {
    expect(shouldRaceVideo(true, false, true, true, false, false, false)).toBe(false);
    expect(shouldRaceVideo(true, false, true, true, false, false, true)).toBe(true);
  });
});

describe("MediaRace", () => {
  it("does not start a candidate when RTC is ready before the delay", async () => {
    vi.useFakeTimers();
    try {
      const started = vi.fn();
      const promoted = vi.fn();
      const cancelled = vi.fn();
      const race = new MediaRace({
        onStartCandidate: started,
        onPromoteFallback: promoted,
        onCancelCandidate: cancelled,
      });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS - 1);
      race.rtcVideoReady(token);
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(started).not.toHaveBeenCalled();
      expect(cancelled).not.toHaveBeenCalled();
      expect(promoted).not.toHaveBeenCalled();
      expect(race.state).toBe("rtc");
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels a started candidate exactly once when RTC wins", async () => {
    vi.useFakeTimers();
    try {
      const started = vi.fn();
      const cancelled = vi.fn();
      const race = new MediaRace({ onStartCandidate: started, onCancelCandidate: cancelled });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      expect(started).toHaveBeenCalledTimes(1);
      expect(race.candidateActive).toBe(true);
      race.rtcVideoReady(token);
      race.rtcVideoReady(token); // duplicate is ignored
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(cancelled).toHaveBeenCalledTimes(1);
      expect(cancelled).toHaveBeenCalledWith("rtc_ready");
    } finally {
      vi.useRealTimers();
    }
  });

  it("NEVER promotes on a timeout and RTC can still win afterwards", async () => {
    vi.useFakeTimers();
    try {
      const started = vi.fn();
      const promoted = vi.fn();
      const race = new MediaRace({ onStartCandidate: started, onPromoteFallback: promoted });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      expect(started).toHaveBeenCalledTimes(1);
      // Far past the old 1.5 s grace: still waiting, nothing promoted.
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(promoted).not.toHaveBeenCalled();
      expect(race.state).toBe("waiting");
      // A late RTC frame still wins the race.
      race.rtcVideoReady(token);
      expect(race.state).toBe("rtc");
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(promoted).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("promotes exactly once on a transport failure", async () => {
    vi.useFakeTimers();
    try {
      const promoted = vi.fn();
      const cancelled = vi.fn();
      const race = new MediaRace({ onPromoteFallback: promoted, onCancelCandidate: cancelled });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      race.rtcFailure(token, true, "WebRTC 连接失败");
      expect(promoted).toHaveBeenCalledTimes(1);
      expect(promoted).toHaveBeenCalledWith("WebRTC 连接失败");
      expect(race.state).toBe("ws");
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(promoted).toHaveBeenCalledTimes(1);
      expect(cancelled).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("never promotes on a business error and cancels a live candidate", async () => {
    vi.useFakeTimers();
    try {
      const promoted = vi.fn();
      const cancelled = vi.fn();
      const race = new MediaRace({ onPromoteFallback: promoted, onCancelCandidate: cancelled });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      race.rtcFailure(token, false, "麦克风权限被拒绝");
      expect(cancelled).toHaveBeenCalledWith("rtc_business_error");
      expect(promoted).not.toHaveBeenCalled();
      expect(race.state).toBe("idle");
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(promoted).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("a failed candidate does not promote on its own", async () => {
    vi.useFakeTimers();
    try {
      const promoted = vi.fn();
      const race = new MediaRace({ onPromoteFallback: promoted });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      race.markCandidateFailed(token);
      expect(race.candidateFailed).toBe(true);
      expect(race.candidateActive).toBe(false);
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(promoted).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels a started candidate even if it already failed when RTC wins", async () => {
    vi.useFakeTimers();
    try {
      const cancelled = vi.fn();
      const race = new MediaRace({ onCancelCandidate: cancelled });
      const token = race.start();
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      race.markCandidateFailed(token);
      expect(race.candidateFailed).toBe(true);
      race.rtcVideoReady(token);
      expect(cancelled).toHaveBeenCalledWith("rtc_ready");
      expect(race.state).toBe("rtc");
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancel and repeated start ignore stale timers and callbacks", async () => {
    vi.useFakeTimers();
    try {
      const started = vi.fn();
      const promoted = vi.fn();
      const cancelled = vi.fn();
      const race = new MediaRace({
        onStartCandidate: started,
        onPromoteFallback: promoted,
        onCancelCandidate: cancelled,
      });
      const first = race.start();
      race.cancel();
      await vi.advanceTimersByTimeAsync(LONG_WAIT_MS);
      expect(started).not.toHaveBeenCalled();
      expect(promoted).not.toHaveBeenCalled();
      race.rtcVideoReady(first);
      race.rtcFailure(first, true, "late");
      expect(promoted).not.toHaveBeenCalled();

      const second = race.start();
      const third = race.start(); // repeated start invalidates the second token
      await vi.advanceTimersByTimeAsync(WS_VIDEO_CANDIDATE_DELAY_MS);
      expect(started).toHaveBeenCalledTimes(1);
      race.rtcFailure(second, true, "stale transport failure");
      expect(promoted).not.toHaveBeenCalled();
      expect(race.state).toBe("waiting");
      // The current token still promotes on a real transport failure.
      race.rtcFailure(third, true, "current transport failure");
      expect(promoted).toHaveBeenCalledTimes(1);
      expect(promoted).toHaveBeenCalledWith("current transport failure");
      expect(race.state).toBe("ws");
      expect(third).toBeGreaterThan(second);
    } finally {
      vi.useRealTimers();
    }
  });
});
