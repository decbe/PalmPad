<script lang="ts">
  import type { AppShortcut } from "../lib/client";

  interface Props {
    apps: AppShortcut[];
    busy: string;
    error: string;
    onActivate: (id: string) => void;
    onClose: () => void;
  }

  let { apps, busy, error, onActivate, onClose }: Props = $props();
  let query = $state("");

  const filtered = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return apps;
    return apps.filter((app) => app.name.toLowerCase().includes(needle));
  });

  function hueClass(id: string): string {
    let hash = 0;
    for (let index = 0; index < id.length; index += 1) {
      hash = (hash * 31 + id.charCodeAt(index)) >>> 0;
    }
    return `hue-${hash % 4}`;
  }
</script>

<div class="apps-panel">
  <button type="button" class="apps-scrim" aria-label="关闭应用面板" onclick={onClose}></button>
  <div class="apps-card" role="dialog" aria-modal="true" aria-label="电脑上的应用">
    <div class="apps-head">
      <h2 class="apps-title">电脑上的应用</h2>
      <button type="button" class="icon-btn" onclick={onClose} aria-label="关闭">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    </div>

    {#if error}
      <p class="apps-empty">{error}</p>
    {:else if apps.length === 0}
      <p class="apps-empty">
        电脑端还没有勾选应用。<br />
        在电脑控制台的「应用快捷方式」里选好后再连接。
      </p>
    {:else}
      {#if apps.length > 6}
        <div class="apps-filter">
          <input
            type="search"
            placeholder="筛选应用…"
            bind:value={query}
            aria-label="筛选应用"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
          />
        </div>
      {/if}
      {#if filtered.length === 0}
        <p class="apps-empty">没有匹配的应用</p>
      {:else}
        <div class="apps-grid">
          {#each filtered as app (app.id)}
            <button
              type="button"
              class="app-item"
              class:busy={busy === app.id}
              class:dimmed={busy !== "" && busy !== app.id}
              disabled={busy !== ""}
              onclick={() => onActivate(app.id)}
            >
              <span class="app-tile" class:launching={busy === app.id}>
                {#if app.icon}
                  <img src={app.icon} alt="" decoding="async" />
                {:else}
                  <span class="app-tile-fallback {hueClass(app.id)}">{(app.name.trim()[0] || "A").toUpperCase()}</span>
                {/if}
              </span>
              <span class="app-name">{busy === app.id ? "正在打开…" : app.name}</span>
            </button>
          {/each}
        </div>
      {/if}
    {/if}
  </div>
</div>
