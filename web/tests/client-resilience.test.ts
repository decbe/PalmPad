import { afterEach, describe, expect, it, vi } from "vitest";

import { PalmpadClient, type SocketLike } from "../src/lib/client";
import { encodeMessage } from "../src/lib/wire";
import { toArrayBuffer } from "../src/lib/bytes";

function fakeSocket(): SocketLike & { send: ReturnType<typeof vi.fn>; close: ReturnType<typeof vi.fn> } {
  return {
    readyState: 1,
    binaryType: "arraybuffer",
    send: vi.fn(),
    close: vi.fn(),
    onopen: null,
    onmessage: null,
    onerror: null,
    onclose: null,
  };
}

type Internals = {
  ws: SocketLike | null;
  tx: { seal(bytes: Uint8Array): Uint8Array } | null;
  rx: { open(bytes: Uint8Array): Uint8Array } | null;
  lastReceivedAt: number;
  handlers: {
    onState?: (state: string) => void;
    onLatency?: (ms: number) => void;
  };
  startPing(): void;
  dispatch(message: Record<string, unknown>): void;
  nextFrame(): Promise<Uint8Array>;
};

function live(now = Date.now()) {
  const socket = fakeSocket();
  const client = new PalmpadClient();
  const states: string[] = [];
  const internals = client as unknown as Internals;
  internals.ws = socket;
  internals.tx = { seal: (bytes) => bytes };
  internals.rx = { open: (bytes) => bytes };
  internals.lastReceivedAt = now;
  internals.handlers = { onState: (state) => states.push(state) };
  return { client, socket, states, internals };
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  delete (globalThis as unknown as { document?: unknown }).document;
});

describe("client close and forceDrop", () => {
  it("close() rejects a pending nextFrame and an in-flight handshake", async () => {
    const { client, internals } = live();
    const frame = internals.nextFrame();
    client.close();
    await expect(frame).rejects.toThrow("client closed");

    const socket = fakeSocket();
    const connecting = new PalmpadClient();
    const promise = connecting.connect({
      url: "ws://host/ws/control",
      identity: { publicKey: new Uint8Array(32), privateKey: new Uint8Array(32) } as never,
      socketFactory: () => socket,
      openTimeoutMs: 0,
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    connecting.close();
    await expect(promise).rejects.toThrow(/client closed|closed/);
    expect(socket.close).toHaveBeenCalledOnce();
  });

  it("forceDrop is synchronous, emits closed once, and rejects pending media tickets", async () => {
    const { client, socket, states } = live();
    const video = client.requestWsVideo();
    const mic = client.requestWsMic();
    const audio = client.requestAudio();

    client.forceDrop(new Error("network offline"));

    expect(states).toEqual(["closed"]);
    expect(socket.close).toHaveBeenCalledOnce();
    await expect(video).rejects.toThrow("network offline");
    await expect(mic).rejects.toThrow("network offline");
    await expect(audio).rejects.toThrow("network offline");

    client.forceDrop(new Error("again"));
    expect(states).toEqual(["closed"]);
    expect(socket.close).toHaveBeenCalledOnce();
  });
});

describe("control-lane heartbeat", () => {
  it("drops a visible half-open socket after the pong timeout", () => {
    vi.useFakeTimers({ now: 10_000 });
    const { client, socket, states, internals } = live(Date.now());
    internals.startPing();

    vi.advanceTimersByTime(5_000); // sends the first ping
    expect(socket.close).not.toHaveBeenCalled();
    vi.advanceTimersByTime(5_000); // no frame within PONG_TIMEOUT_MS

    expect(states).toEqual(["closed"]);
    expect(socket.close).toHaveBeenCalledOnce();
    client.close();
  });

  it("stays connected while pongs arrive", () => {
    vi.useFakeTimers({ now: 10_000 });
    const { client, states, internals } = live(Date.now());
    internals.startPing();

    for (let i = 0; i < 4; i += 1) {
      vi.advanceTimersByTime(5_000);
      internals.dispatch({ type: "pong", t: Date.now() });
    }
    expect(states).toEqual([]);
    client.close();
  });

  it("does not kill a hidden page; visibility recovery decides", () => {
    vi.useFakeTimers({ now: 10_000 });
    (globalThis as unknown as { document: unknown }).document = {
      visibilityState: "hidden",
    };
    const { client, states, socket, internals } = live(Date.now());
    internals.startPing();

    vi.advanceTimersByTime(30_000);
    expect(states).toEqual([]);
    expect(socket.close).not.toHaveBeenCalled();
    client.close();
  });

  it("probeAlive resolves on an inbound frame and false on timeout", async () => {
    vi.useFakeTimers({ now: 10_000 });
    const alive = live(Date.now());
    const probe = alive.client.probeAlive(1_000);
    alive.internals.dispatch({ type: "pong", t: 1 });
    await expect(probe).resolves.toBe(true);
    alive.client.close();

    const silent = live(Date.now());
    const dead = silent.client.probeAlive(1_000);
    await vi.advanceTimersByTimeAsync(1_100);
    await expect(dead).resolves.toBe(false);
    silent.client.close();
  });
});

describe("connect handshake and approval timeouts", () => {
  it("times out a stalled handshake and closes the client", async () => {
    vi.useFakeTimers();
    try {
      const socket = fakeSocket();
      const client = new PalmpadClient();
      const closeSpy = vi.spyOn(client, "close");
      const promise = client.connect({
        url: "ws://host/ws/control",
        identity: { publicKey: new Uint8Array(32), privateKey: new Uint8Array(32) } as never,
        socketFactory: () => socket,
        openTimeoutMs: 0,
        handshakeTimeoutMs: 50,
        approvalTimeoutMs: 100,
      });
      const assertion = expect(promise).rejects.toThrow("连接握手超时");
      await vi.advanceTimersByTimeAsync(60);
      await assertion;
      expect(closeSpy).toHaveBeenCalled();
      expect(socket.close).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("times out waiting for PC approval and keeps a clear message", async () => {
    vi.useFakeTimers();
    try {
      const socket = fakeSocket();
      let replied = false;
      socket.send = vi.fn(() => {
        if (replied) return;
        replied = true;
        const hello = encodeMessage({
          type: "hello",
          protocol: 6,
          device_id: null,
          device_name: "PC",
          role: "desktop",
          capabilities: ["text"],
        });
        queueMicrotask(() => {
          socket.onmessage?.({ data: toArrayBuffer(hello) });
        });
      });
      const client = new PalmpadClient();
      (client as unknown as { handshakeXx(): unknown }).handshakeXx = async () => ({
        handshakeHash: () => new Uint8Array(32),
        remoteStaticKey: new Uint8Array(32),
        sas: () => "123456",
      });
      const closeSpy = vi.spyOn(client, "close");
      const promise = client.connect({
        url: "ws://host/ws/control",
        identity: { publicKey: new Uint8Array(32), privateKey: new Uint8Array(32) } as never,
        socketFactory: () => socket,
        openTimeoutMs: 0,
        handshakeTimeoutMs: 1_000,
        approvalTimeoutMs: 100,
      });
      const assertion = expect(promise).rejects.toThrow("配对等待超时，请重试");
      await vi.advanceTimersByTimeAsync(150);
      await assertion;
      expect(closeSpy).toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
