/**
 * End-to-end test for the actual mini-program bundle.
 *
 * A fake `wx` maps connectSocket to Node's `ws`, storage to a Map, and omits
 * UDP/WebAudio. The bundle is required from apps/weapp/miniprogram/lib, so this
 * exercises the generated artifact (polyfill assumptions, lane, client, session)
 * against the real Rust server.
 */

import { afterAll, beforeAll, expect, it } from "vitest";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { createRequire } from "node:module";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "node:net";
import { WebSocket } from "ws";

import type { WxLike, WxSocketTask } from "../src/weapp/wx";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const BUNDLE = join(REPO, "apps", "weapp", "miniprogram", "lib", "palmpad.js");
const BINARY = join(REPO, "target", "debug", "palmpad");
const CARGO = process.env.CARGO ?? join(process.env.HOME ?? "", ".cargo", "bin", "cargo");
const require = createRequire(import.meta.url);

let server: ChildProcess | undefined;
let stdout = "";
let dataDir = "";
let downloadDir = "";
let port = 0;
const uploadPayload = new Uint8Array(180 * 1024);
for (let index = 0; index < uploadPayload.length; index += 1) {
  uploadPayload[index] = (index * 19 + 11) % 256;
}

function fakeWx(): WxLike {
  const map = new Map<string, string>();
  const sockets = new Set<WebSocket>();
  return {
    connectSocket(options: { url: string }): WxSocketTask {
      const ws = new WebSocket(options.url);
      ws.binaryType = "arraybuffer";
      sockets.add(ws);
      ws.on("close", () => sockets.delete(ws));
      return {
        send(sendOptions: { data: ArrayBuffer | string }): void {
          ws.send(sendOptions.data as ArrayBuffer);
        },
        close(): void {
          ws.close();
        },
        onOpen(callback: () => void): void {
          ws.once("open", callback);
        },
        onMessage(callback: (result: { data: ArrayBuffer | string }) => void): void {
          ws.on("message", (data) => {
            callback({ data: data as ArrayBuffer });
          });
        },
        onError(callback: (error: unknown) => void): void {
          ws.on("error", callback);
        },
        onClose(callback: (result: unknown) => void): void {
          ws.once("close", callback);
        },
      };
    },
    getStorageSync(key: string): unknown {
      return map.get(key) ?? "";
    },
    setStorageSync(key: string, value: unknown): void {
      map.set(key, String(value));
    },
    removeStorageSync(key: string): void {
      map.delete(key);
    },
    getDeviceInfo() {
      return { model: "Test Phone" };
    },
    getSystemInfoSync() {
      return { model: "Test Phone", SDKVersion: "3.10.0" };
    },
    getAppBaseInfo() {
      return { SDKVersion: "3.10.0" };
    },
    chooseMessageFile(options: {
      success: (result: { tempFiles: Array<{ path: string; name: string; size: number }> }) => void;
    }): void {
      options.success({
        tempFiles: [
          {
            path: "wxfile://mini-upload.bin",
            name: "mini上传.bin",
            size: uploadPayload.length,
          },
        ],
      });
    },
    getFileSystemManager() {
      return {
        readFile(options: {
          filePath: string;
          position?: number;
          length?: number;
          success: (result: { data: ArrayBuffer }) => void;
          fail?: (error: unknown) => void;
        }): void {
          if (options.filePath !== "wxfile://mini-upload.bin") {
            options.fail?.(new Error("unknown temp file"));
            return;
          }
          const start = options.position ?? 0;
          const end = Math.min(start + (options.length ?? uploadPayload.length), uploadPayload.length);
          const slice = uploadPayload.slice(start, end);
          options.success({ data: slice.buffer.slice(slice.byteOffset, slice.byteOffset + slice.byteLength) });
        },
      };
    },
  };
}

