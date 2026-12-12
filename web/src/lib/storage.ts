/** Persistent pairing state for the PWA (localStorage). */

import { fromHex, hex } from "./bytes";
import { generateKeyPair, type KeyPair } from "./noise";
import { browserStorage, type StorageLike } from "./storageLike";

const STORAGE_KEY = "palmpad.identity.v1";

interface StoredShape {
  secretKey: string;
  publicKey: string;
  deviceId?: string;
  serverPublicKey?: string;
  deviceName?: string;
}

export interface StoredState {
  identity: KeyPair;
  deviceId?: string;
  serverPublicKey?: Uint8Array;
  deviceName?: string;
}

export function loadState(storage?: StorageLike): StoredState {
  const target = storage ?? browserStorage();
  try {
    const raw = target?.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as StoredShape;
      const identity = {
        secretKey: fromHex(parsed.secretKey),
        publicKey: fromHex(parsed.publicKey),
      };
      if (identity.secretKey.length === 32 && identity.publicKey.length === 32) {
        return {
          identity,
          deviceId: parsed.deviceId,
          serverPublicKey: parsed.serverPublicKey
            ? fromHex(parsed.serverPublicKey)
            : undefined,
          deviceName: parsed.deviceName,
        };
      }
    }
  } catch {
    // Corrupt or unavailable storage: fall through to a fresh identity.
  }
  const identity = generateKeyPair();
  save({ identity }, storage);
  return { identity };
}

export function save(state: StoredState, storage?: StorageLike): void {
  const target = storage ?? browserStorage();
  if (!target) return;
  const value: StoredShape = {
    secretKey: hex(state.identity.secretKey),
    publicKey: hex(state.identity.publicKey),
    deviceId: state.deviceId,
    serverPublicKey: state.serverPublicKey ? hex(state.serverPublicKey) : undefined,
    deviceName: state.deviceName,
  };
  try {
    target.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    // Private mode or quota: pairing will not survive this page load.
  }
}

export function forget(storage?: StorageLike): void {
  const target = storage ?? browserStorage();
  try {
    target?.removeItem(STORAGE_KEY);
  } catch {
    // Nothing to do.
  }
}