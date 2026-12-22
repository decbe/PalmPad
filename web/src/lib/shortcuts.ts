/**
 * Phone-local custom keyboard shortcuts.
 *
 * A binding is a modifier chord plus one target key. The phone stores it in
 * localStorage and sends it through the existing `key` control message, so the
 * PC injects it exactly like a real key press. Key names are the serde names
 * of the Rust `Key` enum (snake_case, e.g. `digit0`, `page_up`), not the
 * platform wire names.
 */

export const MAX_SHORTCUTS = 12;
export const MAX_LABEL_LENGTH = 12;
export const SHORTCUT_STORAGE_KEY = "palmpad.shortcuts";

export interface ShortcutModifiers {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
}

export type ShortcutModifierName = keyof ShortcutModifiers;

export interface ShortcutBinding {
  id: string;
  label?: string;
  /** Rust `Key` serde name, e.g. `e`, `digit1`, `page_up`. */
  key: string;
  mods: ShortcutModifiers;
}

export const SHORTCUT_MODIFIERS: { key: ShortcutModifierName; label: string }[] = [
  { key: "ctrl", label: "Ctrl" },
  { key: "alt", label: "Alt" },
  { key: "shift", label: "Shift" },
  { key: "meta", label: "Meta" },
];

export interface ShortcutKeyOption {
  key: string;
  label: string;
}

export interface ShortcutKeyGroup {
  group: string;
  keys: ShortcutKeyOption[];
}

function letters(): ShortcutKeyOption[] {
  return Array.from({ length: 26 }, (_, index) => {
    const letter = String.fromCharCode(97 + index);
    return { key: letter, label: letter.toUpperCase() };
  });
}

function digits(): ShortcutKeyOption[] {
  return Array.from({ length: 10 }, (_, digit) => ({
    key: `digit${digit}`,
    label: String(digit),
  }));
}

function functionKeys(): ShortcutKeyOption[] {
  return Array.from({ length: 12 }, (_, index) => {
    const number = index + 1;
    return { key: `f${number}`, label: `F${number}` };
  });
}

const NAVIGATION_KEYS: ShortcutKeyOption[] = [
  { key: "enter", label: "Enter" },
  { key: "escape", label: "Esc" },
  { key: "tab", label: "Tab" },
  { key: "space", label: "空格" },
  { key: "backspace", label: "⌫" },
  { key: "delete", label: "Del" },
  { key: "insert", label: "Ins" },
  { key: "home", label: "Home" },
  { key: "end", label: "End" },
  { key: "page_up", label: "PgUp" },
  { key: "page_down", label: "PgDn" },
  { key: "up", label: "↑" },
  { key: "down", label: "↓" },
  { key: "left", label: "←" },
  { key: "right", label: "→" },
];

const MEDIA_KEYS: ShortcutKeyOption[] = [
  { key: "volume_up", label: "音量+" },
  { key: "volume_down", label: "音量−" },
  { key: "volume_mute", label: "静音" },
  { key: "print_screen", label: "PrtSc" },
];

const PUNCTUATION_KEYS: ShortcutKeyOption[] = [
  { key: "comma", label: "," },
  { key: "period", label: "." },
  { key: "slash", label: "/" },
  { key: "semicolon", label: ";" },
  { key: "quote", label: "'" },
  { key: "left_bracket", label: "[" },
  { key: "right_bracket", label: "]" },
  { key: "backslash", label: "\\" },
  { key: "minus", label: "-" },
  { key: "equal", label: "=" },
  { key: "backtick", label: "`" },
];

/** Selectable target keys, grouped for the picker. */
export const SHORTCUT_KEY_GROUPS: ShortcutKeyGroup[] = [
  { group: "字母", keys: letters() },
  { group: "数字", keys: digits() },
  { group: "功能键", keys: functionKeys() },
  { group: "编辑 / 导航", keys: NAVIGATION_KEYS },
  { group: "媒体 / 系统", keys: MEDIA_KEYS },
  { group: "标点", keys: PUNCTUATION_KEYS },
];

export const SHORTCUT_KEYS: ShortcutKeyOption[] = SHORTCUT_KEY_GROUPS.flatMap(
  (group) => group.keys,
);

const KEY_LABELS = new Map(
  SHORTCUT_KEYS.map((option) => [option.key, option.label] as const),
);

export function isShortcutKey(value: unknown): value is string {
  return typeof value === "string" && KEY_LABELS.has(value);
}

export function shortcutKeyLabel(key: string): string {
  return KEY_LABELS.get(key) ?? key;
}

export function emptyShortcutMods(): ShortcutModifiers {
  return { ctrl: false, alt: false, shift: false, meta: false };
}

