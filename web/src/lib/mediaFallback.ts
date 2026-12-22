/**
 * Decide whether a WebRTC failure should switch this capability to the
 * WebSocket media fallback. Business errors (permissions, user stop, device
 * revoked, ...) must keep their existing UI handling and must never trigger a
 * silent fallback. Only transport/negotiation failures do.
 */

import { RequestError } from "./client";
import { WsMicError } from "./wsMic";
import {
  MIC_PERMISSION_NEUTRAL_MESSAGE,
  MIC_UNAVAILABLE_MESSAGE,
  MIC_WRITE_FAILED_MESSAGE,
} from "./micSession";

/**
 * Error codes that must never cause a fallback, regardless of the message.
 * A code can be missing in legacy paths, so `shouldFallbackFromRtc` also
 * matches well-known messages as a second line of defence.
 */
const BUSINESS_CODES = new Set([
  "permission",
  "capture_denied",
  "audio_unavailable",
  "mic_unavailable",
  "mic_insecure",
  "mic_unsupported",
  "revoked",
  "sharing_stopped",
  "superseded",
  "control_closed",
  "replaced",
  "mic_failed",
  "not_ready",
]);

/** Substrings in business error messages (both English and the app's Chinese UI). */
const BUSINESS_MESSAGES = [
  "permission",
  "not allowed",
  "denied",
  "revoked",
  "superseded",
  "sharing stopped",
  "not ready",
  "insecure",
  "https",
  "没有权限",
  "拒绝",
  "已撤销",
  "已停止共享",
  "不安全",
];

/** Transport/negotiation failures that are the target of the fallback. */
const FALLBACK_CODES = new Set([
  "unsupported",
  "timeout",
  "ice_failed",
  "bad_offer",
  "rtc_unavailable",
  "rtc_failed",
  "negotiate_failed",
  "negotiation_failed",
  "connection_failed",
  "transport_failed",
  "sdp_error",
]);

const FALLBACK_MESSAGES = [
  "webrtc",
  "rtc",
  "ice",
  "negotiat",
  "offer",
  "answer",
  "timeout",
  "timed out",
  "unsupported",
  "not supported",
  "连接失败",
  "协商",
  "不支持",
  "超时",
];

function normalize(value: string): string {
  return value.toLowerCase().trim();
}

/**
 * True when an RTC failure is a transport/negotiation problem that the
 * WebSocket media path can work around.
 */
export function shouldFallbackFromRtc(code?: string, message?: string): boolean {
  const normalizedCode = normalize(code ?? "");
  const normalizedMessage = normalize(message ?? "");
  if (BUSINESS_CODES.has(normalizedCode)) return false;
  if (BUSINESS_MESSAGES.some((needle) => normalizedMessage.includes(needle))) {
    return false;
  }
  if (FALLBACK_CODES.has(normalizedCode)) return true;
  if (FALLBACK_MESSAGES.some((needle) => normalizedMessage.includes(needle))) {
    return true;
  }
  // An unknown code with no message is most likely a local transport failure
  // (e.g. `RTCPeerConnection` constructor threw). Empty opaque messages from
  // the server are handled above by the business-code set.
  return normalizedCode === "" && normalizedMessage === "";
}

/** UI phase used by VideoViewer for a failed screen session. */
export type VideoFailurePhase = "failed";

/**
 * Translate a WsVideoController phase into the UI phase. Runtime closes and
 * transport errors are failures; only "error" is already a failure phase.
 * `stopped` means the user closed the video and must not flash a failed state.
 */
export function mapWsVideoPhase(
  phase: string,
  detail?: string,
): { failed: boolean; detail?: string } {
  if (phase === "error") return { failed: true, detail };
  if (phase === "closed") {
    if (detail === "user_stopped" || detail === "stopped") return { failed: false, detail };
    return {
      failed: true,
      detail: detail === "server_closed" ? "电脑端已停止共享" : "屏幕连接已断开，请重试",
    };
  }
  return { failed: false, detail };
}

export function isBusinessMediaMessage(message: string): boolean {
  return /permission|denied|not allowed|拒绝|权限|不支持|unsupported|revoked|superseded|not_ready|mic_insecure|mic_unsupported|audio_unavailable|scope/i.test(
    message,
  );
}

export function isMicTransportError(cause: unknown): boolean {
  if (cause instanceof WsMicError) {
    return (
      cause.code === "transport" ||
      cause.code === "mic_request_failed" ||
      cause.code === "mic_failed"
    );
  }
  const message = cause instanceof Error ? cause.message : String(cause);
  if (isBusinessMediaMessage(message)) return false;
  return /连接已关闭|连接出错|无法打开|关闭|timed out|timeout|not connected|request failed|connection closed|disconnected/i.test(
    message,
  );
}

export function videoFailureText(code: string, message: string): string {
  switch (code) {
    case "capture_denied":
      return "电脑端未共享屏幕";
    case "rtc_unavailable":
      return "电脑端暂不支持屏幕画面";
    case "permission":
      return "这台手机没有屏幕视频权限";
    case "bad_offer":
      return "屏幕连接协商失败";
    default:
      return message || code || "屏幕连接失败";
  }
}

export function videoFailureDetail(failure: unknown): string {
  if (failure instanceof RequestError) {
    return videoFailureText(failure.code, failure.message);
  }
  return failure instanceof Error ? failure.message : String(failure);
}

export function rtcStopReasonText(
  reason: string,
  micActive = false,
  videoActive = false,
): string {
  switch (reason) {
    case "sharing_stopped":
      return micActive ? "电脑端已结束媒体会话" : "电脑端已停止屏幕共享";
    case "capture_denied":
      return videoActive ? "电脑端未共享屏幕" : "电脑端已结束媒体会话";
    case "revoked":
      return "设备已被撤销";
    case "permission":
      if (micActive) return MIC_PERMISSION_NEUTRAL_MESSAGE;
      return videoActive ? "设备缺少屏幕视频权限" : MIC_PERMISSION_NEUTRAL_MESSAGE;
    case "mic_failed":
      return videoActive
        ? "电脑端已结束媒体会话（手机麦克风写入失败）"
        : MIC_WRITE_FAILED_MESSAGE;
    case "mic_unavailable":
      return videoActive
        ? "电脑端已结束媒体会话（手机麦克风不可用）"
        : MIC_UNAVAILABLE_MESSAGE;
    case "superseded":
      return "连接已被新会话替换";
    case "control_closed":
      return "控制连接已断开";
    case "replaced":
      return "媒体会话已被替换";
    default:
      return videoActive ? "电脑端已结束屏幕共享" : "电脑端已结束媒体会话";
  }
}
