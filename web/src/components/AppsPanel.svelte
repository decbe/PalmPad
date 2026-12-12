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
      <div class="apps-grid">
        {#each apps as app (app.id)}
          <button
            type="button"
            class="app-item"
            class:busy={busy !== ""}
            disabled={busy !== ""}
            onclick={() => onActivate(app.id)}
          >
            <span class="app-tile">
              {#if app.icon}
                <img src={app.icon} alt="" decoding="async" />
              {:else}
                {(app.name.trim()[0] || "A").toUpperCase()}
              {/if}
            </span>
            <span class="app-name">{busy === app.id ? "启动中…" : app.name}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
</div>
