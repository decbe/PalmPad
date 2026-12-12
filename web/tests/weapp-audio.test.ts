/**
 * Mini-program PCM player: fake WebAudioContext + fake media socket carrying
 * lane-sealed kind 0x11 frames. This isolates the scheduling/jitter path from
 * WeChat; the Rust PCM lane is covered by m3_audio.
 */

import { describe, expect, it } from "vitest";

import { MiniAudio, PCM_CODEC, KIND_PCM_S16LE, type AudioStatus } from "../src/weapp/audio";
import { encodeMediaFrame } from "../src/lib/media";
import { LaneCipher } from "../src/lib/lane";
import type { PalmpadClient } from "../src/lib/client";
import type { WxLike, WxSocketTask } from "../src/weapp/wx";

function fakeContext() {
  return {
    sampleRate: 48_000,
    currentTime: 0,
    destination: {},
    state: "running",
    createBuffer(count: number, length: number, sampleRate: number) {
      const data: Float32Array[] = [];
      for (let index = 0; index < count; index += 1) data.push(new Float32Array(length));
      return {
        duration: length / sampleRate,
        getChannelData: (channel: number) => data[channel],
        copyToChannel: (source: Float32Array, channel: number) => data[channel].set(source),
      };
    },
    createBufferSource() {
      return {
        buffer: null as unknown,
        onended: null as (() => void) | null,
        connect(): void {},
        disconnect(): void {},
        start(): void {},
        stop(): void {},
      };
    },
    async resume(): Promise<void> {},
    async suspend(): Promise<void> {},
    async close(): Promise<void> {},
  };
}

interface FakeTask {
  open(): void;
  message(data: ArrayBuffer): void;
  close(): void;
}

function fakeWx(): { wx: WxLike; current: () => FakeTask | null } {
  let active: FakeTask | null = null;
  let openHandler: (() => void) | null = null;
  let messageHandler: ((result: { data: ArrayBuffer | string }) => void) | null = null;
  let closeHandler: ((result: unknown) => void) | null = null;
  const wx: WxLike = {
    connectSocket(): WxSocketTask {
      active = {
        open: () => openHandler?.(),
        message: (data: ArrayBuffer) => messageHandler?.({ data }),
        close: () => closeHandler?.({}),
      };
      return {
        send(): void {},
        close(): void {
          closeHandler?.({});
        },
        onOpen(callback: () => void): void {
          openHandler = callback;
        },
        onMessage(callback: (result: { data: ArrayBuffer | string }) => void): void {
          messageHandler = callback;
        },
        onError(): void {},
        onClose(callback: (result: unknown) => void): void {
          closeHandler = callback;
        },
      };
    },
    getStorageSync(): unknown {
      return "";
    },
    setStorageSync(): void {},
    removeStorageSync(): void {},
    createWebAudioContext(): unknown {
      return fakeContext();
    },
  };
  return { wx, current: () => active };
}

