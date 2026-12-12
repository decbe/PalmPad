/**
 * Per-PC "the phone wants this computer's audio" intent.
 *
 * The audio stream itself is per control session and cannot survive a reload,
 * but the user's on/off choice should. Entries are keyed by the PC's static
 * public key (base64url) so switching to another paired computer never starts
 * audio unexpectedly.
 */

const STORAGE_KEY = "palmpad.audio";
const VERSION = 1;
const MAX_SERVERS = 32;

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

interface ServerIntent {
  on: boolean;
  updatedAt: number;
}

interface StoredShape {
  v: number;
  servers: Record<string, ServerIntent>;
}

function storageOrDefault(storage?: StorageLike): StorageLike | null {
  if (storage) return storage;
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function parse(raw: string | null): StoredShape {
  const empty: StoredShape = { v: VERSION, servers: {} };
  if (!raw) return empty;
  try {
    const value = JSON.parse(raw) as unknown;
    if (!value || typeof value !== "object") return empty;
    const shape = value as Partial<StoredShape>;
    if (shape.v !== VERSION || !shape.servers || typeof shape.servers !== "object") {
      return empty;
    }
    const servers: Record<string, ServerIntent> = {};
    for (const [key, entry] of Object.entries(shape.servers)) {
      if (!key || !entry || typeof entry !== "object") continue;
      const candidate = entry as Partial<ServerIntent>;
      if (typeof candidate.on !== "boolean") continue;
      servers[key] = {
        on: candidate.on,
        updatedAt:
          typeof candidate.updatedAt === "number" && Number.isFinite(candidate.updatedAt)
            ? candidate.updatedAt
            : 0,
      };
    }
    return { v: VERSION, servers };
  } catch {
    return empty;
  }
}

function write(shape: StoredShape, storage: StorageLike): void {
  const entries = Object.entries(shape.servers)
    .sort((left, right) => right[1].updatedAt - left[1].updatedAt)
    .slice(0, MAX_SERVERS);
  const value: StoredShape = { v: VERSION, servers: Object.fromEntries(entries) };
  try {
    storage.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
    // Private mode or quota: the in-memory controller state still works.
  }
}

/** Whether this PC's audio was on the last time the user touched it. */
export function loadAudioIntent(serverKey: string, storage?: StorageLike): boolean {
  const target = storageOrDefault(storage);
  if (!target) return false;
  try {
    return parse(target.getItem(STORAGE_KEY)).servers[serverKey]?.on === true;
  } catch {
    return false;
  }
}

export function saveAudioIntent(
  serverKey: string,
  on: boolean,
  storage?: StorageLike,
  now = Date.now(),
): void {
  const target = storageOrDefault(storage);
  if (!target) return;
  let shape: StoredShape;
  try {
    shape = parse(target.getItem(STORAGE_KEY));
  } catch {
    shape = { v: VERSION, servers: {} };
  }
  shape.servers[serverKey] = { on, updatedAt: now };
  write(shape, target);
}

export function forgetAudioIntent(serverKey: string, storage?: StorageLike): void {
  const target = storageOrDefault(storage);
  if (!target) return;
  let shape: StoredShape;
  try {
    shape = parse(target.getItem(STORAGE_KEY));
  } catch {
    return;
  }
  if (!(serverKey in shape.servers)) return;
  delete shape.servers[serverKey];
  write(shape, target);
}

/** Exposed for tests: the storage key and the pruning cap. */
export const AUDIO_INTENT_KEY = STORAGE_KEY;
export const MAX_AUDIO_SERVERS = MAX_SERVERS;