export function normalizeShortcutMods(value: unknown): ShortcutModifiers {
  const record =
    value && typeof value === "object" ? (value as Record<string, unknown>) : {};
  return {
    ctrl: record.ctrl === true,
    alt: record.alt === true,
    shift: record.shift === true,
    meta: record.meta === true,
  };
}

export function sanitizeShortcutLabel(value: unknown): string | undefined {
  if (typeof value !== "string") return undefined;
  const cleaned = value.replace(/[\u0000-\u001f\u007f]/g, "").trim();
  if (!cleaned) return undefined;
  return Array.from(cleaned).slice(0, MAX_LABEL_LENGTH).join("").trim() || undefined;
}

export function nextShortcutId(existing: Iterable<string>): string {
  const used = new Set(existing);
  let sequence = used.size + 1;
  while (used.has(`shortcut-${sequence}`)) sequence += 1;
  return `shortcut-${sequence}`;
}

/**
 * Tolerantly parse stored or edited shortcuts: drop entries with an unknown
 * key or malformed shape, regenerate missing/duplicate ids, normalise labels
 * and modifiers, and cap the list.
 */
export function sanitizeShortcuts(value: unknown): ShortcutBinding[] {
  if (!Array.isArray(value)) return [];
  const valid: Record<string, unknown>[] = [];
  for (const raw of value) {
    if (valid.length >= MAX_SHORTCUTS) break;
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) continue;
    const record = raw as Record<string, unknown>;
    if (!isShortcutKey(record.key)) continue;
    valid.push(record);
  }
  // Reserve every explicit id first so a regenerated id never steals one that
  // appears later in the list.
  const reserved = new Set<string>();
  for (const record of valid) {
    if (typeof record.id !== "string") continue;
    const id = record.id.trim();
    if (id) reserved.add(id);
  }
  const usedIds = new Set<string>();
  let sequence = 0;

  return valid.map((record) => {
    let id = typeof record.id === "string" ? record.id.trim() : "";
    if (!id || usedIds.has(id)) {
      do {
        sequence += 1;
        id = `shortcut-${sequence}`;
      } while (usedIds.has(id) || reserved.has(id));
      reserved.add(id);
    }
    usedIds.add(id);

    const label = sanitizeShortcutLabel(record.label);
    const binding: ShortcutBinding = {
      id,
      key: record.key as string,
      mods: normalizeShortcutMods(record.mods),
    };
    if (label) binding.label = label;
    return binding;
  });
}

/**
 * Parse the PC-owned list delivered as `config { key: "shortcuts" }`. A bad or
 * missing payload becomes an empty list (which clears the phone's copy).
 */
export function sanitizeShortcutConfig(value: unknown): ShortcutBinding[] {
  if (Array.isArray(value)) return sanitizeShortcuts(value);
  if (!value || typeof value !== "object") return [];
  const record = value as Record<string, unknown>;
  return sanitizeShortcuts(record.shortcuts);
}

/** e.g. `Ctrl + E`, shown when a shortcut has no custom label. */
export function formatShortcut(
  binding: Pick<ShortcutBinding, "key" | "mods">,
): string {
  const parts: string[] = [];
  if (binding.mods.ctrl) parts.push("Ctrl");
  if (binding.mods.alt) parts.push("Alt");
  if (binding.mods.shift) parts.push("Shift");
  if (binding.mods.meta) parts.push("Meta");
  parts.push(shortcutKeyLabel(binding.key));
  return parts.join(" + ");
}

export function loadShortcuts(): ShortcutBinding[] {
  try {
    const raw = localStorage.getItem(SHORTCUT_STORAGE_KEY);
    if (!raw) return [];
    return sanitizeShortcuts(JSON.parse(raw));
  } catch {
    return [];
  }
}

export function saveShortcuts(shortcuts: ShortcutBinding[]): void {
  try {
    localStorage.setItem(
      SHORTCUT_STORAGE_KEY,
      JSON.stringify(sanitizeShortcuts(shortcuts)),
    );
  } catch {
    // Storage unavailable or quota exceeded: the in-memory list still works.
  }
}

export interface ShortcutKeySender {
  key(
    key: string,
    mods: ShortcutModifiers,
    action?: "press" | "down" | "up",
  ): void;
}

/** Send one binding as a plain `key` press — never merged with latch state. */
export function sendShortcut(
  sender: ShortcutKeySender,
  binding: ShortcutBinding,
): void {
  if (!isShortcutKey(binding.key)) return;
  const mods = normalizeShortcutMods(binding.mods);
  sender.key(binding.key, mods, "press");
}