describe("mini PCM player", () => {
  it("primes a suspended context synchronously from the audio toggle", () => {
    const calls: string[] = [];
    const wx = {
      connectSocket(): WxSocketTask {
        throw new Error("unused");
      },
      getStorageSync(): unknown {
        return "";
      },
      setStorageSync(): void {},
      removeStorageSync(): void {},
      createWebAudioContext(): unknown {
        const context = {
          sampleRate: 48_000,
          currentTime: 0,
          destination: {},
          state: "suspended",
          createBuffer(): never {
            throw new Error("unused");
          },
          createBufferSource(): never {
            throw new Error("unused");
          },
          resume(): Promise<void> {
            calls.push("resume");
            context.state = "running";
            return Promise.resolve();
          },
          suspend(): Promise<void> {
            return Promise.resolve();
          },
          close(): Promise<void> {
            return Promise.resolve();
          },
        };
        return context;
      },
    } as unknown as WxLike;
    const audio = new MiniAudio(wx, () => {});
    audio.prime();
    expect(calls).toEqual(["resume"]);
  });

  it("recreates a context that never reaches running", async () => {
    let created = 0;
    let closed = 0;
    const statuses: AudioStatus[] = [];
    const wx = {
      connectSocket(): WxSocketTask {
        throw new Error("unused");
      },
      getStorageSync(): unknown {
        return "";
      },
      setStorageSync(): void {},
      removeStorageSync(): void {},
      createWebAudioContext(): unknown {
        created += 1;
        return {
          sampleRate: 48_000,
          currentTime: 0,
          destination: {},
          state: "suspended",
          createBuffer(): never {
            throw new Error("unused");
          },
          createBufferSource(): never {
            throw new Error("unused");
          },
          resume(): Promise<void> {
            return Promise.resolve();
          },
          suspend(): Promise<void> {
            return Promise.resolve();
          },
          close(): Promise<void> {
            closed += 1;
            return Promise.resolve();
          },
        };
      },
    } as unknown as WxLike;
    const audio = new MiniAudio(wx, (status) => statuses.push(status));
    const client = { handshakeHash: () => new Uint8Array(32) } as unknown as PalmpadClient;

    await audio.start(client, "ws://127.0.0.1:12000/ws/control", {
      ticket: "test-ticket",
      sampleRate: 48_000,
      channels: 1,
      frameMs: 20,
      bitrate: 48_000,
      expiresMs: 60_000,
      codec: PCM_CODEC,
    });

    const last = statuses[statuses.length - 1];
    expect(created).toBe(2);
    expect(closed).toBe(1);
    expect(last?.state).toBe("error");
    expect(last?.detail).toContain("音频未启动");
  });

  it("rejects a non-PCM ticket without opening the media lane", async () => {
    const { wx, current } = fakeWx();
    const statuses: AudioStatus[] = [];
    const audio = new MiniAudio(wx, (status) => statuses.push(status));
    const client = { handshakeHash: () => new Uint8Array(32) } as unknown as PalmpadClient;

    await audio.start(client, "ws://127.0.0.1:12000/ws/control", {
      ticket: "test-ticket",
      sampleRate: 48_000,
      channels: 1,
      frameMs: 20,
      bitrate: 48_000,
      expiresMs: 60_000,
      codec: "opus",
    });

    expect(current()).toBeNull();
    expect(statuses.find((status) => status.state === "error")?.detail).toContain("PCM");
  });

  it("rejects a legacy ticket that omits the codec", async () => {
    const { wx, current } = fakeWx();
    const statuses: AudioStatus[] = [];
    const audio = new MiniAudio(wx, (status) => statuses.push(status));
    const client = { handshakeHash: () => new Uint8Array(32) } as unknown as PalmpadClient;

    await audio.start(client, "ws://127.0.0.1:12000/ws/control", {
      ticket: "test-ticket",
      sampleRate: 48_000,
      channels: 1,
      frameMs: 20,
      bitrate: 48_000,
      expiresMs: 60_000,
    });

    expect(current()).toBeNull();
    expect(statuses.find((status) => status.state === "error")?.detail).toContain("PCM");
  });

  it("decrypts kind 0x11 frames and schedules audio buffers", async () => {
    const { wx, current } = fakeWx();
    const statuses: AudioStatus[] = [];
    const audio = new MiniAudio(wx, (status) => statuses.push(status));
    audio.setVolume(0.5);
    const hash = new Uint8Array(32).fill(7);
    const client = { handshakeHash: () => hash } as unknown as PalmpadClient;
    const tx = new LaneCipher(hash, "media", "r2i");
    const ticket = {
      ticket: "test-ticket",
      sampleRate: 48_000,
      channels: 1,
      frameMs: 20,
      bitrate: 48_000,
      expiresMs: 60_000,
      codec: PCM_CODEC,
    };

    await audio.start(client, "ws://127.0.0.1:12000/ws/control", ticket);
    const task = current();
    expect(task).not.toBeNull();
    task?.open();

    const samples = new Int16Array(960);
    for (let index = 0; index < samples.length; index += 1) {
      samples[index] = Math.round(Math.sin(index / 12) * 12000);
    }
    const payload = new Uint8Array(samples.buffer);
    for (let seq = 0; seq < 12; seq += 1) {
      const frame = encodeMediaFrame(KIND_PCM_S16LE, 1, seq, 1_700_000_000_000 + seq * 20, 0, payload);
      const sealed = tx.seal(frame);
      task?.message(
        sealed.buffer.slice(sealed.byteOffset, sealed.byteOffset + sealed.byteLength) as ArrayBuffer,
      );
      await new Promise((resolve) => setTimeout(resolve, 5));
    }

    const deadline = Date.now() + 5_000;
    while (Date.now() < deadline) {
      if (statuses.some((status) => status.state === "playing" && status.frames >= 3)) break;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    const playing = statuses.find((status) => status.state === "playing");
    expect(playing).toBeDefined();
    expect(playing?.frames).toBeGreaterThanOrEqual(3);
    expect(playing?.bytes).toBeGreaterThanOrEqual(960 * 2 * 3);
    expect(playing?.detail).toBeNull();
    audio.stop();
    expect(audio.snapshot.state).toBe("off");
  });
});
