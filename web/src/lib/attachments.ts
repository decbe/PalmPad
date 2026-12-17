/**
 * Attachment composer policy shared by the phone UI and its tests.
 *
 * The phone uploads each file with the existing `file_*` protocol, receives
 * its absolute path from `file_result.path`, and sends the paths in
 * `text_commit.attachments`. The host appends one path per line after the
 * typed text and inserts the result. `composeCommitText` mirrors the host's
 * `palmpad_server::attachments::compose` so the optimistic history row shows
 * exactly what was sent; the host remains the authority.
 */

export interface AttachmentLimits {
  available: boolean;
  maxFiles: number;
  maxBytes: number;
  detail: string | null;
}

/** What the phone knows before the host answers the config request. */
export const DEFAULT_ATTACHMENT_LIMITS: AttachmentLimits = {
  available: false,
  maxFiles: 3,
  maxBytes: 1024 * 1024 * 1024,
  detail: "正在检查电脑的附件支持…",
};

/** The host refuses more than this many paths in one commit. */
const ABSOLUTE_MAX_FILES = 9;
/** The host's transfer lane caps a single file at 8 GiB. */
const ABSOLUTE_MAX_BYTES = 8 * 1024 * 1024 * 1024;
/** Larger images are not worth decoding for a 36px chip. */
export const PREVIEW_MAX_BYTES = 32 * 1024 * 1024;

const PREVIEW_MIME = new Set([
  "image/png",
  "image/jpeg",
  "image/webp",
  "image/gif",
  "image/bmp",
]);

const IMAGE_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "gif",
  "webp",
  "bmp",
  "heic",
  "heif",
  "avif",
  "svg",
]);

const VIDEO_EXTENSIONS = new Set([
  "mp4",
  "m4v",
  "mov",
  "webm",
  "mkv",
  "avi",
  "3gp",
  "ts",
]);

export interface FileLike {
  name: string;
  size: number;
  type: string;
  lastModified: number;
}

export type AttachmentKind = "image" | "video" | "file";

export type AttachmentStatus = "pending" | "uploading" | "done" | "failed";

/** One queued file as the composer renders it. */
export interface AttachmentDraft {
  key: string;
  file: File;
  name: string;
  size: number;
  kind: AttachmentKind;
  /** Local object URL for a safe, small preview; videos/files use an icon. */
  previewUrl?: string;
  status: AttachmentStatus;
  /** 0..1 for the current upload. */
  progress: number;
  /** Cached BLAKE3 so a retry after a dropped link does not re-hash 1 GB. */
  hash?: string;
  /** Absolute path returned by `file_result`; reused on retry. */
  remotePath?: string;
  error?: string;
}

export interface RejectedFile {
  name: string;
  reason: string;
}

function clampInteger(
  value: unknown,
  min: number,
  max: number,
  fallback: number,
): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, Math.round(value)));
}

/**
 * Parse the host's `config {key:"attachments"}` reply. A server that predates
 * the feature echoes the request string back; that is treated as "unsupported"
 * rather than pretended to be a policy object.
 */
export function sanitizeAttachmentLimits(value: unknown): AttachmentLimits {
  if (!value || typeof value !== "object") {
    return { ...DEFAULT_ATTACHMENT_LIMITS, detail: "当前电脑不支持附件" };
  }
  const record = value as Record<string, unknown>;
  const available = record.available === true;
  const maxFiles = clampInteger(
    record.max_files,
    1,
    ABSOLUTE_MAX_FILES,
    DEFAULT_ATTACHMENT_LIMITS.maxFiles,
  );
  const maxBytes = clampInteger(
    record.max_bytes,
    1,
    ABSOLUTE_MAX_BYTES,
    DEFAULT_ATTACHMENT_LIMITS.maxBytes,
  );
  const detail =
    typeof record.detail === "string" && record.detail.length > 0
      ? record.detail
      : available
        ? null
        : "当前电脑未启用附件";
  return {
    available,
    maxFiles,
    maxBytes,
    detail: available ? null : detail,
  };
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const rounded = value >= 10 ? Math.round(value).toString() : value.toFixed(1);
  return `${rounded.replace(/\.0$/, "")} ${units[unit]}`;
}

/**
 * The text a commit will insert. Mirrors the host's compose rule: no
 * attachments leaves the text untouched; otherwise one path per line follows
 * the trailing-trimmed text, and paths-only is valid. Only used for the
 * optimistic history row; the host composes the text it actually inserts.
 */
export function composeCommitText(text: string, paths: string[]): string {
  if (paths.length === 0) return text;
  const head = text.trimEnd();
  const joined = paths.join("\n");
  return head.length === 0 ? joined : `${head}\n${joined}`;
}

function extensionOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function kindOf(file: FileLike): AttachmentKind {
  const mime = file.type.toLowerCase();
  if (mime.startsWith("image/")) return "image";
  if (mime.startsWith("video/")) return "video";
  const extension = extensionOf(file.name);
  if (IMAGE_EXTENSIONS.has(extension)) return "image";
  if (VIDEO_EXTENSIONS.has(extension)) return "video";
  return "file";
}

/**
 * Only decode formats every target browser can render, and only when the file
 * is small enough that a thumbnail cannot stall the phone. HEIC (common from
 * iPhones) gets the generic image icon instead of a broken `<img>`.
 */
export function canPreviewImage(file: FileLike): boolean {
  return (
    kindOf(file) === "image" &&
    file.size <= PREVIEW_MAX_BYTES &&
    PREVIEW_MIME.has(file.type.toLowerCase())
  );
}

function duplicateKey(file: FileLike): string {
  return `${file.name}\u0000${file.size}\u0000${file.lastModified}`;
}

/**
 * Filter a picker selection against the host's policy and the queued files.
 * The accepted files keep their picker order; every refusal carries a reason
 * the composer can show.
 */
export function acceptFiles<T extends FileLike>(
  incoming: T[],
  existing: FileLike[],
  limits: AttachmentLimits,
): { accepted: T[]; rejected: RejectedFile[] } {
  const accepted: T[] = [];
  const rejected: RejectedFile[] = [];
  if (!limits.available) {
    for (const file of incoming) {
      rejected.push({
        name: file.name,
        reason: limits.detail ?? "当前电脑未启用附件",
      });
    }
    return { accepted, rejected };
  }

  const seen = new Set(existing.map(duplicateKey));
  let free = Math.max(0, limits.maxFiles - existing.length);
  for (const file of incoming) {
    if (file.size > limits.maxBytes) {
      rejected.push({
        name: file.name,
        reason: `单个附件不能超过 ${formatBytes(limits.maxBytes)}`,
      });
      continue;
    }
    const key = duplicateKey(file);
    if (seen.has(key)) {
      rejected.push({ name: file.name, reason: "已添加过同名文件" });
      continue;
    }
    if (free <= 0) {
      rejected.push({
        name: file.name,
        reason: `一次最多 ${limits.maxFiles} 个附件`,
      });
      continue;
    }
    seen.add(key);
    free -= 1;
    accepted.push(file);
  }
  return { accepted, rejected };
}
