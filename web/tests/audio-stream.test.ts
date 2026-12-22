import { afterEach, describe, expect, it, vi } from "vitest";

import {
  AudioBlockedError,
  AudioStream,
  type AudioStreamOptions,
} from "../src/lib/audio";
import type { SocketLike } from "../src/lib/client";

class FakeSocket implements SocketLike {
  binaryType?: string;
  readyState = 1;
  onopen: ((event: unknown) => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;

  send(): void {}

  close(): void {
    this.readyState = 3;
  }
}

class FakeGain {
  readonly gain = { value: 1 };
  connect(): void {}
  disconnect(): void {}
}

class FakeContext {
  state: string;
  onstatechange: (() => void) | null = null;
  readonly destination = {};
  readonly close = vi.fn(async () => {
    this.state = "closed";
  });

  constructor(
    state: string,
    private readonly resumeRejects = false,
  ) {
    this.state = state;
  }

  readonly resume = vi.fn(async () => {
    if (this.resumeRejects) throw new Error("NotAllowedError");
    this.state = "running";
  });

  createGain(): FakeGain {
    return new FakeGain();
  }
}

class FakeAudioDecoder {
  constructor(_options: unknown) {}
  configure(): void {}
  close(): void {}
}

afterEach(() => {
  vi.unstubAllGlobals();
});

function options(
  context: FakeContext,
  socket: FakeSocket,
  ownsContext: boolean,
  onState?: (state: string) => void,
): AudioStreamOptions {
  return {
    url: "ws://media",
    ticket: "ticket",
    handshakeHash: new Uint8Array(32),
    audioContext: context as unknown as AudioContext,
    ownsContext,
    socketFactory: () => socket,
    onState: (state) => onState?.(state),
  };
}

describe("AudioStream ownership and teardown", () => {
  it("does not close a shared AudioContext on stop", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    const context = new FakeContext("running");
    const socket = new FakeSocket();
    const stream = new AudioStream(options(context, socket, false));
    await stream.start();
    stream.stop();
    expect(context.close).not.toHaveBeenCalled();
  });

  it("closes a context it owns on stop", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    const context = new FakeContext("running");
    const socket = new FakeSocket();
    const stream = new AudioStream(options(context, socket, true));
    await stream.start();
    stream.stop();
    expect(context.close).toHaveBeenCalledOnce();
  });

  it("throws AudioBlockedError when resume is refused", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    const context = new FakeContext("suspended", true);
    const socket = new FakeSocket();
    const stream = new AudioStream(options(context, socket, false));
    await expect(stream.start()).rejects.toBeInstanceOf(AudioBlockedError);
    stream.stop();
    expect(context.close).not.toHaveBeenCalled();
    expect(socket.readyState).toBe(3);
  });

  it("releases the ticker and decoder when the socket closes unexpectedly", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    const context = new FakeContext("running");
    const socket = new FakeSocket();
    const states: string[] = [];
    const stream = new AudioStream(options(context, socket, false, (state) => states.push(state)));
    await stream.start();
    expect(states).toContain("playing");
    socket.onclose?.({});
    expect(states.at(-1)).toBe("closed");
    expect(context.close).not.toHaveBeenCalled();
  });
});

describe("AudioStream stall watchdog", () => {
  it("reports an error and closes after ~4s without frames while visible", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    vi.useFakeTimers();
    let now = 1_000;
    const nowSpy = vi.spyOn(performance, "now").mockImplementation(() => now);
    try {
      const context = new FakeContext("running");
      const socket = new FakeSocket();
      const states: string[] = [];
      const errors: string[] = [];
      const stream = new AudioStream({
        ...options(context, socket, false, (state) => states.push(state)),
        isVisible: () => true,
        onError: (message) => errors.push(message),
      });
      await stream.start();
      const internals = stream as unknown as {
        firstFrameAt: number;
        lastFrameAtValue: number;
        startedPlaying: boolean;
      };
      internals.firstFrameAt = now;
      internals.lastFrameAtValue = now;
      internals.startedPlaying = true;

      now += 1_000;
      vi.advanceTimersByTime(1_000);
      expect(errors).toEqual([]);

      now += 4_000;
      vi.advanceTimersByTime(1_000);
      expect(errors).toHaveLength(1);
      expect(states.at(-1)).toBe("closed");
      expect(socket.readyState).toBe(3);
    } finally {
      nowSpy.mockRestore();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("excludes hidden time from the stall budget", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    vi.useFakeTimers();
    let now = 1_000;
    let visible = true;
    const nowSpy = vi.spyOn(performance, "now").mockImplementation(() => now);
    try {
      const context = new FakeContext("running");
      const socket = new FakeSocket();
      const errors: string[] = [];
      const stream = new AudioStream({
        ...options(context, socket, false),
        isVisible: () => visible,
        onError: (message) => errors.push(message),
      });
      await stream.start();
      const internals = stream as unknown as {
        firstFrameAt: number;
        lastFrameAtValue: number;
        startedPlaying: boolean;
      };
      internals.firstFrameAt = now;
      internals.lastFrameAtValue = now;
      internals.startedPlaying = true;

      now += 1_000;
      visible = false;
      vi.advanceTimersByTime(1_000);
      now += 8_000;
      vi.advanceTimersByTime(1_000);
      visible = true;
      now += 1_000;
      vi.advanceTimersByTime(1_000);
      expect(errors).toEqual([]);

      now += 4_000;
      vi.advanceTimersByTime(1_000);
      expect(errors).toHaveLength(1);
    } finally {
      nowSpy.mockRestore();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("does not fire after an explicit stop", async () => {
    vi.stubGlobal("AudioDecoder", FakeAudioDecoder);
    vi.useFakeTimers();
    let now = 1_000;
    const nowSpy = vi.spyOn(performance, "now").mockImplementation(() => now);
    try {
      const context = new FakeContext("running");
      const socket = new FakeSocket();
      const errors: string[] = [];
      const stream = new AudioStream({
        ...options(context, socket, false),
        isVisible: () => true,
        onError: (message) => errors.push(message),
      });
      await stream.start();
      const internals = stream as unknown as {
        firstFrameAt: number;
        lastFrameAtValue: number;
        startedPlaying: boolean;
      };
      internals.firstFrameAt = now;
      internals.lastFrameAtValue = now;
      internals.startedPlaying = true;
      stream.stop();
      now += 10_000;
      vi.advanceTimersByTime(5_000);
      expect(errors).toEqual([]);
    } finally {
      nowSpy.mockRestore();
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });
});
