<script lang="ts">
  import { displayApp, relativeTime, type HistoryItem } from "../lib/history";

  interface Props {
    entries: HistoryItem[];
    fontPx: number;
    limit: number;
  }

  let { entries, fontPx, limit }: Props = $props();

  // The strip only re-renders on sends; keep "3 分钟前" honest without a tick
  // on every pointer event.
  let now = $state(Date.now());
  $effect(() => {
    const timer = setInterval(() => {
      now = Date.now();
    }, 30_000);
    return () => clearInterval(timer);
  });

  const shown = $derived(entries.slice(0, Math.max(1, limit)));
</script>

{#if entries.length > 0}
  <div
    class="history-strip"
    style={`--history-font:${fontPx}px`}
    aria-hidden="true"
  >
    {#each shown as entry (entry.id)}
      {@const label = displayApp(entry.app)}
      <div class="history-row" class:plain={!label}>
        {#if label}
          <span class="history-avatar">{label.slice(0, 1)}</span>
          <span class="history-main">
            <span class="history-app">
              {label}{#if entry.status === "failed"} · 未送达{/if}
            </span>
            <span class="history-text">{entry.text}</span>
          </span>
        {:else}
          <span class="history-dot" aria-hidden="true"></span>
          <span class="history-main">
            <span class="history-text">
              {entry.text}{#if entry.status === "failed"}<span class="history-fail"> · 未送达</span>{/if}
            </span>
          </span>
        {/if}
        <span class="history-time">{relativeTime(entry.at, now)}</span>
      </div>
    {/each}
  </div>
{/if}
