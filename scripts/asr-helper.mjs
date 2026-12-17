#!/usr/bin/env node
// PalmPad local ASR helper.
//
// Speaks newline-delimited JSON on stdin/stdout and transcribes 16 kHz mono
// s16le PCM with the transcribe-cpp engine + SenseVoice model that Orca has
// already installed on this PC. The model is loaded once and reused across
// requests; requests are serialized. No text ever goes to a cloud service.
//
// Protocol (one JSON object per line):
//   in : {"id": 1, "cmd": "transcribe", "pcm": "/tmp/x.s16le",
//         "engine": ".../dist/index.js", "model": "...gguf", "backend": "cpu"}
//   out: {"id": 1, "ok": true, "text": "...", "language": "zh"}
//   out: {"id": 1, "ok": false, "code": "engine_error", "message": "..."}
//
// The helper also works as a one-shot CLI for manual checks:
//   node scripts/asr-helper.mjs --pcm /tmp/x.s16le [--engine PATH] [--model PATH]

import { existsSync, readFileSync, unlinkSync } from "node:fs";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const SAMPLE_RATE = 16000;
// Leave a safety margin below the model's 30 s hard cap.
const SEGMENT_SAMPLES = 29 * SAMPLE_RATE;
const SPLIT_SEARCH_SAMPLES = 5 * SAMPLE_RATE;
const FRAME_SAMPLES = 320; // 20 ms
const MIN_SPEECH_SECONDS = 0.2;
const SILENCE_RMS = 0.0015;
const DEFAULT_IDLE_MS = 5 * 60 * 1000;

// stdout carries protocol replies only; library logs go to stderr.
const writeReply = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);
console.log = (...args) => console.error(...args);

function helperError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function defaultEnginePath() {
  const root = process.env.PALMPAD_ORCA_DIR || "/opt/Orca";
  return `${root}/resources/node_modules/transcribe-cpp/dist/index.js`;
}

function defaultModelPath() {
  const configHome =
    process.env.XDG_CONFIG_HOME ||
    (process.env.HOME ? `${process.env.HOME}/.config` : "");
  return `${configHome}/orca/speech-models/sense-voice-zh-en-ja-ko-yue/SenseVoiceSmall-Q8_0.gguf`;
}

function resolvePaths(request = {}) {
  return {
    engine:
      request.engine || process.env.PALMPAD_ASR_ENGINE_PATH || defaultEnginePath(),
    model: request.model || process.env.PALMPAD_ASR_MODEL || defaultModelPath(),
    backend: request.backend || process.env.PALMPAD_ASR_BACKEND || "cpu",
  };
}

function readPcm16(path) {
  let raw;
  try {
    raw = readFileSync(path);
  } catch (error) {
    throw helperError("invalid_pcm", `无法读取录音数据：${error.message}`);
  }
  if (raw.length < 2) {
    throw helperError("empty_audio", "录音数据为空");
  }
  const count = Math.floor(raw.length / 2);
  const samples = new Float32Array(count);
  for (let index = 0; index < count; index += 1) {
    samples[index] = raw.readInt16LE(index * 2) / 32768;
  }
  return samples;
}

function frameRms(samples, start, end) {
  let sum = 0;
  const length = end - start;
  for (let index = start; index < end; index += 1) {
    const value = samples[index];
    sum += value * value;
  }
  return Math.sqrt(sum / Math.max(1, length));
}

