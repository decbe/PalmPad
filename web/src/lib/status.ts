/**
 * Connection-state colour semantics for the phone's status pill.
 *
 * The phone reconnects by itself after a transport drop; that is a warning,
 * not a failure. Green means "connected and usable", amber means "working on
 * it", red means "closed/fatal", grey means "not connected yet".
 */

export type ConnectionPhase =
  | "idle"
  | "connecting"
  | "pairing"
  | "connected"
  | "closed";

export type ConnectionTone = "ok" | "warn" | "danger" | "idle";

export function connectionTone(
  phase: ConnectionPhase,
  linkDown: boolean,
  error: string,
): ConnectionTone {
  if (linkDown) return "warn";
  switch (phase) {
    case "connected":
      return "ok";
    case "connecting":
    case "pairing":
      return "warn";
    case "closed":
      return "danger";
    default:
      return error.trim() ? "danger" : "idle";
  }
}
