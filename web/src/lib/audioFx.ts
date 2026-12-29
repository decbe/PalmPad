export interface AudioFxState {
  enabled: boolean;
  denoise: boolean;
}

export const DEFAULT_AUDIO_FX: AudioFxState = {
  enabled: false,
  denoise: false,
};

/** Safely parse the `ControlMessage::Config { key: "audio_fx" }` payload. */
export function sanitizeAudioFx(value: unknown): AudioFxState {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return { ...DEFAULT_AUDIO_FX };
  }
  const record = value as Record<string, unknown>;
  const enabled = record.enabled === true;
  const denoise = record.denoise === true;
  return { enabled, denoise: enabled && denoise };
}