/** Find the leading/trailing speech bounds so silence does not waste a window. */
function speechRange(samples) {
  const frames = Math.floor(samples.length / FRAME_SAMPLES);
  if (frames === 0) return { start: 0, end: 0 };
  const rms = new Float32Array(frames);
  let peak = 0;
  for (let index = 0; index < frames; index += 1) {
    const start = index * FRAME_SAMPLES;
    const value = frameRms(samples, start, start + FRAME_SAMPLES);
    rms[index] = value;
    if (value > peak) peak = value;
  }
  if (peak < SILENCE_RMS) return { start: 0, end: 0 };
  const threshold = Math.max(SILENCE_RMS, peak * 0.04);
  let first = 0;
  while (first < frames && rms[first] < threshold) first += 1;
  let last = frames - 1;
  while (last >= first && rms[last] < threshold) last -= 1;
  if (first > last) return { start: 0, end: 0 };
  const margin = Math.round(0.15 * SAMPLE_RATE);
  const start = Math.max(0, first * FRAME_SAMPLES - margin);
  const end = Math.min(samples.length, (last + 1) * FRAME_SAMPLES + margin);
  return { start, end };
}

/**
 * Split speech into <=29 s pieces. The cut lands on the quietest 20 ms frame
 * near the end of the window, so words are rarely cut in half.
 */
function splitSegments(samples) {
  if (samples.length <= SEGMENT_SAMPLES) return [samples];
  const segments = [];
  let start = 0;
  while (samples.length - start > SEGMENT_SAMPLES) {
    const searchStart = start + SEGMENT_SAMPLES - SPLIT_SEARCH_SAMPLES;
    const searchEnd = start + SEGMENT_SAMPLES;
    let best = searchEnd;
    let bestRms = Infinity;
    for (let position = searchStart; position + FRAME_SAMPLES <= searchEnd; position += FRAME_SAMPLES) {
      const value = frameRms(samples, position, position + FRAME_SAMPLES);
      if (value < bestRms) {
        bestRms = value;
        best = position;
      }
    }
    segments.push(samples.slice(start, best));
    start = best;
  }
  if (start < samples.length) segments.push(samples.slice(start));
  return segments;
}

function isAsciiWordChar(ch) {
  return /[A-Za-z0-9]/.test(ch);
}

function joinSegments(parts) {
  let out = "";
  for (const part of parts) {
    if (!part) continue;
    if (!out) {
      out = part;
      continue;
    }
    const last = out[out.length - 1];
    const first = part[0];
    const needsSpace =
      (isAsciiWordChar(last) && isAsciiWordChar(first)) ||
      (/[.!?,;:]/.test(last) && isAsciiWordChar(first));
    out += needsSpace ? ` ${part}` : part;
  }
  return out.trim();
}

let engineModule = null;
let model = null;
let modelKey = "";

function disposeModel() {
  if (model) {
    try {
      model.dispose();
    } catch {
      // The native model may already be gone.
    }
    model = null;
    modelKey = "";
  }
}

async function ensureModel(paths) {
  for (const [kind, path] of [
    ["engine_missing", paths.engine],
    ["model_missing", paths.model],
  ]) {
    if (!path || !existsSync(path)) {
      throw helperError(
        kind,
        kind === "engine_missing"
          ? `未找到本地语音识别引擎：${path || "(未配置)"}`
          : `未找到本地语音识别模型：${path || "(未配置)"}`,
      );
    }
  }
  const key = `${paths.engine}\n${paths.model}\n${paths.backend}`;
  if (model && modelKey === key) return model;
  disposeModel();
  try {
    engineModule = await import(pathToFileURL(paths.engine).href);
    if (typeof engineModule.initialize === "function") {
      await engineModule.initialize();
    }
    const Loader = engineModule.TranscribeModel;
    if (!Loader || typeof Loader.load !== "function") {
      throw new Error("transcribe-cpp module has no TranscribeModel.load");
    }
    model = await Loader.load(paths.model, { backend: paths.backend });
    modelKey = key;
    return model;
  } catch (error) {
    disposeModel();
    throw helperError(
      "engine_load_failed",
      `加载本地语音识别引擎/模型失败：${error.message || String(error)}`,
    );
  }
}

