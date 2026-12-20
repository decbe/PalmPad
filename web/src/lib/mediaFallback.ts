/**
 * Decide whether a WebRTC failure should switch this capability to the
 * WebSocket media fallback. Business errors (permissions, user stop, device
 * revoked, ...) must keep their existing UI handling and must never trigger a
 * silent fallback. Only transport/negotiation failures do.
 */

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
