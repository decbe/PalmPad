<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { toggleAudio, toggleMic, toggleVideo } from "../lib/app/rtcMedia.js";
  import { haptic, openSheet, toggleFullscreen, toggleMagnifier } from "../lib/app/shell.js";
  import { micToggleTitle } from "../lib/micSession";

  let moreOpen = $state(false);

  const micActive = $derived(app.micState === "on" || app.micState === "starting");
  const videoActive = $derived(app.rtcStatus?.video === true || app.videoOpen);
  const audioActive = $derived(app.audioStatus !== "off");
  const streamCount = $derived(
    [micActive, app.videoOpen, audioActive].filter(Boolean).length,
  );

  function openMore() {
    haptic(5);
    moreOpen = !moreOpen;
  }

  function runAndClose(action: () => void) {
    moreOpen = false;
    action();
  }
</script>

<!-- Phone top bar: connection pill, at most four quick actions and overflow. -->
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
      {#if streamCount > 0 && !app.linkDown}
        <span class="stream-dots" aria-label={`${streamCount} 项媒体传输中`}>
          {#if app.rtcStatus?.video === true || app.videoOpen}<span class="stream-dot video"></span>{/if}
          {#if micActive}<span class="stream-dot mic"></span>{/if}
          {#if audioActive}<span class="stream-dot audio"></span>{/if}
        </span>
      {/if}
      {#if app.linkDown}
        <span class="history-sub">
          {app.reconnectCountdown > 0 ? `重连中 (${app.reconnectCountdown}s)` : "重连中…"}
        </span>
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
      <button
        type="button"
        class="icon-btn"
        onclick={() => { haptic(6); moreOpen = false; app.composerPanel = null; app.appsOpen = true; }}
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
      <button
        type="button"
        class="icon-btn"
        class:on={moreOpen}
        aria-label="更多操作"
        aria-expanded={moreOpen}
        aria-haspopup="menu"
        title="更多操作"
        onclick={openMore}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
          <circle cx="5" cy="12" r="1.8" />
          <circle cx="12" cy="12" r="1.8" />
          <circle cx="19" cy="12" r="1.8" />
        </svg>
      </button>
    </div>
    {#if moreOpen}
      <div class="top-more-backdrop" role="presentation" onclick={() => (moreOpen = false)}></div>
      <div class="top-more-menu" role="menu" aria-label="更多操作">
        {#if app.rtcStatus?.mic === true}
          <button
            type="button"
            class="top-more-row"
            class:active={micActive}
            role="menuitemcheckbox"
            aria-checked={micActive}
            disabled={app.linkDown && app.micState !== "on"}
            onclick={() => runAndClose(() => void toggleMic())}
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="9" y="3" width="6" height="11" rx="3" />
              <path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M8.5 21h7" />
            </svg>
            <span class="top-more-label">
              <strong>{micActive ? "关闭手机麦克风" : "开启手机麦克风"}</strong>
              <span>{micActive ? "语音正从手机传向电脑" : "把手机当作电脑麦克风"}</span>
            </span>
          </button>
        {/if}
        {#if app.videoOpen}
          <button
            type="button"
            class="top-more-row"
            class:active={app.magnifierOn}
            role="menuitemcheckbox"
            aria-checked={app.magnifierOn}
            onclick={() => runAndClose(toggleMagnifier)}
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <circle cx="11" cy="11" r="6.5" />
              <path d="m16 16 4.5 4.5" />
              <path d="M11 8.2v5.6M8.2 11h5.6" />
            </svg>
            <span class="top-more-label">
              <strong>{app.magnifierOn ? "关闭放大镜" : "开启放大镜"}</strong>
              <span>放大屏幕鼠标周围的细节</span>
            </span>
          </button>
        {/if}
        {#if app.fullscreenSupported}
          <button
            type="button"
            class="top-more-row"
            role="menuitem"
            onclick={() => runAndClose(() => void toggleFullscreen())}
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              {#if app.isFullscreen}
                <path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5" />
              {:else}
                <path d="M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5" />
              {/if}
            </svg>
            <span class="top-more-label">
              <strong>{app.isFullscreen ? "退出全屏" : "进入全屏"}</strong>
              <span>隐藏浏览器地址栏，扩大触控板</span>
            </span>
          </button>
        {/if}
        <button
          type="button"
          class="top-more-row"
          role="menuitem"
          onclick={() => runAndClose(() => openSheet("session"))}
        >
          <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.7 1.7 0 0 0 .3 1.9l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.9-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.9 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.9.3h.1a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.9-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.9v.1a1.7 1.7 0 0 0 1.5 1h.1a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z" />
          </svg>
          <span class="top-more-label">
            <strong>连接与偏好</strong>
            <span>主题、配色与连接详情</span>
          </span>
        </button>
      </div>
    {/if}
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
