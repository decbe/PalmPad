import { describe, expect, it, vi } from "vitest";
import { blake3 } from "@noble/hashes/blake3";
import { LaneCipher } from "../src/lib/lane";
import {
  encodeMediaFrame,
  encodeVideoPayload,
  KIND_VIDEO_H264,
  MIC_PCM_FRAME_SAMPLES,
  KIND_MIC_PCM16,
} from "../src/lib/media";
import { parseVideoMessage, WsVideoController } from "../src/lib/wsVideo";
import { mapWsVideoPhase } from "../src/lib/mediaFallback";
import { WsMicError } from "../src/lib/wsMic";
import { describeRtcMicError, MIC_PROMPT_MESSAGE, MIC_UNAVAILABLE_MESSAGE } from "../src/lib/micSession";
import { avc1CodecFromSps, avcCDecoderDescription, fmp4InitSegment, fmp4MediaSegment } from "../src/lib/h264";
import { pcmFrames, WsMicController, WsMicError } from "../src/lib/wsMic";
import { RequestError } from "../src/lib/client";
import { MIC_PROMPT_MESSAGE, MIC_UNAVAILABLE_MESSAGE } from "../src/lib/micSession";

const HASH = blake3(new TextEncoder().encode("test-session"));

/** Server→phone media frames: the server seals with `r2i`, the phone opens with `i2r`. */
function sealers() {
  const server = LaneCipher.forPeer(HASH, "media", "r2i");
  const phone = LaneCipher.forPeer(HASH, "media", "i2r");
  return {
    sealVideo: (seq: number, annexB: Uint8Array, keyframe: boolean) =>
      server.tx.seal(
        encodeMediaFrame(KIND_VIDEO_H264, 1, seq, seq * 33, keyframe ? 1 : 0, encodeVideoPayload(320, 240, annexB)),
      ),
    sealVideoSized: (seq: number, width: number, height: number, annexB: Uint8Array, keyframe: boolean) =>
      server.tx.seal(
        encodeMediaFrame(KIND_VIDEO_H264, 1, seq, seq * 33, keyframe ? 1 : 0, encodeVideoPayload(width, height, annexB)),
      ),
    sealAudio: (payload: Uint8Array) => server.tx.seal(encodeMediaFrame(0x10, 1, 0, 0, 0, payload)),
    rx: phone.rx,
  };
}

const SPS = new Uint8Array([0x67, 0x42, 0xe0, 0x1f, 0x8a]);
const PPS = new Uint8Array([0x68, 0xce, 0x3c, 0x80]);
const IDR = new Uint8Array([0x65, 0x88, 0x84]);
const IDR_AU = new Uint8Array([0, 0, 0, 1, ...SPS, 0, 0, 1, ...PPS, 0, 0, 0, 1, ...IDR]);
const P_AU = new Uint8Array([0, 0, 0, 1, 0x41, 0x9a]);

describe("parseVideoMessage", () => {
  it("drops P frames before the first IDR and accepts the IDR", () => {
    const { sealVideo, rx } = sealers();
    expect(parseVideoMessage(sealVideo(0, P_AU, false), rx, false)).toBeNull();
    const parsed = parseVideoMessage(sealVideo(1, IDR_AU, true), rx, false);
    expect(parsed).not.toBeNull();
    expect(parsed!.keyframe).toBe(true);
    expect(parsed!.width).toBe(320);
    expect(parsed!.height).toBe(240);
    expect(parsed!.ptsMs).toBe(33);
    expect(Array.from(parsed!.annexB)).toEqual(Array.from(IDR_AU));
  });

  it("ignores corrupt or wrong-kind frames", () => {
    const { sealVideo, sealAudio, rx } = sealers();
    expect(parseVideoMessage(new Uint8Array([1, 2, 3]), rx, true)).toBeNull();
    expect(parseVideoMessage(sealAudio(new Uint8Array([1, 2])), rx, true)).toBeNull();
    const valid = sealVideo(0, IDR_AU, true);
    expect(parseVideoMessage(valid, rx, true)).not.toBeNull();
  });
});

class FakeSocket {
  readyState = 0;
  binaryType?: string;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  sent: Uint8Array[] = [];
  closed = false;
  send(data: ArrayBuffer | Uint8Array): void {
    this.sent.push(data instanceof Uint8Array ? data : new Uint8Array(data));
  }
  close(): void {
    this.closed = true;
  }
  open(): void {
    this.readyState = 1;
    this.onopen?.({});
  }
  frame(data: Uint8Array): void {
    this.onmessage?.({ data });
  }
}

describe("WsVideoController", () => {
  it("opens a media socket, decodes an IDR and renders to canvas", async () => {
    const socket = new FakeSocket();
    const keyframeRequests: number[] = [];
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-1", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: () => keyframeRequests.push(1),
      stopWsVideo: vi.fn(),
    };
    const frames: Array<{ data: Uint8Array; keyFrame: boolean }> = [];
    const decoder = {
      configure: vi.fn(),
      decode: (data: { data: Uint8Array; keyFrame: boolean; timestamp: number }) => frames.push(data),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const drawn: unknown[] = [];
    const canvas = {
      width: 0,
      height: 0,
      getContext: () => ({ drawImage: (image: unknown) => drawn.push(image) }),
      captureStream: () => ({ getTracks: () => [{ stop: vi.fn() }] }),
    } as unknown as HTMLCanvasElement;
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas,
      onStream: vi.fn(),
      createDecoder: () => decoder as never,
      socketFactory: () => socket as never,
    });

    const { sealVideo } = sealers();
    const started = controller.start();
    await new Promise((resolve) => setTimeout(resolve, 0)); // let ticket + getUserMedia promises resolve
    socket.open();
    await started;
    socket.frame(sealVideo(0, P_AU, false));
    socket.frame(sealVideo(1, IDR_AU, true));
    socket.frame(sealVideo(2, P_AU, false));
    expect(frames.length).toBe(2);
    expect(frames[0].keyFrame).toBe(true);
    expect(frames[1].keyFrame).toBe(false);
    controller.stop();
    expect(client.stopWsVideo).toHaveBeenCalled();
    expect(socket.closed).toBe(true);
    expect(decoder.close).toHaveBeenCalled();
  });
  it("falls back to an MSE fMP4 source when WebCodecs is unavailable", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-2", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const buffers: Array<{ mime: string; data: Uint8Array }> = [];
    const listeners: Record<string, Array<() => void>> = {};
    const sourceBuffer = {
      updating: false,
      onupdateend: null as (() => void) | null,
      onerror: null as (() => void) | null,
      appendBuffer(data: Uint8Array) {
        buffers.push({ mime, data });
        queueMicrotask(() => {
          for (const fn of [...(listeners.updateend ?? [])]) fn();
        });
      },
      addEventListener(type: string, fn: () => void) {
        (listeners[type] ??= []).push(fn);
      },
      removeEventListener(type: string, fn: () => void) {
        listeners[type] = (listeners[type] ?? []).filter((candidate) => candidate !== fn);
      },
    };
    let mime = "";
    const source = {
      readyState: "open",
      addSourceBuffer(value: string) {
        mime = value;
        return sourceBuffer;
      },
      addEventListener() {},
      removeEventListener() {},
    };
    const video = {
      src: "",
      play: vi.fn(async () => {}),
      captureStream: vi.fn(() => ({ getTracks: () => [{ stop: vi.fn() }] })),
    } as unknown as HTMLVideoElement;
    const objectUrls: string[] = [];
    const realCreate = URL.createObjectURL;
    // The controller turns the MediaSource into an object URL for <video>.
    URL.createObjectURL = vi.fn(() => {
      const url = "blob:mse";
      objectUrls.push(url);
      return url;
    });
    const realRevoke = URL.revokeObjectURL;
    URL.revokeObjectURL = vi.fn((url: string) => {
      const index = objectUrls.indexOf(url);
      if (index >= 0) objectUrls.splice(index, 1);
    });
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      createDecoder: () => null,
      createMediaSource: () => source,
      videoElement: video,
      socketFactory: () => socket as never,
    });
    try {
      const { sealVideo } = sealers();
      const started = controller.start();
      await new Promise((resolve) => setTimeout(resolve, 0));
      socket.open();
      await started;
      socket.frame(sealVideo(0, IDR_AU, true));
      await Promise.resolve();
      expect(buffers.length).toBe(2); // init segment + media segment
      expect(buffers[0].mime).toContain("avc1.42e01f");
      expect(video.src).toBe("blob:mse");
      expect(objectUrls.length).toBe(1);
      controller.stop();
      expect(objectUrls.length).toBe(0);
      expect(client.stopWsVideo).toHaveBeenCalled();
    } finally {
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });
});

describe("decoder failure counting", () => {
  it("only fails after 3 consecutive decoder errors, reset by a decoded frame", async () => {
    const socket = new FakeSocket();
    const phases: string[] = [];
    let decoderError: ((m: string) => void) | null = null;
    let decoderFrame: ((f: { close(): void }) => void) | null = null;
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-dec", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn(),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const canvas = {
      width: 0, height: 0,
      getContext: () => ({ drawImage: vi.fn() }),
      captureStream: () => ({ getTracks: () => [] }),
    } as unknown as HTMLCanvasElement;
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas,
      onPhase: (phase) => phases.push(phase),
      createDecoder: (_cfg, onFrame, _onConfig, onError) => {
        decoderFrame = onFrame;
        decoderError = onError;
        return decoder as never;
      },
      socketFactory: () => socket as never,
    });
    const seal = sealers();
    let seq = 0;
    const sendIdr = () => socket.frame(seal.sealVideo(seq++, IDR_AU, true));
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    sendIdr(); // configure decoder
    expect(decoderError).not.toBeNull();
    decoderError!("e1");
    sendIdr(); // error closed the decoder; a new IDR reconfigures it
    decoderError!("e2");
    // A successful frame resets the consecutive counter.
    sendIdr();
    decoderFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
    sendIdr();
    decoderError!("e3");
    sendIdr();
    decoderError!("e4");
    expect(phases).not.toContain("error");
    // Three consecutive errors (no intervening frame) terminates.
    sendIdr();
    decoderError!("e5");
    sendIdr();
    decoderError!("e6");
    sendIdr();
    decoderError!("e7");
    expect(phases).toContain("error");
    controller.stop();
  });
});

