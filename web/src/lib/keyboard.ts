/**
 * On-screen keyboard layout.
 *
 * One surface, 17 keys: the modifiers, the five editing keys, four arrows and
 * the five shortcuts a phone IME cannot produce. Function keys and the
 * navigation cluster live on the PC's own keyboard; duplicating them here made
 * the touchpad small and the layout confusing. Keys are canonical protocol
 * names, so the PWA can never ask the PC for a key it cannot inject.
 */

export type ModifierName = "ctrl" | "alt" | "shift";

export const MOD_KEYS: { key: ModifierName; label: string }[] = [
  { key: "ctrl", label: "Ctrl" },
  { key: "alt", label: "Alt" },
  { key: "shift", label: "Shift" },
];

/** Row 1 after the modifiers: the three keys that need no chord. */
export const EDGE_KEYS: string[] = ["escape", "tab", "space"];

/** Row 2: editing and direction. */
export const ACTION_KEYS: string[] = [
  "backspace",
  "enter",
  "left",
  "up",
  "down",
  "right",
];

/**
 * Every name the Rust `Key` enum can carry today: the serde snake_case names,
 * not the platform `wire_name()` spellings (`escape`, `digit0`, `page_up`).
 */
export const PROTOCOL_KEYS = new Set<string>([
  ..."abcdefghijklmnopqrstuvwxyz",
  ...Array.from({ length: 10 }, (_, digit) => `digit${digit}`),
  "enter",
  "escape",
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
  "page_up",
  "page_down",
  "insert",
  ...Array.from({ length: 12 }, (_, index) => `f${index + 1}`),
  "volume_up",
  "volume_down",
  "volume_mute",
  "print_screen",
  "comma",
  "period",
  "slash",
  "semicolon",
  "quote",
  "left_bracket",
  "right_bracket",
  "backslash",
  "minus",
  "equal",
  "backtick",
]);

const LABELS: Record<string, string> = {
  backspace: "⌫",
  enter: "Enter",
  escape: "Esc",
  tab: "Tab",
  space: "空格",
  left: "←",
  up: "↑",
  down: "↓",
  right: "→",
  insert: "Ins",
  home: "Home",
  page_up: "PgUp",
  delete: "Del",
  end: "End",
  page_down: "PgDn",
  volume_up: "音量+",
  volume_down: "音量−",
  volume_mute: "静音",
  print_screen: "PrtSc",
  comma: ",",
  period: ".",
  slash: "/",
  semicolon: ";",
  quote: "'",
  left_bracket: "[",
  right_bracket: "]",
  backslash: "\\",
  minus: "-",
  equal: "=",
  backtick: "`",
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

export interface ComboKey {
  key: string;
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
  modLabel: string;
  keyLabel: string;
}

/** Shortcuts that cannot be reached from a phone IME. */
export const COMBOS: ComboKey[] = [
  { key: "c", ctrl: true, modLabel: "Ctrl", keyLabel: "C" },
  { key: "v", ctrl: true, modLabel: "Ctrl", keyLabel: "V" },
  { key: "x", ctrl: true, modLabel: "Ctrl", keyLabel: "X" },
  { key: "z", ctrl: true, modLabel: "Ctrl", keyLabel: "Z" },
  { key: "a", ctrl: true, modLabel: "Ctrl", keyLabel: "A" },
];

export function keyLabel(key: string, shifted = false): string {
  if (shifted) {
    if (SHIFTED_DIGITS[key]) return SHIFTED_DIGITS[key];
    if (/^[a-z]$/.test(key)) return key.toUpperCase();
  }
  return LABELS[key] ?? key;
}

export function isModifier(key: string): key is ModifierName {
  return key === "ctrl" || key === "alt" || key === "shift";
}
