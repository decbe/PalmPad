import { app } from "./state.svelte.js";
import { newId } from "./state.svelte.js";
import { appendDictation } from "../asr";
import { acceptFiles, composeCommitText, type FileLike } from "../attachments";
import { mergeEntries } from "../history";
import { uploadErrorText, uploadKindFor, type UploadItem } from "../upload";
import * as shell from "./shell.js";
import * as input from "./input.js";

import { DictationController } from "../asr";
export function appendDictatedText(recognized: string): void {
  const next = appendDictation(app.text, recognized);
  if (next === app.text) return;
  app.text = next;
  app.enterReady = true;
  app.previewActive = app.text.trim().length > 0;
  syncTextareaHeight();
  schedulePreview(150);
  shell.haptic(8);
}

export function expandComposer(): void {
  app.composerPanel = null;
  app.composerExpanded = true;
}

export function collapseComposer(): void {
  app.composerPanel = null;
  app.composerExpanded = false;
  app.textareaEl?.blur();
}

export function cancelDictation(): void {
  shell.haptic(5);
  app.dictation.cancel();
}

export function toggleDictation(): void {
  if (!app.connected || !app.client) {
    app.notice = "未连接电脑";
    return;
  }
  shell.haptic(6);
  if (app.dictationState === "idle") {
    app.error = "";
    app.enterReady = false;
    if (!app.client.supports("asr")) {
      app.notice = "电脑端不支持语音识别，请更新电脑端 PalmPad 后重试";
      return;
    }
    if (app.asrHost && !app.asrHost.available) {
      app.notice = app.asrHost.detail ?? "电脑端未配置语音识别 API";
      return;
    }
    app.composerPanel = null;
    app.textareaEl?.blur();
  }
  void app.dictation.toggle(app.client, app.connected);
}

export function syncTextareaHeight(): void {
  if (!app.textareaEl) return;
  const visual = window.visualViewport?.height ?? app.viewportH ?? 700;
  const max = Math.min(200, Math.round(visual * 0.32));
  app.textareaEl.style.height = "auto";
  app.textareaEl.style.height = `${Math.min(app.textareaEl.scrollHeight, max)}px`;
}

export function onInput(): void {
  syncTextareaHeight();
  // Typing after a send/dictation means the user is editing, not submitting.
  app.enterReady = false;
  if (!app.connected) return;
  app.previewActive = app.text.trim().length > 0;
  schedulePreview(150);
}

export function schedulePreview(delay: number): void {
  if (app.previewTimer) clearTimeout(app.previewTimer);
  app.previewTimer = setTimeout(() => {
    app.previewTimer = null;
    if (!app.client || !app.connected || app.desktopControlling) return;
    app.client.preview(app.draftId, app.text);
  }, delay);
}

export function sendPreviewNow(): void {
  if (!app.client || !app.connected || input.inputBlocked()) return;
  if (app.previewTimer) {
    clearTimeout(app.previewTimer);
    app.previewTimer = null;
  }
  app.client.preview(app.draftId, app.text);
}

export function clearDraft(): void {
  app.text = "";
  app.enterReady = false;
  app.previewActive = false;
  if (app.previewTimer) {
    clearTimeout(app.previewTimer);
    app.previewTimer = null;
  }
  if (!app.desktopControlling) app.client?.preview(app.draftId, "");
  syncTextareaHeight();
  app.textareaEl?.focus();
}

export function toggleKeyboard(): void {
  shell.haptic(5);
  if (app.composerPanel === "keyboard") {
    app.composerPanel = null;
    return;
  }
  // The system IME and the shortcut keyboard must never be open together.
  app.textareaEl?.blur();
  app.enterReady = false;
  app.composerPanel = "keyboard";
}

export function onComposerFocus(): void {
  app.composerPanel = null;
  app.composerExpanded = true;
  app.enterReady = false;
}

/**
 * The morphing voice key turned into the PC 回车 key: tap sends Enter and
 * hands the slot back to the mic.
 */
export function pressEnterFromVoice(): void {
  if (!app.connected || input.inputBlocked()) return;
  input.press("enter");
  app.enterReady = false;
}

/** Long-press on the 回车 state returns to the mic without pressing Enter. */
export function dismissEnterReady(): void {
  app.enterReady = false;
}

