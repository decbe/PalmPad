import { describe, expect, it, vi } from "vitest";

import type { AudioStreamOptions } from "../src/lib/audio";
import { AudioBlockedError } from "../src/lib/audio";
import {
  AudioController,
  type AudioClient,
  type AudioStreamLike,
  type GestureTarget,
} from "../src/lib/audioSession";
import { loadAudioIntent, saveAudioIntent, type StorageLike } from "../src/lib/audioIntent";
import { toBase64Url } from "../src/lib/bytes";
import { RequestError, type AudioTicket } from "../src/lib/client";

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

function ticket(id = "ticket"): AudioTicket {
  return {
    ticket: id,
    sampleRate: 48_000,
    channels: 1,
    frameMs: 20,
    bitrate: 48_000,
    expiresMs: 60_000,
  };
}

class FakeClient implements AudioClient {
  readonly serverPublicKey = new Uint8Array([1, 2, 3]);
  requests = 0;
  next: () => Promise<AudioTicket> = () => Promise.resolve(ticket());
  requestAudio(): Promise<AudioTicket> {
    this.requests += 1;
    return this.next();
  }
  handshakeHash(): Uint8Array | null {
    return new Uint8Array([7, 7]);
  }
  stopAudio(): void {}
}

class FakeStream implements AudioStreamLike {
  frameCount = 0;
  byteCount = 0;
  underrunCount = 0;
  coverage = 1;
  started = false;
  stopped = false;
  lastFrameAtValue = 0;

  constructor(readonly options: AudioStreamOptions) {}

  get lastFrameAt(): number {
    return this.lastFrameAtValue;
  }

  async start(): Promise<void> {
    this.started = true;
    this.options.onState?.("playing");
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.options.onState?.("closed");
  }

  /** Simulate the media socket dying on its own. */
  lose(): void {
    this.options.onState?.("closed");
  }
}

class FakeContext {
  state: string;
  onstatechange: (() => void) | null = null;
  readonly resume = vi.fn(async () => {
    this.state = this.resumeTo;
  });
  readonly suspend = vi.fn(async () => {
    this.state = "suspended";
  });
  readonly close = vi.fn(async () => {
    this.state = "closed";
  });

  constructor(
    state = "running",
    private readonly resumeTo = "running",
  ) {
    this.state = state;
  }

  change(state: string): void {
    this.state = state;
    this.onstatechange?.();
  }
}

class FakeGestureTarget implements GestureTarget {
  private listeners = new Map<string, Set<(event: Event) => void>>();

  addEventListener(type: string, listener: (event: Event) => void): void {
    const set = this.listeners.get(type) ?? new Set();
    set.add(listener);
    this.listeners.set(type, set);
  }

  removeEventListener(type: string, listener: (event: Event) => void): void {
    this.listeners.get(type)?.delete(listener);
  }

  dispatch(type = "pointerdown", audioButton = false): void {
    const event = { type, audioButton } as unknown as Event;
    for (const listener of [...(this.listeners.get(type) ?? [])]) listener(event);
  }

  count(): number {
    let total = 0;
    for (const set of this.listeners.values()) total += set.size;
    return total;
  }
}

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

interface Harness {
  client: FakeClient;
  storage: MemoryStorage;
  streams: FakeStream[];
  contexts: FakeContext[];
  gestures: FakeGestureTarget;
  controller: AudioController;
  states: string[];
  errors: Array<{ message: string; automatic: boolean }>;
  contextFactory: (state?: string) => void;
}

function harness(options: {
  contextState?: string;
  resumeRejects?: boolean;
  contextStates?: string[];
  startBlocked?: boolean;
  isVisible?: () => boolean;
} = {}): Harness {
  const storage = new MemoryStorage();
  const client = new FakeClient();
  const streams: FakeStream[] = [];
  const contexts: FakeContext[] = [];
  const gestures = new FakeGestureTarget();
  const states: string[] = [];
  const errors: Array<{ message: string; automatic: boolean }> = [];
  const queued = options.contextStates ? [...options.contextStates] : [];
  const contextFactory = (state = "running") => {
    const context = new FakeContext(state);
    if (options.resumeRejects) {
      context.resume.mockRejectedValue(new Error("NotAllowedError"));
    }
    contexts.push(context);
  };
  const controller = new AudioController({
    storage,
    isVisible: options.isVisible ?? (() => true),
    now: () => 10_000,
    gestureTarget: gestures,
    isAudioControlEvent: (event) => Boolean((event as { audioButton?: boolean }).audioButton),
    createContext: () => {
      const state = queued.shift() ?? options.contextState ?? "running";
      contextFactory(state);
      return contexts[contexts.length - 1] as unknown as AudioContext;
    },
    createStream: (streamOptions) => {
      const stream = new FakeStream(streamOptions);
      if (options.startBlocked) {
        stream.start = async () => {
          throw new AudioBlockedError();
        };
      }
      streams.push(stream);
      return stream;
    },
    onState: (state) => states.push(state),
    onError: (message, automatic) => errors.push({ message, automatic }),
  });
  return {
    client,
    storage,
    streams,
    contexts,
    gestures,
    controller,
    states,
    errors,
    contextFactory,
  };
}

