/**
 * M0 placeholder. In M1 these types are generated from the Rust definitions
 * with `ts-rs`; do not hand-edit this file after generation starts.
 */

export type ClientRole = "phone" | "desktop" | "pwa";

export type TextStatus = "inserted" | "command" | "failed";

export type KeyAction = "press" | "down" | "up";

export type MouseAction = "move" | "click" | "double" | "down" | "up" | "wheel";

export type MouseButton = "left" | "right" | "middle";

export type FileStatus = "done" | "failed" | "cancelled";

export type ClipboardKind = "text" | "image";

export type AsrEngineKind = "local_sherpa" | "local_whisper" | "cloud";

export interface Hello {
  protocol: number;
  device_id?: string;
  role: ClientRole;
  capabilities: string[];
}
