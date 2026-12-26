import type { DictationState } from "./asr";

export type VoiceKeyMode = "mic" | "busy" | "done";

/**
 * One morphing key for the composer: mic → busy spinner → 完成 while
 * dictating. Sending text is handled by the send button and the keyboard's
 * Enter key, never by changing this key into 发送 or 回车.
 */
export function voiceKeyMode(state: DictationState): VoiceKeyMode {
  if (state === "recording") return "done";
  if (state === "starting" || state === "transcribing") return "busy";
  return "mic";
}
