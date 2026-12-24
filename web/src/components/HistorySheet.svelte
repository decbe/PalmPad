<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import {
    displayApp,
    fullTime,
    relativeTime,
    statusLabel,
    type HistoryItem,
  } from "../lib/history";
  import { refillDraft, resendText } from "../lib/app/composer.js";

  interface Props {
    entries: HistoryItem[];
    onRefresh: () => void;
    onClose: () => void;
  }

  let { entries, onRefresh, onClose }: Props = $props();

  let selected = $state<HistoryItem | null>(null);
  let copied = $state(false);
  let copyTimer: ReturnType<typeof setTimeout> | null = null;
  let query = $state("");
  let activeApp = $state("__all__");
  let resending = $state(false);
  let resendNote = $state("");

  let sheetEl = $state<HTMLElement | undefined>(undefined);
  let previousFocus: HTMLElement | null = null;
  let dragStartY = 0;
  let dragging = $state(false);
  let dragY = $state(0);

  onMount(() => {
    previousFocus =
      typeof document !== "undefined"
        ? (document.activeElement as HTMLElement | null)
        : null;
    void tick().then(() => sheetEl?.focus({ preventScroll: true }));
  });

  onDestroy(() => {
    if (copyTimer) clearTimeout(copyTimer);
    previousFocus?.focus?.({ preventScroll: true });
  });

  function onGrabDown(event: PointerEvent): void {
    dragging = true;
    dragStartY = event.clientY;
    dragY = 0;
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  }

  function onGrabMove(event: PointerEvent): void {
    if (!dragging) return;
    dragY = Math.max(0, event.clientY - dragStartY);
  }

  function onGrabUp(): void {
    if (!dragging) return;
    dragging = false;
    if (dragY > 90) onClose();
    dragY = 0;
  }

  const appFilters = $derived.by(() => {
    const set = new Set<string>();
    for (const entry of entries) {
      const label = displayApp(entry.app);
      if (label) set.add(label);
    }
    return [...set];
  });

  const filtered = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    return entries.filter((entry) => {
      const label = displayApp(entry.app);
      if (activeApp !== "__all__" && label !== activeApp) return false;
      if (!needle) return true;
      return (
        entry.text.toLowerCase().includes(needle) ||
        label.toLowerCase().includes(needle) ||
        (entry.device ?? "").toLowerCase().includes(needle)
      );
    });
  });

  const selectedLabel = $derived(selected ? displayApp(selected.app) : "");

  function hueClass(label: string): string {
    let hash = 0;
    for (let index = 0; index < label.length; index += 1) {
      hash = (hash * 31 + label.charCodeAt(index)) >>> 0;
    }
    return `hue-${hash % 4}`;
  }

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

  function fillDraft(text: string): void {
    resendNote = "";
    refillDraft(text);
    onClose();
  }

  async function resend(text: string): Promise<void> {
    if (resending) return;
    resending = true;
    resendNote = "";
    await resendText(text);
    resending = false;
    resendNote = "已发送到电脑";
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key !== "Escape") return;
    event.preventDefault();
    if (selected) selected = null;
    else onClose();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="scrim show" role="presentation" onclick={onClose}></div>
<div
  bind:this={sheetEl}
  class="sheet history-sheet open"
  class:dragging
  style={dragY > 0 ? `transform:translateY(${dragY}px);transition:none` : undefined}
  role="dialog"
  aria-modal="true"
  aria-label="发送记录"
  tabindex="-1"
