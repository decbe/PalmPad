import { app } from "./state.svelte.js";
import { type LocalPrefs, type ThemeMode } from "../storage";

export function applyTheme(mode: ThemeMode): void {
  if (typeof document === "undefined") return;
  if (mode === "auto") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", mode);
  }
}

export function savePrefs(next: LocalPrefs): void {
  app.prefs = next;
  applyTheme(next.theme);
  try {
    localStorage.setItem("palmpad.prefs", JSON.stringify(next));
  } catch {
    // Storage unavailable.
  }
}

export function haptic(ms = 8): void {
  if (!app.prefs.haptics) return;
  try {
    navigator.vibrate?.(ms);
  } catch {
    // Vibrate unsupported.
  }
}

export function showToast(message: string): void {
  app.toastText = message;
  if (app.toastTimer) clearTimeout(app.toastTimer);
  app.toastTimer = setTimeout(() => {
    app.toastText = "";
  }, 1600);
}

export function feedback(message: string): void {
  app.padFb = message;
  if (app.fbTimer) clearTimeout(app.fbTimer);
  app.fbTimer = setTimeout(() => {
    app.padFb = "";
  }, 560);
}

export function spawnRipple(x: number, y: number, kind: "left" | "right" | "middle"): void {
  const id = ++app.rippleSeq;
  app.ripples = [...app.ripples.slice(-4), { id, x, y, kind }];
  setTimeout(() => {
    app.ripples = app.ripples.filter((r) => r.id !== id);
  }, 450);
}

export function openSheet(kind: "error" | "session"): void {
  app.composerPanel = null;
  app.sheet = kind;
}

export function closeSheet(): void {
  app.sheet = null;
}

export async function toggleFullscreen(): Promise<void> {
  if (!app.fullscreenSupported) return;
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch {
    // Denied or unsupported.
  }
}

export function toggleMagnifier(): void {
  haptic(5);
  app.magnifierOn = !app.magnifierOn;
}
