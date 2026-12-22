<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { choose, connectManual } from "../lib/app/connect.js";
  import { scanLan } from "../lib/app/session.js";
  import { takeBackControl } from "../lib/app/input.js";
  import { cancelPairing, resetPairing } from "../lib/app/session.js";
  import { hudMain, hudVars } from "../lib/app/hud.svelte.js";
  import { formatAddress } from "../lib/servers";
</script>

<!-- Pre-session screens: pairing card or computer picker. -->
{#if app.phase === "pairing"}
  <section class="setup">
    <div class="setup-card pairing-card">
      <div class="sas-shield" aria-hidden="true">
        <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
          <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z" />
          <path d="m9 12 2 2 4-4" />
        </svg>
      </div>
      <p class="sas-label">核对电脑端配对安全码</p>
      <p class="sas-code">{app.formattedSas}</p>
      <p class="sas-hint">请确认电脑屏幕上显示的数字与上方完全一致后再点允许；若数字不符请立即取消。</p>
      <button type="button" class="ghost-btn full" onclick={cancelPairing}>取消本次配对</button>
    </div>

    <div class="hud setup-hud" style={`--hud-opacity:${app.hud.opacity}`} aria-hidden="true">
      <p class="hud-main">{hudMain()}</p>
      <p class="hud-vars">{hudVars()}</p>
    </div>
  </section>
{:else}
  <section class="setup">
    <div class="setup-card">
      <div class="setup-head">
        <svg class="setup-logo" viewBox="0 0 1024 1024" aria-hidden="true">
          <rect class="tile" width="1024" height="1024" rx="224" />
          <rect class="outline" x="192" y="144" width="640" height="480" rx="112" fill="none" stroke-width="64" />
          <circle class="eye" cx="512" cy="384" r="92" />
          <rect class="bar" x="352" y="728" width="64" height="104" rx="32" />
          <rect class="bar-accent" x="480" y="664" width="64" height="168" rx="32" />
          <rect class="bar" x="608" y="728" width="64" height="104" rx="32" />
        </svg>
        <div>
          <h1>连接电脑</h1>
          <p class="setup-sub">触控板 · 语音上屏 · 系统音频</p>
        </div>
      </div>

      {#if app.phase === "connecting"}
        <div class="connecting-box">
          <span class="radar-dot"></span>
          <p class="lead">{app.connectingLabel ? `正在连接 ${app.connectingLabel}` : "正在建立加密通道…"}</p>
        </div>
      {:else if app.candidates.length === 0}
        <p class="lead">
          {app.nativeShell
            ? "正在搜寻同一局域网中运行 PalmPad 的电脑…"
            : "首次使用请用手机相机扫描电脑端二维码；或展开下方手动填写地址。"}
        </p>
      {:else}
        <p class="lead">选择下方电脑一键直连。首次连接需在电脑上确认 6 位验证码。</p>
      {/if}

      <div class="server-list">
        {#each app.candidates as candidate (candidate.pk || candidate.fp || candidate.addresses[0]?.host)}
          <button
            type="button"
            class="server-row"
            class:active={app.currentPk === candidate.pk && app.phase === "connecting"}
            disabled={app.phase === "connecting"}
            onclick={() => choose(candidate)}
          >
            <span class="server-ico" aria-hidden="true">
              <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                <rect x="3" y="4" width="18" height="12" rx="2" />
                <path d="M8 20h8M12 16v4" />
              </svg>
            </span>
            <span class="server-info">
              <span class="server-main">
                <span class="server-name">{candidate.name || "PalmPad"}</span>
                {#if candidate.paired}<span class="badge">已配对</span>{/if}
                {#if candidate.reachable}<span class="badge online">在线</span>{/if}
              </span>
              <span class="server-addr">
                {#if candidate.addresses[0]}
                  {candidate.addresses[0].tls ? "https://" : ""}{formatAddress(candidate.addresses[0].host, candidate.addresses[0].port)}
                {:else}
                  未广播地址
                {/if}
                {#if candidate.fp} · {candidate.fp}{/if}
              </span>
            </span>
            <svg class="server-go" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="m9 18 6-6-6-6" />
            </svg>
          </button>
        {/each}
      </div>

      {#if app.nativeShell}
        <div class="scan-actions">
          <button type="button" class="ghost" disabled={app.scanning || app.deepScanning} onclick={() => void scanLan("broadcast")}>
            {app.scanning ? "扫描中…" : "扫描局域网"}
          </button>
          <button type="button" class="ghost" disabled={app.scanning || app.deepScanning} onclick={() => void scanLan("deep")}>
            {app.deepScanning ? "深度扫描中…" : "深度扫描"}
          </button>
        </div>
      {/if}
      {#if app.discoveryNotice}
        <p class="note">{app.discoveryNotice}</p>
      {/if}

      {#if app.error}
        <div class="setup-error">
          <p>{app.error}</p>
          <div class="error-actions">
            {#if app.leaseBlocked}
              <button type="button" class="primary" onclick={takeBackControl}>接管控制权</button>
            {/if}
            {#if app.currentPk || app.knownServers.length > 0}
              <button type="button" class="ghost-btn" onclick={resetPairing}>清除已存配对</button>
            {/if}
          </div>
        </div>
      {/if}

      {#if app.token}
        <button type="button" class="primary" onclick={() => void connectManual()}>立即连接</button>
      {/if}

      {#if !app.token}
        <details class="manual" open={app.candidates.length === 0 && !app.nativeShell}>
          <summary>手动输入电脑地址</summary>
          <div class="field-row">
            <label for="host">电脑 IP 与端口</label>
            <input id="host" bind:value={app.serverHost} placeholder="192.168.1.20:12000 或 https://…:12443" inputmode="url" autocapitalize="off" autocorrect="off" spellcheck="false" />
          </div>
          <div class="field-row">
            <label for="token">配对令牌（可选）</label>
            <input id="token" bind:value={app.manualToken} placeholder="扫码自动填入，手动可留空" autocapitalize="off" autocorrect="off" spellcheck="false" />
          </div>
          <button type="button" class="primary" onclick={() => void connectManual()}>连接</button>
        </details>
      {/if}
    </div>

    <div class="hud setup-hud" style={`--hud-opacity:${app.hud.opacity}`} aria-hidden="true">
      <p class="hud-main">{hudMain()}</p>
      <p class="hud-vars">{hudVars()}</p>
    </div>
  </section>
{/if}
