<script lang="ts">
  import { onMount } from "svelte";
  import { app } from "./lib/app/state.svelte.js";
  import { init } from "./lib/app/session.js";
  import { showToast } from "./lib/app/shell.js";
  import { hudMain, hudVars } from "./lib/app/hud.svelte.js";
  import AppTopbar from "./components/AppTopbar.svelte";
  import AppSetup from "./components/AppSetup.svelte";
  import AppPad from "./components/AppPad.svelte";
  import AppComposer from "./components/AppComposer.svelte";
  import AppOverlays from "./components/AppOverlays.svelte";
  import AppSheet from "./components/AppSheet.svelte";

  onMount(init);

  $effect(() => {
    const message = app.notice;
    if (!message) return;
    showToast(message);
    app.notice = "";
  });
</script>

<main
  class="app"
  style={`--composer-h:${app.composerH}px;--kb-inset:${app.kbInset}px${app.videoBottom > 0 ? `;--video-bottom:${app.videoBottom}px` : ""}`}
>
  {#if app.connected && app.hud.mode === "strip"}
    <div class="hud strip" style={`--hud-opacity:${Math.min(1, app.hud.opacity + 0.52)}`} aria-hidden="true">
      <p class="hud-main">{hudMain()}</p>
      <p class="hud-vars">{hudVars()}</p>
    </div>
  {/if}
  <AppTopbar />
  {#if !app.sessionActive}
    <AppSetup />
  {:else}
    <AppPad />
    <AppComposer />
    <AppOverlays />
  {/if}
  <AppSheet />
</main>
