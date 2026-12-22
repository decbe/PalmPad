/**
 * Cross-language test: the TypeScript Noise/lane implementation talks to the
 * real Rust server. This is the main guard against protocol drift; it covers
 * XX pairing, the 6-digit SAS, encrypted text commit, and IK reconnect.
 */

import { afterAll, beforeAll, expect, it } from "vitest";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createServer } from "node:net";
import { fileURLToPath } from "node:url";
import { WebSocket } from "ws";

import { PalmpadClient, type SocketLike } from "../src/lib/client";
import { generateKeyPair } from "../src/lib/noise";
import { AudioStream } from "../src/lib/audio";
import { decodeMediaFrame, KIND_AUDIO_OPUS, mediaUrl } from "../src/lib/media";
import { LaneCipher } from "../src/lib/lane";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const BINARY = join(REPO, "target", "debug", "palmpad");
const CARGO = process.env.CARGO ?? join(process.env.HOME ?? "", ".cargo", "bin", "cargo");

let server: ChildProcess | undefined;
let port = 0;
let baseUrl = "";
let stdout = "";
let dataDir = "";
let downloadDir = "";
let shareDir = "";

function socketFactory(url: string): SocketLike {
  return new WebSocket(url) as unknown as SocketLike;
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

  port = await freePort();
  baseUrl = `http://127.0.0.1:${port}`;
  dataDir = mkdtempSync(join(tmpdir(), "palmpad-web-test-"));
  downloadDir = mkdtempSync(join(tmpdir(), "palmpad-web-files-"));
  shareDir = mkdtempSync(join(tmpdir(), "palmpad-web-share-"));
  writeFileSync(join(dataDir, "settings.json"), JSON.stringify({ send_mode: "manual" }));
  server = spawn(BINARY, [`127.0.0.1:${port}`], {
    cwd: REPO,
    env: {
      ...process.env,
      PALMPAD_DATA_DIR: dataDir,
      PALMPAD_DOWNLOAD_DIR: downloadDir,
      PALMPAD_SHARE_DIR: shareDir,
      PALMPAD_TEXT_SINK: "log",
      PALMPAD_AUDIO: "synthetic",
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
  await waitFor(
    async () => {
      try {
        const response = await fetch(`${baseUrl}/health`);
        return response.ok ? true : undefined;
      } catch {
        return undefined;
      }
    },
    "health endpoint",
  );
}, 120_000);

afterAll(() => {
  server?.kill("SIGTERM");
  if (dataDir) rmSync(dataDir, { recursive: true, force: true });
  if (downloadDir) rmSync(downloadDir, { recursive: true, force: true });
  if (shareDir) rmSync(shareDir, { recursive: true, force: true });
});

it("pairs over XX, commits text, then reconnects with IK", async () => {
  const token = await waitFor(
    () => stdout.match(/#token=([A-Za-z0-9_-]+)/)?.[1],
    "pairing token",
  );

  const identity = generateKeyPair();
  let sas = "";
  let initialAutoSend: boolean | undefined;
  let attachConfig: Record<string, unknown> | null = null;
  const client = new PalmpadClient();
  const info = await client.connect({
    url: `ws://127.0.0.1:${port}/ws/control`,
    token,
    deviceName: "PWA test",
    identity,
    socketFactory,
    handlers: {
      onSas: (code) => (sas = code),
      onConfig: (key, value) => {
        if (key === "auto_send" && typeof value === "boolean") {
          initialAutoSend = value;
        }
        if (key === "attachments") {
          attachConfig = value as Record<string, unknown>;
        }
      },
    },
  });

  expect(sas).toMatch(/^\d{6}$/);
  expect(info.deviceId).toHaveLength(16);
  expect(info.serverPublicKey).toHaveLength(32);
  // The desktop setting must arrive in the first config; it used to be read
  // and discarded before the client announced `connected`.
  expect(initialAutoSend).toBe(false);
  // The composer asks for the host's attachment policy after auth; the reply
  // carries both availability and the limits the host enforces on the commit.
  await waitFor(
    () => (attachConfig?.available === true ? true : undefined),
    "attachments config",
  );
  expect(attachConfig).toMatchObject({
    available: true,
    max_files: 3,
    max_bytes: 1024 * 1024 * 1024,
    detail: null,
  });

  const first = await client.commit("e2e-1", "跨语言配对成功", true);
  expect(first.status).toBe("inserted");
  // The sink prints on the server's stdout pipe; the WebSocket result can win
  // the race against the data event.
  await waitFor(
    () => (stdout.includes("跨语言配对成功") ? true : undefined),
    "committed text in the server log",
  );
  client.close();

  // Reconnect with the stored device identity; the burned token is not used.
  // IK is already authenticated, so the phone must not show a SAS page again.
  let reconnectSas = "";
  const again = new PalmpadClient();
  const reconnected = await again.connect({
    url: `ws://127.0.0.1:${port}/ws/control`,
    identity,
    deviceId: info.deviceId,
    serverPublicKey: info.serverPublicKey,
    deviceName: "PWA test",
    socketFactory,
    handlers: {
      onSas: (code) => (reconnectSas = code),
    },
  });
  expect(reconnectSas).toBe("");
  expect(reconnected.deviceId).toBe(info.deviceId);

  // A first pairing over a multi-address candidate verifies the announced
  // static key after XX message 2; a mismatch must abort before the phone
  // reveals its own static key or the PC creates a device.
  const stranger = new PalmpadClient();
  const wrongKey = new Uint8Array(32);
  wrongKey[0] = 1;
  await expect(
    stranger.connect({
      url: `ws://127.0.0.1:${port}/ws/control`,
      deviceName: "PWA identity test",
      identity: generateKeyPair(),
      expectServerKey: wrongKey,
      socketFactory,
    }),
  ).rejects.toMatchObject({ code: "identity_mismatch" });

  const second = await again.commit("e2e-2", "重连成功", false);
  expect(second.status).toBe("inserted");
  await waitFor(
    () => (stdout.includes("重连成功") ? true : undefined),
    "reconnected text in the server log",
  );

  // Chunked file upload: 600 KiB over five 128 KiB chunks, BLAKE3 verified by
  // the server, then the bytes compared on disk.
  const payload = new Uint8Array(600 * 1024);
  for (let index = 0; index < payload.length; index += 1) {
    payload[index] = (index * 31 + 7) % 256;
  }
  const file = new File([payload], "跨语言上传.bin", {
    type: "application/octet-stream",
  });
  const uploaded = await again.uploadFile(file, { chunkSize: 128 * 1024 });
  expect(uploaded.status).toBe("done");
  expect(uploaded.path).toBeTruthy();
  const saved = readFileSync(uploaded.path!);
  expect(saved.length).toBe(payload.length);
  expect(Buffer.compare(saved, Buffer.from(payload))).toBe(0);

  // The composer attaches files by uploading them first, then committing the
  // absolute paths the host returned. The CLI's logging sink prints the exact
  // composed text, so this checks the real end-to-end path insertion.
  const attached = await again.commit("e2e-media-1", "查看这个文件", false, [
    uploaded.path!,
  ]);
  expect(attached.status).toBe("inserted");
  await waitFor(
    () =>
      stdout.includes(`查看这个文件\n${uploaded.path!}`) ? true : undefined,
    "attachment path in the server log",
  );

  // Audio lane: a ticket from the control lane, then Opus frames over the same
  // /ws/media endpoint. The media keys come from the same Noise transcript.
  const hash = again.handshakeHash();
  expect(hash).not.toBeNull();
  // The CLI build used by this test has no Opus encoder
  // unless built with `--features audio`, so accept either a clear refusal or
  // real frames — and check the frame layout when frames arrive.
  const audioTicket = await again.requestAudio(48_000);
  expect(audioTicket.ticket.length).toBeGreaterThan(10);
  expect(audioTicket.sampleRate).toBe(48_000);
  const audioRx = LaneCipher.forPeer(hash!, "media", "i2r").rx;
  const audioSocket = new WebSocket(`${mediaUrl(`ws://127.0.0.1:${port}/ws/control`)}?ticket=${audioTicket.ticket}`);
  audioSocket.binaryType = "arraybuffer";
  const firstAudio = await new Promise<string | number>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("no audio frame")), 8_000);
    audioSocket.onmessage = (event) => {
      clearTimeout(timer);
      if (typeof event.data === "string") {
        resolve(event.data);
        return;
      }
      const frame = decodeMediaFrame(audioRx.open(new Uint8Array(event.data as ArrayBuffer)));
      resolve(frame.kind === KIND_AUDIO_OPUS ? frame.payload.length : -1);
    };
    audioSocket.onerror = () => reject(new Error("audio socket error"));
  });
  if (typeof firstAudio === "string") {
    expect(firstAudio).toContain("Opus encoder");
  } else {
    expect(firstAudio).toBeGreaterThan(0);
  }
  audioSocket.close();
  again.stopAudio();

  // PC → phone download: list the shared folder, then fetch a file and check
  // both the bytes and the BLAKE3 digest the server advertised.
  const sharedBody = new Uint8Array(400 * 1024);
  for (let index = 0; index < sharedBody.length; index += 1) {
    sharedBody[index] = (index * 13 + 5) % 256;
  }
  writeFileSync(join(shareDir, "共享文件.bin"), sharedBody);

  const listed = await again.listSharedFiles();
  expect(listed.map((file) => file.name)).toContain("共享文件.bin");
  const sharedEntry = listed.find((file) => file.name === "共享文件.bin")!;
  expect(sharedEntry.size).toBe(sharedBody.length);

  let received = 0;
  const downloaded = await again.downloadFile("共享文件.bin", {
    onProgress: (bytes) => {
      received = bytes;
    },
  });
  expect(downloaded.status).toBe("done");
  expect(received).toBe(sharedBody.length);
  const downloadedBytes = new Uint8Array(await downloaded.blob!.arrayBuffer());
  expect(Buffer.compare(Buffer.from(downloadedBytes), Buffer.from(sharedBody))).toBe(0);

  await expect(again.downloadFile("missing.bin")).resolves.toMatchObject({
    status: "failed",
  });

  // Subdirectories: the list marks folders, and a download can name a relative
  // path below the share root. Traversal is still refused by the server.
  mkdirSync(join(shareDir, "docs", "2026"), { recursive: true });
  const nestedBody = Buffer.from("nested report", "utf8");
  writeFileSync(join(shareDir, "docs", "2026", "report.txt"), nestedBody);

  const rootList = await again.listSharedFiles();
  expect(rootList.find((file) => file.name === "docs")?.dir).toBe(true);
  const docsList = await again.listSharedFiles("docs");
  expect(docsList.find((file) => file.name === "2026")?.dir).toBe(true);

  const nested = await again.downloadFile("report.txt", { path: "docs/2026" });
  expect(nested.status).toBe("done");
  expect(
    Buffer.compare(
      Buffer.from(new Uint8Array(await nested.blob!.arrayBuffer())),
      nestedBody,
    ),
  ).toBe(0);
  await expect(
    again.downloadFile("report.txt", { path: "../etc" }),
  ).resolves.toMatchObject({ status: "failed" });

  again.close();
}, 90_000);

it("pairs from the address alone, without a token", async () => {
  // The native shell has no QR scanner: it only knows the PC address. The
  // SAS approval on the PC must be enough to register the device.
  const identity = generateKeyPair();
  let sas = "";
  const client = new PalmpadClient();
  const info = await client.connect({
    url: `ws://127.0.0.1:${port}/ws/control`,
    deviceName: "Android test",
    identity,
    socketFactory,
    handlers: {
      onSas: (code) => (sas = code),
    },
  });

  expect(sas).toMatch(/^\d{6}$/);
  expect(info.deviceId).toHaveLength(16);

  const result = await client.commit("notoken-1", "无令牌配对成功", true);
  expect(result.status).toBe("inserted");
  await waitFor(
    () => (stdout.includes("无令牌配对成功") ? true : undefined),
    "committed text in the server log",
  );
  client.close();
}, 30_000);