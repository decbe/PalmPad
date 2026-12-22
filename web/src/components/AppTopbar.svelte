<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { toggleAudio, toggleMic, toggleVideo } from "../lib/app/rtcMedia.js";
  import { haptic, openSheet, toggleFullscreen, toggleMagnifier } from "../lib/app/shell.js";
  import { micToggleTitle } from "../lib/micSession";
</script>

<!-- Phone top bar: connection pill and quick actions. -->
<header class="topbar">
  {#if app.sessionActive}
    <button
      type="button"
      class="top-pill"
      class:ok={app.connectionToneValue === "ok"}
      class:warn={app.connectionToneValue === "warn"}
      class:danger={app.connectionToneValue === "danger"}
      class:down={app.linkDown}
      onclick={() => openSheet("session")}
      aria-label={app.linkDown ? "连接已断开，正在重连" : "当前连接与偏好设置"}
    >
      <span
        class="dot"
        class:ok={app.connectionToneValue === "ok"}
        class:warn={app.connectionToneValue === "warn"}
        class:danger={app.connectionToneValue === "danger"}
      ></span>
      <strong class="conn-name">{app.serverName}</strong>
      {#if app.linkDown}
        <span class="history-sub">重连中…</span>
      {/if}
      <svg class="conn-chev" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m6 9 6 6 6-6" />
      </svg>
    </button>
    <div class="top-actions">
      {#if app.rtcStatus?.video === true || app.videoOpen}
        <button
          type="button"
          class="icon-btn video-toggle"
          class:on={app.videoOpen}
          onclick={() => void toggleVideo()}
          disabled={app.linkDown && !app.videoOpen}
          aria-pressed={app.videoOpen}
          aria-label={app.videoOpen ? "关闭屏幕画面" : "查看屏幕画面"}
          title={app.videoOpen ? "关闭屏幕画面" : "查看屏幕画面"}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="3" y="4" width="18" height="12.5" rx="2.2" />
            <path d="M8.5 20h7M12 16.5V20" />
          </svg>
        </button>
      {/if}
      {#if app.videoOpen}
        <button
          type="button"
          class="icon-btn magnifier"
          class:on={app.magnifierOn}
          aria-pressed={app.magnifierOn}
          onclick={toggleMagnifier}
          aria-label={app.magnifierOn ? "关闭放大镜" : "开启放大镜"}
          title={app.magnifierOn ? "关闭放大镜" : "开启放大镜"}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="11" cy="11" r="6.5" />
            <path d="m16 16 4.5 4.5" />
            <path d="M11 8.2v5.6M8.2 11h5.6" />
          </svg>
        </button>
      {/if}
      {#if app.rtcStatus?.mic === true}
        <button
          type="button"
          class="icon-btn mic-toggle"
          class:on={app.micState === "on" || app.micState === "starting"}
          class:busy={app.micState === "starting"}
          class:error={app.micState === "error"}
          onclick={toggleMic}
          disabled={app.linkDown && app.micState !== "on"}
          aria-pressed={app.micState === "on"}
          aria-label={micToggleTitle(app.micState, app.micDetail)}
          title={micToggleTitle(app.micState, app.micDetail)}
        >
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="9" y="3" width="6" height="11" rx="3" />
            <path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M8.5 21h7" />
          </svg>
        </button>
      {/if}
      <button
        type="button"
        class="icon-btn audio-toggle"
        class:on={app.audioStatus !== "off"}
        class:busy={app.audioStatus === "starting"}
        onclick={toggleAudio}
        disabled={app.linkDown}
        aria-pressed={app.audioStatus !== "off"}
        aria-label={app.audioStatus !== "off" ? "关闭电脑声音" : "打开电脑声音"}
        title={app.audioStatus !== "off"
          ? `关闭电脑声音${app.audioTransport === "rtc" ? "（WebRTC）" : app.audioTransport === "ws" ? "（WebSocket）" : ""}`
          : "打开电脑声音"}
      >
        {#if app.audioStatus !== "off"}
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z" />
            <path d="M15.2 9.2a4 4 0 0 1 0 5.6M18 6.6a7.6 7.6 0 0 1 0 10.8" />
          </svg>
        {:else}
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z" />
            <path d="m16 9.5 5 5M21 9.5l-5 5" />
          </svg>
        {/if}
      </button>
      {#if app.fullscreenSupported}
        <button
          type="button"
          class="icon-btn"
          onclick={() => void toggleFullscreen()}
          aria-label={app.isFullscreen ? "退出全屏" : "进入全屏"}
          title={app.isFullscreen ? "退出全屏" : "进入全屏"}
        >
          {#if app.isFullscreen}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" />
            </svg>
          {:else}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />
            </svg>
          {/if}
        </button>
      {/if}
      <button
        type="button"
        class="icon-btn"
        onclick={() => { haptic(6); app.composerPanel = null; app.appsOpen = true; }}
        aria-label="电脑上的应用"
        title="电脑上的应用"
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <rect x="4" y="4" width="5.4" height="5.4" rx="1.6" />
          <rect x="14.6" y="4" width="5.4" height="5.4" rx="1.6" />
          <rect x="4" y="14.6" width="5.4" height="5.4" rx="1.6" />
          <rect x="14.6" y="14.6" width="5.4" height="5.4" rx="1.6" />
        </svg>
      </button>
    </div>
  {:else}
    <div
      class="top-pill"
      class:idle={app.connectionToneValue === "idle"}
      class:danger={app.connectionToneValue === "danger"}
      style="pointer-events:none"
    >
      <span
        class="dot"
        class:idle={app.connectionToneValue === "idle"}
        class:danger={app.connectionToneValue === "danger"}
      ></span>
      <strong class="conn-name">PalmPad</strong>
      <span class="history-sub">{app.status}</span>
    </div>
  {/if}
</header>
