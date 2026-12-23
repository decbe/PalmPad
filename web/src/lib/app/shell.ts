import { app } from "./state.svelte.js";
import { ACCENT_IDS, type AccentId, type LocalPrefs, type ThemeMode } from "../storage";

export interface AccentOption {
  id: AccentId;
  label: string;
  hint: string;
  light: string;
  dark: string;
}

export const ACCENTS: AccentOption[] = [
  { id: "cupertino", label: "苹果蓝", hint: "清澈专业", light: "#0066CC", dark: "#409CFF" },
  { id: "google", label: "晴空蓝", hint: "温和明亮", light: "#1A73E8", dark: "#8AB4F8" },
  { id: "graphite", label: "石墨黑", hint: "极致单色", light: "#18181B", dark: "#F4F4F5" },
  { id: "iris", label: "靛紫", hint: "紫蓝研发感", light: "#4F46E5", dark: "#818CF8" },
  { id: "sage", label: "鼠尾草", hint: "柔和护眼", light: "#2D6A5A", dark: "#6FBFA6" },
  { id: "teal", label: "海雾青", hint: "冷静通透", light: "#0E7490", dark: "#4CC9E0" },
];

export function effectiveDark(mode: ThemeMode): boolean {
  if (mode === "dark") return true;
  if (mode === "light") return false;
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  );
}

function updateChrome(mode: ThemeMode, accent: AccentId): void {
  if (typeof document === "undefined") return;
  const dark = effectiveDark(mode);
  const google = accent === "google";
  const bg = dark ? (google ? "#111318" : "#0B0B0C") : google ? "#F8F9FA" : "#F5F5F7";
  const meta = document.getElementById("theme-color");
  if (meta) meta.setAttribute("content", bg);
}

export function applyTheme(mode: ThemeMode, accent: AccentId = app.prefs.accent): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  if (mode === "auto") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", mode);
  root.setAttribute("data-accent", (ACCENT_IDS as string[]).includes(accent) ? accent : "cupertino");
  updateChrome(mode, accent);
}

export function savePrefs(next: LocalPrefs): void {
  app.prefs = next;
  applyTheme(next.theme, next.accent);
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

let coachTimer: ReturnType<typeof setTimeout> | null = null;

/** Replay the first-run pad gesture coach card for four seconds. */
export function showCoachAgain(): void {
  app.coach = true;
  if (coachTimer) clearTimeout(coachTimer);
  coachTimer = setTimeout(() => {
    app.coach = false;
    coachTimer = null;
  }, 4000);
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
