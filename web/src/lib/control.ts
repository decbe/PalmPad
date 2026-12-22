/**
 * Control-lease status pushed by the host as a structured `config` value.
 * Older servers push plain "taken"/"released" strings, which are handled by
 * the caller as a generic lease hint.
 */
export interface ControlStatus {
  /** "desktop" | "device" | "idle", or "" for an unrecognised payload. */
  owner: "desktop" | "device" | "idle" | "";
  label: string;
  canTake: boolean;
  id?: string;
}

/**
 * Interpret a legacy string ack. `taken` is sent to the device that took
 * control (so it owns the lease now); `released` means nobody owns it.
 * Returns null for structured configs or unknown values.
 */
export function legacyControlAck(value: unknown): "owned" | "free" | null {
  if (value === "taken") return "owned";
  if (value === "released") return "free";
  return null;
}

/** Parse the structured `control` config, tolerating legacy/partial payloads. */
export function parseControlConfig(value: unknown): ControlStatus {
  const record = value && typeof value === "object" ? (value as Record<string, unknown>) : null;
  if (!record) return { owner: "", label: "", canTake: true };
  const owner = String(record.owner ?? "");
  const known = owner === "desktop" || owner === "device" || owner === "idle";
  return {
    owner: known ? (owner as ControlStatus["owner"]) : "",
    label: typeof record.label === "string" ? record.label : "",
    canTake: record.can_take !== false,
    id: typeof record.id === "string" ? record.id : undefined,
  };
}
