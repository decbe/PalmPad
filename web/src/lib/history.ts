/**
 * Sent-text history model for the phone.
 *
 * The host stores the entries and the phone only mirrors them: there is no
 * local copy, so an offline phone shows an empty list by design.
 */

export type HistoryStatus = "inserted" | "command" | "failed";

/** One entry as the host reports it (`history_list` and `text_result`). */
export interface HistoryItem {
  id: number;
  /** Foreground app name at commit time; empty when the host could not tell. */
  app: string;
  /** Focused window title, when the platform exposes it. */
  title?: string;
  text: string;
  status: HistoryStatus;
  /** Unix milliseconds. */
  at: number;
  device?: string;
}

export type HistoryFont = "s" | "m" | "l";

export const HISTORY_FONT_PX: Record<HistoryFont, number> = { s: 12, m: 14, l: 17 };

export const HISTORY_FONT_LABEL: Record<HistoryFont, string> = {
  s: "小",
  m: "标准",
  l: "大",
};

export function isHistoryFont(value: unknown): value is HistoryFont {
  return value === "s" || value === "m" || value === "l";
}

/** App names the host reports are executable stems, not display strings.
 *  An empty report means "the host could not identify the app": return an
 *  empty string so the UI can switch to its compact, agent-less row instead of
 *  inventing an "未知应用" label. */
export function displayApp(app: string): string {
  const trimmed = app.trim().replace(/\.exe$/i, "");
  if (!trimmed) return "";
  // Reverse-DNS identifiers (`org.gnome.Nautilus`) only carry noise up front.
  const parts = trimmed.split(".");
  const name = parts.length > 1 && /^[a-z]{2,4}$/.test(parts[0]) ? parts[parts.length - 1] : trimmed;
  return name
    .split(/[-_.\s]+/)
    .filter(Boolean)
    .map((word) => (/[A-Z]/.test(word) ? word : word.charAt(0).toUpperCase() + word.slice(1)))
    .join(" ");
}

/** Display label for one entry; empty when the host had no app attribution. */
export function historyLabel(entry: HistoryItem): string {
  return displayApp(entry.app);
}

function sameDay(a: Date, b: Date): boolean {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

function clock(date: Date): string {
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${hours}:${minutes}`;
}

/** Compact timestamp for the list: "刚刚", "3 分钟前", "14:20", "昨天", "12月8日". */
export function relativeTime(at: number, now = Date.now()): string {
  if (!Number.isFinite(at) || at <= 0) return "";
  const date = new Date(at);
  const current = new Date(now);
  const diff = Math.max(0, now - at);
  if (diff < 60_000) return "刚刚";
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (sameDay(date, current)) return clock(date);
  const yesterday = new Date(current);
  yesterday.setDate(current.getDate() - 1);
  if (sameDay(date, yesterday)) return "昨天";
  if (date.getFullYear() === current.getFullYear()) {
    return `${date.getMonth() + 1}月${date.getDate()}日`;
  }
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()}`;
}

/** Absolute timestamp for the detail view. */
export function fullTime(at: number): string {
  const date = new Date(at);
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()} ${pad(
    date.getHours(),
  )}:${pad(date.getMinutes())}`;
}

export function statusLabel(status: HistoryStatus): string {
  if (status === "command") return "已执行指令";
  if (status === "failed") return "未送达";
  return "已上屏";
}

/** Sanitize one wire entry; anything missing the id or body is dropped. */
export function toHistoryItem(raw: unknown): HistoryItem | null {
  if (!raw || typeof raw !== "object") return null;
  const record = raw as Record<string, unknown>;
  const text = typeof record.text === "string" ? record.text : "";
  const id = Number(record.id);
  if (!text || !Number.isFinite(id)) return null;
  const status =
    record.status === "command" || record.status === "failed" ? record.status : "inserted";
  const at = Number(record.at);
  const title = typeof record.title === "string" && record.title ? record.title : undefined;
  const device =
    typeof record.device === "string" && record.device ? record.device : undefined;
  return {
    id,
    app: typeof record.app === "string" ? record.app : "",
    title,
    text,
    status,
    at: Number.isFinite(at) && at > 0 ? at : Date.now(),
    device,
  };
}

/** Parse a `history_list` payload, dropping malformed rows. */
export function parseHistoryList(raw: unknown): HistoryItem[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map(toHistoryItem)
    .filter((item): item is HistoryItem => item !== null);
}

/** Newest first, de-duplicated by id, capped at `max`. */
export function mergeEntries(current: HistoryItem[], incoming: HistoryItem[], max = 200): HistoryItem[] {
  const seen = new Set<number>();
  const merged: HistoryItem[] = [];
  for (const item of [...incoming, ...current]) {
    if (seen.has(item.id)) continue;
    seen.add(item.id);
    merged.push(item);
  }
  merged.sort((left, right) => right.at - left.at || right.id - left.id);
  return merged.slice(0, max);
}

/** How many rows fit the ambient strip at a given font size. */
export function visibleRows(heightPx: number, fontPx: number): number {
  const row = fontPx * 1.35 + 22;
  return Math.max(1, Math.min(8, Math.floor(heightPx / row)));
}
