/**
 * Phone-as-PC-microphone helpers: state labels and readable Chinese error
 * messages shared between RtcController and the top-bar toggle in App.svelte.
 */

export type PhoneMicState = "off" | "starting" | "on" | "standby" | "error";
export type MicPermission = "granted" | "prompt" | "denied" | "unknown";

/** Same wording as the dictation microphone path in asr.ts. */
export const MIC_INSECURE_MESSAGE =
  "当前页面不是安全环境，请使用 HTTPS 或 PalmPad 手机应用打开";
export const MIC_UNSUPPORTED_MESSAGE = "当前浏览器不支持手机麦克风采集";
export const MIC_PERMISSION_MESSAGE =
  "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风";
export const MIC_NO_DEVICE_MESSAGE = "没有找到麦克风，请确认手机已连接麦克风";
export const MIC_BUSY_MESSAGE = "麦克风被其他应用占用，请关闭后重试";
export const MIC_PROMPT_MESSAGE =
  "电脑未授予手机麦克风权限，请在电脑端「设备」页勾选「麦克风」";
export const MIC_PERMISSION_NEUTRAL_MESSAGE =
  "设备缺少所需权限，请在电脑端「设备」页检查音频、视频与麦克风权限";
export const MIC_UNAVAILABLE_MESSAGE =
  "电脑端虚拟麦克风不可用，请检查电脑端的虚拟音频设备（Linux PipeWire / Windows Steam Streaming Microphone）";
export const MIC_WRITE_FAILED_MESSAGE =
  "手机麦克风写入失败，请检查电脑端的虚拟音频设备（Linux PipeWire / Windows Steam Streaming Microphone）";
export const MIC_STANDBY_MESSAGE = "麦克风正由其他设备使用，点按切换回本机";

const MIC_PERMISSION_STORAGE_KEY = "palmpad.micPermission";

function permissionStorage(): Pick<Storage, "getItem" | "setItem" | "removeItem"> | null {
  try {
    if (typeof localStorage === "undefined") return null;
    return localStorage;
  } catch {
    return null;
  }
}

/** Persisted fallback for browsers without permissions.query('microphone'). */
export function storedMicPermission(): "granted" | "denied" | null {
  try {
    const value = permissionStorage()?.getItem(MIC_PERMISSION_STORAGE_KEY);
    return value === "granted" || value === "denied" ? value : null;
  } catch {
    return null;
  }
}

export function rememberMicPermission(state: MicPermission): void {
  try {
    const storage = permissionStorage();
    if (!storage) return;
    if (state === "granted" || state === "denied") {
      storage.setItem(MIC_PERMISSION_STORAGE_KEY, state);
    } else if (state === "prompt" || state === "unknown") {
      storage.removeItem(MIC_PERMISSION_STORAGE_KEY);
    }
  } catch {
    // Storage unavailable: session-only state still works.
  }
}

export function normalizeMicPermission(value: unknown): MicPermission {
  return value === "granted" || value === "prompt" || value === "denied"
    ? value
    : "unknown";
}

export interface MicPermissionStatusLike {
  state?: string;
  onchange?: (() => void) | null;
  addEventListener?: (type: string, listener: () => void) => void;
  removeEventListener?: (type: string, listener: () => void) => void;
}

export interface MicPermissionWatch {
  state: MicPermission;
  dispose: () => void;
}

/**
 * Probe the browser microphone permission and optionally subscribe to changes.
 * Browsers without `navigator.permissions.query('microphone')` (notably older
 * iOS Safari) fall back to the persisted result of a previous successful
 * getUserMedia call, otherwise report `unknown` (keeping the node lazy).
 */
export async function probeMicPermission(
  onChange?: (state: MicPermission) => void,
): Promise<MicPermissionWatch> {
  const globals = globalThis as unknown as {
    navigator?: {
      permissions?: {
        query?: (descriptor: { name: string }) => Promise<MicPermissionStatusLike>;
      };
    };
  };
  try {
    const status = await globals.navigator?.permissions?.query?.({ name: "microphone" });
    if (status) {
      const initial = normalizeMicPermission(status.state);
      if (initial !== "unknown") rememberMicPermission(initial);
      let disposed = false;
      const emit = () => {
        if (disposed) return;
        const next = normalizeMicPermission(status.state);
        rememberMicPermission(next);
        onChange?.(next);
      };
      if (status.addEventListener) {
        status.addEventListener("change", emit);
      } else {
        status.onchange = emit;
      }
      return {
        state: initial !== "unknown"
          ? initial
          : (storedMicPermission() ?? "unknown"),
        dispose: () => {
          if (disposed) return;
          disposed = true;
          if (status.removeEventListener) {
            status.removeEventListener("change", emit);
          } else if (status.onchange === emit) {
            status.onchange = null;
          }
        },
      };
    }
  } catch {
    // TypeError / unsupported descriptor: use the persisted fallback below.
  }
  return { state: storedMicPermission() ?? "unknown", dispose: () => {} };
}

export function micStandbyMessage(byDeviceName?: string | null): string {
  const name = byDeviceName?.trim();
  return name ? `已由「${name}」接管，点按切换回本机` : MIC_STANDBY_MESSAGE;
}

export interface MicCaptureError {
  code: string;
  message: string;
}

