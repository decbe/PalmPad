import { describe, expect, it, vi } from "vitest";

import type { AudioStreamOptions } from "../src/lib/audio";
import {
  AudioController,
  type AudioClient,
  type AudioRtcBridge,
  type AudioStreamLike,
} from "../src/lib/audioSession";
import { saveAudioIntent, type StorageLike } from "../src/lib/audioIntent";
import { toBase64Url } from "../src/lib/bytes";
import type { AudioTicket } from "../src/lib/client";

class MemoryStorage implements StorageLike {
  readonly values = new Map<string, string>();
  getItem(key: string): string | null {
    return this.values.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.values.set(key, value);
  }
  removeItem(key: string): void {
    this.values.delete(key);
  }
}

class FakeClient implements AudioClient {
  readonly serverPublicKey = new Uint8Array([4, 5, 6]);
  requests = 0;
  requestAudio(): Promise<AudioTicket> {
    this.requests += 1;
    return Promise.resolve({
      ticket: "t",
      sampleRate: 48_000,
      channels: 1,
      frameMs: 20,
      bitrate: 48_000,
      expiresMs: 60_000,
    });
  }
  handshakeHash(): Uint8Array | null {
    return new Uint8Array([1, 2]);
  }
  stopAudio(): void {}
}

class FakeStream implements AudioStreamLike {
  frameCount = 0;
  byteCount = 0;
  underrunCount = 0;
  coverage = 1;
  lastFrameAt = 0;
  stopped = false;
  constructor(readonly options: AudioStreamOptions) {}
  async start(): Promise<void> {
    this.options.onState?.("playing");
  }
  stop(): void {
    this.stopped = true;
  }
}

class FakeContext {
  state = "running";
  onstatechange: (() => void) | null = null;
  readonly sources: Array<{ connect: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }> = [];
  readonly destination = {};
  resume = vi.fn(async () => {
    this.state = "running";
  });
  suspend = vi.fn(async () => {
    this.state = "suspended";
  });
  close = vi.fn(async () => {
    this.state = "closed";
  });
  createMediaStreamSource = vi.fn(() => {
    const source = { connect: vi.fn(), disconnect: vi.fn() };
    this.sources.push(source);
    return source;
  });
}

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function setup(options: {
  rtc?: Partial<AudioRtcBridge>;
  rtcAvailable?: boolean;
} = {}) {
  const storage = new MemoryStorage();
  const client = new FakeClient();
  const key = toBase64Url(client.serverPublicKey);
  saveAudioIntent(key, true, storage, 1);
  const contexts: FakeContext[] = [];
  const streams: FakeStream[] = [];
  const transports: Array<string | null> = [];
  const states: string[] = [];
  const context = new FakeContext();
  contexts.push(context);
  const bridge: AudioRtcBridge = {
    available: () => options.rtcAvailable ?? true,
    start: vi.fn(async () => {}),
    stop: vi.fn(),
    connected: vi.fn(() => false),
    ...options.rtc,
  };
  const controller = new AudioController({
    storage,
    isVisible: () => true,
    rtc: bridge,
    createContext: () => context as unknown as AudioContext,
    createStream: (streamOptions) => {
      const stream = new FakeStream(streamOptions);
      streams.push(stream);
      return stream;
    },
    onState: (state) => states.push(state),
    onTransport: (transport) => transports.push(transport ?? null),
  });
  return { storage, client, bridge, contexts, context, streams, transports, states, controller };
}

describe("AudioController RTC bridge", () => {
  it("uses RTC audio first and plays the remote track", async () => {
    const h = setup();
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.bridge.start).toHaveBeenCalledTimes(1);
    expect(h.client.requests).toBe(0);
    expect(h.controller.usingRtc).toBe(true);
    expect(h.controller.currentTransport).toBe("rtc");

    const stream = { id: "remote-audio" } as unknown as MediaStream;
    h.controller.attachRtcTrack(stream);
    expect(h.context.createMediaStreamSource).toHaveBeenCalledWith(stream);
    expect(h.context.sources[0].connect).toHaveBeenCalledWith(h.context.destination);
    expect(h.controller.state).toBe("playing");
    expect(h.transports).toContain("rtc");
  });

  it("falls back to the WebSocket lane when RTC negotiation fails", async () => {
    const start = vi.fn(async () => {
      throw new Error("audio capture is not configured");
    });
    const h = setup({ rtc: { start } });
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(start).toHaveBeenCalledTimes(1);
    expect(h.bridge.stop).toHaveBeenCalled();
    expect(h.client.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
    expect(h.streams[0].options.url).toBe("ws://media");
    expect(h.controller.currentTransport).toBe("ws");
    expect(h.controller.state).toBe("playing");
  });

  it("falls back after a live RTC session fails and does not retry RTC on that client", async () => {
    const h = setup();
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.controller.usingRtc).toBe(true);

    h.controller.onRtcFailure("WebRTC 连接失败");
    await tick();
    await tick();
    expect(h.bridge.stop).toHaveBeenCalled();
    expect(h.client.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
    expect(h.controller.currentTransport).toBe("ws");
    expect(h.controller.state).toBe("playing");

    // Visibility check keeps using the fallback lane without retrying RTC.
    h.controller.onVisible();
    await tick();
    expect(h.bridge.start).toHaveBeenCalledTimes(1);
  });

  it("falls back to WS if the host stops the session while RTC audio is still starting", async () => {
    let resolveStart!: () => void;
    const start = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveStart = resolve;
        }),
    );
    const h = setup({ rtc: { start } });
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.controller.usingRtc).toBe(false);
    expect(h.client.requests).toBe(0);

    // Host rejects/stops before rtc.start() settles.
    h.controller.onRtcFailure("电脑端已结束屏幕共享");
    resolveStart();
    await tick();
    await tick();
    await tick();
    expect(h.client.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
    expect(h.controller.currentTransport).toBe("ws");
    expect(h.controller.state).toBe("playing");
  });

  it("does not select RTC when the host does not advertise it", async () => {
    const h = setup({ rtcAvailable: false });
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.bridge.start).not.toHaveBeenCalled();
    expect(h.client.requests).toBe(1);
    expect(h.controller.currentTransport).toBe("ws");
  });

  it("stops the RTC bridge when the user turns audio off", async () => {
    const h = setup();
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    h.controller.disable();
    expect(h.bridge.stop).toHaveBeenCalled();
    expect(h.controller.state).toBe("off");
    expect(h.controller.currentTransport).toBeNull();
  });
});