function enableIntent(h: Harness): void {
  const key = toBase64Url(h.client.serverPublicKey!);
  saveAudioIntent(key, true, h.storage, 1);
}

describe("AudioController", () => {
  it("auto-starts one stream on attach and replaces it on reconnect", async () => {
    const h = harness();
    enableIntent(h);
    const first = h.client;
    h.controller.attach(first, "ws://media-1");
    await tick();
    await tick();

    expect(first.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
    expect(h.streams[0].started).toBe(true);
    expect(h.controller.state).toBe("playing");

    const second = new FakeClient();
    h.controller.attach(second, "ws://media-2");
    await tick();
    await tick();

    expect(h.streams[0].stopped).toBe(true);
    expect(h.streams).toHaveLength(2);
    expect(second.requests).toBe(1);
    expect(h.controller.state).toBe("playing");
  });

  it("drops an in-flight ticket when the user turns audio off", async () => {
    const h = harness();
    enableIntent(h);
    let resolveTicket!: (value: AudioTicket) => void;
    h.client.next = () =>
      new Promise<AudioTicket>((resolve) => {
        resolveTicket = resolve;
      });

    h.controller.attach(h.client, "ws://media");
    await tick();
    expect(h.client.requests).toBe(1);
    // Intent is on, so this is an off toggle.
    h.controller.toggleFromGesture();
    resolveTicket(ticket());
    await tick();
    await tick();

    expect(h.streams).toHaveLength(0);
    expect(h.controller.state).toBe("off");
    expect(loadAudioIntent(toBase64Url(h.client.serverPublicKey!), h.storage)).toBe(false);
  });

  it("ignores a late close from a replaced stream", async () => {
    const h = harness();
    enableIntent(h);
    h.controller.attach(h.client, "ws://media-1");
    await tick();
    await tick();
    const first = h.streams[0];

    const second = new FakeClient();
    h.controller.attach(second, "ws://media-2");
    await tick();
    await tick();
    expect(h.streams).toHaveLength(2);

    first.lose();
    expect(h.controller.state).toBe("playing");
    expect(h.streams[1].stopped).toBe(false);
  });

  it("goes to interrupted on an unexpected close without retrying", async () => {
    const h = harness();
    enableIntent(h);
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.controller.state).toBe("playing");

    h.streams[0].lose();
    expect(h.controller.state).toBe("interrupted");
    await tick();
    await tick();
    expect(h.client.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
  });

  it("resumes silently on the next user gesture when autoplay is blocked", async () => {
    const h = harness({ contextStates: ["suspended", "running"], resumeRejects: true });
    enableIntent(h);
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();

    // The suspended context was discarded; no ticket was spent.
    expect(h.client.requests).toBe(0);
    expect(h.controller.state).toBe("waiting");
    expect(h.gestures.count()).toBeGreaterThan(0);

    // The audio button itself must not consume the silent-resume listener.
    h.gestures.dispatch("pointerdown", true);
    await tick();
    expect(h.client.requests).toBe(0);

    h.gestures.dispatch("pointerdown", false);
    await tick();
    await tick();
    await tick();
    expect(h.client.requests).toBe(1);
    expect(h.streams).toHaveLength(1);
    expect(h.controller.state).toBe("playing");
    expect(h.gestures.count()).toBe(0);
  });

  it("turns the intent off on permission errors but keeps it on for not-ready", async () => {
    const denied = harness();
    enableIntent(denied);
    denied.client.next = () =>
      Promise.reject(new RequestError("no audio scope", "permission"));
    denied.controller.attach(denied.client, "ws://media");
    await tick();
    await tick();
    expect(denied.controller.state).toBe("off");
    expect(loadAudioIntent(toBase64Url(denied.client.serverPublicKey!), denied.storage)).toBe(false);

    const busy = harness();
    enableIntent(busy);
    busy.client.next = () =>
      Promise.reject(new RequestError("session not ready", "audio_not_ready"));
    busy.controller.attach(busy.client, "ws://media");
    await tick();
    await tick();
    expect(busy.controller.state).toBe("waiting");
    expect(loadAudioIntent(toBase64Url(busy.client.serverPublicKey!), busy.storage)).toBe(true);
  });

  it("restarts a stalled stream silently when the page becomes visible", async () => {
    const h = harness();
    enableIntent(h);
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    expect(h.controller.state).toBe("playing");

    h.streams[0].lastFrameAtValue = 1; // now() is 10_000
    h.controller.onVisible();
    await tick();
    await tick();
    await tick();

    expect(h.streams[0].stopped).toBe(true);
    expect(h.streams).toHaveLength(2);
    expect(h.client.requests).toBe(2);
  });

  it("releases a stream that fails to start because autoplay is blocked", async () => {
    const h = harness({ startBlocked: true });
    enableIntent(h);
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();

    expect(h.streams).toHaveLength(1);
    expect(h.streams[0].stopped).toBe(true);
    expect(h.controller.state).toBe("waiting");
    expect(h.gestures.count()).toBeGreaterThan(0);
  });

  it("stops playback and clears listeners on dispose", async () => {
    const h = harness();
    enableIntent(h);
    h.controller.attach(h.client, "ws://media");
    await tick();
    await tick();
    h.controller.dispose();
    expect(h.streams[0].stopped).toBe(true);
    expect(h.gestures.count()).toBe(0);
    expect(h.controller.state).toBe("off");
  });
});

describe("AudioController transport self-heal", () => {
  it("retries a transport-closed stream with backoff and resumes playback", async () => {
    vi.useFakeTimers();
    try {
      const h = harness();
      enableIntent(h);
      h.controller.attach(h.client, "ws://media");
      await vi.advanceTimersByTimeAsync(0);
      expect(h.controller.state).toBe("playing");

      h.streams[0].lose();
      expect(h.controller.state).toBe("interrupted");
      await vi.advanceTimersByTimeAsync(499);
      expect(h.client.requests).toBe(1);
      await vi.advanceTimersByTimeAsync(2);
      await vi.advanceTimersByTimeAsync(0);

      expect(h.client.requests).toBe(2);
      expect(h.streams).toHaveLength(2);
      expect(h.controller.state).toBe("playing");
      h.controller.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("retries after a runtime stream error without surfacing a banner", async () => {
    vi.useFakeTimers();
    try {
      const h = harness();
      enableIntent(h);
      h.controller.attach(h.client, "ws://media");
      await vi.advanceTimersByTimeAsync(0);
      expect(h.controller.state).toBe("playing");

      h.streams[0].options.onError?.("音频流已中断");
      expect(h.controller.state).toBe("error");
      expect(h.errors.every((entry) => entry.automatic)).toBe(true);
      await vi.advanceTimersByTimeAsync(501);
      await vi.advanceTimersByTimeAsync(0);

      expect(h.client.requests).toBe(2);
      expect(h.streams).toHaveLength(2);
      expect(h.controller.state).toBe("playing");
      h.controller.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("cancels a pending retry when the user turns audio off or disposes", async () => {
    vi.useFakeTimers();
    try {
      const h = harness();
      enableIntent(h);
      h.controller.attach(h.client, "ws://media");
      await vi.advanceTimersByTimeAsync(0);
      h.streams[0].lose();
      h.controller.toggleFromGesture();
      await vi.advanceTimersByTimeAsync(700);
      expect(h.client.requests).toBe(1);
      expect(h.controller.state).toBe("off");
      expect(loadAudioIntent(toBase64Url(h.client.serverPublicKey!), h.storage)).toBe(false);

      // Re-enable and verify dispose also cancels a scheduled retry.
      h.controller.toggleFromGesture();
      await vi.advanceTimersByTimeAsync(0);
      expect(h.controller.state).toBe("playing");
      h.streams.at(-1)!.lose();
      h.controller.dispose();
      await vi.advanceTimersByTimeAsync(700);
      expect(h.client.requests).toBe(2);
      expect(h.controller.state).toBe("off");
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not retry while the page is hidden", async () => {
    vi.useFakeTimers();
    try {
      let visible = true;
      const h = harness({ isVisible: () => visible });
      enableIntent(h);
      h.controller.attach(h.client, "ws://media");
      await vi.advanceTimersByTimeAsync(0);
      h.streams[0].lose();
      visible = false;
      await vi.advanceTimersByTimeAsync(2_000);
      expect(h.client.requests).toBe(1);
      expect(h.controller.state).toBe("interrupted");
      h.controller.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not retry business permission failures", async () => {
    vi.useFakeTimers();
    try {
      const h = harness();
      enableIntent(h);
      h.client.next = () => Promise.reject(new RequestError("no audio scope", "permission"));
      h.controller.attach(h.client, "ws://media");
      await vi.advanceTimersByTimeAsync(0);
      await vi.advanceTimersByTimeAsync(2_000);
      expect(h.client.requests).toBe(1);
      expect(h.controller.state).toBe("off");
      expect(loadAudioIntent(toBase64Url(h.client.serverPublicKey!), h.storage)).toBe(false);
      h.controller.dispose();
    } finally {
      vi.useRealTimers();
    }
  });
});
