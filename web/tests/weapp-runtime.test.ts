/**
 * Real devices lack TextEncoder/TextDecoder/btoa/atob and a synchronous
 * crypto.getRandomValues. This test runs runtime.js in that state and checks
 * the polyfills plus the async-seeded random pool.
 */

import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import type { WxLike } from "../src/weapp/wx";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const RUNTIME = join(REPO, "apps", "weapp", "miniprogram", "lib", "runtime.js");
const require = createRequire(import.meta.url);

type Runtime = {
  install(): void;
  seed(wx: WxLike): Promise<void>;
  encodeUtf8(input: string): Uint8Array;
  decodeUtf8(bytes: Uint8Array): string;
};

let runtime: Runtime;
let saved: {
  TextEncoder: PropertyDescriptor | undefined;
  TextDecoder: PropertyDescriptor | undefined;
  btoa: PropertyDescriptor | undefined;
  atob: PropertyDescriptor | undefined;
  crypto: PropertyDescriptor | undefined;
};

function fakeWx(): WxLike {
  const map = new Map<string, string>();
  return {
    connectSocket(): never {
      throw new Error("not used");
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
    getRandomValues(options: {
      length: number;
      success: (result: { randomValues: ArrayBuffer }) => void;
    }): void {
      const buffer = new ArrayBuffer(options.length);
      const view = new Uint8Array(buffer);
      for (let index = 0; index < view.length; index += 1) {
        view[index] = (index * 31 + 7) % 256;
      }
      setTimeout(() => options.success({ randomValues: buffer }), 0);
    },
  };
}

beforeAll(() => {
  saved = {
    TextEncoder: Object.getOwnPropertyDescriptor(globalThis, "TextEncoder"),
    TextDecoder: Object.getOwnPropertyDescriptor(globalThis, "TextDecoder"),
    btoa: Object.getOwnPropertyDescriptor(globalThis, "btoa"),
    atob: Object.getOwnPropertyDescriptor(globalThis, "atob"),
    crypto: Object.getOwnPropertyDescriptor(globalThis, "crypto"),
  };
  for (const name of ["TextEncoder", "TextDecoder", "btoa", "atob", "crypto"] as const) {
    Object.defineProperty(globalThis, name, {
      configurable: true,
      writable: true,
      value: undefined,
    });
  }
  delete require.cache[require.resolve(RUNTIME)];
  runtime = require(RUNTIME) as Runtime;
  runtime.install();
});

afterAll(() => {
  for (const [name, descriptor] of Object.entries(saved)) {
    if (descriptor) {
      Object.defineProperty(globalThis, name, descriptor);
    } else {
      delete (globalThis as unknown as Record<string, unknown>)[name];
    }
  }
  delete require.cache[require.resolve(RUNTIME)];
});

describe("runtime polyfills", () => {
  it("encodes and decodes UTF-8 including Chinese and emoji", () => {
    expect(Array.from(runtime.encodeUtf8("你好"))).toEqual([
      0xe4, 0xbd, 0xa0, 0xe5, 0xa5, 0xbd,
    ]);
    expect(Array.from(runtime.encodeUtf8("😀"))).toEqual([0xf0, 0x9f, 0x98, 0x80]);
    expect(runtime.decodeUtf8(runtime.encodeUtf8("中文 😀 ok"))).toBe("中文 😀 ok");
  });

  it("installs base64 helpers", () => {
    const globals = globalThis as unknown as {
      btoa(input: string): string;
      atob(input: string): string;
      TextEncoder: new () => { encode(input: string): Uint8Array };
    };
    expect(globals.btoa("hello")).toBe("aGVsbG8=");
    expect(globals.atob("aGVsbG8=")).toBe("hello");
    const encoder = new globals.TextEncoder();
    expect(Array.from(encoder.encode("é"))).toEqual([0xc3, 0xa9]);
  });

  it("seeds a synchronous random pool from wx.getRandomValues", async () => {
    const globals = globalThis as unknown as {
      crypto: { getRandomValues(view: Uint8Array): Uint8Array };
    };
    expect(typeof globals.crypto.getRandomValues).toBe("function");
    // Before seeding the pool is empty; the error is intentional.
    expect(() => globals.crypto.getRandomValues(new Uint8Array(8))).toThrow();
    await runtime.seed(fakeWx());
    const bytes = globals.crypto.getRandomValues(new Uint8Array(16));
    expect(bytes).toHaveLength(16);
    expect(Array.from(bytes.slice(0, 4))).toEqual([7, 38, 69, 100]);
    expect(Array.from(bytes)).not.toEqual(new Array(16).fill(0));
  });
});
