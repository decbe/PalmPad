<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { inputBlocked, persistShortcuts } from "../lib/app/input.js";
  import { haptic } from "../lib/app/shell.js";
  import AppsPanel from "./AppsPanel.svelte";
  import HistorySheet from "./HistorySheet.svelte";
  import ShortcutsEditor from "./ShortcutsEditor.svelte";
</script>

<!-- Apps, history and shortcut overlays. -->
  {#if app.appsOpen}
    <AppsPanel
      apps={app.apps}
      busy={app.appBusy}
      error={app.error}
      onActivate={(id) => {
        if (inputBlocked()) return;
        haptic(7);
        app.appBusy = id;
        app.notice = "";
        app.error = "";
        app.appsOpen = false;
        app.client?.activateApp(id);
      }}
      onClose={() => (app.appsOpen = false)}
    />
  {/if}

  {#if app.historyOpen}
    <HistorySheet
      entries={app.historyEntries}
      onRefresh={() => app.client?.requestHistory(80)}
      onClose={() => (app.historyOpen = false)}
    />
  {/if}

  {#if app.shortcutsOpen}
    <ShortcutsEditor
      shortcuts={app.shortcuts}
      onSave={(next) => {
        persistShortcuts(next);
        app.shortcutsOpen = false;
      }}
      onClose={() => (app.shortcutsOpen = false)}
    />
  {/if}
