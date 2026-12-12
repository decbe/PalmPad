/**
 * The small slice of Web Storage the saved-server/identity modules need.
 *
 * The PWA defaults to `localStorage`; the WeChat mini program injects a
 * `wx.getStorageSync`/`setStorageSync` adapter instead.
 */

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export function browserStorage(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}
