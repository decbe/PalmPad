/** Persistent pairing state for the PWA (localStorage). */

import { fromHex, hex } from "./bytes";
import { generateKeyPair, type KeyPair } from "./noise";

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

export function loadState(): StoredState {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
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
  save({ identity });
  return { identity };
}

export function save(state: StoredState): void {
  const value: StoredShape = {
    secretKey: hex(state.identity.secretKey),
    publicKey: hex(state.identity.publicKey),
    deviceId: state.deviceId,
    serverPublicKey: state.serverPublicKey ? hex(state.serverPublicKey) : undefined,
    deviceName: state.deviceName,
  };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    // Private mode or quota: pairing will not survive this page load.
  }
}

export function forget(): void {
  try {
    localStorage.removeItem(STORAGE_KEY);
  } catch {
    // Nothing to do.
  }
}