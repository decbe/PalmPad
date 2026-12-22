import { describe, expect, it } from "vitest";

import {
  ASR_MAX_BYTES,
  ASR_SAMPLE_RATE,
  DictationController,
  MicError,
  MicRecorder,
  Pcm16Resampler,
  appendDictation,
  describeMicError,
  pcm16ToBytes,
  sanitizeAsrStatus,
  type AsrClientLike,
  type AudioContextLike,
  type AudioNodeLike,
  type DictationState,
  type MediaDevicesLike,
  type MediaStreamLike,
  type RecorderLike,
  type ScriptProcessorLike,
} from "../src/lib/asr";

function int16Of(bytes: Uint8Array): number[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const samples: number[] = [];
  for (let offset = 0; offset + 1 < bytes.length; offset += 2) {
    samples.push(view.getInt16(offset, true));
  }
  return samples;
}

describe("PCM resampling and encoding", () => {
  it("resamples 48 kHz to 16 kHz with the expected sample count and shape", () => {
    const resampler = new Pcm16Resampler(48_000);
    // 480 samples of a 1 kHz sine at 48 kHz → about 160 samples at 16 kHz.
    const input = new Float32Array(480);
    for (let index = 0; index < input.length; index += 1) {
      input[index] = Math.sin((2 * Math.PI * 1000 * index) / 48_000);
    }
    const output = resampler.push(input);
    expect(output.length).toBeGreaterThanOrEqual(158);
    expect(output.length).toBeLessThanOrEqual(161);
    expect(Math.max(...output)).toBeGreaterThan(25_000);
    expect(Math.min(...output)).toBeLessThan(-25_000);
  });

  it("keeps resampling continuous across streaming blocks", () => {
    const whole = new Pcm16Resampler(24_000);
    const streamed = new Pcm16Resampler(24_000);
    const signal = new Float32Array(2400);
    for (let index = 0; index < signal.length; index += 1) {
      signal[index] = Math.sin((2 * Math.PI * 440 * index) / 24_000) * 0.5;
    }
    const all = whole.push(signal);
    const parts: number[] = [];
    for (let offset = 0; offset < signal.length; offset += 400) {
      parts.push(...streamed.push(signal.subarray(offset, offset + 400)));
    }
    expect(parts.length).toBe(all.length);
    // The one-sample delay inherent to linear interpolation is consistent;
    // values must be close, not shifted or reset by block boundaries.
    const maxDelta = Math.max(
      ...all.map((value, index) => Math.abs(value - (parts[index] ?? 0))),
    );
    expect(maxDelta).toBeLessThanOrEqual(1200);
  });

  it("serialises little-endian s16le bytes", () => {
    const bytes = pcm16ToBytes(Int16Array.from([0, 1, -1, 0x1234, -12345]));
    expect(Array.from(bytes)).toEqual([0x00, 0x00, 0x01, 0x00, 0xff, 0xff, 0x34, 0x12, 0xc7, 0xcf]);
    expect(int16Of(bytes)).toEqual([0, 1, -1, 0x1234, -12345]);
  });
});

class FakeNode implements AudioNodeLike {
  readonly targeted: AudioNodeLike[] = [];
  disconnected = false;

  constructor(readonly kind: string) {}

  connect(destination: AudioNodeLike): void {
    this.targeted.push(destination);
  }

  disconnect(): void {
    this.disconnected = true;
  }
}

class FakeGain extends FakeNode {
  readonly gain = { value: 1 };
}

class FakeProcessor extends FakeNode implements ScriptProcessorLike {
  onaudioprocess: ScriptProcessorLike["onaudioprocess"] = null;

  constructor() {
    super("processor");
  }

  emit(samples: Float32Array): void {
    this.onaudioprocess?.({
      inputBuffer: {
        numberOfChannels: 1,
        length: samples.length,
        getChannelData: () => samples,
      },
    });
  }
}

class FakeContext implements AudioContextLike {
  readonly sampleRate = 48_000;
  state = "running";
  readonly destination = new FakeNode("destination");
  readonly sources: FakeNode[] = [];
  processers: FakeProcessor[] = [];
  gains: FakeGain[] = [];
  resumed = 0;
  closed = 0;

  createMediaStreamSource(): FakeNode {
    const source = new FakeNode("source");
    this.sources.push(source);
    return source;
  }

  createScriptProcessor(): ScriptProcessorLike {
    const processor = new FakeProcessor();
    this.processers.push(processor);
    return processor;
  }

  createGain(): FakeGain {
    const gain = new FakeGain("gain");
    this.gains.push(gain);
    return gain;
  }