describe("MSE frame stats", () => {
  function setupVideo(overrides: Record<string, unknown> = {}) {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-stats", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const video = {
      src: "", muted: false, playsInline: false, autoplay: false,
      disableRemotePlayback: false,
      videoWidth: 320, videoHeight: 240, currentTime: 0,
      play: vi.fn(async () => {}),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
      ...overrides,
    } as unknown as HTMLVideoElement;
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-stats");
    URL.revokeObjectURL = vi.fn(() => {});
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      createDecoder: () => null,
      createMediaSource: () => ({
        readyState: "open",
        addSourceBuffer: () => ({
          updating: false,
          appendBuffer: vi.fn(),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        }),
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      }),
      videoElement: video,
      socketFactory: () => socket as never,
    });
    return { controller, socket, video, client, restore: () => { URL.createObjectURL = realCreate; URL.revokeObjectURL = realRevoke; } };
  }

  it("counts presented frames via requestVideoFrameCallback", async () => {
    let cb: ((now: number) => void) | null = null;
    const cancel = vi.fn();
    const { controller, socket, video, restore } = setupVideo({
      requestVideoFrameCallback: (fn: (now: number) => void) => { cb = fn; return 42; },
      cancelVideoFrameCallback: cancel,
    });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    const stats = (controller as unknown as { stats: { framesDecoded: number } }).stats;
    cb!(perf_now());
    cb!(perf_now() + 16);
    expect(stats.framesDecoded).toBe(2);
    controller.stop();
    expect(cancel).toHaveBeenCalledWith(42);
    restore();
  });

  it("counts via getVideoPlaybackQuality and resets baseline on new source", async () => {
    let total = 0;
    const { controller, socket, video, restore } = setupVideo({
      requestVideoFrameCallback: undefined,
      getVideoPlaybackQuality: () => ({ totalVideoFrames: total }),
    });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    const stats = (controller as unknown as { stats: { framesDecoded: number; fps: number } }).stats;
    const before = stats.framesDecoded;
    total = 3;
    (controller as unknown as { pollFrameStats(v: HTMLVideoElement): void }).pollFrameStats(video);
    // rAF may also poll concurrently; the video reports a monotonic total, so
    // the count must never exceed the baseline plus the total reported.
    expect(stats.framesDecoded).toBeGreaterThan(before);
    expect(stats.framesDecoded).toBeLessThanOrEqual(before + 3);
    // Reset baseline as if a new source/resolution was set up.
    (controller as unknown as { startFrameStats(v: HTMLVideoElement): void }).startFrameStats(video);
    const beforeReset = stats.framesDecoded;
    total = 5;
    (controller as unknown as { pollFrameStats(v: HTMLVideoElement): void }).pollFrameStats(video);
    expect(stats.framesDecoded).toBeGreaterThan(beforeReset);
    expect(stats.framesDecoded).toBeLessThanOrEqual(beforeReset + 5);
    expect(stats.fps).toBeGreaterThan(0);
    controller.stop();
    restore();
  });
});

function perf_now(): number { return 1000; }

describe("MSE sourceopen flow", () => {
  it("waits for sourceopen before addSourceBuffer/append", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-so", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const buffers: Array<{ mime: string; data: Uint8Array }> = [];
    const sourceListeners: Record<string, Array<() => void>> = {};
    const sourceBuffer = {
      updating: false,
      onupdateend: null as (() => void) | null,
      onerror: null as (() => void) | null,
      appendBuffer(data: Uint8Array) {
        buffers.push({ mime, data });
        queueMicrotask(() => {
          for (const fn of [...(bufferListeners.updateend ?? [])]) fn();
        });
      },
      addEventListener(type: string, fn: () => void) {
        (bufferListeners[type] ??= []).push(fn);
      },
      removeEventListener(type: string, fn: () => void) {
        bufferListeners[type] = (bufferListeners[type] ?? []).filter((c) => c !== fn);
      },
    };
    const bufferListeners: Record<string, Array<() => void>> = {};
    let mime = "";
    let addCount = 0;
    const source = {
      readyState: "closed",
      addSourceBuffer(value: string) {
        addCount++;
        mime = value;
        return sourceBuffer;
      },
      addEventListener(type: string, fn: () => void) {
        (sourceListeners[type] ??= []).push(fn);
      },
      removeEventListener() {},
    };
    const video = {
      src: "",
      play: vi.fn(async () => {}),
      captureStream: vi.fn(() => ({ getTracks: () => [{ stop: vi.fn() }] })),
    } as unknown as HTMLVideoElement;
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-so");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        createDecoder: () => null,
        createMediaSource: () => source,
        videoElement: video,
        socketFactory: () => socket as never,
      });
      const { sealVideo } = sealers();
      const started = controller.start();
      await new Promise((resolve) => setTimeout(resolve, 0));
      socket.open();
      await started;
      socket.frame(sealVideo(0, IDR_AU, true));
      expect(addCount).toBe(0);
      expect(buffers.length).toBe(0);
      source.readyState = "open";
      for (const fn of sourceListeners.sourceopen ?? []) fn();
      expect(addCount).toBe(1);
      expect(mime).toContain("avc1.42e01f");
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(buffers.length).toBe(2);
      controller.stop();
    } finally {
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("keeps a contiguous MSE timeline with a fixed 30 fps sample slot", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-dur", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const durations: number[] = [];
    const sourceBuffer = {
      updating: false,
      onupdateend: null as (() => void) | null,
      onerror: null as (() => void) | null,
      appendBuffer(data: Uint8Array) {
        // trun payload: version/flags(4) + count(4) + offset(4) + duration(4) + size(4)
        // The trun box starts somewhere inside moof; locate the 28-byte trun.
        for (let i = 0; i + 28 <= data.length; i++) {
          if (data[i + 4] === 0x74 && data[i + 5] === 0x72 && data[i + 6] === 0x75 && data[i + 7] === 0x6e) {
            durations.push(new DataView(data.buffer, data.byteOffset + i + 20, 4).getUint32(0, false));
            break;
          }
        }
        queueMicrotask(() => {
          for (const fn of [...(durationListeners.updateend ?? [])]) fn();
        });
      },
      addEventListener(type: string, fn: () => void) {
        (durationListeners[type] ??= []).push(fn);
      },
      removeEventListener(type: string, fn: () => void) {
        durationListeners[type] = (durationListeners[type] ?? []).filter((c) => c !== fn);
      },
    };
    const durationListeners: Record<string, Array<() => void>> = {};
    const source = {
      readyState: "open",
      addSourceBuffer: () => sourceBuffer,
      addEventListener() {},
      removeEventListener() {},
    };
    const video = { src: "", play: vi.fn(async () => {}), captureStream: vi.fn(() => ({ getTracks: () => [] })) } as unknown as HTMLVideoElement;
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-dur");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        createDecoder: () => null,
        createMediaSource: () => source,
        videoElement: video,
        socketFactory: () => socket as never,
      });
      const { sealVideo } = sealers();
      const started = controller.start();
      await new Promise((resolve) => setTimeout(resolve, 0));
      socket.open();
      await started;
      socket.frame(sealVideo(0, IDR_AU, true)); // pts 0 -> tick 0
      await Promise.resolve();
      socket.frame(sealVideo(1, P_AU, false)); // pts 33 -> next 30 fps slot
      await Promise.resolve();
      expect(durations).toEqual([3000, 3000]);
      controller.stop();
    } finally {
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });
});

