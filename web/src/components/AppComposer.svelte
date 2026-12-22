<script lang="ts">
  import { app } from "../lib/app/state.svelte.js";
  import { cancelUpload, clearDraft, dismissUpload, onComposerFocus, onComposerKeydown, onFilesPicked, onInput, openHistoryFromComposer, pickFiles, sendFromComposer, toggleDictation, toggleKeyboard } from "../lib/app/composer.js";
  import { inputBlocked, press, pressCombo, pressShortcut, toggleDrag } from "../lib/app/input.js";
  import { haptic } from "../lib/app/shell.js";
  import KeyboardDrawer from "./KeyboardDrawer.svelte";
  import { uploadPercent } from "../lib/upload";
</script>

<!-- Floating composer card with toolbar, uploads and on-screen keyboard. -->
  <div class="composer-shell" class:kb-open={app.kbInset > 0} bind:clientHeight={app.composerH}>
    <!-- Floating controls above the card: history on the left; drag and
         keyboard on the right. They sit on the canvas, not inside the card. -->
    <div class="composer-toolbar">
      <button
        type="button"
        class="composer-tool history"
        onclick={openHistoryFromComposer}
        aria-label="会话记录"
        title="会话记录"
      >
        <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M3 12a9 9 0 1 0 3-6.7" />
          <path d="M3 4v5h5" />
          <path d="M12 8v4.5l3 1.8" />
        </svg>
        <span>记录</span>
      </button>

      <div class="composer-tools" role="group" aria-label="输入辅助">
        <button
          type="button"
          class="composer-tool icon drag"
          class:on={app.dragLocked}
          aria-pressed={app.dragLocked}
          onclick={toggleDrag}
          aria-label={app.dragLocked ? "结束拖拽" : "开启拖拽"}
          title={app.dragLocked ? "结束拖拽" : "开启拖拽"}
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M18 11V6a2 2 0 0 0-4 0v5" />
            <path d="M14 10V4a2 2 0 0 0-4 0v7" />
            <path d="M10 10.5V6a2 2 0 0 0-4 0v8" />
            <path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15" />
          </svg>
        </button>
        <button
          type="button"
          class="composer-tool icon kbd"
          class:on={app.composerPanel === "keyboard"}
          aria-expanded={app.composerPanel === "keyboard"}
          aria-controls="composerKeyboard"
          onclick={toggleKeyboard}
          aria-label="屏幕键盘"
          title="屏幕键盘"
        >
          <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2.5" y="6" width="19" height="12" rx="2.6" />
            <path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M6 13.5h.01M10 13.5h.01M14 13.5h.01M18 13.5h.01M8 16.4h8" />
          </svg>
        </button>
      </div>
    </div>

    <section
      class="composer-card"
      class:keyboard-open={app.composerPanel === "keyboard"}
      aria-label="输入文字"
    >
      {#if app.uploads.length > 0}
        <div class="composer-uploads" aria-label="待发送附件">
          {#each app.uploads as item (item.id)}
            <div
              class="upload-item"
              class:done={item.status === "done"}
              class:failed={item.status === "failed"}
              title={item.detail ?? item.name}
            >
              <span class="upload-icon" aria-hidden="true">
                {#if item.kind === "image"}
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                    <rect x="3" y="5" width="18" height="14" rx="2.5" />
                    <circle cx="8.5" cy="10" r="1.4" />
                    <path d="m4 17 5-4.5 3.5 3 2.5-2 5 4" />
                  </svg>
                {:else}
                  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z" />
                    <path d="M14 3v5h5M9 13h6M9 17h4" />
                  </svg>
                {/if}
              </span>
              <span class="upload-name">{item.name}</span>
              <span class="upload-state">
                {#if item.status === "queued"}
                  等待
                {:else if item.status === "uploading"}
                  {uploadPercent(item.sent, item.total)}%
                {:else if item.status === "done"}
                  已上传
                {:else}
                  失败
                {/if}
              </span>
              {#if item.status === "uploading" || item.status === "queued"}
                <button
                  type="button"
                  class="upload-cancel"
                  onclick={() => cancelUpload(item.id)}
                  aria-label={`取消上传 ${item.name}`}
                  title="取消上传"
                >
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <path d="M18 6 6 18M6 6l12 12" />
                  </svg>
                </button>
              {:else}
                <button
                  type="button"
                  class="upload-cancel"
                  onclick={() => dismissUpload(item.id)}
                  aria-label={`移除 ${item.name}`}
                  title="移除"
                >
                  <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <path d="M18 6 6 18M6 6l12 12" />
                  </svg>
                </button>
              {/if}
              {#if item.status === "uploading" || item.status === "queued"}
                <span
                  class="upload-progress"
                  style={`width:${uploadPercent(item.sent, item.total)}%`}
                  aria-hidden="true"
                ></span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}

      {#if app.dictationState !== "idle"}
        <div class="asr-status" role="status" aria-live="polite">
          {#if app.dictationState === "recording"}
            <span class="asr-dot" aria-hidden="true"></span>
            <span>正在聆听… 点按麦克风结束</span>
          {:else if app.dictationState === "transcribing"}
            <span class="asr-spinner" aria-hidden="true"></span>
            <span>正在识别…</span>
          {:else}
            <span class="asr-spinner" aria-hidden="true"></span>
            <span>准备麦克风…</span>
          {/if}
        </div>
      {/if}

      <div class="composer-input">
        {#if app.previewActive}
          <span class="preview-pulse" title="正在同步至电脑浮窗"></span>
        {/if}
        <textarea
          bind:this={app.textareaEl}
          bind:value={app.text}
          oninput={onInput}
          onfocus={onComposerFocus}
          onkeydown={onComposerKeydown}
          placeholder="随心输入"
          rows="1"
          enterkeyhint="send"
          aria-label="输入内容"
        ></textarea>
        {#if app.text.length > 0}
          <button type="button" class="clear-btn" onclick={clearDraft} aria-label="清空草稿">
            <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M18 6 6 18M6 6l12 12" />
            </svg>
          </button>
        {/if}
      </div>

      <div class="composer-row">
        <button
          type="button"
          class="composer-circle plus"
          disabled={!app.connected}
          onclick={pickFiles}
          aria-label="添加附件"
          title={app.attachLimits.available
            ? "添加图片 / 视频 / 文件"
            : (app.attachLimits.detail ?? "当前电脑未启用附件")}
        >
          <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true">
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>

        <button
          type="button"
          class="composer-circle mic"
          class:recording={app.dictationState === "recording"}
          class:transcribing={app.dictationState === "transcribing" || app.dictationState === "starting"}
          class:on={app.dictationState !== "idle"}
          disabled={!app.connected}
          onclick={toggleDictation}
          aria-label={app.dictationState === "idle"
            ? "语音输入"
            : app.dictationState === "recording"
              ? "停止录音并识别"
              : app.dictationState === "transcribing"
                ? "取消识别"
                : "取消录音准备"}
          title={app.asrButtonTitle}
        >
          {#if app.dictationState === "recording"}
            <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
              <rect x="6" y="6" width="12" height="12" rx="2.5" />
            </svg>
          {:else if app.dictationState === "transcribing" || app.dictationState === "starting"}
            <span class="asr-inline-spinner" aria-hidden="true"></span>
          {:else}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <rect x="9" y="3" width="6" height="11" rx="3" />
              <path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3M9 21h6" />
            </svg>
          {/if}
        </button>

        <div class="composer-actions" role="group" aria-label="编辑与发送">
          <button
            type="button"
            class="composer-circle"
            onclick={() => press("backspace")}
            aria-label="退格"
            title="退格（电脑）"
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M20 6H9.8a2 2 0 0 0-1.5.7l-3.6 4.6a1 1 0 0 0 0 1.4l3.6 4.6a2 2 0 0 0 1.5.7H20a1.5 1.5 0 0 0 1.5-1.5v-9A1.5 1.5 0 0 0 20 6Z" />
              <path d="m12.6 9.8 4.4 4.4M17 9.8l-4.4 4.4" />
            </svg>
          </button>
          <button
            type="button"
            class="composer-circle"
            onclick={() => press("enter")}
            aria-label="回车"
            title="回车（电脑）"
          >
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M20 5v7.5a3 3 0 0 1-3 3H5" />
              <path d="m9 11.5-4 4 4 4" />
            </svg>
          </button>
          <button
            type="button"
            class="composer-circle send"
            disabled={app.submitBusy ||
              !app.connected ||
              (app.text.trim().length === 0 && app.uploads.length === 0) ||
              app.uploadsPending}
            onclick={sendFromComposer}
            aria-label="发送"
            title="发送"
          >
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M12 19V5M5.5 11.5 12 5l6.5 6.5" />
            </svg>
          </button>
        </div>
      </div>

      {#if app.composerPanel === "keyboard"}
        <div class="composer-panel keyboard" id="composerKeyboard">
          <KeyboardDrawer
            ctrl={app.ctrl}
            alt={app.alt}
            shift={app.shift}
            shortcuts={app.shortcuts}
            computerShortcuts={app.pcShortcuts}
            onToggleMod={(key) => {
              if (inputBlocked()) {
                app.ctrl = false;
                app.alt = false;
                app.shift = false;
                return;
              }
              haptic(5);
              if (key === "ctrl") app.ctrl = !app.ctrl;
              else if (key === "alt") app.alt = !app.alt;
              else app.shift = !app.shift;
            }}
            onPress={press}
            onCombo={pressCombo}
            onShortcut={pressShortcut}
            onEditShortcuts={() => {
              haptic(5);
              app.shortcutsOpen = true;
            }}
            onClose={() => {
              haptic(5);
              app.composerPanel = null;
            }}
          />
        </div>
      {/if}
    </section>

    <input
      bind:this={app.fileInputEl}
      class="file-input"
      type="file"
      multiple
      tabindex="-1"
      aria-hidden="true"
      onchange={onFilesPicked}
    />
  </div>