async function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const probe = createServer();
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const address = probe.address();
      if (typeof address === "string" || address === null) {
        reject(new Error("cannot allocate a port"));
        return;
      }
      const chosen = address.port;
      probe.close(() => resolve(chosen));
    });
  });
}

async function waitFor<T>(
  fn: () => T | Promise<T | undefined> | undefined,
  label: string,
  timeout = 20_000,
): Promise<T> {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await fn();
    if (value !== undefined) return value;
    if (Date.now() > deadline) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

beforeAll(async () => {
  execFileSync(CARGO, ["build", "-q", "-p", "palmpad-cli"], {
    cwd: REPO,
    stdio: "inherit",
  });
  execFileSync("node", [join(REPO, "scripts", "build-weapp.mjs")], {
    cwd: REPO,
    stdio: "inherit",
  });

  port = await freePort();
  dataDir = mkdtempSync(join(tmpdir(), "palmpad-weapp-test-"));
  downloadDir = mkdtempSync(join(tmpdir(), "palmpad-weapp-files-"));
  server = spawn(BINARY, [`127.0.0.1:${port}`], {
    cwd: REPO,
    env: {
      ...process.env,
      PALMPAD_DATA_DIR: dataDir,
      PALMPAD_DOWNLOAD_DIR: downloadDir,
      PALMPAD_TEXT_SINK: "log",
      PALMPAD_AUTO_APPROVE: "1",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  server.stdout?.on("data", (chunk: Buffer) => {
    stdout += chunk.toString();
  });
  server.stderr?.on("data", (chunk: Buffer) => {
    stdout += chunk.toString();
  });
  await waitFor(
    () => (stdout.includes("/health") ? true : undefined),
    "server startup",
  );
}, 120_000);

afterAll(() => {
  server?.kill("SIGTERM");
  if (dataDir) rmSync(dataDir, { recursive: true, force: true });
  if (downloadDir) rmSync(downloadDir, { recursive: true, force: true });
});

it("pairs, stores the identity, and sends text through the built bundle", async () => {
  const token = await waitFor(
    () => stdout.match(/#token=([^\s&#]+)/)?.[1],
    "pairing token",
  );

  const { MiniSession } = require(BUNDLE) as {
    MiniSession: new (wx: WxLike) => {
      init(): Promise<void>;
      pairText(raw: string): Promise<boolean>;
      sendText(text: string): Promise<{ status: string } | null>;
      chooseFile(): Promise<void>;
      snapshot(): {
        phase: string;
        sas: string | null;
        server: { fp: string; host: string; port: number } | null;
        servers: Array<{ pk: string }>;
        audio: { available: boolean };
        file: { state: string } | null;
      };
      disconnect(): void;
    };
  };
  const wx = fakeWx();
  const session = new MiniSession(wx);
  await session.init();

  const paired = await session.pairText(
    `http://127.0.0.1:${port}/#token=${token}`,
  );
  expect(paired).toBe(true);
  const connected = await waitFor(
    () => (session.snapshot().phase === "connected" ? session.snapshot() : undefined),
    "connected session",
  );
  expect(connected.sas).toMatch(/^\d{6}$/);
  expect(connected.server).not.toBeNull();
  expect(connected.server?.fp).toHaveLength(16);
  expect(connected.servers).toHaveLength(1);
  expect(connected.audio.available).toBe(false);

  const result = await session.sendText("微信小程序跨语言");
  expect(result?.status).toBe("inserted");
  await waitFor(
    () => (stdout.includes("微信小程序跨语言") ? true : undefined),
    "committed text in the server log",
  );

  await session.chooseFile();
  await waitFor(
    () => (session.snapshot().file?.state === "done" ? true : undefined),
    "file upload",
  );
  const saved = readFileSync(join(downloadDir, "mini上传.bin"));
  expect(Buffer.compare(saved, Buffer.from(uploadPayload))).toBe(0);

  session.disconnect();
  expect(session.snapshot().phase).toBe("idle");
});