describe("WS video failure paths", () => {
  function setupMse(opts: { sourceReady?: string; addThrows?: boolean; bufferThrows?: boolean; triggerBufferError?: boolean }) {
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-fail");
    URL.revokeObjectURL = vi.fn(() => {});
    const socket = new FakeSocket();
    const phases: Array<{ phase: string; detail?: string }> = [];
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-fail", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const bufferListeners: Record<string, Array<() => void>> = {};
    const sourceBuffer = {
      updating: false,
      appendBuffer: vi.fn((data: Uint8Array) => {
        if (opts.bufferThrows) throw new Error("append failed");
        queueMicrotask(() => {
          for (const fn of [...(bufferListeners.updateend ?? [])]) fn();
        });
      }),
      addEventListener(type: string, fn: () => void) { (bufferListeners[type] ??= []).push(fn); },
      removeEventListener(type: string, fn: () => void) { bufferListeners[type] = (bufferListeners[type] ?? []).filter((c) => c !== fn); },
    };
    const sourceListeners: Record<string, Array<() => void>> = {};
    const source = {
      readyState: opts.sourceReady ?? "closed",
      addSourceBuffer: vi.fn((mime: string) => {
        if (opts.addThrows) throw new Error("InvalidStateError");
        return sourceBuffer;
      }),
      addEventListener(type: string, fn: () => void) { (sourceListeners[type] ??= []).push(fn); },
      removeEventListener() {},
    };
    const video = {
      src: "", muted: false, playsInline: false, autoplay: false,
      disableRemotePlayback: false,
      play: vi.fn(async () => {}),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
    } as unknown as HTMLVideoElement;
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      createDecoder: () => null,
      createMediaSource: () => source,
      videoElement: video,
      onPhase: (phase, detail) => phases.push({ phase, detail }),
      socketFactory: () => socket as never,
      sourceOpenTimeoutMs: 20,
    });
    return { controller, socket, client, source, sourceBuffer, video, phases, sourceListeners, bufferListeners, restoreUrl: () => { URL.createObjectURL = realCreate; URL.revokeObjectURL = realRevoke; } };
  }

  it("sets disableRemotePlayback on the video element (not the source)", async () => {
    const { controller, socket, video, restoreUrl } = setupMse({ sourceReady: "open" });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    expect((video as unknown as { disableRemotePlayback: boolean }).disableRemotePlayback).toBe(true);
    controller.stop();
    restoreUrl();
  });

  it("enters error phase when addSourceBuffer throws", async () => {
    const { controller, socket, phases, restoreUrl } = setupMse({ sourceReady: "open", addThrows: true });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    expect(phases.some((p) => p.phase === "error")).toBe(true);
    controller.stop();
    restoreUrl();
  });

  it("enters error phase when SourceBuffer emits error", async () => {
    const { controller, socket, phases, bufferListeners, restoreUrl } = setupMse({ sourceReady: "open" });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    for (const fn of bufferListeners.error ?? []) fn();
    expect(phases.some((p) => p.phase === "error")).toBe(true);
    controller.stop();
    restoreUrl();
  });

  it("enters error phase when appendBuffer throws (no silent continue)", async () => {
    const { controller, socket, phases, sourceBuffer, restoreUrl } = setupMse({ sourceReady: "open", bufferThrows: true });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    expect(sourceBuffer.appendBuffer).toHaveBeenCalledTimes(1);
    expect(phases.some((p) => p.phase === "error")).toBe(true);
    controller.stop();
    restoreUrl();
  });

  it("times out to error phase when source never opens", async () => {
    const { controller, socket, phases, restoreUrl } = setupMse({ sourceReady: "closed" });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    await new Promise((r) => setTimeout(r, 60));
    expect(phases.some((p) => p.phase === "error")).toBe(true);
    controller.stop();
    restoreUrl();
  });
});