  async resume(): Promise<void> {
    this.resumed += 1;
    this.state = "running";
  }

  async close(): Promise<void> {
    this.closed += 1;
  }
}

function fakeStream(): MediaStreamLike & { tracks: Array<{ stopped: boolean; stop(): void }> } {
  const tracks = [
    {
      stopped: false,
      stop() {
        this.stopped = true;
      },
    },
  ];
  return {
    tracks,
    getTracks() {
      return tracks;
    },
  };
}

describe("MicRecorder", () => {
  it("captures the microphone, resamples and stops cleanly", async () => {
    const stream = fakeStream();
    const context = new FakeContext();
    const devices: MediaDevicesLike = {
      async getUserMedia() {
        return stream;
      },
    };
    const recorder = new MicRecorder({
      mediaDevices: devices,
      createContext: () => context,
      isSecureContext: () => true,
    });
    const chunks: Uint8Array[] = [];
    await recorder.start((pcm) => chunks.push(pcm));
    expect(context.sources).toHaveLength(1);
    expect(context.processers).toHaveLength(1);
    expect(context.gains).toHaveLength(1);
    const source = context.sources[0];
    const processor = context.processers[0];
    const gain = context.gains[0];
    // The source must feed the processor, otherwise the input buffer is silent.
    expect(source.targeted).toEqual([processor]);
    expect(processor.targeted).toEqual([gain]);
    expect(gain.gain.value).toBe(0);
    expect(gain.targeted).toEqual([context.destination]);
    const input = new Float32Array(4096);
    for (let index = 0; index < input.length; index += 1) {
      input[index] = Math.sin((2 * Math.PI * 440 * index) / 48_000) * 0.8;
    }
    processor.emit(input);
    expect(chunks).toHaveLength(1);
    // 4096 samples at 48 kHz is 1365 samples at 16 kHz = 2730 bytes.
    expect(chunks[0].length).toBeGreaterThan(2700);
    expect(chunks[0].length % 2).toBe(0);
    await recorder.stop();
    expect(context.closed).toBe(1);
    expect(source.disconnected).toBe(true);
    expect(processor.disconnected).toBe(true);
    expect(gain.disconnected).toBe(true);
    expect(stream.tracks[0].stopped).toBe(true);
    // Events after stop are ignored.
    processor.emit(input);
    expect(chunks).toHaveLength(1);
  });

  it("resumes a suspended AudioContext before capturing", async () => {
    const stream = fakeStream();
    const context = new FakeContext();
    context.state = "suspended";
    const recorder = new MicRecorder({
      mediaDevices: {
        async getUserMedia() {
          return stream;
        },
      },
      createContext: () => context,
      isSecureContext: () => true,
    });
    await recorder.start(() => undefined);
    expect(context.resumed).toBe(1);
    await recorder.stop();
  });

  it("maps permission, missing-device and insecure-context failures", async () => {
    const denied = new MicRecorder({
      mediaDevices: {
        async getUserMedia() {
          const error = new Error("denied");
          error.name = "NotAllowedError";
          throw error;
        },
      },
      createContext: () => new FakeContext(),
      isSecureContext: () => true,
    });
    await expect(denied.start(() => undefined)).rejects.toBeInstanceOf(MicError);
    await expect(denied.start(() => undefined)).rejects.toThrow(/麦克风权限被拒绝/);

    const missing = new MicRecorder({
      mediaDevices: {
        async getUserMedia() {
          const error = new Error("missing");
          error.name = "NotFoundError";
          throw error;
        },
      },
      createContext: () => new FakeContext(),
      isSecureContext: () => true,
    });
    await expect(missing.start(() => undefined)).rejects.toThrow(/没有找到麦克风/);

    const insecure = new MicRecorder({
      mediaDevices: undefined,
      createContext: () => new FakeContext(),
      isSecureContext: () => false,
    });
    await expect(insecure.start(() => undefined)).rejects.toThrow(/安全环境/);
    expect(describeMicError(Object.assign(new Error("busy"), { name: "NotReadableError" }))).toContain(
      "占用",
    );
  });
});

class FakeRecorder implements RecorderLike {
  onPcm: ((pcm: Uint8Array) => void) | null = null;
  started = 0;
  stopped = 0;
  failure: unknown = null;

  async start(onPcm: (pcm: Uint8Array) => void): Promise<void> {
    this.started += 1;
    if (this.failure) throw this.failure;
    this.onPcm = onPcm;
  }

  async stop(): Promise<void> {
    this.stopped += 1;
    this.onPcm = null;
  }

  emit(pcm: Uint8Array): void {
    this.onPcm?.(pcm);
  }
}

