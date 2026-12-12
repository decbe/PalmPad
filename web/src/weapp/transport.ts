/** `wx.connectSocket` → the transport-neutral `SocketLike` used by the core. */

import type { SocketLike, SocketFactory } from "../lib/client";
import type { StorageLike } from "../lib/storageLike";
import type { WxLike, WxSocketTask } from "./wx";

function toArrayBuffer(data: ArrayBuffer | Uint8Array): ArrayBuffer {
  if (data instanceof ArrayBuffer) return data;
  return data.buffer.slice(
    data.byteOffset,
    data.byteOffset + data.byteLength,
  ) as ArrayBuffer;
}

/**
 * `SocketTask` delivers events through registration callbacks, while the core
 * assigns handler properties. Messages can arrive before `onmessage` is set
 * (the media lane starts streaming right after the upgrade), so queue them.
 */
export class WxSocket implements SocketLike {
  binaryType = "arraybuffer";
  readyState = 0;
  onopen: ((event: unknown) => void) | null = null;
  onerror: ((event: unknown) => void) | null = null;
  onclose: ((event: unknown) => void) | null = null;

  private messageHandler: ((event: { data: unknown }) => void) | null = null;
  private pendingMessages: Array<{ data: unknown }> = [];

  constructor(
    private readonly task: WxSocketTask,
  ) {
    task.onOpen(() => {
      this.readyState = 1;
      this.onopen?.({});
    });
    task.onMessage((result) => {
      const event = { data: result.data };
      if (this.messageHandler) this.messageHandler(event);
      else this.pendingMessages.push(event);
    });
    task.onError((error) => {
      this.onerror?.(error);
    });
    task.onClose((result) => {
      this.readyState = 3;
      this.onclose?.(result);
    });
  }

  get onmessage(): ((event: { data: unknown }) => void) | null {
    return this.messageHandler;
  }

  set onmessage(handler: ((event: { data: unknown }) => void) | null) {
    this.messageHandler = handler;
    if (!handler) return;
    const pending = this.pendingMessages;
    this.pendingMessages = [];
    for (const event of pending) handler(event);
  }

  send(data: ArrayBuffer | Uint8Array): void {
    this.task.send({ data: toArrayBuffer(data) });
  }

  close(): void {
    this.task.close({});
  }
}

export function socketFactory(wx: WxLike): SocketFactory {
  return (url: string): SocketLike => {
    const task = wx.connectSocket({
      url,
      tcpNoDelay: true,
      perMessageDeflate: false,
    });
    return new WxSocket(task);
  };
}

export function storage(wx: WxLike): StorageLike {
  return {
    getItem(key: string): string | null {
      const value = wx.getStorageSync(key);
      if (typeof value === "string") return value;
      if (value === undefined || value === null || value === "") return null;
      return String(value);
    },
    setItem(key: string, value: string): void {
      wx.setStorageSync(key, value);
    },
    removeItem(key: string): void {
      wx.removeStorageSync(key);
    },
  };
}

export function deviceName(wx: WxLike): string {
  const model = wx.getDeviceInfo?.().model ?? wx.getSystemInfoSync?.().model ?? "";
  return model ? `微信小程序 · ${model}` : "微信小程序";
}

export function sdkVersion(wx: WxLike): string {
  return (
    wx.getAppBaseInfo?.().SDKVersion ??
    wx.getSystemInfoSync?.().SDKVersion ??
    "unknown"
  );
}

export function localIp(wx: WxLike): Promise<string | null> {
  if (!wx.getLocalIPAddress) return Promise.resolve(null);
  return new Promise((resolve) => {
    wx.getLocalIPAddress?.({
      success: (result) => resolve(result.localip || null),
      fail: () => resolve(null),
    });
  });
}
