export type MediaKind = "image" | "document";
export type UploadStatus = "queued" | "uploading" | "done" | "failed";

export interface UploadItem {
  id: number;
  name: string;
  kind: MediaKind;
  sent: number;
  total: number;
  /** Used to keep the same file from being queued twice. */
  lastModified: number;
  status: UploadStatus;
  detail: string | null;
}

/** The upload chip only needs two visuals: image preview vs. generic file. */
export function uploadKindFor(mime: string): MediaKind {
  return mime.startsWith("image/") ? "image" : "document";
}

export function uploadPercent(sent: number, total: number): number {
  if (!Number.isFinite(sent) || !Number.isFinite(total) || total <= 0) return 0;
  return Math.max(0, Math.min(100, Math.floor((sent / total) * 100)));
}

export function uploadErrorText(cause: unknown): string {
  if (
    cause !== null &&
    typeof cause === "object" &&
    "code" in cause &&
    (cause as { code?: unknown }).code === "permission"
  ) {
    return "手机没有文件传输权限（files）";
  }
  const message = cause instanceof Error ? cause.message : String(cause ?? "");
  if (!message || message === "not connected") return "未连接电脑";
  if (message.includes("timed out")) return "传输超时";
  if (message === "upload cancelled") return "已取消上传";
  return message;
}
