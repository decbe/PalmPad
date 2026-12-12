<script lang="ts">
  import {
    displayApp,
    fullTime,
    relativeTime,
    statusLabel,
    type HistoryItem,
  } from "../lib/history";

  interface Props {
    entries: HistoryItem[];
    onRefresh: () => void;
    onClose: () => void;
  }

  let { entries, onRefresh, onClose }: Props = $props();

  let selected = $state<HistoryItem | null>(null);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;

  function legacyCopy(text: string): void {
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  }

  async function copyText(text: string): Promise<void> {
    try {
      if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(text);
      else legacyCopy(text);
    } catch {
      // The host is served over plain http on a LAN, where the async clipboard
      // is unavailable; the selection fallback still works there.
      legacyCopy(text);
    }
    copied = true;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copied = false;
    }, 1400);
  }
</script>

<div class="history-sheet" role="dialog" aria-modal="true" aria-label="发送记录">
  <div class="history-head">
    {#if selected}
      <button type="button" class="icon-btn" onclick={() => (selected = null)} aria-label="返回列表">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m15 18-6-6 6-6" />
        </svg>
      </button>
      <div>
        <h2>记录详情</h2>
        <p class="history-sub">{displayApp(selected.app)} · {fullTime(selected.at)}</p>
      </div>
    {:else}
      <div>
        <h2>发送记录</h2>
        <p class="history-sub">只读 · 原文保存在电脑上</p>
      </div>
    {/if}

    <div class="history-head-actions">
      {#if !selected}
        <button type="button" class="icon-btn" onclick={onRefresh} aria-label="刷新">
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M21 12a9 9 0 1 1-3.2-6.9" />
            <path d="M21 3v6h-6" />
          </svg>
        </button>
      {/if}
      <button type="button" class="icon-btn" onclick={onClose} aria-label="关闭">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    </div>
  </div>

  {#if selected}
    <div class="history-detail">
      <p class="history-detail-text">{selected.text}</p>
      <div class="history-meta">
        <span>应用 <b>{displayApp(selected.app)}</b></span>
        {#if selected.title}<span>窗口 <b>{selected.title}</b></span>{/if}
        <span>时间 <b>{fullTime(selected.at)}</b></span>
        {#if selected.device}<span>来自 <b>{selected.device}</b></span>{/if}
        <span>状态 <b>{statusLabel(selected.status)}</b></span>
      </div>
      <div class="history-actions">
        <button type="button" class="ghost-btn full" onclick={() => void copyText(selected?.text ?? "")}>
          {copied ? "已复制" : "复制全文"}
        </button>
      </div>
    </div>
  {:else}
    <div class="history-list">
      {#if entries.length === 0}
        <p class="history-empty">
          还没有发送记录。<br />
          从手机发出的文字会按应用记在这台电脑上。
        </p>
      {:else}
        {#each entries as entry (entry.id)}
          <button type="button" class="history-item" onclick={() => (selected = entry)}>
            <span class="history-avatar">{displayApp(entry.app).slice(0, 1)}</span>
            <span class="history-main">
              <span class="history-app">{displayApp(entry.app)} · {relativeTime(entry.at)}</span>
              <span class="history-text">{entry.text}</span>
            </span>
          </button>
        {/each}
      {/if}
    </div>
  {/if}
</div>
