/** Bundle entry for `apps/weapp/miniprogram/lib/palmpad.js`. */

export {
  MiniSession,
  MINI_CAPABILITIES,
  type MiniAudioState,
  type MiniDevice,
  type MiniFileState,
  type MiniPhase,
  type MiniPrefs,
  type MiniSnapshot,
} from "./session";
export { parsePairing, type PairingInfo } from "./pairing";
export { discover, probeHealth, DISCOVER_PORT, DISCOVER_REQUEST } from "./discovery";
export {
  WxSocket,
  socketFactory,
  storage,
  deviceName,
  sdkVersion,
  localIp,
} from "./transport";
export { MiniAudio, audioAvailable, PCM_CODEC, KIND_PCM_S16LE } from "./audio";
export { wxFileSource } from "./file";
export type { WxLike, WxSocketTask, WxUdpSocket } from "./wx";

export { TouchpadTracker, type TouchpadEvent } from "../lib/touchpad";
export { PointerMotion, DEFAULT_POINTER, sanitizePointer } from "../lib/pointer";
export {
  MOD_KEYS,
  EDGE_KEYS,
  ACTION_KEYS,
  COMBOS,
  keyLabel,
  isModifier,
} from "../lib/keyboard";
export {
  formatFields,
  formatMain,
  formatVars,
  sanitizeHud,
  DEFAULT_HUD,
  type HudField,
  type TelemetrySnapshot,
} from "../lib/telemetry";
export { relativeTime, fullTime, statusLabel, displayApp } from "../lib/history";
export {
  shortFingerprint,
  formatAddress,
  splitHostPort,
  DEFAULT_PORT,
} from "../lib/servers";
export { toBase64Url, fromBase64Url } from "../lib/bytes";
