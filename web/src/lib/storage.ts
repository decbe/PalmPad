/** Persistent pairing state for the PWA (localStorage). */

import { fromHex, hex } from "./bytes";
import { generateKeyPair, type KeyPair } from "./noise";
import { isHistoryFont, type HistoryFont } from "./history";
import { sanitizeLegacyMagnifierScale, sanitizeMagnifierWidthRatio } from "./videoView";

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

export type ThemeMode = "auto" | "dark" | "light";
export type AccentId = "cupertino" | "google" | "graphite" | "iris" | "sage" | "teal";
export const ACCENT_IDS: AccentId[] = [
  "cupertino",
  "google",
  "graphite",
  "iris",
  "sage",
  "teal",
];

export interface LocalPrefs {
  theme: ThemeMode;
  accent: AccentId;
  followPcAccent: boolean;
  detailedTelemetry: boolean;
  scrollRail: boolean;
  haptics: boolean;
  /** Row font size of the ambient history list. */
  historyFont: HistoryFont;
  /** Phone-local custom magnifier width as a fraction of the frame width. */
  magnifierWidthRatio: number | null;
  /** Legacy phone-local multiplier, kept only until it is migrated. */
  magnifierScale: number;
}

export const DEFAULT_PREFS: LocalPrefs = {
  theme: "auto",
  accent: "cupertino",
  followPcAccent: true,
  detailedTelemetry: false,
  scrollRail: true,
  haptics: true,
  historyFont: "m",
  magnifierWidthRatio: null,
  magnifierScale: 1,
};

export function loadPrefs(): LocalPrefs {
  try {
    const raw = localStorage.getItem("palmpad.prefs");
    if (!raw) return { ...DEFAULT_PREFS };
    const parsed = JSON.parse(raw) as Partial<LocalPrefs>;
    return {
      theme:
        parsed.theme === "dark" || parsed.theme === "light" || parsed.theme === "auto"
          ? parsed.theme
          : "auto",
      accent:
        typeof parsed.accent === "string" &&
        (ACCENT_IDS as string[]).includes(parsed.accent)
          ? (parsed.accent as AccentId)
          : "cupertino",
      followPcAccent:
        typeof parsed.followPcAccent === "boolean" ? parsed.followPcAccent : true,
      detailedTelemetry:
        typeof parsed.detailedTelemetry === "boolean" ? parsed.detailedTelemetry : false,
      scrollRail: typeof parsed.scrollRail === "boolean" ? parsed.scrollRail : true,
      haptics: typeof parsed.haptics === "boolean" ? parsed.haptics : true,
      historyFont: isHistoryFont(parsed.historyFont) ? parsed.historyFont : "m",
      magnifierWidthRatio: sanitizeMagnifierWidthRatio(parsed.magnifierWidthRatio),
      magnifierScale: sanitizeLegacyMagnifierScale(parsed.magnifierScale),
    };
  } catch {
    return { ...DEFAULT_PREFS };
  }
}

export function persistPrefs(next: LocalPrefs): void {
  try {
    localStorage.setItem("palmpad.prefs", JSON.stringify(next));
  } catch {
    // Storage unavailable.
  }
}
