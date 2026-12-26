import { describe, expect, it, vi } from "vitest";
import { blake3 } from "@noble/hashes/blake3";
import { PalmpadClient, type SocketLike } from "../src/lib/client";
import { encodeMessage, decodeMessage } from "../src/lib/wire";

/** Buffer control frames injected by the fake server. */
function harness() {
  const inbound: Array<Uint8Array> = [];
  const sent: Uint8Array[] = [];
  const socket: SocketLike = {
    readyState: 1,
    binaryType: "arraybuffer",
    send: (data) => sent.push(data instanceof Uint8Array ? data : new Uint8Array(data)),
    close: vi.fn(),
    onopen: null,
    onerror: null,
    onclose: null,
    onmessage: null,
  };
  const client = new PalmpadClient();
  return { client, socket, inbound, sent };
}

describe("WS media ticket requests", () => {
  it("resolves requestWsVideo by request_id", async () => {
    const { client } = harness();
    // Connect with a fake socket to initialise the control lane, then inject a
    // ticket by dispatching through the public handler surface.
    // Use `as any` to reach the private dispatch in this white-box test.
    const dispatch = (client as unknown as { dispatch(message: Record<string, unknown>): void }).dispatch;
    const resolve = vi.fn();
    (client as unknown as { wsVideoRequests: Map<string, { resolve: (t: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }> }).wsVideoRequests.set(
      "wsv-1",
      { resolve, reject: vi.fn(), timer: setTimeout(() => {}, 1000) },
    );
    dispatch.call(client, {
      type: "video_ticket",
      request_id: "wsv-1",
      ticket: "v-1",
      expires_ms: 60_000,
      codec: "avc1.42e01f",
      width: 320,
      height: 240,
      max_width: 1920,
      max_height: 1080,
      fps: 30,
      bitrate_kbps: 4000,
    });
    expect(resolve).toHaveBeenCalledOnce();
    expect(resolve.mock.calls[0][0]).toMatchObject({ ticket: "v-1", fps: 30, bitrateKbps: 4000 });
  });

  it("rejects video_error and mic_error by request_id", () => {
    const { client } = harness();
    const dispatch = (client as unknown as { dispatch(message: Record<string, unknown>): void }).dispatch;
    const rejectVideo = vi.fn();
    const rejectMic = vi.fn();
    const registry = client as unknown as {
      wsVideoRequests: Map<string, { resolve: (t: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>;
      wsMicRequests: Map<string, { resolve: (t: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>;
    };
    registry.wsVideoRequests.set("wsv-2", { resolve: vi.fn(), reject: rejectVideo, timer: setTimeout(() => {}, 1000) });
    registry.wsMicRequests.set("wsm-2", { resolve: vi.fn(), reject: rejectMic, timer: setTimeout(() => {}, 1000) });
    dispatch.call(client, { type: "video_error", request_id: "wsv-2", code: "rtc_unavailable", message: "no encoder" });
    dispatch.call(client, { type: "mic_error", request_id: "wsm-2", code: "mic_unavailable", message: "no mic" });
    expect(rejectVideo.mock.calls[0][0]).toMatchObject({ code: "rtc_unavailable" });
    expect(rejectMic.mock.calls[0][0]).toMatchObject({ code: "mic_unavailable" });
  });

  it("rejects all pending WS media requests on close", () => {
    const { client } = harness();
    const rejectVideo = vi.fn();
    const rejectMic = vi.fn();
    const registry = client as unknown as {
      wsVideoRequests: Map<string, { resolve: (t: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>;
      wsMicRequests: Map<string, { resolve: (t: unknown) => void; reject: (e: Error) => void; timer: ReturnType<typeof setTimeout> }>;
    };
    registry.wsVideoRequests.set("wsv-3", { resolve: vi.fn(), reject: rejectVideo, timer: setTimeout(() => {}, 5000) });
    registry.wsMicRequests.set("wsm-3", { resolve: vi.fn(), reject: rejectMic, timer: setTimeout(() => {}, 5000) });
    client.close();
    expect(rejectVideo).toHaveBeenCalled();
    expect(rejectMic).toHaveBeenCalled();
    expect(registry.wsVideoRequests.size).toBe(0);
    expect(registry.wsMicRequests.size).toBe(0);
  });
});

describe("control lane liveness", () => {
  it("rejects WS media requests immediately while the socket is closing", async () => {
    vi.useFakeTimers();
    try {
      const { client, socket, sent } = harness();
      const internals = client as unknown as {
        ws: SocketLike | null;
        tx: { seal(bytes: Uint8Array): Uint8Array } | null;
        wsVideoRequests: Map<string, unknown>;
        wsMicRequests: Map<string, unknown>;
      };
      socket.readyState = 2; // CLOSING: sends are silently discarded by browsers
      internals.ws = socket;
      internals.tx = { seal: (bytes) => bytes };
      await expect(client.requestWsVideo()).rejects.toThrow("not connected");
      await expect(client.requestWsMic()).rejects.toThrow("not connected");
      expect(internals.wsVideoRequests.size).toBe(0);
      expect(internals.wsMicRequests.size).toBe(0);
      expect(sent).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("ensureAlive closes a half-open socket synchronously and rejects pending media", async () => {
    const { client, socket } = harness();
    const internals = client as unknown as {
      ws: SocketLike | null;
      tx: { seal(bytes: Uint8Array): Uint8Array } | null;
      rx: unknown;
      lastReceivedAt: number;
      handlers: { onState?: (state: string) => void };
    };
    const states: string[] = [];
    internals.ws = socket;
    internals.tx = { seal: (bytes) => bytes };
    internals.rx = null;
    internals.lastReceivedAt = 1_000;
    internals.handlers = { onState: (state) => states.push(state) };

    const pending = client.requestWsVideo();
    expect(client.ensureAlive(45_000, 2_000)).toBe(false);
    expect(client.ensureAlive(45_000, 100_000)).toBe(true);
    expect(socket.close).toHaveBeenCalledOnce();
    await expect(pending).rejects.toThrow("connection closed");
    expect(states).toEqual(["closed"]);
    expect(internals.ws).toBeNull();
    expect(internals.tx).toBeNull();

    // A late browser close event must not report the session closed twice.
    socket.onclose?.({});
    expect(states).toEqual(["closed"]);
  });
});

describe("phone hello capabilities", () => {
  it("advertises ws_media in hello.capabilities", async () => {
    const { client, socket, sent } = harness();
    void client.connect({
      url: "wss://host/ws/control",
      identity: { publicKey: new Uint8Array(32), privateKey: new Uint8Array(32) } as never,
      socketFactory: () => socket,
      openTimeoutMs: 0,
    });
    // The client sends its hello before waiting for the server; no need to
    // complete the handshake to inspect the first frame.
    await new Promise((resolve) => setTimeout(resolve, 0));
    const hello = decodeMessage(sent[0]) as { type: string; capabilities: string[] };
    expect(hello.type).toBe("hello");
    expect(hello.capabilities).toContain("ws_media");
  });
});

describe("control lane heartbeat replies and microphone messages", () => {
  function withLane() {
    const { client, socket, sent } = harness();
    const internals = client as unknown as {
      ws: SocketLike | null;
      tx: { seal(bytes: Uint8Array): Uint8Array } | null;
      handlers: Record<string, (...args: unknown[]) => void>;
      dispatch(message: Record<string, unknown>): void;
    };
    internals.ws = socket;
    internals.tx = { seal: (bytes) => bytes };
    internals.handlers = {};
    return { client, socket, sent, internals };
  }

  it("answers a server ping with an encrypted pong carrying t", () => {
    const { internals, sent } = withLane();
    internals.dispatch({ type: "ping", t: 12345 });
    expect(sent).toHaveLength(1);
    expect(decodeMessage(sent[0])).toEqual({ type: "pong", t: 12345 });
  });

  it("forwards mic_preempted with device id and name", () => {
    const { internals } = withLane();
    const handler = vi.fn();
    internals.handlers.onMicPreempted = handler;
    internals.dispatch({
      type: "mic_preempted",
      by_device_id: "dev-ipad",
      by_device_name: "iPad Air",
    });
    expect(handler).toHaveBeenCalledWith("dev-ipad", "iPad Air");
  });

  it("sends mic_permission and mic_release messages", () => {
    const { client, sent } = withLane();
    client.reportMicPermission("granted");
    client.releaseMic("req-1");
    expect(sent.map((frame) => decodeMessage(frame))).toEqual([
      { type: "mic_permission", state: "granted" },
      { type: "mic_release", request_id: "req-1" },
    ]);
  });
});
