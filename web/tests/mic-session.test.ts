import { describe, expect, it } from "vitest";

import {
  MIC_INSECURE_MESSAGE,
  MIC_PROMPT_MESSAGE,
  MIC_UNAVAILABLE_MESSAGE,
  MIC_WRITE_FAILED_MESSAGE,
  describeMicCaptureError,
  describeRtcMicError,
  isRtcMicFailure,
  micToggleTitle,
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
  });

  it("describes the toggle states", () => {
    expect(micToggleTitle("off")).toContain("电脑麦克风");
    expect(micToggleTitle("starting")).toContain("正在开启");
    expect(micToggleTitle("on")).toBe("关闭手机麦克风");
    expect(micToggleTitle("error", "没有找到麦克风")).toContain("没有找到麦克风");
  });
});
