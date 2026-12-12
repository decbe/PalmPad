/**
 * Pure helpers for the live text target UI.
 *
 * The phone never decides which field to write into: the host binds the OS
 * focus and reports one of the target states below. These helpers only turn
 * that state into copy and decide whether a draft may be seeded/replaced.
 */

import type {
  TextFieldList,
  TextTargetInfo,
  TextTargetResult,
  TextTargetState,
  TextTargetValue,
  TextSyncEvent,
  TextSyncState,
} from "./client";
import type { WireMessage } from "./wire";

export type TargetPhase =
  | "live"
  | "monitor"
  | "paused"
  | "lost"
  | "ended";

/** "seed" fills an empty draft, "ask" means both sides have content. */
export type SeedChoice = "none" | "seed" | "ask";

export function seedChoice(
  draft: string,
  value: string | null | undefined,
): SeedChoice {
  if (value === null || value === undefined || value === "") return "none";
  if (draft.trim() === "") return "seed";
  if (draft === value) return "none";
  return "ask";
}

/**
 * A remote value may replace the textarea only while the phone is idle:
 * nothing typed since the last preview, no scheduled preview, no IME
 * composition. Otherwise the new value waits behind a "load" button.
 */
export function canAdoptRemote(draft: {
  text: string;
  lastSent: string;
  composing: boolean;
  pending: boolean;
}): boolean {
  return !draft.composing && !draft.pending && draft.text === draft.lastSent;
}

export function targetPhase(
  target: TextTargetInfo,
  sync: TextSyncState | null,
): TargetPhase {
  if (sync === "ended") return "ended";
  if (sync === "target_lost") return "lost";
  if (
    sync === "paused_focus" ||
    sync === "paused_caret" ||
    sync === "paused_conflict" ||
    sync === "paused_unsupported"
  ) {
    return "paused";
  }
  return target.live ? "live" : "monitor";
}

/** Short human label: app plus the field's label or role. */
export function targetLabel(target: TextTargetInfo): string {
  const field = target.label?.trim() || target.role?.trim() || "";
  const app = target.app.trim();
  if (app && field) return `${app} · ${field}`;
  return app || field || "输入框";
}

export function targetStatus(
  target: TextTargetInfo,
  sync: TextSyncState | null,
  detail: string | null,
): string {
  switch (sync) {
    case "syncing":
      return target.live ? "实时同步中" : "仅发送时插入";
    case "paused_focus":
      return "电脑焦点已离开";
    case "paused_caret":
      return "光标已移动";
    case "paused_conflict":
      return "电脑端已修改";
    case "paused_unsupported":
      return "无法读取输入框";
    case "target_lost":
      return "输入框已失效";
    case "ended":
      return "同步已结束";
    default:
      if (!target.live) {
        if (!target.readable) return "仅发送时插入（值不可读）";
        if (target.hasSelection) return "仅发送时插入（有选区）";
        if (!target.caretAtEnd) return "仅发送时插入（光标不在末尾）";
        return "仅发送时插入";
      }
      return detail || "实时同步中";
  }
}

/** Whether this pause offers a force-send of the phone draft. */
export function canOverwrite(sync: TextSyncState | null): boolean {
  return sync === "paused_conflict";
}

function optionalString(value: unknown): string | undefined {
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

/** Optional field content: an empty string is meaningful here. */
function optionalText(value: unknown): string | undefined {
  return typeof value === "string" ? value : undefined;
}

function textTargetStatus(value: unknown): TextTargetState {
  switch (value) {
    case "bound":
    case "needs_focus":
    case "unsupported":
    case "busy":
    case "failed":
      return value;
    default:
      return "failed";
  }
}

function textSyncState(value: unknown): TextSyncState {
  switch (value) {
    case "syncing":
    case "paused_focus":
    case "paused_caret":
    case "paused_conflict":
    case "paused_unsupported":
    case "target_lost":
    case "ended":
      return value;
    default:
      return "ended";
  }
}

export function parseTextTarget(message: WireMessage): TextTargetResult {
  const raw =
    message.target && typeof message.target === "object"
      ? (message.target as Record<string, unknown>)
      : null;
  return {
    request: String(message.request ?? ""),
    draft: String(message.draft ?? ""),
    status: textTargetStatus(message.status),
    liveId: optionalString(message.live_id),
    target: raw
      ? {
          app: String(raw.app ?? ""),
          title: optionalString(raw.title),
          role: optionalString(raw.role),
          label: optionalString(raw.label),
          value: optionalText(raw.value),
          secure: raw.secure === true,
          live: raw.live === true,
          readable: raw.readable === true,
          caretAtEnd: raw.caret_at_end === true,
          hasSelection: raw.has_selection === true,
        }
      : undefined,
    detail: typeof message.detail === "string" ? message.detail : null,
  };
}

export function parseTextFieldList(message: WireMessage): TextFieldList {
  const fields = Array.isArray(message.fields) ? message.fields : [];
  return {
    request: String(message.request ?? ""),
    app: String(message.app ?? ""),
    title: optionalString(message.title),
    fields: fields.map((entry) => {
      const value = entry as Record<string, unknown>;
      return {
        id: String(value.id ?? ""),
        role: String(value.role ?? ""),
        label: optionalString(value.label),
        value: optionalText(value.value),
        focused: value.focused === true,
        secure: value.secure === true,
      };
    }),
    detail: typeof message.detail === "string" ? message.detail : null,
  };
}

export function parseTextSync(message: WireMessage): TextSyncEvent {
  return {
    liveId: String(message.live_id ?? ""),
    state: textSyncState(message.state),
    detail: typeof message.detail === "string" ? message.detail : null,
  };
}

export function parseTextTargetValue(message: WireMessage): TextTargetValue {
  return {
    liveId: String(message.live_id ?? ""),
    text: typeof message.text === "string" ? message.text : "",
    at: Number(message.at ?? 0),
  };
}
