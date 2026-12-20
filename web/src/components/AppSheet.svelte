<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { takeBackControl } from "../lib/app/input.js";
  import { disconnectSession, resetPairing, retryFromErrorSheet, switchComputer } from "../lib/app/session.js";
  import { closeSheet, savePrefs } from "../lib/app/shell.js";
</script>

<!-- Bottom sheet for session settings and connection errors. -->
{#if app.sheet}
  <div class="scrim show" role="presentation" onclick={closeSheet}></div>
  <div
    class="sheet open"
    role="dialog"
    aria-modal="true"
    aria-label={app.sheet === "session" ? "连接与偏好" : "连接异常"}
    tabindex="-1"
  >
    <div class="grab" aria-hidden="true"></div>
    <header class="sheet-head">
      <h2>{app.sheet === "session" ? "连接与偏好" : "连接异常"}</h2>
      <button type="button" class="icon-btn" onclick={closeSheet} aria-label="关闭">
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
      </button>
    </header>
    <div class="sheet-body">
      {#if app.sheet === "session"}
        <div class="session-card">
          <div class="session-row">
            <span>当前电脑</span>
            <strong>{app.serverName}</strong>
          </div>
          <div class="session-row">
            <span>网络地址</span>
            <strong class="mono">{app.serverHost || "未知"}</strong>
          </div>
          <div class="session-row">
            <span>延迟 / 输入后端</span>
            <strong class="mono">{app.latency !== null ? `${Math.round(app.latency)}ms` : "—"} · {app.inputBackend || "未知"}</strong>
          </div>
        </div>

        <div class="pref-group">
          <div class="pref-row">
            <span>主题外观</span>
            <div class="pref-seg" role="group" aria-label="主题外观">
              <button type="button" class:active={app.prefs.theme === "auto"} onclick={() => savePrefs({ ...app.prefs, theme: "auto" })}>自动</button>
              <button type="button" class:active={app.prefs.theme === "dark"} onclick={() => savePrefs({ ...app.prefs, theme: "dark" })}>深色</button>
              <button type="button" class:active={app.prefs.theme === "light"} onclick={() => savePrefs({ ...app.prefs, theme: "light" })}>浅色</button>
            </div>
          </div>

          <div class="pref-row">
            <span>记录字号</span>
            <div class="pref-seg" role="group" aria-label="发送记录字号">
              <button type="button" class:active={app.prefs.historyFont === "s"} onclick={() => savePrefs({ ...app.prefs, historyFont: "s" })}>小</button>
              <button type="button" class:active={app.prefs.historyFont === "m"} onclick={() => savePrefs({ ...app.prefs, historyFont: "m" })}>标准</button>
              <button type="button" class:active={app.prefs.historyFont === "l"} onclick={() => savePrefs({ ...app.prefs, historyFont: "l" })}>大</button>
            </div>
          </div>

          <label class="pref-switch">
            <div>
              <strong>单手边缘滚动条</strong>
              <span>在触控板右侧显示单指滚屏滑轨</span>
            </div>
            <input
              type="checkbox"
              checked={app.prefs.scrollRail}
              onchange={(e) => savePrefs({ ...app.prefs, scrollRail: e.currentTarget.checked })}
            />
          </label>

          <label class="pref-switch">
            <div>
              <strong>触觉震动反馈</strong>
              <span>轻点、右键和快捷键时触发轻微震动</span>
            </div>
            <input
              type="checkbox"
              checked={app.prefs.haptics}
              onchange={(e) => savePrefs({ ...app.prefs, haptics: e.currentTarget.checked })}
            />
          </label>
        </div>

        <div class="error-actions">
          <button type="button" class="ghost-btn" onclick={disconnectSession}>断开并切换其他电脑</button>
          <button type="button" class="danger-btn" onclick={resetPairing}>清除本机配对信息</button>
        </div>
      {:else}
        <p class="error-copy">{app.error || "连接异常，可以重试或清除配对。"}</p>
        <div class="error-actions">
          {#if app.leaseBlocked}
            <button type="button" class="primary" onclick={takeBackControl}>接管控制权</button>
          {/if}
          {#if app.canRetry}
            <button type="button" class={app.leaseBlocked ? "ghost-btn" : "primary"} onclick={retryFromErrorSheet}>重新连接</button>
          {/if}
          <button type="button" class="ghost-btn" onclick={() => { closeSheet(); switchComputer(); }}>{app.canRetry ? "切换电脑" : "重新扫码 / 输入地址"}</button>
          <button type="button" class="danger-btn" onclick={() => { closeSheet(); resetPairing(); }}>清除配对</button>
        </div>
      {/if}
    </div>
  </div>
{/if}