export function onComposerKeydown(event: KeyboardEvent): void {
  if (event.key !== "Enter" || event.shiftKey) return;
  if (event.isComposing || event.keyCode === 229) return;
  if ((!app.text.trim() && app.uploads.length === 0) || app.submitBusy || !app.connected) return;
  event.preventDefault();
  sendFromComposer();
}

export function sendFromComposer(): void {
  void submitDraft(false);
}

export function openHistoryFromComposer(): void {
  shell.haptic(6);
  app.composerPanel = null;
  app.historyOpen = true;
  app.client?.requestHistory(80);
}

/** Re-fill the composer from a history entry without sending it yet. */
export function refillDraft(text: string): void {
  app.text = text;
  app.enterReady = false;
  app.previewActive = text.trim().length > 0;
  app.composerExpanded = true;
  app.composerPanel = null;
  syncTextareaHeight();
  schedulePreview(150);
  setTimeout(() => app.textareaEl?.focus({ preventScroll: true }), 60);
}

/** Re-send a history entry through the normal commit pipeline. */
export async function resendText(text: string): Promise<void> {
  if (!app.connected || !app.client || app.submitBusy) return;
  if (input.inputBlocked()) return;
  app.error = "";
  app.submitBusy = true;
  try {
    const result = await app.client.commit(newId(), text, []);
    if (result.status !== "failed") {
      app.counters.commits += 1;
      app.notice = "已重新发送";
      if (result.entryId !== undefined && result.at !== undefined) {
        app.historyEntries = mergeEntries(app.historyEntries, [
          {
            id: result.entryId,
            app: result.app ?? "",
            text,
            status: result.status,
            at: result.at,
          },
        ]);
      }
    } else {
      app.notice = result.detail ?? "填入失败";
    }
  } catch (cause) {
    app.notice = cause instanceof Error ? cause.message : String(cause);
  } finally {
    app.submitBusy = false;
  }
}

export function pickFiles(): void {
  if (!app.connected || app.submitBusy) return;
  shell.haptic(5);
  if (!app.attachLimits.available) {
    app.notice = app.attachLimits.detail ?? "当前电脑未启用附件";
    return;
  }
  // The system picker would otherwise sit behind the IME/tools panel.
  app.composerPanel = null;
  app.textareaEl?.blur();
  app.fileInputEl?.click();
}

export function onFilesPicked(event: Event): void {
  const input = event.currentTarget as HTMLInputElement | null;
  if (!input) return;
  const files = Array.from(input.files ?? []);
  input.value = "";
  if (files.length === 0) return;
  // The host caps one commit at max_files/max_bytes. Reject before uploading
  // so the picker never leaves a file the commit would refuse.
  const existing: FileLike[] = app.uploads.map((item) => ({
    name: item.name,
    size: item.total,
    type: "",
    lastModified: item.lastModified,
  }));
  const { accepted, rejected } = acceptFiles(files, existing, app.attachLimits);
  if (rejected.length > 0) app.notice = rejected[0].reason;
  if (accepted.length > 0) enqueueUploads(accepted);
}

export function enqueueUploads(files: File[]): void {
  if (!app.connected) {
    app.notice = "未连接电脑";
    return;
  }
  for (const file of files) {
    const id = ++app.uploadSeq;
    const kind = uploadKindFor(file.type);
    const item: UploadItem = {
      id,
      name: file.name || (kind === "image" ? "图片" : "文件"),
      kind,
      sent: 0,
      total: file.size,
      lastModified: file.lastModified,
      status: "queued",
      detail: null,
    };
    app.uploads = [...app.uploads, item];
    app.uploadTasks.set(id, { file, controller: new AbortController() });
  }
  void pumpUploads();
}

