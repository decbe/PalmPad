/**
 * On-screen keyboard layout. The keys are the canonical protocol names, so the
 * PWA can never ask the PC for a key the input backends do not implement.
 */

export type KeyboardPage = "fn" | "nav";

export const FUNCTION_ROWS: string[][] = [
  ["f1", "f2", "f3", "f4", "f5", "f6"],
  ["f7", "f8", "f9", "f10", "f11", "f12"],
];

export const NAV_ROWS: string[][] = [
  ["insert", "home", "pageup"],
  ["delete", "end", "pagedown"],
];

/** Every name the Rust `Key` enum can carry today. */
export const PROTOCOL_KEYS = new Set<string>([
  ..."abcdefghijklmnopqrstuvwxyz",
  ..."0123456789",
  "enter",
  "esc",
  "tab",
  "space",
  "backspace",
  "delete",
  "up",
  "down",
  "left",
  "right",
  "home",
  "end",
  "pageup",
  "pagedown",
  "insert",
  "f1",
  "f2",
  "f3",
  "f4",
  "f5",
  "f6",
  "f7",
  "f8",
  "f9",
  "f10",
  "f11",
  "f12",
]);

const LABELS: Record<string, string> = {
  backspace: "⌫",
  enter: "Enter",
  esc: "Esc",
  tab: "Tab",
  space: "空格",
  left: "←",
  up: "↑",
  down: "↓",
  right: "→",
  insert: "Ins",
  home: "Home",
  pageup: "PgUp",
  delete: "Del",
  end: "End",
  pagedown: "PgDn",
};

const SHIFTED_DIGITS: Record<string, string> = {
  "1": "!",
  "2": "@",
  "3": "#",
  "4": "$",
  "5": "%",
  "6": "^",
  "7": "&",
  "8": "*",
  "9": "(",
  "0": ")",
};

export function rowsFor(page: KeyboardPage): string[][] {
  return page === "fn" ? FUNCTION_ROWS : NAV_ROWS;
}

/** Flat navigation row (the design shows all six in one line). */
export const NAV_KEYS: string[] = NAV_ROWS.flat();

/** Directional arrow keys supported by the protocol. */
export const ARROW_KEYS: string[] = ["left", "up", "down", "right"];

export interface ComboKey {
  key: string;
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
  modLabel: string;
  keyLabel: string;
}

/** Common shortcuts that cannot be reached from a phone IME. */
export const COMBOS: ComboKey[] = [
  { key: "c", ctrl: true, modLabel: "Ctrl", keyLabel: "C" },
  { key: "v", ctrl: true, modLabel: "Ctrl", keyLabel: "V" },
  { key: "x", ctrl: true, modLabel: "Ctrl", keyLabel: "X" },
  { key: "z", ctrl: true, modLabel: "Ctrl", keyLabel: "Z" },
  { key: "a", ctrl: true, modLabel: "Ctrl", keyLabel: "A" },
  { key: "s", ctrl: true, modLabel: "Ctrl", keyLabel: "S" },
  { key: "tab", alt: true, modLabel: "Alt", keyLabel: "Tab" },
  { key: "tab", shift: true, modLabel: "Shift", keyLabel: "Tab" },
];

export function nextPage(page: KeyboardPage): KeyboardPage {
  return page === "fn" ? "nav" : "fn";
}

export function pageLabel(page: KeyboardPage): string {
  return page === "fn" ? "F1–F12" : "导航键";
}

export function keyLabel(key: string, shifted = false): string {
  if (shifted) {
    if (SHIFTED_DIGITS[key]) return SHIFTED_DIGITS[key];
    if (/^[a-z]$/.test(key)) return key.toUpperCase();
  }
  return LABELS[key] ?? key;
}

export function isModifier(key: string): key is "ctrl" | "alt" | "shift" {
  return key === "ctrl" || key === "alt" || key === "shift";
}
