import type { DictationState } from "./asr";

export type VoiceKeyMode = "mic" | "busy" | "done" | "enter";

/**
 * One morphing key for the composer: mic → busy spinner → 完成 while
 * dictating → 回车 once a result (or the sent draft) is waiting for the PC.
 */
export function voiceKeyMode(
  state: DictationState,
  enterReady: boolean,
): VoiceKeyMode {
  if (state === "recording") return "done";
  if (state === "starting" || state === "transcribing") return "busy";
  return enterReady ? "enter" : "mic";
}