class FakeClient implements AsrClientLike {
  calls: string[] = [];
  chunks: Uint8Array[] = [];
  stopResult = "你好世界";
  stopFailure: unknown = null;
  manualStop: {
    resolve: (result: { id: string; text: string; language?: string | null }) => void;
    reject: (error: unknown) => void;
    promise: Promise<{ id: string; text: string; language?: string | null }>;
  } | null = null;

  asrStart(id: string): void {
    this.calls.push(`start:${id}`);
  }

  asrChunk(id: string, data: Uint8Array): void {
    this.calls.push(`chunk:${id}:${data.length}`);
    this.chunks.push(data);
  }

  asrStop(id: string): Promise<{ id: string; text: string; language?: string | null }> {
    this.calls.push(`stop:${id}`);
    if (this.stopFailure) return Promise.reject(this.stopFailure);
    if (this.manualStop) return this.manualStop.promise;
    return Promise.resolve({ id, text: this.stopResult, language: "zh" });
  }

  asrCancel(id: string): void {
    this.calls.push(`cancel:${id}`);
  }

  manual(): void {
    let resolve!: (result: { id: string; text: string; language?: string | null }) => void;
    let reject!: (error: unknown) => void;
    const promise = new Promise<{ id: string; text: string; language?: string | null }>(
      (res, rej) => {
        resolve = res;
        reject = rej;
      },
    );
    this.manualStop = { resolve, reject, promise };
  }
}

function harness(options: { recorder?: FakeRecorder; manual?: boolean } = {}) {
  const recorder = options.recorder ?? new FakeRecorder();
  const states: DictationState[] = [];
  const texts: string[] = [];
  const errors: string[] = [];
  const notices: string[] = [];
  let seq = 0;
  const controller = new DictationController({
    createRecorder: () => recorder,
    newId: () => `id-${++seq}`,
    onState: (state) => states.push(state),
    onText: (text) => texts.push(text),
    onError: (message) => errors.push(message),
    onNotice: (message) => notices.push(message),
  });
  const client = new FakeClient();
  if (options.manual) client.manual();
  return { controller, recorder, client, states, texts, errors, notices };
}

