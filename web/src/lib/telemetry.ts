/**
 * Pure model for the always-on telemetry HUD.
 *
 * The HUD is read-only and never receives pointer events. It comes in two
 * forms: a field panel in the touchpad's top-right corner (one label/value row
 * per fact, values right-aligned) and a top strip that also carries a compact
 * `PALMPAD_*` line so the same numbers can be compared with the PC's logs.
 * Formatting lives here, away from the DOM, so the wording and the omission
 * rules are unit-testable.
 */

export type HudMode = "off" | "watermark" | "strip";

export interface HudConfig {
  mode: HudMode;
  /** 0.1 – 0.6; watermark defaults low enough to read through. */
  opacity: number;
}

// The panel is the default: it sits in the pad's top-right corner, out of the
// way of the gestures. The PC can still switch to the strip or turn it off.
export const DEFAULT_HUD: HudConfig = { mode: "watermark", opacity: 0.22 };

export function sanitizeHud(value: unknown): HudConfig {
  const record =
    value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  const mode: HudMode =
    record.mode === "off" || record.mode === "strip" || record.mode === "watermark"
      ? record.mode
      : DEFAULT_HUD.mode;
  const raw = Number(record.opacity);
  const opacity = Number.isFinite(raw)
    ? Math.min(0.6, Math.max(0.1, raw))
    : DEFAULT_HUD.opacity;
  return { mode, opacity };
}

export interface VideoTelemetry {
  width: number;
  height: number;
  fps: number;
  bitrateKbps: number;
}

export interface TelemetrySnapshot {
  connected: boolean;
  latencyMs: number | null;
  audioFrames: number;
  audioBytes: number;
  audioUnderruns: number;
  /** Received / expected frames while playing; null before audio starts. */
  audioCoverage: number | null;
  autoSend: boolean;
  inputBackend: string;
  inputDetail: string | null;
  audioBackend: string;
  pointerEvents: number;
  keyEvents: number;
  commits: number;
  /** Live touchpad speed in px/s; the panel keeps a row for it even at rest. */
  pointerSpeed: number;
  /** PC address as typed by the user (host:port). */
  host: string;
  paired: boolean;
  /** Last reported video stats while the viewer is playing; null otherwise. */
  video?: VideoTelemetry | null;
}

export function formatMain(s: TelemetrySnapshot): string {
  const parts: string[] = [];
  if (!s.connected) {
    parts.push("未连接");
  } else {
    parts.push("已连接");
    if (s.latencyMs !== null) parts.push(`${Math.max(0, Math.round(s.latencyMs))}ms`);
  }
  if (s.audioFrames > 0) {
    let audio = `音频 ${s.audioFrames}帧/${formatBytes(s.audioBytes)}`;
    if (s.audioCoverage !== null) {
      audio += ` 覆盖${Math.round(Math.min(1, Math.max(0, s.audioCoverage)) * 100)}%`;
    }
    if (s.audioUnderruns > 0) audio += ` 欠载${s.audioUnderruns}`;
    parts.push(audio);
  }
  parts.push(`上屏 ${s.autoSend ? "自动" : "手动"}`);
  if (s.inputBackend) parts.push(`输入 ${s.inputBackend}`);
  if (s.video) {
    parts.push(
      `画面 ${s.video.width}×${s.video.height} ${Math.max(0, Math.round(s.video.fps))}fps ${Math.max(0, Math.round(s.video.bitrateKbps))}kbps`,
    );
  }
  parts.push(`指针 ${s.pointerEvents}`);
  parts.push(`按键 ${s.keyEvents}`);
  parts.push(`上屏 ${s.commits}`);
  return parts.join(" · ");
}

export function formatVars(s: TelemetrySnapshot): string {
  if (!s.connected) {
    const host = s.host || "未填写地址";
    return `连接方式 ${s.paired ? "已配对身份" : "扫码 / 令牌"} · ${host}`;
  }
  const vars = [
    `PALMPAD_TEXT_MODE=${s.autoSend ? "auto" : "manual"}`,
    `PALMPAD_INPUT=${s.inputBackend || "unknown"}`,
    `PALMPAD_AUDIO=${s.audioBackend || "unknown"}`,
    `PALMPAD_AUDIO_FRAMES=${s.audioFrames}`,
    `PALMPAD_AUDIO_BYTES=${s.audioBytes}`,
    `PALMPAD_AUDIO_UNDERRUNS=${s.audioUnderruns}`,
  ];
  if (s.audioCoverage !== null) {
    vars.push(
      `PALMPAD_AUDIO_COVERAGE=${s.audioCoverage.toFixed(3)}`,
    );
  }
  vars.push(
    `PALMPAD_POINTER_EVENTS=${s.pointerEvents}`,
    `PALMPAD_KEY_EVENTS=${s.keyEvents}`,
    `PALMPAD_COMMITS=${s.commits}`,
  );
  if (s.latencyMs !== null) {
    vars.push(`PALMPAD_LATENCY_MS=${Math.max(0, Math.round(s.latencyMs))}`);
  }
  if (s.video) {
    vars.push(
      `PALMPAD_VIDEO=${s.video.width}x${s.video.height}@${Math.max(0, Math.round(s.video.fps))}fps/${Math.max(0, Math.round(s.video.bitrateKbps))}kbps`,
    );
  }
  if (s.inputDetail) vars.push(`PALMPAD_INPUT_DETAIL=${s.inputDetail}`);
  return vars.join(" ");
}

export interface HudField {
  label: string;
  value: string;
}

/**
 * Field-per-row view of the same facts, drawn in the touchpad's top-right
 * corner. The panel is always visible; rows that carry no meaning yet (audio
 * before the stream starts, coverage before playback) are left out instead of
 * showing zeroes, and the speed row stays so the panel never collapses.
 */
export function formatFields(s: TelemetrySnapshot): HudField[] {
  const fields: HudField[] = [
    { label: "连接", value: s.connected ? "已连接" : "未连接" },
  ];
  if (!s.connected) return fields;
  if (s.latencyMs !== null) {
    fields.push({
      label: "延迟",
      value: `${Math.max(0, Math.round(s.latencyMs))} ms`,
    });
  }
  if (s.video) {
    fields.push({
      label: "画面",
      value: `${s.video.width}×${s.video.height} · ${Math.max(0, Math.round(s.video.fps))}fps · ${Math.max(0, Math.round(s.video.bitrateKbps))}kbps`,
    });
  }
  if (s.audioFrames > 0) {
    fields.push({
      label: "音频",
      value: `${s.audioFrames} 帧 · ${formatBytes(s.audioBytes)}`,
    });
    if (s.audioCoverage !== null) {
      fields.push({
        label: "覆盖",
        value: `${Math.round(Math.min(1, Math.max(0, s.audioCoverage)) * 100)}%`,
      });
    }
    if (s.audioUnderruns > 0) {
      fields.push({ label: "欠载", value: String(s.audioUnderruns) });
    }
  }
  fields.push({ label: "发送", value: s.autoSend ? "自动" : "手动" });
  fields.push({ label: "指针", value: String(s.pointerEvents) });
  fields.push({
    label: "速度",
    value: `${Math.max(0, Math.round(s.pointerSpeed))} px/s`,
  });
  return fields;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}
