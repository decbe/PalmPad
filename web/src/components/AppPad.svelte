<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { collapseComposer } from "../lib/app/composer.js";
  import { padCancel, padDown, padMove, padUp, railDown, railMove, railUp, setMagnifierResizing, takeBackControl, toggleDrag } from "../lib/app/input.js";
  import { retryNow, switchComputer } from "../lib/app/session.js";
  import { openSheet, savePrefs } from "../lib/app/shell.js";
  import { hudFields } from "../lib/app/hud.svelte.js";
  import VideoViewer from "./VideoViewer.svelte";
  import HistoryStrip from "./HistoryStrip.svelte";

  function onPadDown(event: PointerEvent) {
    if (app.composerExpanded || app.composerPanel) collapseComposer();
    if (app.coach) {
      app.coach = false;
      try {
        localStorage.setItem("palmpad.coach", "1");
      } catch {
        // Storage unavailable.
      }
    }
    padDown(event);
  }

  const latencyLabel = $derived(
    app.latency !== null ? `${Math.round(app.latency)} ms` : "—",
  );
</script>

<!-- Trackpad, video, ambient history and the notice stack. -->
  <section
    class="pad"
    class:touched={app.padTouched}
    class:drag-locked={app.dragLocked}
    class:has-rail={app.prefs.scrollRail}
    class:video-open={app.videoOpen}
    bind:this={app.padEl}
    onpointerdown={onPadDown}
    onpointermove={padMove}
    onpointerup={padUp}
    onpointercancel={padCancel}
    role="presentation"
  >
    <div class="pad-grid" aria-hidden="true"></div>
    {#if app.videoOpen}
      <VideoViewer
        stream={app.videoStream}
        surface={app.videoSurface}
        surfaceSize={app.videoSurfaceSize}
        phase={app.videoPhase}
        detail={app.videoDetail}
        magnifierSize={app.magnifierSize}
        magnifierWidthRatio={app.prefs.magnifierWidthRatio}
        legacyMagnifierScale={app.prefs.magnifierScale}
        cursor={app.videoCursor}
        cursorAvailable={app.cursorAvailable}
        mode={app.magnifierMode}
        finger={app.finger}
        onFrameBottom={(bottom) => (app.videoBottom = bottom)}
        onMagnifierWidthRatio={(ratio) => savePrefs({ ...app.prefs, magnifierWidthRatio: ratio, magnifierScale: 1 })}
        onResizeStateChange={setMagnifierResizing}
      />
    {/if}
    <HistoryStrip
      entries={app.historyEntries}
      fontPx={app.historyFontPx}
      limit={app.historyRows}
    />

    {#if app.dragLocked}
      <div class="drag-lock-capsule" role="status">
        <span class="drag-lock-dot" aria-hidden="true"></span>
        <span>已锁定左键拖拽</span>
        <button type="button" onclick={toggleDrag}>点此释放</button>
      </div>
    {/if}

    {#if app.hud.mode === "watermark"}
      <div class="hud-panel" class:detailed={app.prefs.detailedTelemetry} style={`--hud-opacity:${app.hud.opacity}`} aria-hidden="true">
        <dl>
          {#if app.prefs.detailedTelemetry}
            {#each hudFields() as field (field.label)}
              <div class="hud-field">
                <dt>{field.label}</dt>
                <dd>{field.value}</dd>
              </div>
            {/each}
          {:else}
            <div class="hud-field">
              <dt>延迟</dt>
              <dd>{latencyLabel}</dd>
            </div>
            <div class="hud-field">
              <dt>连接</dt>
              <dd>{app.connected ? "已连接" : app.linkDown ? "重连中" : "未连接"}</dd>
            </div>
          {/if}
        </dl>
      </div>
    {/if}

    {#if app.coach}
      <div class="pad-coach" role="note">
        <div class="coach-row">
          <span class="coach-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M9 11V6a1.5 1.5 0 0 1 3 0v5" /><path d="M12 10V8a1.5 1.5 0 0 1 3 0v3" /><path d="M15 11.5a1.5 1.5 0 0 1 3 0V15a6 6 0 0 1-6 6h-1.2a5 5 0 0 1-3.7-1.7L4 16a1.5 1.5 0 0 1 2.1-2.1L9 16" /></svg>
          </span>
          <span><b>单指</b> 移动指针 · 轻点左键</span>
        </div>
        <div class="coach-row">
          <span class="coach-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="2" /><path d="M12 3v3M12 18v3M3 12h3M18 12h3" /><circle cx="12" cy="12" r="7" /></svg>
          </span>
          <span><b>长按</b> 触发右键菜单</span>
        </div>
        <div class="coach-row">
          <span class="coach-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8 7v10M16 7v10" /><path d="m5 10 3-3 3 3M13 14l3 3 3-3" /></svg>
          </span>
          <span><b>双指</b> 滚屏与缩放</span>
        </div>
        <div class="coach-row">
          <span class="coach-ico" aria-hidden="true">
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 8h16M4 12h16M4 16h16" /><path d="m13 9 3 3-3 3" /></svg>
          </span>
          <span><b>三指</b> 横扫切换窗口</span>
        </div>
      </div>
    {/if}

          {#each app.ripples as ripple (ripple.id)}
            <div
              class="ripple"
              class:right={ripple.kind === "right"}
              class:middle={ripple.kind === "middle"}
              style={`left:${ripple.x}px;top:${ripple.y}px`}
            ></div>
          {/each}

          {#if app.finger.show}
            <div class="finger" class:two={app.finger.two} style={`left:${app.finger.x}px;top:${app.finger.y}px`}></div>
          {/if}

          {#if app.padFb}<div class="keyfb show">{app.padFb}</div>{/if}
          {#if app.toastText}<div class="toast show" role="status" aria-live="polite">{app.toastText}</div>{/if}

          {#if app.prefs.scrollRail}
            <div
              class="pad-scroll-rail"
              class:active={app.railActive}
              onpointerdown={railDown}
              onpointermove={railMove}
              onpointerup={railUp}
              onpointercancel={railUp}
              role="slider"
              aria-label="单手上下滚动条"
              aria-valuenow={0}
              tabindex="-1"
            >
              <span class="rail-grip" aria-hidden="true"></span>
            </div>
          {/if}
  </section>


  {#if app.linkDown || app.desktopControlling || app.inputWarning || app.error}
    <div class="notice-stack">
      {#if app.desktopControlling}
        <div class="notice-bar warn" role="status" aria-live="polite">
          <span>桌面端正在控制，可点此取回控制权</span>
          <button type="button" onclick={takeBackControl}>取回控制权</button>
        </div>
      {/if}
      {#if app.linkDown}
        <div
          class="notice-bar warn reconnect"
          role="button"
          tabindex="0"
          onclick={retryNow}
          onkeydown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              retryNow();
            }
          }}
        >
          <span>
            {app.reconnectCountdown > 0
              ? `连接已断开，${app.reconnectCountdown}s 后重试`
              : "正在重新连接…"}
          </span>
          <button type="button" onclick={(event) => { event.stopPropagation(); retryNow(); }}>重试</button>
          <button type="button" onclick={(event) => { event.stopPropagation(); switchComputer(); }}>换电脑</button>
        </div>
      {/if}
      {#if app.inputWarning}
        <div class="notice-bar warn" role="status"><span>{app.inputWarning}</span></div>
      {/if}
      {#if app.error}
        <div class="notice-bar error" role="alert">
          <span>{app.error}</span>
          <button type="button" onclick={() => openSheet("error")}>处理</button>
        </div>
      {/if}
    </div>
  {/if}
