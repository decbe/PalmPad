<script lang="ts">
  import type { TextField } from "../lib/client";

  interface Props {
    open: boolean;
    app: string;
    title?: string;
    fields: TextField[];
    busy: boolean;
    detail: string | null;
    onRefresh: () => void;
    onSelect: (id: string) => void;
    onClose: () => void;
  }

  let { open, app, title, fields, busy, detail, onRefresh, onSelect, onClose }: Props =
    $props();

  function fieldName(field: TextField): string {
    if (field.label?.trim()) return field.label.trim();
    if (field.value?.trim()) return field.value.trim();
    return field.role || "输入框";
  }
</script>

<section class="target-sheet" class:open aria-label="选择电脑输入框" aria-hidden={!open}>
  <div class="sheet-head">
    <span class="sheet-grab" aria-hidden="true"></span>
    <span class="sheet-title">{app || "电脑输入框"}</span>
    <button type="button" class="sheet-close" onclick={onClose} aria-label="关闭">
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m6 9 6 6 6-6" />
      </svg>
    </button>
  </div>

  {#if title}
    <p class="sheet-sub">{title}</p>
  {/if}

  <div class="sheet-body">
    {#if busy}
      <p class="sheet-note">正在读取电脑输入框…</p>
    {:else if detail}
      <p class="sheet-note danger">{detail}</p>
    {:else if fields.length === 0}
      <p class="sheet-note">
        这个窗口没有可识别的输入框。先在电脑上点一下目标输入框，再回到这里绑定焦点。
      </p>
    {:else}
      {#each fields as field (field.id)}
        <button
          type="button"
          class="sheet-row"
          class:focused={field.focused}
          onclick={() => onSelect(field.id)}
        >
          <span class="row-main">
            <span class="row-name">{fieldName(field)}</span>
            <span class="row-meta">
              {field.role}{field.secure ? " · 密码框（不可同步）" : ""}
            </span>
          </span>
          {#if field.secure}
            <span class="row-tag">安全</span>
          {:else if field.focused}
            <span class="row-tag on">当前</span>
          {/if}
        </button>
      {/each}
    {/if}
  </div>

  <div class="sheet-actions">
    <button type="button" class="sheet-btn" disabled={busy} onclick={onRefresh}>
      刷新列表
    </button>
    <button type="button" class="sheet-btn primary" onclick={onClose}>
      完成
    </button>
  </div>
</section>

<style>
  .target-sheet {
    position: absolute;
    left: 0;
    right: 0;
    bottom: 0;
    z-index: 70;
    display: flex;
    flex-direction: column;
    gap: 10px;
    max-height: 72%;
    padding: 10px 16px calc(14px + env(safe-area-inset-bottom, 0px));
    background: var(--surface);
    border-top: 1px solid var(--line);
    border-radius: 22px 22px 0 0;
    box-shadow: 0 -10px 30px rgba(0, 0, 0, 0.12);
    transform: translateY(100%);
    visibility: hidden;
    transition: transform 0.24s var(--ease), visibility 0s linear 0.24s;
  }
  .target-sheet.open {
    transform: translateY(0);
    visibility: visible;
    transition: transform 0.24s var(--ease), visibility 0s;
  }

  .sheet-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .sheet-grab {
    display: none;
  }
  .sheet-title {
    font-size: 13px;
    font-weight: 600;
    color: var(--ink-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sheet-close {
    width: 30px;
    height: 30px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--fill);
    color: var(--muted);
    flex: 0 0 auto;
  }

  .sheet-sub {
    margin: -4px 0 0;
    font-size: 12px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .sheet-body {
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
  }

  .sheet-note {
    margin: 8px 2px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--muted);
  }
  .sheet-note.danger {
    color: var(--danger);
  }

  .sheet-row {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    padding: 12px 12px;
    border-radius: 14px;
    background: var(--fill);
    text-align: left;
    transition: transform 0.1s, background-color 0.15s;
  }
  .sheet-row:active {
    transform: scale(0.985);
  }
  .sheet-row.focused {
    background: var(--accent-soft);
  }
  .row-main {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    flex: 1;
  }
  .row-name {
    font-size: 15px;
    color: var(--ink);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row-meta {
    font-size: 11px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row-tag {
    flex: 0 0 auto;
    padding: 3px 8px;
    border-radius: 999px;
    font-size: 11px;
    font-weight: 600;
    color: var(--muted);
    background: var(--surface-3);
  }
  .row-tag.on {
    color: var(--accent-text);
    background: var(--accent-soft);
  }

  .sheet-actions {
    display: flex;
    gap: 8px;
  }
  .sheet-btn {
    flex: 1;
    height: 42px;
    border-radius: 14px;
    font-size: 14px;
    font-weight: 600;
    color: var(--ink);
    background: var(--fill);
    transition: transform 0.1s;
  }
  .sheet-btn:active {
    transform: scale(0.98);
  }
  .sheet-btn.primary {
    color: var(--accent-ink);
    background: var(--accent);
  }
  .sheet-btn:disabled {
    opacity: 0.5;
  }
</style>
