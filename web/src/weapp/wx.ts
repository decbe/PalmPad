/**
 * Minimal WeChat API surface used by the mini-program client.
 *
 * Keeping this interface local (instead of pulling `miniprogram-api-typings`)
 * means the same core can run under Vitest with a fake `wx` object.
 */

export interface WxSocketTask {
  send(options: {
    data: ArrayBuffer | string;
    success?: () => void;
    fail?: (error: unknown) => void;
  }): void;
  close(options?: { code?: number; reason?: string }): void;
  onOpen(callback: () => void): void;
  onMessage(callback: (result: { data: ArrayBuffer | string }) => void): void;
  onError(callback: (error: unknown) => void): void;
  onClose(callback: (result: unknown) => void): void;
}

export interface WxUdpRemoteInfo {
  address: string;
  port: number;
  family?: string;
  size?: number;
}

export interface WxUdpSocket {
  bind(port?: number): void;
  onMessage(
    callback: (result: { message: ArrayBuffer | string; remoteInfo: WxUdpRemoteInfo }) => void,
  ): void;
  onError(callback: (error: unknown) => void): void;
  send(options: {
    address: string;
    port: number;
    message: string | ArrayBuffer;
    setBroadcast?: boolean;
  }): void;
  close(): void;
}

export interface WxRequestResult {
  statusCode: number;
  data: unknown;
}

export interface WxFileSystemManager {
  readFile(options: {
    filePath: string;
    position?: number;
    length?: number;
    success: (result: { data: ArrayBuffer | string }) => void;
    fail?: (error: unknown) => void;
  }): void;
}

export interface WxTempFile {
  path: string;
  name: string;
  size: number;
  type?: string;
}

export interface WxLike {
  connectSocket(options: {
    url: string;
    tcpNoDelay?: boolean;
    perMessageDeflate?: boolean;
    success?: () => void;
    fail?: (error: unknown) => void;
  }): WxSocketTask;
  getStorageSync(key: string): unknown;
  setStorageSync(key: string, value: unknown): void;
  removeStorageSync(key: string): void;
  getRandomValues?(options: {
    length: number;
    success: (result: { randomValues: ArrayBuffer }) => void;
    fail?: (error: unknown) => void;
  }): void;
  createUDPSocket?(): WxUdpSocket;
  getSystemInfoSync?(): { model?: string; SDKVersion?: string; platform?: string };
  getDeviceInfo?(): { model?: string };
  getAppBaseInfo?(): { SDKVersion?: string };
  getLocalIPAddress?(options: {
    success: (result: { localip: string; netmask?: string }) => void;
    fail?: (error: unknown) => void;
  }): void;
  request?(options: {
    url: string;
    method?: string;
    timeout?: number;
    success: (result: WxRequestResult) => void;
    fail?: (error: unknown) => void;
  }): void;
  scanCode?(options: {
    onlyFromCamera?: boolean;
    success: (result: { result: string }) => void;
    fail?: (error: unknown) => void;
  }): void;
  vibrateShort?(options: { type?: "heavy" | "medium" | "light"; fail?: (error: unknown) => void }): void;
  setKeepScreenOn?(options: { keepScreenOn: boolean; fail?: (error: unknown) => void }): void;
  getClipboardData?(options: {
    success: (result: { data: string }) => void;
    fail?: (error: unknown) => void;
  }): void;
  setClipboardData?(options: {
    data: string;
    success?: () => void;
    fail?: (error: unknown) => void;
  }): void;
  chooseMessageFile?(options: {
    count: number;
    type: "file" | "image" | "video" | "all";
    success: (result: { tempFiles: WxTempFile[] }) => void;
    fail?: (error: unknown) => void;
  }): void;
  getFileSystemManager?(): WxFileSystemManager;
  createWebAudioContext?(): unknown;
}
