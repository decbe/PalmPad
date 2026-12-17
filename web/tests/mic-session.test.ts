import { describe, expect, it } from "vitest";

import {
  MIC_INSECURE_MESSAGE,
  MIC_PERMISSION_NEUTRAL_MESSAGE,
  MIC_PROMPT_MESSAGE,
  MIC_UNAVAILABLE_MESSAGE,
  MIC_WRITE_FAILED_MESSAGE,
  describeMicCaptureError,
  describeRtcMicError,
  isRtcMicFailure,
  micToggleTitle,
  syncPreservedReconcileFailure,
} from "../src/lib/micSession";

describe("micSession helpers", () => {
  it("maps getUserMedia errors to Chinese guidance", () => {
    expect(describeMicCaptureError({ name: "NotAllowedError" })).toEqual({
      code: "mic_permission",
      message: "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风",
    });
    expect(describeMicCaptureError({ name: "NotFoundError" }).code).toBe("mic_no_device");
    expect(describeMicCaptureError({ name: "NotReadableError" }).code).toBe("mic_busy");
    expect(describeMicCaptureError(new Error("boom")).message).toContain("boom");
  });

  it("maps RTC and host mic errors, including missing scope and backend", () => {
    expect(describeRtcMicError("mic_insecure")).toBe(MIC_INSECURE_MESSAGE);
    expect(describeRtcMicError("permission")).toBe(MIC_PROMPT_MESSAGE);
    expect(describeRtcMicError("permission")).toContain("麦克风");
    expect(describeRtcMicError("mic_unavailable")).toBe(MIC_UNAVAILABLE_MESSAGE);
    expect(describeRtcMicError("mic_failed")).toBe(MIC_WRITE_FAILED_MESSAGE);
    expect(describeRtcMicError("mic_no_device")).toContain("没有找到麦克风");
    expect(describeRtcMicError("ice_failed", "网络失败")).toBe("网络失败");
    expect(isRtcMicFailure("mic_permission")).toBe(true);
    expect(isRtcMicFailure("permission", "device lacks scope: mic")).toBe(true);
    expect(isRtcMicFailure("audio_unavailable", "audio capture is not configured")).toBe(false);
    expect(describeRtcMicError("permission", "device lacks scope: audio")).toBe(
      MIC_PERMISSION_NEUTRAL_MESSAGE,
    );
    expect(describeRtcMicError("permission", "device lacks scope: mic")).toBe(MIC_PROMPT_MESSAGE);
  });

  it("syncs retained-session UI from actual tracks rather than the failed target", () => {
    // Closing the mic failed and the controller already stopped the old mic;
    // video remains playing and the mic UI must be off.
    expect(
      syncPreservedReconcileFailure({
        targetVideo: true,
        targetMic: false,
        hasVideo: true,
        hasAudio: false,
        hasMic: false,
        phase: "playing",
        code: "bad_offer",
        message: "offer rejected",
        videoFailure: "屏幕连接协商失败",
      }),
    ).toEqual({
      activeKey: "v",
      videoPhase: "playing",
      videoDetail: "",
      micWanted: false,
      micState: "off",
      micDetail: "",
      micError: "",
    });

    // Mic is still live in the retained session after a video/audio request
    // fails (even with a mic-flavoured code): keep the mic UI on, no error.
    expect(
      syncPreservedReconcileFailure({
        targetVideo: false,
        targetMic: true,
        hasVideo: false,
        hasAudio: true,
        hasMic: true,
        phase: "playing",
        code: "mic_unavailable",
        message: "virtual microphone is not available",
        videoFailure: "",
      }),
    ).toMatchObject({
      activeKey: "am",
      micWanted: true,
      micState: "on",
      micDetail: "",
      micError: "",
    });

    // A mic-only session adding video fails (permission): keep mic running,
    // show the video request as failed with its detail.
    expect(
      syncPreservedReconcileFailure({
        targetVideo: true,
        targetMic: true,
        hasVideo: false,
        hasAudio: false,
        hasMic: true,
        phase: "playing",
        code: "permission",
        message: "device lacks scope: video",
        videoFailure: "这台手机没有屏幕视频权限",
      }),
    ).toEqual({
      activeKey: "m",
      videoPhase: "failed",
      videoDetail: "这台手机没有屏幕视频权限",
      micWanted: true,
      micState: "on",
      micDetail: "",
      micError: "",
    });

    // Adding a mic to a retained video session fails: mic shows error, video
    // stays playing.
    expect(
      syncPreservedReconcileFailure({
        targetVideo: true,
        targetMic: true,
        hasVideo: true,
        hasAudio: false,
        hasMic: false,
        phase: "playing",
        code: "mic_unavailable",
        message: "virtual microphone is not available",
        videoFailure: "",
      }),
    ).toMatchObject({
      activeKey: "v",
      videoPhase: "playing",
      micWanted: false,
      micState: "error",
      micDetail: MIC_UNAVAILABLE_MESSAGE,
      micError: MIC_UNAVAILABLE_MESSAGE,
    });
  });

  it("describes the toggle states", () => {
    expect(micToggleTitle("off")).toContain("电脑麦克风");
    expect(micToggleTitle("starting")).toContain("正在开启");
    expect(micToggleTitle("on")).toBe("关闭手机麦克风");
    expect(micToggleTitle("error", "没有找到麦克风")).toContain("没有找到麦克风");
  });
});
