import { app } from "./state.svelte.js";
import {
  formatFields,
  formatMain,
  formatVars,
  type TelemetrySnapshot,
} from "../telemetry";

const telemetry = $derived.by((): TelemetrySnapshot => {
  app.hudTick;
  return {
    connected: app.connected,
    latencyMs: app.latency,
    audioFrames: app.audio.frameCount,
    audioBytes: app.audio.byteCount,
    audioUnderruns: app.audio.underrunCount,
    audioCoverage: app.audio.coverage,
    autoSend: app.autoSend,
    inputBackend: app.inputBackend,
    inputDetail: app.inputDetail,
    audioBackend: app.audioBackend,
    pointerEvents: app.counters.pointer,
    keyEvents: app.counters.key,
    commits: app.counters.commits,
    host: app.serverHost,
    paired: app.paired,
    pointerSpeed: app.padSpeed,
    video:
      app.videoOpen && app.videoPhase === "playing" && app.videoStats
        ? {
            width: app.videoStats.width,
            height: app.videoStats.height,
            fps: app.videoStats.fps,
            bitrateKbps: app.videoStats.bitrateKbps,
          }
        : null,
  };
});

export function hudMain(): string {
  return formatMain(telemetry);
}

export function hudVars(): string {
  return formatVars(telemetry);
}

export function hudFields() {
  return formatFields(telemetry);
}
