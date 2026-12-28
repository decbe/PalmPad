export interface AudioFxState {
  enabled: boolean;
  denoise: boolean;
  latencyMs: number;
}

export const DEFAULT_AUDIO_FX: AudioFxState = {
  enabled: false,
  denoise: false,
  latencyMs: 0,
};

/** Safely parse the `ControlMessage::Config { key: "audio_fx" }` payload. */
export function sanitizeAudioFx(value: unknown): AudioFxState {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { ...DEFAULT_AUDIO_FX };
  }
  const record = value as Record<string, unknown>;
  const enabled = record.enabled === true;
  const denoise = record.denoise === true;
  const rawLatency = record.latencyMs ?? record.latency_ms;
  const latency =
    typeof rawLatency === "number" && Number.isFinite(rawLatency) && rawLatency >= 0
      ? Math.min(rawLatency, 1000)
      : 0;
  return { enabled, denoise: enabled && denoise, latencyMs: latency };
}
