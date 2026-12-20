<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { padCancel, padDown, padMove, padUp, railDown, railMove, railUp, setMagnifierResizing, takeBackControl } from "../lib/app/input.js";
  import { retryNow, switchComputer } from "../lib/app/session.js";
  import { openSheet, savePrefs } from "../lib/app/shell.js";
  import { hudFields } from "../lib/app/hud.svelte.js";
  import VideoViewer from "./VideoViewer.svelte";
  import HistoryStrip from "./HistoryStrip.svelte";
</script>

<!-- Trackpad, video, ambient history and the notice stack. -->
  <section
    class="pad"
    class:touched={app.padTouched}
    class:drag-locked={app.dragLocked}
    class:has-rail={app.prefs.scrollRail}
    class:video-open={app.videoOpen}
    bind:this={app.padEl}
    onpointerdown={padDown}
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

    {#if app.hud.mode === "watermark"}
      <div class="hud-panel" style={`--hud-opacity:${app.hud.opacity}`} aria-hidden="true">
        <dl>
          {#each hudFields() as field (field.label)}
            <div class="hud-field">
              <dt>{field.label}</dt>
              <dd>{field.value}</dd>
            </div>
          {/each}
        </dl>
      </div>
    {/if}

    {#if app.coach}
      <div class="pad-coach">
        单指移动 · 轻点左键 · 长按右键<br />双指滚屏/缩放 · 三指横扫切窗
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
        <div class="notice-bar warn reconnect" role="status">
          <span>
            {app.reconnectCountdown > 0
              ? `连接已断开，${app.reconnectCountdown}s 后重试`
              : "正在重新连接…"}
          </span>
          <button type="button" onclick={retryNow}>重试</button>
          <button type="button" onclick={switchComputer}>换电脑</button>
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