describe("WS video direct surface", () => {
  it("notifies a visible MSE video surface and clears it on stop without appends or captureStream", async () => {
    const originalDocument = globalThis.document;
    const removed: string[] = [];
    const appended: string[] = [];
    const makeEl = (tag: string) => {
      const el = {
        tagName: tag,
        style: {} as Record<string, string>,
        parentNode: null as unknown,
        src: "",
        muted: false,
        playsInline: false,
        autoplay: false,
        width: 0,
        height: 0,
        pause: vi.fn(),
        removeAttribute: vi.fn(),
        load: vi.fn(),
        remove: vi.fn(() => removed.push(tag)),
        play: vi.fn(async () => {}),
        getContext: vi.fn(() => ({ drawImage: vi.fn() })),
        captureStream: vi.fn(() => ({ getTracks: () => [] })),
      };
      return el;
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: (tag: string) => makeEl(tag),
      body: {
        appendChild: (el: { tagName: string }) => appended.push(el.tagName),
      },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-dom");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const socket = new FakeSocket();
      const client = {
        requestWsVideo: vi.fn(async () => ({ ticket: "v-dom", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
        requestWsVideoKeyframe: vi.fn(),
        stopWsVideo: vi.fn(),
      };
      const surfaces: Array<{ kind: string; width: number; height: number } | null> = [];
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        onSurface: (next) => surfaces.push(next && { kind: next.kind, width: next.width, height: next.height }),
        createDecoder: () => null,
        createMediaSource: () => ({
          readyState: "open",
          addSourceBuffer: () => ({
            updating: false,
            appendBuffer: vi.fn(),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          }),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        }),
        socketFactory: () => socket as never,
      });
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(sealers().sealVideo(0, IDR_AU, true));
      // No hidden DOM and no captureStream: the element is owned by VideoViewer.
      expect(appended).toEqual([]);
      expect(surfaces).toContainEqual({ kind: "video", width: 320, height: 240 });
      controller.stop();
      expect(surfaces[surfaces.length - 1]).toBeNull();
    } finally {
      (globalThis as unknown as { document: unknown }).document = originalDocument;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });
});

describe("WS video direct surface", () => {
  it("WebCodecs: draws frames to a canvas surface and enters playing", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-canvas", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    let decoderOnFrame: ((frame: { displayWidth?: number; displayHeight?: number; close(): void }) => void) | null = null;
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn(),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const drawn: unknown[] = [];
    const canvas = {
      width: 0,
      height: 0,
      getContext: () => ({ drawImage: (image: unknown) => drawn.push(image) }),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
    };
    const surfaces: Array<{ kind: string; width: number; height: number } | null> = [];
    const phases: string[] = [];
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas: canvas as unknown as HTMLCanvasElement,
      onSurface: (next) => surfaces.push(next && { kind: next.kind, width: next.width, height: next.height }),
      onPhase: (phase) => phases.push(phase),
      createDecoder: (_cfg, onFrame) => {
        decoderOnFrame = onFrame;
        return decoder as never;
      },
      socketFactory: () => socket as never,
    });
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealers().sealVideo(0, IDR_AU, true));
    decoderOnFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
    expect(surfaces).toContainEqual({ kind: "canvas", width: 320, height: 240 });
    expect(canvas.width).toBe(320);
    expect(canvas.height).toBe(240);
    expect(drawn.length).toBe(1);
    expect(phases).toContain("playing");
    expect(canvas.captureStream).not.toHaveBeenCalled();
    controller.stop();
    expect(surfaces[surfaces.length - 1]).toBeNull();
  });

  it("MSE: uses the video element as surface with disableRemotePlayback, no hidden DOM", async () => {
    const originalDocument = globalThis.document;
    const appended: string[] = [];
    const removed: string[] = [];
    const makeEl = (tag: string) => ({
      tagName: tag,
      style: {} as Record<string, string>,
      parentNode: null as unknown,
      src: "",
      muted: false,
      playsInline: false,
      autoplay: false,
      disableRemotePlayback: false,
      width: 0,
      height: 0,
      pause: vi.fn(),
      removeAttribute: vi.fn(),
      load: vi.fn(),
      remove: vi.fn(() => removed.push(tag)),
      play: vi.fn(async () => {}),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
    });
    (globalThis as unknown as { document: unknown }).document = {
      createElement: (tag: string) => makeEl(tag),
      body: { appendChild: (el: { tagName: string }) => appended.push(el.tagName) },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-surface");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const socket = new FakeSocket();
      const client = {
        requestWsVideo: vi.fn(async () => ({ ticket: "v-mse", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
        requestWsVideoKeyframe: vi.fn(),
        stopWsVideo: vi.fn(),
      };
      let surfaceEl: HTMLVideoElement | null = null;
      const appendedBuffers: Uint8Array[] = [];
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        createDecoder: () => null,
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appendedBuffers.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (type: string, fn: () => void) => { (listeners[type] ??= []).push(fn); },
              removeEventListener: (type: string, fn: () => void) => { listeners[type] = (listeners[type] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          };
        },
        onSurface: (next) => { if (next?.kind === "video") surfaceEl = next.element as HTMLVideoElement; },
        socketFactory: () => socket as never,
      });
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(sealers().sealVideo(0, IDR_AU, true));
      await Promise.resolve();
      expect(surfaceEl).not.toBeNull();
      expect((surfaceEl as unknown as { disableRemotePlayback: boolean }).disableRemotePlayback).toBe(true);
      expect(appended).toEqual([]);
      expect((surfaceEl as unknown as { captureStream: ReturnType<typeof vi.fn> }).captureStream).not.toHaveBeenCalled();
      expect(appendedBuffers.length).toBe(2);
      controller.stop();
      expect(removed).toContain("video");
    } finally {
      (globalThis as unknown as { document: unknown }).document = originalDocument;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("preferMse skips WebCodecs and appends to an MSE video surface", async () => {
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-forced");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const socket = new FakeSocket();
      const client = {
        requestWsVideo: vi.fn(async () => ({ ticket: "v-ios", codec: "avc1.42c032", width: 320, height: 240, fps: 30 })),
        requestWsVideoKeyframe: vi.fn(),
        stopWsVideo: vi.fn(),
      };
      const createDecoder = vi.fn();
      const buffers: Array<{ mime: string; data: Uint8Array }> = [];
      const listeners: Record<string, Array<() => void>> = {};
      let mime = "";
      const video = {
        src: "",
        muted: false,
        playsInline: false,
        autoplay: false,
        disableRemotePlayback: false,
        play: vi.fn(async () => {}),
        pause: vi.fn(),
        load: vi.fn(),
        removeAttribute: vi.fn(),
      } as unknown as HTMLVideoElement;
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        preferMse: true,
        videoElement: video,
        createDecoder: createDecoder as never,
        createMediaSource: () => ({
          readyState: "open",
          addSourceBuffer: (value: string) => {
            mime = value;
            return {
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                buffers.push({ mime, data });
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (type: string, fn: () => void) => { (listeners[type] ??= []).push(fn); },
              removeEventListener: (type: string, fn: () => void) => {
                listeners[type] = (listeners[type] ?? []).filter((candidate) => candidate !== fn);
              },
            };
          },
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        }),
        socketFactory: () => socket as never,
      });
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(sealers().sealVideo(0, IDR_AU, true));
      await Promise.resolve();
      expect(createDecoder).not.toHaveBeenCalled();
      expect(buffers.length).toBe(2);
      expect(mime).toBe('video/mp4; codecs="avc1.42e01f"');
      controller.stop();
    } finally {
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("preferMse falls back to WebCodecs when the browser has no MSE", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-ios", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const frames: Array<{ data: Uint8Array; keyFrame: boolean }> = [];
    const decoder = {
      configure: vi.fn(),
      decode: (data: { data: Uint8Array; keyFrame: boolean; timestamp: number }) => frames.push(data),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const createDecoder = vi.fn(() => decoder as never);
    const canvas = {
      width: 0,
      height: 0,
      getContext: () => ({ drawImage: vi.fn() }),
    } as unknown as HTMLCanvasElement;
    const errors: string[] = [];
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas,
      preferMse: true,
      // iPhone Safari < 17.1: no ManagedMediaSource and no classic MediaSource.
      createMediaSource: () => null,
      createDecoder,
      onError: (message) => errors.push(message),
      socketFactory: () => socket as never,
    });
    const { sealVideo } = sealers();
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(sealVideo(0, IDR_AU, true));
    expect(createDecoder).toHaveBeenCalledTimes(1);
    expect(frames.length).toBe(1);
    expect(errors).toEqual([]);
    expect(controller.currentPhase).not.toBe("error");
    controller.stop();
  });

  it("replaces the notified surface on resolution change", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-res", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    let decoderOnFrame: ((frame: { displayWidth?: number; displayHeight?: number; close(): void }) => void) | null = null;
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn(),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const surfaces: Array<{ width: number; height: number } | null> = [];
    const canvas = { width: 0, height: 0, getContext: () => ({ drawImage: vi.fn() }) };
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas: canvas as unknown as HTMLCanvasElement,
      onSurface: (next) => surfaces.push(next && { width: next.width, height: next.height }),
      createDecoder: (_cfg, onFrame) => { decoderOnFrame = onFrame; return decoder as never; },
      socketFactory: () => socket as never,
    });
    const seal = sealers();
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    decoderOnFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
    expect(surfaces).toContainEqual({ width: 320, height: 240 });
    // Repeated frames of the same size must not re-notify the surface.
    decoderOnFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
    decoderOnFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
    expect(surfaces.filter((s) => s?.width === 320).length).toBe(1);
    // A new IDR with a different size reconfigures the decoder and surfaces.
    socket.frame(seal.sealVideoSized(1, 640, 360, IDR_AU, true));
    decoderOnFrame!({ displayWidth: 640, displayHeight: 360, close: vi.fn() });
    expect(surfaces).toContainEqual({ width: 640, height: 360 });
    // No detach/re-attach flash: the canvas is never cleared mid-stream.
    expect(surfaces.indexOf(null)).toBe(-1);
    controller.stop();
    expect(surfaces[surfaces.length - 1]).toBeNull();
    expect(surfaces.filter((s) => s === null).length).toBe(1);
  });

  it("MSE: waits for readyState >= 2 before entering playing", async () => {
    const originalDocument = globalThis.document;
    const originalRaf = globalThis.requestAnimationFrame;
    const originalCancel = globalThis.cancelAnimationFrame;
    let rafCallbacks: Array<(now: number) => void> = [];
    globalThis.requestAnimationFrame = ((cb: (now: number) => void) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    }) as typeof requestAnimationFrame;
    globalThis.cancelAnimationFrame = (() => {}) as typeof cancelAnimationFrame;
    const tickRaf = () => {
      const pending = rafCallbacks;
      rafCallbacks = [];
      for (const cb of pending) cb(performance.now());
    };
    const videoEl = {
      tagName: "video",
      style: {},
      parentNode: null,
      src: "",
      muted: false,
      playsInline: false,
      autoplay: false,
      disableRemotePlayback: false,
      readyState: 1,
      videoWidth: 320,
      videoHeight: 240,
      currentTime: 0,
      pause: vi.fn(),
      removeAttribute: vi.fn(),
      load: vi.fn(),
      remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => videoEl,
      body: { appendChild: vi.fn() },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-ready");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const socket = new FakeSocket();
      const client = {
        requestWsVideo: vi.fn(async () => ({ ticket: "v-ready", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
        requestWsVideoKeyframe: vi.fn(),
        stopWsVideo: vi.fn(),
      };
      const phases: string[] = [];
      const controller = new WsVideoController({
        controlUrl: "wss://host/ws/control",
        handshakeHash: HASH,
        client,
        createDecoder: () => null,
        createMediaSource: () => ({
          readyState: "open",
          addSourceBuffer: () => ({
            updating: false,
            appendBuffer: vi.fn(),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          }),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        }),
        videoElement: videoEl as unknown as HTMLVideoElement,
        onPhase: (phase) => phases.push(phase),
        socketFactory: () => socket as never,
      });
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(sealers().sealVideo(0, IDR_AU, true));
      // rAF ticks with metadata but no displayable frame: still not playing.
      tickRaf();
      expect(phases).not.toContain("playing");
      videoEl.readyState = 2;
      tickRaf();
      expect(phases).toContain("playing");
      controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = originalDocument;
      globalThis.requestAnimationFrame = originalRaf;
      globalThis.cancelAnimationFrame = originalCancel;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });
});

describe("default WebCodecs adapter (real API shape)", () => {
  function installFakeDocument() {
    const original = globalThis.document;
    const canvas = {
      tagName: "CANVAS",
      width: 0,
      height: 0,
      style: {},
      getContext: () => ({ drawImage: vi.fn() }),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => canvas,
      body: { appendChild: vi.fn() },
    };
    return { canvas, restore: () => { (globalThis as unknown as { document: unknown }).document = original; } };
  }

  function startController(options: { createDecoder?: never; createMediaSource?: () => unknown } = {}) {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-default", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const phases: string[] = [];
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      onPhase: (phase) => phases.push(phase),
      createMediaSource: options.createMediaSource as never,
      socketFactory: () => socket as never,
    });
    return { controller, socket, client, phases };
  }

  it("constructs real EncodedVideoChunk instances and enters playing on output", async () => {
    const originalVideoDecoder = (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder;
    const originalChunk = (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk;
    const doc = installFakeDocument();
    const chunks: Array<{ type: string; timestamp: number; data: Uint8Array }> = [];
    const configureCalls: DecoderConfig[] = [];
    let outputFrame: ((frame: { displayWidth?: number; displayHeight?: number; close(): void }) => void) | null = null;
    class FakeChunk {
      type: string;
      timestamp: number;
      data: Uint8Array;
      constructor(init: { type: string; timestamp: number; data: Uint8Array }) {
        this.type = init.type;
        this.timestamp = init.timestamp;
        this.data = init.data;
        chunks.push(init);
      }
    }
    class FakeVideoDecoder {
      constructor(init: { output: (frame: unknown) => void }) { outputFrame = init.output as never; }
      configure(config: DecoderConfig) { configureCalls.push(config); }
      decode(chunk: unknown) { expect(chunk).toBeInstanceOf(FakeChunk); }
      async flush() {}
      close() {}
    }
    (globalThis as unknown as { VideoDecoder: unknown }).VideoDecoder = FakeVideoDecoder;
    (globalThis as unknown as { EncodedVideoChunk: unknown }).EncodedVideoChunk = FakeChunk;
    try {
      const { controller, socket, phases } = startController();
      const seal = sealers();
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      expect(chunks.length).toBe(1);
      expect(chunks[0].type).toBe("key");
      expect(chunks[0].timestamp).toBe(0);
      expect(chunks[0].data.length).toBeGreaterThan(0);
      expect(configureCalls.length).toBe(1);
      expect(configureCalls[0].codec).toBe("avc1.42e01f");
      expect(configureCalls[0].codedWidth).toBe(320);
      expect(configureCalls[0].codedHeight).toBe(240);
      expect(configureCalls[0].description?.length).toBeGreaterThan(0);
      socket.frame(seal.sealVideo(1, P_AU, false));
      expect(chunks[1].type).toBe("delta");
      expect(chunks[1].timestamp).toBe(33_000);
      outputFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      expect(phases).toContain("playing");
      controller.stop();
    } finally {
      (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder = originalVideoDecoder;
      (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk = originalChunk;
      doc.restore();
    }
  });

  it("falls back to MSE without EncodedVideoChunk", async () => {
    const originalVideoDecoder = (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder;
    const originalChunk = (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk;
    (globalThis as unknown as { VideoDecoder: unknown }).VideoDecoder = class {
      constructor() {}
      configure() {}
      decode() { throw new Error("unexpected"); }
      async flush() {}
      close() {}
    };
    (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk = undefined;
    const doc = installFakeDocument();
    const appended: Uint8Array[] = [];
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:mse-fallback");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const { controller, socket } = startController({
        createMediaSource: () => ({
          readyState: "open",
          addSourceBuffer: () => ({
            updating: false,
            appendBuffer: (data: Uint8Array) => appended.push(data),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          }),
          addEventListener: vi.fn(),
          removeEventListener: vi.fn(),
        }),
      });
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      socket.frame(sealers().sealVideo(0, IDR_AU, true));
      expect(appended.length).toBeGreaterThanOrEqual(1);
      controller.stop();
    } finally {
      (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder = originalVideoDecoder;
      (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk = originalChunk;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
      doc.restore();
    }
  });

  it("enters error after repeated decode failures instead of looping", async () => {
    const originalVideoDecoder = (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder;
    const originalChunk = (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk;
    const doc = installFakeDocument();
    class FakeChunk {
      constructor(_init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class ThrowingDecoder {
      constructor(_init: { output: (frame: unknown) => void }) {}
      configure() {}
      decode() { throw new TypeError("plain object is not EncodedVideoChunk"); }
      async flush() {}
      close() {}
    }
    (globalThis as unknown as { VideoDecoder: unknown }).VideoDecoder = ThrowingDecoder;
    (globalThis as unknown as { EncodedVideoChunk: unknown }).EncodedVideoChunk = FakeChunk;
    try {
      const { controller, socket, phases } = startController();
      const seal = sealers();
      const started = controller.start();
      await new Promise((r) => setTimeout(r, 0));
      socket.open();
      await started;
      // Each IDR reconfigures a decoder, then decode throws. After 3 consecutive
      // failures the controller terminates instead of retrying forever.
      for (let seq = 0; seq < 4; seq++) {
        socket.frame(seal.sealVideo(seq, IDR_AU, true));
      }
      expect(phases).toContain("error");
      controller.stop();
    } finally {
      (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder = originalVideoDecoder;
      (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk = originalChunk;
      doc.restore();
    }
  });
});

describe("WS video robustness", () => {
  function installCanvas(onDraw?: (image: unknown, w: number, h: number) => void) {
    const original = globalThis.document;
    const canvas = {
      tagName: "CANVAS",
      width: 0,
      height: 0,
      style: {},
      getContext: () => ({
        drawImage: (image: unknown, _x: number, _y: number, w: number, h: number) => onDraw?.(image, w, h),
      }),
      captureStream: vi.fn(() => ({ getTracks: () => [] })),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: (tag: string) => (tag === "canvas" ? canvas : {}),
      body: { appendChild: vi.fn() },
    };
    return { canvas, restore: () => { (globalThis as unknown as { document: unknown }).document = original; } };
  }

  function makeController(overrides: {
    createDecoder?: (...args: unknown[]) => unknown;
    createMediaSource?: () => unknown;
    onSurface?: (s: unknown) => void;
    onPhase?: (p: string, d?: string) => void;
    onError?: (m: string) => void;
    canvas?: HTMLCanvasElement;
    videoElement?: HTMLVideoElement;
  } = {}) {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-robust", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas: overrides.canvas,
      videoElement: overrides.videoElement,
      onSurface: overrides.onSurface as never,
      onPhase: overrides.onPhase as never,
      onError: overrides.onError,
      createDecoder: overrides.createDecoder as never,
      createMediaSource: overrides.createMediaSource as never,
      socketFactory: () => socket as never,
    });
    return { controller, socket, client };
  }

  async function open(controller: WsVideoController, socket: FakeSocket) {
    const started = controller.start();
    await new Promise((r) => setTimeout(r, 0));
    socket.open();
    await started;
  }

  it("drops a P frame after a sequence gap and requests a keyframe", async () => {
    const seal = sealers();
    const keyframes: number[] = [];
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const { controller, socket, client } = makeController({
      createDecoder: () => {
        keyframes.push(1);
        return decoder as never;
      },
    });
    client.requestWsVideoKeyframe = vi.fn(() => keyframes.push(2));
    await open(controller, socket);
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    expect(decoder.decode).toHaveBeenCalledTimes(1);
    // seq 2 instead of 1: reference chain broken.
    socket.frame(seal.sealVideo(2, P_AU, false));
    expect(decoder.decode).toHaveBeenCalledTimes(1);
    expect(client.requestWsVideoKeyframe).toHaveBeenCalled();
    // A new IDR (non-contiguous seq) is accepted.
    socket.frame(seal.sealVideo(9, IDR_AU, true));
    expect(decoder.decode).toHaveBeenCalledTimes(2);
    controller.stop();
  });

  it("closes stale frames and ignores stale decoder callbacks", async () => {
    const seal = sealers();
    const closed: number[] = [];
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    let onError: ((m: string) => void) | null = null;
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const { controller, socket } = makeController({
      createDecoder: (_cfg: unknown, frame: unknown, _cfgCb: unknown, error: unknown) => {
        onFrame = frame as never;
        onError = error as never;
        return decoder as never;
      },
    });
    await open(controller, socket);
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    const staleFrame = { close: vi.fn(() => closed.push(1)), displayWidth: 320, displayHeight: 240 };
    // Force a decoder swap via a new IDR with changed SPS/PPS is complex; stop
    // is enough to make the generation stale.
    controller.stop();
    onFrame!(staleFrame);
    expect(staleFrame.close).toHaveBeenCalled();
    expect(closed).toEqual([1]);
    onError!("should be ignored");
    expect(controller.currentPhase).toBe("closed");
  });

  it("caps canvas backing store at 1280px while stats keep source dimensions", async () => {
    const seal = sealers();
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    const surfaces: Array<{ width: number; height: number } | null> = [];
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const doc = installCanvas();
    try {
      const { controller, socket } = makeController({
        canvas: doc.canvas as unknown as HTMLCanvasElement,
        onSurface: (s) => surfaces.push(s && { width: (s as { width: number }).width, height: (s as { height: number }).height }),
        createDecoder: (_cfg: unknown, frame: unknown) => { onFrame = frame as never; return decoder as never; },
      });
      await open(controller, socket);
      socket.frame(seal.sealVideoSized(0, 2560, 1440, IDR_AU, true));
      onFrame!({ displayWidth: 2560, displayHeight: 1440, close: vi.fn() });
      expect(doc.canvas.width).toBe(1280);
      expect(doc.canvas.height).toBe(720);
      expect(surfaces).toContainEqual({ width: 1280, height: 720 });
      const stats = (controller as unknown as { stats: { width: number; height: number } }).stats;
      expect(stats.width).toBe(2560);
      expect(stats.height).toBe(1440);
      controller.stop();
    } finally {
      doc.restore();
    }
  });

  it("queues chunks when decodeQueueSize is full and drains on output", async () => {
    const seal = sealers();
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    const decoded: number[] = [];
    const decoder = {
      decodeQueueSize: 3,
      configure: vi.fn(),
      decode: vi.fn((input: { timestamp: number }) => decoded.push(input.timestamp)),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const doc = installCanvas();
    try {
      const { controller, socket } = makeController({
        canvas: doc.canvas as unknown as HTMLCanvasElement,
        createDecoder: (_cfg: unknown, frame: unknown) => { onFrame = frame as never; return decoder as never; },
      });
      await open(controller, socket);
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      decoder.decodeQueueSize = 4; // full after the first frame
      socket.frame(seal.sealVideo(1, P_AU, false));
      socket.frame(seal.sealVideo(2, P_AU, false));
      expect(decoded.length).toBe(1); // decoder reported full queue
      expect((controller as unknown as { pendingChunks: unknown[] }).pendingChunks.length).toBe(2);
      // Simulate the decoder draining a frame; the successful draw pumps the queue.
      decoder.decodeQueueSize = 0;
      onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      expect(decoded.length).toBe(3);
      expect(decoded).toEqual([0, 33_000, 66_000]);
      controller.stop();
    } finally {
      doc.restore();
    }
  });

  it("feeds queued chunks strictly FIFO and stops pumping when decodeQueueSize fills", async () => {
    const seal = sealers();
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    const decoded: number[] = [];
    let queueSize = 0;
    const decoder = {
      get decodeQueueSize() { return queueSize; },
      configure: vi.fn(),
      decode: vi.fn((input: { timestamp: number }) => {
        decoded.push(input.timestamp);
        queueSize++; // every decode fills one queue slot
      }),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const doc = installCanvas();
    try {
      const { controller, socket } = makeController({
        canvas: doc.canvas as unknown as HTMLCanvasElement,
        createDecoder: (_cfg: unknown, frame: unknown) => { onFrame = frame as never; return decoder as never; },
      });
      await open(controller, socket);
      // Fill the decoder queue so subsequent frames must wait in pendingChunks.
      queueSize = 4;
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      expect(decoded).toEqual([]);
      expect((controller as unknown as { pendingChunks: Array<{ timestamp: number }> }).pendingChunks.map((c) => c.timestamp)).toEqual([0]);
      // New arrivals append to the tail, never jump ahead of the waiting IDR.
      socket.frame(seal.sealVideo(1, P_AU, false));
      socket.frame(seal.sealVideo(2, P_AU, false));
      expect((controller as unknown as { pendingChunks: Array<{ timestamp: number }> }).pendingChunks.map((c) => c.timestamp)).toEqual([0, 33_000, 66_000]);
      // Drain the decoder; a successful draw pumps the queue. Pump must stop
      // at MAX_DECODE_QUEUE because decodeQueueSize grows on every step.
      queueSize = 0;
      onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      expect(decoded).toEqual([0, 33_000, 66_000]);
      expect(queueSize).toBe(3);
      expect((controller as unknown as { pendingChunks: unknown[] }).pendingChunks).toHaveLength(0);
      controller.stop();
    } finally {
      doc.restore();
    }
  });

  it("uses monotonic timestamps for duplicate pts values", async () => {
    const seal = sealers();
    const timestamps: number[] = [];
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn((input: { timestamp: number }) => timestamps.push(input.timestamp)),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const { controller, socket } = makeController({ createDecoder: () => decoder as never });
    await open(controller, socket);
    // Two frames with the same media seq/pts would be duplicate timestamps.
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    expect(timestamps[0]).toBe(0);
    expect(timestamps[1]).toBe(1000);
    controller.stop();
  });

  it("filters SPS/PPS/AUD from AVCC samples before decode", async () => {
    const seal = sealers();
    const decodedData: Uint8Array[] = [];
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn((input: { data: Uint8Array }) => decodedData.push(input.data)),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const { controller, socket } = makeController({ createDecoder: () => decoder as never });
    await open(controller, socket);
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    expect(decodedData.length).toBe(1);
    // Only the IDR slice remains; no SPS(7), PPS(8) or AUD(9) NAL units.
    const avcc = decodedData[0];
    let offset = 0;
    const types: number[] = [];
    while (offset + 4 <= avcc.length) {
      const len = new DataView(avcc.buffer, avcc.byteOffset + offset, 4).getUint32(0, false);
      types.push(avcc[offset + 4] & 0x1f);
      offset += 4 + len;
    }
    expect(types).toEqual([5]);
    controller.stop();
  });

  it("resets the MSE tfdt timeline to zero after a late WebCodecs downgrade", async () => {
    const seal = sealers();
    let seq = 0;
    let onError: ((m: string) => void) | null = null;
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const original = globalThis.document;
    const video = {
      tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
      autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
      currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => video,
      body: { appendChild: vi.fn() },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:timeline");
    URL.revokeObjectURL = vi.fn(() => {});
    const appended: Uint8Array[] = [];
    const doc = installCanvas();
    const tfdtOf = (data: Uint8Array): bigint | null => {
      const find = (bytes: Uint8Array, type: string): Uint8Array => {
        for (let o = 0; o + 8 <= bytes.length; o++) {
          const size = new DataView(bytes.buffer, bytes.byteOffset + o, 4).getUint32(0, false);
          if (size < 8 || size > bytes.length - o) continue;
          const box = bytes.subarray(o, o + size);
          if (new TextDecoder().decode(box.subarray(4, 8)) === type) return box;
          const nested = find(box.subarray(8), type);
          if (nested.length) return nested;
        }
        return new Uint8Array(0);
      };
      const tfdt = find(data, "tfdt");
      if (tfdt.length === 0) return null;
      return new DataView(tfdt.buffer, tfdt.byteOffset + 12, 8).getBigUint64(0, false);
    };
    try {
      const { controller, socket } = makeController({
        canvas: doc.canvas as unknown as HTMLCanvasElement,
        onPhase: () => {},
        onError: () => {},
        createDecoder: (_cfg: unknown, frame: unknown, _c: unknown, error: unknown) => {
          onFrame = frame as never; onError = error as never; return decoder as never;
        },
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appended.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (t: string, fn: () => void) => { (listeners[t] ??= []).push(fn); },
              removeEventListener: (t: string, fn: () => void) => { listeners[t] = (listeners[t] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(), removeEventListener: vi.fn(),
          };
        },
      });
      await open(controller, socket);
      // WebCodecs plays for several seconds (ptsMs is large).
      for (const pts of [0, 1000, 2000, 3000, 4000]) {
        socket.frame(seal.sealVideoSized(seq, 320, 240, IDR_AU, true));
        onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
        seq++;
      }
      // Three consecutive decoder errors downgrade to MSE.
      for (let i = 0; i < 3; i++) {
        socket.frame(seal.sealVideoSized(seq++, 320, 240, IDR_AU, true));
        onError!("transient");
      }
      appended.length = 0;
      socket.frame(seal.sealVideoSized(seq++, 320, 240, IDR_AU, true));
      await Promise.resolve();
      const mediaSegments = appended.filter((s) => new TextDecoder().decode(s.subarray(4, 8)) === "moof");
      expect(mediaSegments.length).toBeGreaterThan(0);
      expect(tfdtOf(mediaSegments[0])).toBe(0n);
      controller.stop();
    } finally {
      doc.restore();
      (globalThis as unknown as { document: unknown }).document = original;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("reconfigures WebCodecs with the new avcC when SPS/PPS bytes change (no MSE)", async () => {
    const seal = sealers();
    const configureCalls: Array<{ codec: string; description?: Uint8Array }> = [];
    let decoderCount = 0;
    const original = globalThis.document;
    const canvas = {
      tagName: "CANVAS", width: 0, height: 0, style: {},
      getContext: () => ({ drawImage: vi.fn() }),
    } as unknown as HTMLCanvasElement;
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => canvas,
      body: { appendChild: vi.fn() },
    };
    const mse = vi.fn(() => ({ readyState: "open", addSourceBuffer: () => ({ updating: false, appendBuffer: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn() }), addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    try {
      const { controller, socket } = makeController({
        canvas,
        createMediaSource: mse as never,
        createDecoder: (cfg: { codec: string; description?: Uint8Array }) => {
          decoderCount++;
          configureCalls.push(cfg);
          return { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null } as never;
        },
      });
      await open(controller, socket);
      const changedSps = new Uint8Array([0x67, 0x42, 0xe0, 0x1f, 0x8b]);
      const changedAu = new Uint8Array([0, 0, 0, 1, ...changedSps, 0, 0, 1, ...PPS, 0, 0, 0, 1, ...IDR]);
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      socket.frame(seal.sealVideo(1, changedAu, true));
      expect(decoderCount).toBe(2);
      expect(configureCalls).toHaveLength(2);
      expect(configureCalls[1].codec).toBe("avc1.42e01f");
      expect(Array.from(configureCalls[1].description!)).toEqual(Array.from(avcCDecoderDescription(changedSps, PPS)));
      expect(mse).not.toHaveBeenCalled();
      controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = original;
    }
  });

  it("rebuilds MSE init when SPS/PPS bytes change in MSE mode", async () => {
    const seal = sealers();
    const appended: Uint8Array[] = [];
    const original = globalThis.document;
    const video = {
      tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
      autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
      currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => video,
      body: { appendChild: vi.fn() },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:sps-change");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const { controller, socket } = makeController({
        createDecoder: () => null, // WebCodecs unavailable → MSE from the first IDR
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appended.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (t: string, fn: () => void) => { (listeners[t] ??= []).push(fn); },
              removeEventListener: (t: string, fn: () => void) => { listeners[t] = (listeners[t] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          };
        },
      });
      await open(controller, socket);
      const changedSps = new Uint8Array([0x67, 0x42, 0xe0, 0x1f, 0x8b]);
      const changedAu = new Uint8Array([0, 0, 0, 1, ...changedSps, 0, 0, 1, ...PPS, 0, 0, 0, 1, ...IDR]);
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      await Promise.resolve();
      expect(appended.length).toBeGreaterThanOrEqual(2); // init + media for first source
      const before = appended.length;
      socket.frame(seal.sealVideo(1, changedAu, true));
      await Promise.resolve();
      expect(appended.length).toBeGreaterThan(before); // new source appends init again
      controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = original;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("restores from an overfull pending chunk queue", async () => {
    const seal = sealers();
    let onError: ((m: string) => void) | null = null;
    const decoder = {
      decodeQueueSize: 4,
      configure: vi.fn(),
      decode: vi.fn(),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const errors: string[] = [];
    const { controller, socket, client } = makeController({
      onError: (m) => errors.push(m),
      createDecoder: (_cfg: unknown, _f: unknown, _c: unknown, error: unknown) => {
        onError = error as never;
        return decoder as never;
      },
    });
    await open(controller, socket);
    socket.frame(seal.sealVideo(0, IDR_AU, true));
    // Queue 31 P frames with the decoder full → exceeds MAX_PENDING_CHUNKS.
    for (let seq = 1; seq <= 31; seq++) socket.frame(seal.sealVideo(seq, P_AU, false));
    expect((controller as unknown as { pendingChunks: unknown[] }).pendingChunks.length).toBe(0);
    expect(client.requestWsVideoKeyframe).toHaveBeenCalled();
    expect(errors).toEqual([]);
    controller.stop();
  });

  it("exposes decodeQueueSize from the default adapter", async () => {
    const originalVideoDecoder = (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder;
    const originalChunk = (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk;
    const doc = installCanvas();
    class FakeChunk {
      constructor(_init: { type: string; timestamp: number; data: Uint8Array }) {}
    }
    class FakeDecoder {
      decodeQueueSize = 2;
      configure() {}
      decode(_chunk: unknown) {}
      async flush() {}
      close() {}
    }
    (globalThis as unknown as { VideoDecoder: unknown }).VideoDecoder = FakeDecoder;
    (globalThis as unknown as { EncodedVideoChunk: unknown }).EncodedVideoChunk = FakeChunk;
    try {
      const { controller, socket } = makeController({ canvas: doc.canvas as unknown as HTMLCanvasElement });
      await open(controller, socket);
      const seal = sealers();
      socket.frame(seal.sealVideo(0, IDR_AU, true));
      expect((controller as unknown as { decoder: { decodeQueueSize?: number } }).decoder?.decodeQueueSize).toBe(2);
      controller.stop();
    } finally {
      (globalThis as unknown as { VideoDecoder?: unknown }).VideoDecoder = originalVideoDecoder;
      (globalThis as unknown as { EncodedVideoChunk?: unknown }).EncodedVideoChunk = originalChunk;
      doc.restore();
    }
  });

  it("does not surface transient decoder errors, and degrades to MSE after 3", async () => {
    const seal = sealers();
    let onError: ((m: string) => void) | null = null;
    let seq = 0;
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const errors: string[] = [];
    const phases: string[] = [];
    const appended: Uint8Array[] = [];
    const original = globalThis.document;
    const video = {
      tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
      autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
      currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => video,
      body: { appendChild: vi.fn() },
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:degrade");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const { controller, socket } = makeController({
        onError: (m) => errors.push(m),
        onPhase: (p) => phases.push(p),
        createDecoder: (_cfg: unknown, _f: unknown, _c: unknown, error: unknown) => {
          onError = error as never;
          return decoder as never;
        },
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appended.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (t: string, fn: () => void) => { (listeners[t] ??= []).push(fn); },
              removeEventListener: (t: string, fn: () => void) => { listeners[t] = (listeners[t] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(),
            removeEventListener: vi.fn(),
          };
        },
      });
      await open(controller, socket);
      const sendIdr = () => socket.frame(seal.sealVideo(seq++, IDR_AU, true));
      sendIdr();
      onError!("transient 1");
      sendIdr();
      onError!("transient 2");
      expect(errors).toEqual([]);
      expect(phases).not.toContain("error");
      sendIdr();
      onError!("transient 3");
      // MSE fallback is armed; the next IDR builds the source and appends.
      sendIdr();
      await Promise.resolve();
      expect(appended.length).toBeGreaterThanOrEqual(2);
      expect(phases).not.toContain("error");
      controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = original;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("fails drawing when the 2D context is unavailable, or downgrades after 3", async () => {
    const seal = sealers();
    let seq = 0;
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    let onError: ((m: string) => void) | null = null;
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const original = globalThis.document;
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => ({ tagName: "CANVAS", width: 0, height: 0, style: {}, getContext: () => null }),
      body: { appendChild: vi.fn() },
    };
    const phases: string[] = [];
    const errors: string[] = [];
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:ctx-null");
    URL.revokeObjectURL = vi.fn(() => {});
    const appended: Uint8Array[] = [];
    const video = {
      tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
      autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
      currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    try {
      // First two draw failures must not surface a global banner.
      const { controller, socket } = makeController({
        onPhase: (p) => phases.push(p),
        onError: (m) => errors.push(m),
        createDecoder: (_cfg: unknown, frame: unknown, _c: unknown, error: unknown) => {
          onFrame = frame as never; onError = error as never; return decoder as never;
        },
      });
      await open(controller, socket);
      socket.frame(seal.sealVideo(seq++, IDR_AU, true));
      onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      expect(phases).not.toContain("playing");
      expect(errors).toEqual([]);
      controller.stop();
      expect(phases).not.toContain("error"); // stopped explicitly, not failed

      // The second controller needs its own lane cipher sequence.
      const seal2 = sealers();
      seq = 0;
      (globalThis as unknown as { document: unknown }).document = {
        createElement: (tag: string) => (tag === "canvas"
          ? { tagName: "CANVAS", width: 0, height: 0, style: {}, getContext: () => null }
          : video),
        body: { appendChild: vi.fn() },
      };
      const appended: Uint8Array[] = [];
      const secondVideo = {
        tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
        autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
        currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
        play: vi.fn(async () => {}),
      };
      const second = makeController({
        videoElement: secondVideo as unknown as HTMLVideoElement,
        onPhase: (p) => phases.push(p),
        onError: (m) => errors.push(m),
        createDecoder: (_cfg: unknown, frame: unknown, _c: unknown, error: unknown) => {
          onFrame = frame as never; onError = error as never; return decoder as never;
        },
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appended.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (t: string, fn: () => void) => { (listeners[t] ??= []).push(fn); },
              removeEventListener: (t: string, fn: () => void) => { listeners[t] = (listeners[t] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(), removeEventListener: vi.fn(),
          };
        },
      });
      await open(second.controller, second.socket);
      for (let i = 0; i < 3; i++) {
        second.socket.frame(seal2.sealVideo(seq++, IDR_AU, true));
        onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      }
      expect(phases).not.toContain("error");
      expect(errors).toEqual([]);
      // The next IDR builds the MSE source (callback refs stay valid).
      second.socket.frame(seal2.sealVideo(seq++, IDR_AU, true));
      await Promise.resolve();
      expect(appended.length).toBeGreaterThanOrEqual(2);
      second.controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = original;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });

  it("treats drawImage throws as consecutive failures and downgrades", async () => {
    const seal = sealers();
    let seq = 0;
    let onFrame: ((f: { close(): void; displayWidth?: number; displayHeight?: number }) => void) | null = null;
    const decoder = { configure: vi.fn(), decode: vi.fn(), flush: async () => {}, close: vi.fn(), onconfig: null, onframe: null };
    const original = globalThis.document;
    const canvas = {
      tagName: "CANVAS", width: 0, height: 0, style: {},
      getContext: () => ({ drawImage: () => { throw new Error("VideoFrame draw failed"); } }),
    } as unknown as HTMLCanvasElement;
    (globalThis as unknown as { document: unknown }).document = {
      createElement: () => canvas,
      body: { appendChild: vi.fn() },
    };
    const phases: string[] = [];
    const appended: Uint8Array[] = [];
    const video = {
      tagName: "VIDEO", style: {}, parentNode: null, src: "", muted: false, playsInline: false,
      autoplay: false, disableRemotePlayback: false, videoWidth: 320, videoHeight: 240, readyState: 2,
      currentTime: 0, pause: vi.fn(), removeAttribute: vi.fn(), load: vi.fn(), remove: vi.fn(),
      play: vi.fn(async () => {}),
    };
    const realCreate = URL.createObjectURL;
    const realRevoke = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => "blob:draw-throw");
    URL.revokeObjectURL = vi.fn(() => {});
    try {
      const { controller, socket } = makeController({
        canvas,
        onPhase: (p) => phases.push(p),
        createDecoder: (_cfg: unknown, frame: unknown) => { onFrame = frame as never; return decoder as never; },
        createMediaSource: () => {
          const listeners: Record<string, Array<() => void>> = {};
          return {
            readyState: "open",
            addSourceBuffer: () => ({
              updating: false,
              appendBuffer: (data: Uint8Array) => {
                appended.push(data);
                queueMicrotask(() => { for (const fn of [...(listeners.updateend ?? [])]) fn(); });
              },
              addEventListener: (t: string, fn: () => void) => { (listeners[t] ??= []).push(fn); },
              removeEventListener: (t: string, fn: () => void) => { listeners[t] = (listeners[t] ?? []).filter((c) => c !== fn); },
            }),
            addEventListener: vi.fn(), removeEventListener: vi.fn(),
          };
        },
      });
      await open(controller, socket);
      for (let i = 0; i < 3; i++) {
        socket.frame(seal.sealVideo(seq++, IDR_AU, true));
        onFrame!({ displayWidth: 320, displayHeight: 240, close: vi.fn() });
      }
      expect(phases).not.toContain("error");
      expect(phases).not.toContain("playing");
      socket.frame(seal.sealVideo(seq++, IDR_AU, true));
      await Promise.resolve();
      expect(appended.length).toBeGreaterThanOrEqual(2);
      controller.stop();
    } finally {
      (globalThis as unknown as { document: unknown }).document = original;
      URL.createObjectURL = realCreate;
      URL.revokeObjectURL = realRevoke;
    }
  });
});

describe("fMP4 segments", () => {
  const findBox = (data: Uint8Array, type: string): Uint8Array => {
    for (let offset = 0; offset + 8 <= data.length; offset++) {
      const size = new DataView(data.buffer, data.byteOffset + offset, 4).getUint32(0, false);
      if (size < 8 || size > data.length - offset) continue;
      const box = data.subarray(offset, offset + size);
      const boxType = new TextDecoder().decode(box.subarray(4, 8));
      if (boxType === type) return box;
      const found = findBox(box.subarray(8), type);
      if (found.length) return found;
    }
    return new Uint8Array(0);
  };
  const boxPayload = (data: Uint8Array) => data.subarray(8);
  /** Find a direct child box, so missing intermediate container boxes fail. */
  const childBox = (data: Uint8Array, type: string): Uint8Array => {
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    let offset = 0;
    while (offset + 8 <= data.length) {
      const size = view.getUint32(offset, false);
      if (size < 8 || size > data.length - offset) break;
      const boxType = new TextDecoder().decode(data.subarray(offset + 4, offset + 8));
      if (boxType === type) return data.subarray(offset, offset + size);
      offset += size;
    }
    return new Uint8Array(0);
  };

  it("builds a valid init segment with mvex/trex and avcC", () => {
    const description = avcCDecoderDescription(SPS, PPS);
    const init = fmp4InitSegment(description, 320, 240);
    expect(new TextDecoder().decode(init.subarray(4, 8))).toBe("ftyp");
    const moov = findBox(init, "moov");
    expect(moov.length).toBeGreaterThan(0);
    expect(findBox(moov, "mvex").length).toBeGreaterThan(0);
    expect(findBox(moov, "trex").length).toBeGreaterThan(0);
    // MSE parsers require the full sample table hierarchy, not flattened
    // boxes: moov > trak > mdia > minf > stbl > stsd > avc1 > avcC.
    const trak = childBox(moov.subarray(8), "trak");
    expect(trak.length).toBeGreaterThan(0);
    const mdia = childBox(trak.subarray(8), "mdia");
    expect(mdia.length).toBeGreaterThan(0);
    const minf = childBox(mdia.subarray(8), "minf");
    expect(minf.length).toBeGreaterThan(0);
    const stbl = childBox(minf.subarray(8), "stbl");
    expect(stbl.length).toBeGreaterThan(0);
    const stsd = childBox(stbl.subarray(8), "stsd");
    expect(stsd.length).toBeGreaterThan(0);
    const avc1 = childBox(stsd.subarray(16), "avc1");
    expect(avc1.length).toBeGreaterThan(0);
    expect(childBox(avc1.subarray(8 + 78), "avcC").length).toBeGreaterThan(0);
    const avcC = findBox(moov, "avcC");
    expect(Array.from(boxPayload(avcC))).toEqual(Array.from(description));
    expect(avc1CodecFromSps(SPS)).toBe("avc1.42e01f");
    const mvhd = findBox(moov, "mvhd");
    const tkhd = findBox(moov, "tkhd");
    // matrix = 9 packed u32 = 36 bytes; fullbox header (4) + 100 mvhd / 84 tkhd prefix.
    const mvhdMatrix = mvhd.subarray(8 + 4 + 32, 8 + 4 + 32 + 36);
    const tkhdMatrix = tkhd.subarray(8 + 4 + 32, 8 + 4 + 32 + 36);
    expect(mvhdMatrix.length).toBe(36);
    expect(tkhdMatrix.length).toBe(36);
    const mvhdView = new DataView(mvhd.buffer, mvhd.byteOffset + 8 + 4 + 32, 36);
    expect(mvhdView.getUint32(0, false)).toBe(0x00010000);
    expect(mvhdView.getUint32(16, false)).toBe(0x00010000);
    expect(mvhdView.getUint32(32, false)).toBe(0x40000000);
    expect(mvhd.length).toBe(108);
  });

  it("builds a media segment with correct fragment fields", () => {
    const avcc = new Uint8Array([0, 0, 0, 3, 0x65, 0x88, 0x84]);
    const segment = fmp4MediaSegment(avcc, 90000, 3000, 7);
    const moof = findBox(segment, "moof");
    const mfhd = findBox(moof, "mfhd");
    const trun = findBox(moof, "trun");
    const tfdt = findBox(moof, "tfdt");
    expect(boxPayload(mfhd)[0]).toBe(0); // version
    expect(new DataView(mfhd.buffer, mfhd.byteOffset + 12, 4).getUint32(0, false)).toBe(7);
    expect(trun[8]).toBe(0); // version
    expect(new Uint8Array([trun[9], trun[10], trun[11]]).reduce((n, b) => (n << 8) | b, 0)).toBe(0x000701);
    const dataOffset = new DataView(trun.buffer, trun.byteOffset + 16, 4).getUint32(0, false);
    const mdat = findBox(segment, "mdat");
    // mdat payload starts 8 bytes after the mdat box header; dataOffset is
    // relative to the start of the moof box.
    expect(dataOffset).toBe(moof.length + 8);
    expect(mdat.length).toBe(8 + 7);
    expect(moof.length).toBe(100);
    expect(tfdt[8]).toBe(1); // version 1, 64-bit decode time
    expect(new DataView(tfdt.buffer, tfdt.byteOffset + 12, 8).getBigUint64(0, false)).toBe(90000n);
    // Per-sample flags: keyframe (sync) by default, P slice when not.
    expect(new DataView(trun.buffer, trun.byteOffset + 28, 4).getUint32(0, false)).toBe(0x02000000);
    const pred = fmp4MediaSegment(avcc, 90000, 3000, 8, false);
    const predTrun = findBox(findBox(pred, "moof"), "trun");
    expect(new DataView(predTrun.buffer, predTrun.byteOffset + 28, 4).getUint32(0, false)).toBe(0x01010000);
  });
});

describe("wsMic PCM framing", () => {
  it("cuts 48k mono samples into 20 ms frames with zero padding", () => {
    const samples = new Int16Array(MIC_PCM_FRAME_SAMPLES + 10);
    samples[0] = 123;
    samples[MIC_PCM_FRAME_SAMPLES] = -42;
    const frames = pcmFrames(samples);
    expect(frames.length).toBe(2);
    expect(frames[0].length).toBe(MIC_PCM_FRAME_SAMPLES * 2);
    expect(new DataView(frames[0].buffer).getInt16(0, true)).toBe(123);
    const second = new DataView(frames[1].buffer);
    expect(second.getInt16(0, true)).toBe(-42);
    expect(second.getInt16(2, true)).toBe(0);
  });

  it("sends sealed PCM frames and stops cleanly", async () => {
    class MicSocket extends FakeSocket {}
    const socket = new MicSocket();
    const client = {
      requestWsMic: vi.fn(async () => ({ ticket: "m-1", sampleRate: 48_000, channels: 1, frameMs: 20 })),
      stopWsMic: vi.fn(),
    };
    const processor = {
      onaudioprocess: null as ((event: { inputBuffer: { numberOfChannels: number; getChannelData(c: number): Float32Array } }) => void) | null,
      connect: vi.fn(),
      disconnect: vi.fn(),
    };
    const tracks = [{ stop: vi.fn() }];
    const context = {
      sampleRate: 48_000,
      state: "running",
      destination: {},
      createMediaStreamSource: () => ({ connect: vi.fn(), disconnect: vi.fn() }),
      createScriptProcessor: () => processor,
      createGain: () => ({ gain: { value: 1 }, connect: vi.fn(), disconnect: vi.fn() }),
      close: vi.fn(async () => {}),
    };
    const controller = new WsMicController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      isSecureContext: true,
      getUserMedia: async () => ({ getTracks: () => tracks }),
      createContext: () => context as never,
      socketFactory: () => socket as never,
    });

    const started = controller.start();
    await new Promise((resolve) => setTimeout(resolve, 0)); // let ticket + getUserMedia promises resolve
    socket.open();
    await started;
    processor.onaudioprocess?.({
      inputBuffer: { numberOfChannels: 1, getChannelData: () => new Float32Array(960).fill(0.5) },
    });
    expect(socket.sent.length).toBe(1);
    const plain = LaneCipher.forPeer(HASH, "media", "r2i").rx.open(socket.sent[0]);
    const frame = decodeFrame(plain);
    expect(frame.kind).toBe(KIND_MIC_PCM16);
    expect(frame.seq).toBe(0);
    expect(frame.payload.length).toBe(1920);
    controller.stop();
    expect(tracks[0].stop).toHaveBeenCalled();
    expect(client.stopWsMic).toHaveBeenCalled();
    expect(socket.closed).toBe(true);
  });

  it("maps mic_error RequestError codes via WsMicController.start()", async () => {
    const tracks = [{ stop: vi.fn() }];
    const onError = vi.fn();
    const client = {
      requestWsMic: vi.fn(async () => { throw new RequestError("scope: mic", "mic_unavailable"); }),
      stopWsMic: vi.fn(),
    };
    const controller = new WsMicController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      isSecureContext: true,
      getUserMedia: async () => ({ getTracks: () => tracks }),
      onError,
    });
    let thrown: unknown;
    try { await controller.start(); } catch (cause) { thrown = cause; }
    expect(thrown).toBeInstanceOf(WsMicError);
    expect((thrown as WsMicError).code).toBe("mic_unavailable");
    expect((thrown as WsMicError).message).toBe(MIC_UNAVAILABLE_MESSAGE);
    expect(onError).toHaveBeenCalledWith(MIC_UNAVAILABLE_MESSAGE);
    expect(tracks[0].stop).toHaveBeenCalled();
    expect(client.stopWsMic).not.toHaveBeenCalled();
  });

  it("keeps readable messages for code-less local errors", async () => {
    const tracks = [{ stop: vi.fn() }];
    const client = {
      requestWsMic: vi.fn(async () => { throw new Error("mic request timed out"); }),
      stopWsMic: vi.fn(),
    };
    const controller = new WsMicController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      isSecureContext: true,
      getUserMedia: async () => ({ getTracks: () => tracks }),
    });
    let thrown: unknown;
    try { await controller.start(); } catch (cause) { thrown = cause; }
    expect(thrown).toBeInstanceOf(WsMicError);
    expect((thrown as WsMicError).code).toBe("mic_request_failed");
    expect((thrown as WsMicError).message).toContain("timed out");
    expect(tracks[0].stop).toHaveBeenCalled();
  });
});

function decodeFrame(bytes: Uint8Array): { kind: number; seq: number; payload: Uint8Array } {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    kind: bytes[0],
    seq: view.getUint32(2, false),
    payload: bytes.subarray(15),
  };
}


describe("WS video bitrate stats", () => {
  it("reports bitrateKbps from the byte window on stop", async () => {
    const socket = new FakeSocket();
    const client = {
      requestWsVideo: vi.fn(async () => ({ ticket: "v-br", codec: "avc1.42e01f", width: 320, height: 240, fps: 30 })),
      requestWsVideoKeyframe: vi.fn(),
      stopWsVideo: vi.fn(),
    };
    const decoder = {
      configure: vi.fn(),
      decode: vi.fn(),
      flush: async () => {},
      close: vi.fn(),
      onconfig: null,
      onframe: null,
    };
    const canvas = {
      width: 0, height: 0,
      getContext: () => ({ drawImage: vi.fn() }),
      captureStream: () => ({ getTracks: () => [] }),
    } as unknown as HTMLCanvasElement;
    const controller = new WsVideoController({
      controlUrl: "wss://host/ws/control",
      handshakeHash: HASH,
      client,
      canvas,
      onStats: vi.fn(),
      createDecoder: () => decoder as never,
      socketFactory: () => socket as never,
    });
    const { sealVideo } = sealers();
    const started = controller.start();
    await new Promise((resolve) => setTimeout(resolve, 0));
    socket.open();
    await started;
    for (let i = 0; i < 30; i++) socket.frame(sealVideo(i, IDR_AU, true));
    const controller2 = controller as unknown as { stats: { bytesReceived: number; bitrateKbps: number } };
    expect(controller2.stats.bytesReceived).toBeGreaterThan(0);
    controller.stop();
    // stop() emits stats; bitrate must be derived from the byte window.
    expect(controller2.stats.bitrateKbps).toBeGreaterThan(0);
  });
});

describe("WS video close phase mapping", () => {
  it("maps runtime closes to failed and user stop to non-failed", () => {
    expect(mapWsVideoPhase("closed", "server_closed")).toEqual({
      failed: true,
      detail: "电脑端已停止共享",
    });
    expect(mapWsVideoPhase("closed", "transport_error").failed).toBe(true);
    expect(mapWsVideoPhase("closed", "stopped").failed).toBe(false);
    expect(mapWsVideoPhase("error", "无法打开视频连接").failed).toBe(true);
  });
});

describe("WS mic ticket error mapping", () => {
  it("maps RequestError codes to Chinese messages", () => {
    expect(describeRtcMicError("permission", "scope: mic")).toBe(MIC_PROMPT_MESSAGE);
    expect(describeRtcMicError("mic_unavailable")).toBe(MIC_UNAVAILABLE_MESSAGE);
    expect(describeRtcMicError("not_ready")).toContain("重新连接");
    expect(describeRtcMicError("permission", "scope: mic")).toContain("电脑未授予");
  });
});