describe("DictationController", () => {
  it("streams PCM chunks and appends the recognised text without sending", async () => {
    const { controller, recorder, client, states, texts } = harness();
    await controller.toggle(client, true);
    expect(controller.current).toBe("recording");
    expect(client.calls).toEqual(["start:id-1"]);
    recorder.emit(new Uint8Array(320));
    recorder.emit(new Uint8Array(640));
    expect(client.chunks.map((chunk) => chunk.length)).toEqual([320, 640]);

    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    expect(recorder.stopped).toBe(1);
    expect(client.calls).toEqual([
      "start:id-1",
      "chunk:id-1:320",
      "chunk:id-1:640",
      "stop:id-1",
    ]);
    expect(texts).toEqual(["你好世界"]);
    expect(states).toEqual(["starting", "recording", "transcribing", "idle"]);
    // Dictation only hands text to the draft; App.svelte never auto-sends.
    expect("commit" in client).toBe(false);
  });

  it("does not start when disconnected or when the microphone is denied", async () => {
    const { controller, recorder, client, errors, states } = harness();
    await controller.toggle(client, false);
    expect(controller.current).toBe("idle");
    expect(errors[0]).toContain("未连接电脑");
    expect(recorder.started).toBe(0);

    errors.length = 0;
    recorder.failure = new MicError("permission", "麦克风权限被拒绝，请在系统或浏览器设置中允许使用麦克风");
    await controller.toggle(client, true);
    expect(states.at(-1)).toBe("idle");
    expect(errors[0]).toContain("麦克风权限被拒绝");
    expect(client.calls).toEqual([]);
  });

  it("maps mic failures without leaving the button stuck", async () => {
    const { controller, recorder, client, errors } = harness();
    recorder.failure = Object.assign(new Error("missing"), { name: "NotFoundError" });
    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    expect(errors[0]).toContain("没有找到麦克风");
  });

  it("cancels a pending transcription when tapped again", async () => {
    const { controller, client, texts, errors, states } = harness({ manual: true });
    await controller.toggle(client, true);
    const finishing = controller.toggle(client, true);
    await Promise.resolve();
    expect(controller.current).toBe("transcribing");
    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    expect(client.calls).toContain("cancel:id-1");
    expect(states.at(-1)).toBe("idle");
    client.manualStop?.resolve({ id: "id-1", text: "迟到的结果" });
    await finishing;
    expect(texts).toEqual([]);
    expect(errors).toEqual([]);
  });

  it("handles an asynchronous asr_error while still recording", async () => {
    const { controller, client, recorder, errors, states } = harness();
    await controller.toggle(client, true);
    const handled = controller.handleRemoteError(
      "id-1",
      "too_long",
      "单次语音最长 60 秒，已自动结束",
    );
    expect(handled).toBe(true);
    expect(controller.current).toBe("idle");
    expect(recorder.stopped).toBe(1);
    expect(states.at(-1)).toBe("idle");
    expect(errors[0]).toContain("60 秒");
    expect(controller.handleRemoteError("other", "engine_error", "x")).toBe(false);
  });

  it("turns a host permission error into Chinese and stops the mic", async () => {
    const { controller, client, recorder, errors } = harness();
    await controller.toggle(client, true);
    const handled = controller.handleHostError("device lacks scope: asr");
    expect(handled).toBe(true);
    expect(controller.current).toBe("idle");
    expect(recorder.stopped).toBe(1);
    expect(errors[0]).toContain("语音识别权限");
    expect(controller.handleHostError("other error")).toBe(false);
  });

  it("maps asr_stop failures to readable errors", async () => {
    const { controller, client, errors, texts } = harness();
    await controller.toggle(client, true);
    client.stopFailure = Object.assign(new Error("缺少模型"), { code: "asr_unavailable" });
    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    expect(texts).toEqual([]);
    expect(errors[0]).toBe("缺少模型");
  });

  it("treats empty recognised text as no speech", async () => {
    const { controller, client, errors, texts } = harness();
    client.stopResult = "   ";
    await controller.toggle(client, true);
    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    expect(texts).toEqual([]);
    expect(errors[0]).toContain("没有识别到语音");
  });

  it("caps the stream at 60 seconds and auto-stops", async () => {
    const { controller, recorder, client, notices, texts } = harness();
    await controller.toggle(client, true);
    const half = ASR_MAX_BYTES / 2;
    recorder.emit(new Uint8Array(half));
    recorder.emit(new Uint8Array(half));
    expect(client.chunks.reduce((sum, chunk) => sum + chunk.length, 0)).toBe(ASR_MAX_BYTES);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(controller.current).toBe("idle");
    expect(notices.some((message) => message.includes("60 秒"))).toBe(true);
    expect(client.calls.some((call) => call.startsWith("stop:id-1"))).toBe(true);
    expect(texts).toEqual(["你好世界"]);
  });

  it("resets quietly on disconnect", async () => {
    const { controller, recorder, client, errors, states } = harness();
    await controller.toggle(client, true);
    controller.reset();
    expect(controller.current).toBe("idle");
    expect(recorder.stopped).toBe(1);
    expect(states.at(-1)).toBe("idle");
    expect(errors).toEqual([]);
    expect(client.calls).not.toContain("cancel:id-1");
  });

  it("cancels the permission prompt when tapped during starting", async () => {
    let resolveStart!: () => void;
    const recorder: RecorderLike = {
      started: 0,
      stopped: 0,
      start() {
        this.started += 1;
        return new Promise<void>((resolve) => {
          resolveStart = resolve;
        });
      },
      stop() {
        this.stopped += 1;
        return Promise.resolve();
      },
    };
    const states: DictationState[] = [];
    const controller = new DictationController({
      createRecorder: () => recorder,
      onState: (state) => states.push(state),
    });
    const client = new FakeClient();
    const starting = controller.toggle(client, true);
    expect(controller.current).toBe("starting");
    await controller.toggle(client, true);
    expect(controller.current).toBe("idle");
    resolveStart();
    await starting;
    expect(recorder.stopped).toBe(1);
    expect(client.calls).toEqual([]);
    expect(states).toEqual(["starting", "idle"]);
  });
});

describe("draft and status helpers", () => {
  it("appends dictation without clobbering the draft", () => {
    expect(appendDictation("", "你好")).toBe("你好");
    expect(appendDictation("已有内容", "，继续")).toBe("已有内容，继续");
    expect(appendDictation("已有内容", "继续")).toBe("已有内容继续");
    expect(appendDictation("hello", "world")).toBe("hello world");
    expect(appendDictation("hello ", "world")).toBe("hello world");
    expect(appendDictation("draft", "  ")).toBe("draft");
  });

  it("sanitises host ASR status config", () => {
    expect(sanitizeAsrStatus({ available: true, detail: null })).toEqual({
      available: true,
      detail: null,
    });
    expect(sanitizeAsrStatus({ available: false, detail: "缺少模型" })).toEqual({
      available: false,
      detail: "缺少模型",
    });
    expect(sanitizeAsrStatus({ detail: "x" })).toBeNull();
    expect(sanitizeAsrStatus("on")).toBeNull();
  });
});