async function transcribeRequest(request) {
  const paths = resolvePaths(request);
  const pcmPath = request.pcm;
  if (!pcmPath) throw helperError("bad_request", "missing pcm path");
  let samples;
  try {
    samples = readPcm16(pcmPath);
  } finally {
    try {
      unlinkSync(pcmPath);
    } catch {
      // The caller removes it too; either removal is enough.
    }
  }
  const range = speechRange(samples);
  const minSamples = Math.round(MIN_SPEECH_SECONDS * SAMPLE_RATE);
  if (range.end - range.start < minSamples) {
    return { ok: true, text: "", language: null };
  }
  const speech = samples.slice(range.start, range.end);
  const segments = splitSegments(speech);
  const loaded = await ensureModel(paths);
  const texts = [];
  let language = null;
  let truncated = false;
  for (const segment of segments) {
    // Hard guard: a single call must never exceed the model's window.
    const window = segment.length > SEGMENT_SAMPLES ? segment.slice(0, SEGMENT_SAMPLES) : segment;
    if (window.length < segment.length) truncated = true;
    const result = await loaded.transcribe(window, { timestamps: "none" });
    const text = typeof result?.text === "string" ? result.text.trim() : "";
    if (result?.truncated) truncated = true;
    if (text) {
      texts.push(text);
      if (!language && typeof result?.language === "string" && result.language) {
        language = result.language;
      }
    }
  }
  return { ok: true, text: joinSegments(texts), language, truncated };
}

let idleMs = Number(process.env.PALMPAD_ASR_IDLE_MS);
if (!Number.isFinite(idleMs) || idleMs <= 0) idleMs = DEFAULT_IDLE_MS;
let idleTimer = null;

function armIdle() {
  if (idleTimer) clearTimeout(idleTimer);
  idleTimer = setTimeout(() => {
    disposeModel();
    process.exit(0);
  }, idleMs);
  idleTimer.unref?.();
}

function runOneShot(argv) {
  const args = Object.fromEntries(
    argv.map((arg, index) => (arg.startsWith("--") ? [arg.slice(2), argv[index + 1]] : null)).filter(Boolean),
  );
  if (!args.pcm) {
    console.error("usage: asr-helper.mjs --pcm FILE [--engine PATH] [--model PATH] [--backend cpu]");
    process.exit(2);
  }
  transcribeRequest({
    pcm: args.pcm,
    engine: args.engine,
    model: args.model,
    backend: args.backend,
  })
    .then((result) => {
      writeReply(result);
      disposeModel();
      process.exit(result.ok ? 0 : 1);
    })
    .catch((error) => {
      writeReply({
        ok: false,
        code: error.code || "engine_error",
        message: error.message || String(error),
      });
      disposeModel();
      process.exit(1);
    });
}

const cliArgs = process.argv.slice(2);
if (cliArgs.includes("--pcm")) {
  runOneShot(cliArgs);
} else {
  const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
  let queue = Promise.resolve();
  lines.on("line", (line) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    queue = queue.then(async () => {
      let request;
      try {
        request = JSON.parse(trimmed);
      } catch {
        writeReply({ id: null, ok: false, code: "bad_request", message: "invalid JSON line" });
        return;
      }
      const id = request?.id ?? null;
      if (idleTimer) {
        clearTimeout(idleTimer);
        idleTimer = null;
      }
      try {
        if (request?.cmd === "transcribe") {
          const result = await transcribeRequest(request);
          writeReply({ id, ...result });
        } else if (request?.cmd === "ping") {
          writeReply({ id, ok: true });
        } else if (request?.cmd === "shutdown") {
          writeReply({ id, ok: true });
          disposeModel();
          process.exit(0);
        } else {
          writeReply({ id, ok: false, code: "bad_request", message: `unknown command: ${request?.cmd}` });
        }
      } catch (error) {
        writeReply({
          id,
          ok: false,
          code: error.code || "engine_error",
          message: error.message || String(error),
        });
      } finally {
        armIdle();
      }
    });
  });
  lines.on("close", () => {
    queue.finally(() => {
      disposeModel();
      process.exit(0);
    });
  });
  armIdle();
}