>
  <div
    class="grab"
    role="button"
    tabindex="-1"
    aria-label="向下拖动关闭"
    onpointerdown={onGrabDown}
    onpointermove={onGrabMove}
    onpointerup={onGrabUp}
    onpointercancel={onGrabUp}
  ></div>
  <header class="sheet-head history-head">
    {#if selected}
      <button type="button" class="icon-btn" onclick={() => (selected = null)} aria-label="返回列表">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m15 18-6-6 6-6" />
        </svg>
      </button>
      <div class="history-title">
        <h2>记录详情</h2>
        <p class="history-sub">
          {selectedLabel ? `${selectedLabel} · ` : ""}{fullTime(selected.at)}
        </p>
      </div>
    {:else}
      <div class="history-title">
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
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    </div>
  </header>

  {#if selected}
    <div class="sheet-body history-detail">
      {#if selected.status === "failed"}
        <div class="history-fail-banner" role="alert">
          <strong>未送达</strong>
          <span>电脑可能不在输入窗口，或当前上屏方式被拒绝。可以调整电脑焦点后重新发送。</span>
        </div>
      {/if}
      <p class="history-detail-text">{selected.text}</p>
      <div class="history-meta">
        {#if selectedLabel}
          <div class="history-meta-row"><span>应用</span><b>{selectedLabel}</b></div>
        {/if}
        {#if selected.title}
          <div class="history-meta-row"><span>窗口</span><b>{selected.title}</b></div>
        {/if}
        <div class="history-meta-row"><span>时间</span><b>{fullTime(selected.at)}</b></div>
        {#if selected.device}
          <div class="history-meta-row"><span>来自</span><b>{selected.device}</b></div>
        {/if}
        <div class="history-meta-row"><span>状态</span><b>{statusLabel(selected.status)}</b></div>
      </div>
      {#if resendNote}
        <p class="history-resend-note" role="status">{resendNote}</p>
      {/if}
      <div class="history-actions">
        <button type="button" class="ghost-btn" onclick={() => void copyText(selected?.text ?? "")}>
          {copied ? "已复制" : "复制全文"}
        </button>
        <button type="button" class="ghost-btn" onclick={() => fillDraft(selected?.text ?? "")}>
          填入草稿
        </button>
        <button
          type="button"
          class="primary"
          disabled={resending}
          onclick={() => void resend(selected?.text ?? "")}
        >
          {resending ? "发送中…" : selected.status === "failed" ? "重试发送" : "一键重发"}
        </button>
      </div>
    </div>
  {:else}
    <div class="sheet-body history-body">
      <div class="history-tools">
        <div class="history-search">
          <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="11" cy="11" r="7" />
            <path d="m16.5 16.5 4.5 4.5" />
          </svg>
          <input
            type="search"
            placeholder="搜索发送内容、应用或设备…"
            bind:value={query}
            aria-label="搜索发送记录"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
          />
          {#if query}
            <button type="button" class="history-search-clear" onclick={() => (query = "")} aria-label="清空搜索">
              <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M18 6 6 18M6 6l12 12" /></svg>
            </button>
          {/if}
        </div>
        {#if appFilters.length > 1}
          <div class="history-filters" role="group" aria-label="按应用筛选">
            <button type="button" class="filter-chip" class:active={activeApp === "__all__"} onclick={() => (activeApp = "__all__")}>全部</button>
            {#each appFilters as label (label)}
              <button type="button" class="filter-chip" class:active={activeApp === label} onclick={() => (activeApp = label)}>{label}</button>
            {/each}
          </div>
        {/if}
      </div>
      <div class="history-list" class:empty={filtered.length === 0}>
        {#if entries.length === 0}
          <p class="history-empty">
            还没有发送记录。<br />
            从手机发出的文字会按应用记在这台电脑上。
          </p>
        {:else if filtered.length === 0}
          <p class="history-empty">没有匹配的记录，试试换个关键词或筛选条件。</p>
        {:else}
          {#each filtered as entry (entry.id)}
            {@const label = displayApp(entry.app)}
            <button
              type="button"
              class="history-item"
              class:plain={!label}
              onclick={() => { resendNote = ""; selected = entry; }}
            >
              {#if label}
                <span class="history-avatar {hueClass(label)}">{label.slice(0, 1)}</span>
                <span class="history-main">
                  <span class="history-app">{label} · {relativeTime(entry.at)}</span>
                  <span class="history-text">{entry.text}</span>
                </span>
              {:else}
                <span class="history-dot" aria-hidden="true"></span>
                <span class="history-main">
                  <span class="history-text">
                    {entry.text}{#if entry.status === "failed"}<span class="history-fail"> · 未送达</span>{/if}
                  </span>
                  <span class="history-app">{relativeTime(entry.at)}</span>
                </span>
              {/if}
            </button>
          {/each}
        {/if}
      </div>
    </div>
  {/if}
</div>