export async function pumpUploads(): Promise<void> {
  if (app.uploadRunning) return;
  app.uploadRunning = true;
  try {
    while (true) {
      const next = app.uploads.find((item) => item.status === "queued");
      if (!next) break;
      const task = app.uploadTasks.get(next.id);
      if (!task) {
        dismissUpload(next.id);
        continue;
      }
      next.status = "uploading";
      next.sent = 0;
      next.detail = null;
      try {
        if (!app.client || !app.connected) throw new Error("not connected");
        const result = await app.client.uploadFile(task.file, {
          signal: task.controller.signal,
          onProgress: (sent, total) => {
            if (!app.uploadTasks.has(next.id)) return;
            next.sent = sent;
            next.total = total;
          },
        });
        if (!app.uploadTasks.has(next.id)) continue;
        app.uploadTasks.delete(next.id);
        if (result.status === "done") {
          next.sent = next.total;
          next.status = "done";
          next.detail = result.path;
          // Keep the chip (and the absolute path) until the draft is sent.
        } else {
          next.status = "failed";
          next.detail = result.detail || "发送失败";
          app.notice = `发送失败：${next.detail}`;
        }
      } catch (cause) {
        if (!app.uploadTasks.has(next.id)) continue;
        app.uploadTasks.delete(next.id);
        if (task.controller.signal.aborted) {
          dismissUpload(next.id);
          continue;
        }
        next.status = "failed";
        next.detail = uploadErrorText(cause);
        app.notice = `发送失败：${next.detail}`;
      }
    }
  } finally {
    app.uploadRunning = false;
  }
}

export function cancelUpload(id: number): void {
  shell.haptic(4);
  const task = app.uploadTasks.get(id);
  task?.controller.abort();
  dismissUpload(id);
}

export function dismissUpload(id: number): void {
  app.uploadTasks.delete(id);
  app.uploads = app.uploads.filter((item) => item.id !== id);
}

export function clearUploads(): void {
  for (const task of app.uploadTasks.values()) task.controller.abort();
  app.uploadTasks.clear();
  app.uploads = [];
}

export async function submitDraft(force: boolean): Promise<void> {
  if (input.inputBlocked()) return;
  const body = app.text.trim();
  if (app.uploadsPending) {
    app.notice = "请等待附件上传完成";
    return;
  }
  if (app.uploads.some((item) => item.status === "failed")) {
    app.notice = "有附件上传失败，请先移除后再发送";
    return;
  }
  const paths = app.uploadedPaths;
  if ((!body && paths.length === 0) || !app.connected || !app.client || app.submitBusy) return;
  if (app.previewTimer) {
    clearTimeout(app.previewTimer);
    app.previewTimer = null;
  }
  const id = app.draftId;
  app.error = "";
  app.notice = "";
  app.submitBusy = true;
  try {
    // The host composes `body + "\n" + paths` and inserts it with the normal
    // text pipeline; text-only commits keep the old packet byte for byte.
    const result = await app.client.commit(id, body, paths);
    if (result.status !== "failed") {
      app.text = "";
      // A text commit is usually followed by Enter on the PC; arm the voice
      // key for that so text-only sends keep the old 回车 workflow.
      app.enterReady = body.length > 0;
      app.previewActive = false;
      app.counters.commits += 1;
      syncTextareaHeight();
      app.draftId = newId();
      clearUploads();
      if (paths.length > 0) {
        app.notice = `已填入${result.app ? ` ${result.app}` : "电脑"}（${paths.length} 个附件）`;
      }
      if (result.entryId !== undefined && result.at !== undefined) {
        app.historyEntries = mergeEntries(app.historyEntries, [
          {
            id: result.entryId,
            app: result.app ?? "",
            text: composeCommitText(body, paths),
            status: result.status,
            at: result.at,
          },
        ]);
      }
    } else {
      app.notice = result.detail ?? "填入失败";
    }
    // A failed commit keeps the draft id and the uploaded paths: fixing the
    // cause and sending again neither re-uploads nor double-inserts.
  } catch (cause) {
    app.notice = cause instanceof Error ? cause.message : String(cause);
  } finally {
    app.submitBusy = false;
  }
}

let dictationTimer: ReturnType<typeof setInterval> | null = null;
function syncDictationTimer(state: string): void {
  if (state === "recording") {
    if (!dictationTimer) {
      app.dictationSeconds = 0;
      dictationTimer = setInterval(() => {
        app.dictationSeconds += 1;
      }, 1000);
    }
  } else {
    if (dictationTimer) {
      clearInterval(dictationTimer);
      dictationTimer = null;
    }
    app.dictationSeconds = 0;
  }
}

app.dictation = new DictationController({
  onState: (state) => {
    app.dictationState = state;
    syncDictationTimer(state);
  },
  onText: (recognized) => {
    appendDictatedText(recognized);
  },
  onError: (message) => {
    // Action-level feedback (e.g. "没有识别到语音"): a toast must not occupy
    // the sticky `app.error` slot that the apps panel and banner read.
    app.notice = message;
  },
  onNotice: (message) => {
    app.notice = message;
  },
  onReset: () => {
    app.enterReady = false;
  },
});