/** Map a getUserMedia rejection into a stable code + readable message. */
export function describeMicCaptureError(cause: unknown): MicCaptureError {
  const name = (cause as { name?: unknown } | null)?.name;
  switch (name) {
    case "NotAllowedError":
    case "PermissionDeniedError":
    case "SecurityError":
      return { code: "mic_permission", message: MIC_PERMISSION_MESSAGE };
    case "NotFoundError":
    case "DevicesNotFoundError":
      return { code: "mic_no_device", message: MIC_NO_DEVICE_MESSAGE };
    case "NotReadableError":
    case "TrackStartError":
      return { code: "mic_busy", message: MIC_BUSY_MESSAGE };
    case "OverconstrainedError":
      return {
        code: "mic_failed",
        message: "麦克风不支持当前录音参数，请换一个输入设备",
      };
    default: {
      const detail = cause instanceof Error ? cause.message : String(cause ?? "");
      return {
        code: "mic_failed",
        message: detail ? `无法启动手机麦克风：${detail}` : "无法启动手机麦克风",
      };
    }
  }
}

/** Map RTC negotiation / host `rtc_error` codes to user-facing guidance. */
export function describeRtcMicError(code: string, message?: string | null): string {
  switch (code) {
    case "mic_insecure":
      return MIC_INSECURE_MESSAGE;
    case "mic_unsupported":
      return MIC_UNSUPPORTED_MESSAGE;
    case "mic_permission":
    case "NotAllowedError":
    case "PermissionDeniedError":
      return MIC_PERMISSION_MESSAGE;
    case "mic_no_device":
    case "NotFoundError":
      return MIC_NO_DEVICE_MESSAGE;
    case "mic_busy":
    case "NotReadableError":
      return MIC_BUSY_MESSAGE;
    case "permission":
      if (/scope:\s*(audio|video)/i.test(message ?? "")) {
        return MIC_PERMISSION_NEUTRAL_MESSAGE;
      }
      return MIC_PROMPT_MESSAGE;
    case "not_ready":
      return "控制会话尚未就绪，请重新连接手机后重试";
    case "mic_unavailable":
      return MIC_UNAVAILABLE_MESSAGE;
    case "revoked":
      return "设备已被撤销";
    case "mic_failed":
      return MIC_WRITE_FAILED_MESSAGE;
    default:
      return message?.trim() || "手机麦克风启动失败，请重试";
  }
}

export interface PreservedSyncInput {
  targetVideo: boolean;
  targetMic: boolean;
  hasVideo: boolean;
  hasAudio: boolean;
  hasMic: boolean;
  phase: string;
  code: string;
  message: string;
  /** Already-mapped failure text for the video panel. */
  videoFailure: string;
}

export interface PreservedSync {
  activeKey: string;
  /** `null` when the failed request was not trying to change video state. */
  videoPhase: "playing" | "connecting" | "failed" | null;
  videoDetail: string;
  micWanted: boolean;
  micState: PhoneMicState;
  micDetail: string;
  micError: string;
}

/**
 * When a staged RTC switch fails before commit, the previous peer/session is
 * kept alive. Synchronize the App's UI from that actual retained session
 * (`hasVideo`/`hasMic`/`phase`) rather than from the failed target or error
 * code, so UI state never claims a live microphone is off or a video is
 * playing when the old session has no video track.
 */
export function syncPreservedReconcileFailure(input: PreservedSyncInput): PreservedSync {
  const activeKey = `${input.hasVideo ? "v" : ""}${input.hasAudio ? "a" : ""}${input.hasMic ? "m" : ""}`;
  let videoPhase: PreservedSync["videoPhase"] = null;
  let videoDetail = "";
  if (input.targetVideo) {
    if (input.hasVideo) {
      videoPhase = input.phase === "playing" ? "playing" : "connecting";
    } else {
      videoPhase = "failed";
      videoDetail = input.videoFailure;
    }
  }
  let micWanted = false;
  let micState: PhoneMicState = "off";
  let micDetail = "";
  let micError = "";
  if (input.hasMic) {
    // The retained session is still capturing/sending the phone mic.
    micWanted = true;
    micState = "on";
  } else if (input.targetMic) {
    micWanted = false;
    micState = "error";
    micDetail = describeRtcMicError(input.code, input.message);
    micError = micDetail;
  }
  return {
    activeKey,
    videoPhase,
    videoDetail,
    micWanted,
    micState,
    micDetail,
    micError,
  };
}

/** Whether a rejected/stopped RTC request points at the phone microphone path. */
export function isRtcMicFailure(code: string, message = ""): boolean {
  return (
    code.startsWith("mic_") ||
    code === "mic_unavailable" ||
    (code === "permission" && /mic/i.test(message)) ||
    /phone microphone|microphone|麦克风/i.test(message)
  );
}

/** Label for the top-bar button's tooltip. */
export function micToggleTitle(state: PhoneMicState, detail = ""): string {
  switch (state) {
    case "starting":
      return "正在开启手机麦克风…";
    case "on":
      return "关闭手机麦克风";
    case "standby":
      return detail || "已由其他设备接管，点按切换回本机";
    case "error":
      return detail ? `手机麦克风不可用：${detail}` : "手机麦克风不可用";
    default:
      return "把手机当作电脑麦克风";
  }
}
