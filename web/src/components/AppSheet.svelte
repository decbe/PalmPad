<script lang="ts">
  import { onDestroy, tick } from "svelte";
  import { app } from "../lib/app/state.svelte.js";
  import { takeBackControl } from "../lib/app/input.js";
  import { disconnectSession, resetPairing, retryFromErrorSheet, switchComputer } from "../lib/app/session.js";
  import { ACCENTS, closeSheet, haptic, savePrefs, showCoachAgain } from "../lib/app/shell.js";

  let sheetEl = $state<HTMLElement | undefined>(undefined);
  let previousFocus: HTMLElement | null = null;
  let dragStartY = 0;
  let dragging = $state(false);
  let dragY = $state(0);

  $effect(() => {
    if (!app.sheet) return;
    previousFocus = typeof document !== "undefined" ? (document.activeElement as HTMLElement | null) : null;
    void tick().then(() => sheetEl?.focus({ preventScroll: true }));
  });

  onDestroy(() => {
    previousFocus?.focus?.({ preventScroll: true });
  });

  function onKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && app.sheet) {
      event.preventDefault();
      closeSheet();
    }
  }

  function onGrabDown(event: PointerEvent) {
    dragging = true;
    dragStartY = event.clientY;
    dragY = 0;
    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
  }

  function onGrabMove(event: PointerEvent) {
    if (!dragging) return;
    dragY = Math.max(0, event.clientY - dragStartY);
  }

  function onGrabUp() {
    if (!dragging) return;
    dragging = false;
    if (dragY > 90) closeSheet();
    dragY = 0;
  }

  function latencyCopy(ms: number | null): { text: string; tone: "ok" | "warn" | "bad" | "none" } {
    if (ms === null) return { text: "—", tone: "none" };
    const rounded = Math.round(ms);
    if (rounded <= 30) return { text: `${rounded} ms · 极佳`, tone: "ok" };
    if (rounded <= 90) return { text: `${rounded} ms · 良好`, tone: "ok" };
    if (rounded <= 180) return { text: `${rounded} ms · 一般`, tone: "warn" };
    return { text: `${rounded} ms · 较慢`, tone: "bad" };
  }

  function backendCopy(): string {
    const raw = (app.inputBackend || "").toLowerCase();
    if (!raw) return "自动选择";
    if (raw.includes("uinput")) return "系统级输入注入";
    if (raw.includes("x11")) return "X11 原生输入";
    if (raw.includes("wayland")) return "Wayland 输入";
    if (raw.includes("windows") || raw.includes("sendinput")) return "Windows 原生输入";
    if (raw.includes("mac") || raw.includes("cg")) return "macOS 原生输入";
    return "系统原生输入";
  }

  const latency = $derived(latencyCopy(app.latency));
</script>

<svelte:window onkeydown={onKeydown} />

<!-- Bottom sheet for session settings and connection errors. -->
{#if app.sheet}
  <div class="scrim show" role="presentation" onclick={closeSheet}></div>
  <div
    bind:this={sheetEl}
    class="sheet open"
    class:dragging
    style={dragY > 0 ? `transform:translateY(${dragY}px);transition:none` : undefined}
    role="dialog"
    aria-modal="true"
    aria-label={app.sheet === "session" ? "连接与偏好" : "连接异常"}
    tabindex="-1"
  >
    <div
      class="grab"
      role="button"
      tabindex="-1"
      aria-label="向下拖动关闭"
      onpointerdown={onGrabDown}
      onpointermove={onGrabMove}
      onpointerup={onGrabUp}
      onpointercancel={onGrabUp}
    ></div>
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
            <span>连接延迟</span>
            <strong class="latency-value {latency.tone}">
              <span class="status-dot {latency.tone}" aria-hidden="true"></span>
              {latency.text}
            </strong>
          </div>
          <details class="session-detail">
            <summary>连接详情</summary>
            <div class="session-row">
              <span>网络地址</span>
              <strong class="mono">{app.serverHost || "未知"}</strong>
            </div>
            <div class="session-row">
              <span>输入方式</span>
              <strong>{backendCopy()}</strong>
            </div>
          </details>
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

          <div class="pref-row palette-pref">
            <span>主题配色</span>
            <div class="palette-row" role="radiogroup" aria-label="主题配色">
              {#each ACCENTS as option (option.id)}
                <button
                  type="button"
                  class="palette-swatch"
                  class:active={app.prefs.accent === option.id}
                  role="radio"
                  aria-checked={app.prefs.accent === option.id}
                  aria-label={`${option.label} · ${option.hint}`}
                  title={`${option.label} · ${option.hint}`}
                  onclick={() => {
                    haptic(4);
                    savePrefs({ ...app.prefs, accent: option.id, followPcAccent: false });
                  }}
                >
                  <span class="swatch-dot" style={`--swatch-light:${option.light};--swatch-dark:${option.dark}`}></span>
                </button>
              {/each}
            </div>
          </div>

          <label class="pref-switch">
            <div>
              <strong>跟随电脑配色</strong>
              <span>连接后自动采用电脑端的浅深外观与强调色</span>
            </div>
            <input
              type="checkbox"
              checked={app.prefs.followPcAccent}
              onchange={(e) => { haptic(5); savePrefs({ ...app.prefs, followPcAccent: e.currentTarget.checked }); }}
            />
          </label>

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

          <label class="pref-switch">
            <div>
              <strong>显示详细遥测</strong>
              <span>在触控板上显示帧数、速度与覆盖层等调试数据</span>
            </div>
            <input
              type="checkbox"
              checked={app.prefs.detailedTelemetry}
              onchange={(e) => savePrefs({ ...app.prefs, detailedTelemetry: e.currentTarget.checked })}
            />
          </label>

          <button
            type="button"
            class="pref-link-row"
            onclick={() => {
              haptic(5);
              closeSheet();
              showCoachAgain();
            }}
          >
            <span>
              <strong>重新查看手势引导</strong>
              <span>单指、双指与三指手势的图示说明</span>
            </span>
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9 18 6-6-6-6" /></svg>
          </button>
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
