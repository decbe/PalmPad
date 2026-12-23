<script lang="ts">
  import {
    ACTION_KEYS,
    COMBOS,
    EDGE_KEYS,
    MOD_KEYS,
    keyLabel,
    type ComboKey,
    type ModifierName,
  } from "../lib/keyboard";
  import {
    MAX_SHORTCUTS,
    formatShortcut,
    type ShortcutBinding,
  } from "../lib/shortcuts";

  interface Props {
    ctrl: boolean;
    alt: boolean;
    shift: boolean;
    /** Phone-local list, editable from the phone. */
    shortcuts: ShortcutBinding[];
    /** PC-configured list, read-only on the phone. */
    computerShortcuts: ShortcutBinding[];
    onToggleMod: (key: ModifierName) => void;
    onPress: (key: string) => void;
    onCombo: (combo: ComboKey) => void;
    onShortcut: (binding: ShortcutBinding) => void;
    onEditShortcuts: () => void;
    onClose: () => void;
  }

  let {
    ctrl,
    alt,
    shift,
    shortcuts,
    computerShortcuts,
    onToggleMod,
    onPress,
    onCombo,
    onShortcut,
    onEditShortcuts,
    onClose,
  }: Props = $props();

  function pressed(key: ModifierName): boolean {
    if (key === "ctrl") return ctrl;
    if (key === "alt") return alt;
    return shift;
  }

  const stickyLabel = $derived(
    [ctrl ? "Ctrl" : "", alt ? "Alt" : "", shift ? "Shift" : ""].filter(Boolean).join(" + "),
  );

  const repeaters = new Map<string, { delay: ReturnType<typeof setTimeout> | null; interval: ReturnType<typeof setInterval> | null }>();

  function repeatable(key: string): boolean {
    return key === "backspace" || key === "delete" || key === "up" || key === "down" || key === "left" || key === "right";
  }

  function startRepeat(key: string, event: PointerEvent): void {
    if (!repeatable(key)) return;
    event.preventDefault();
    onPress(key);
    const state = { delay: null as ReturnType<typeof setTimeout> | null, interval: null as ReturnType<typeof setInterval> | null };
    state.delay = setTimeout(() => {
      state.interval = setInterval(() => onPress(key), 60);
    }, 400);
    repeaters.set(key, state);
  }

  function stopRepeat(key: string): void {
    const state = repeaters.get(key);
    if (!state) return;
    if (state.delay) clearTimeout(state.delay);
    if (state.interval) clearInterval(state.interval);
    repeaters.delete(key);
  }
</script>

<section class="drawer" aria-label="屏幕键盘">
  <div class="drawer-head">
    <span class="drawer-grab" aria-hidden="true"></span>
    <span class="drawer-title">键盘{#if stickyLabel}<small class="kb-sticky-note">已粘滞 {stickyLabel}</small>{/if}</span>
    <button type="button" class="drawer-close" onclick={onClose} aria-label="收起键盘">
      <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="m6 9 6 6 6-6" />
      </svg>
    </button>
  </div>

  <div class="drawer-body">
    <div class="kb-row">
      {#each MOD_KEYS as mod (mod.key)}
        <button
          type="button"
          class="kb-key mod"
          class:active={pressed(mod.key)}
          aria-pressed={pressed(mod.key)}
          onclick={() => onToggleMod(mod.key)}
        >
          {mod.label}
        </button>
      {/each}
      {#each EDGE_KEYS as key (key)}
        <button
          type="button"
          class="kb-key"
          aria-label={keyLabel(key)}
          onpointerdown={(event) => {
            if (repeatable(key)) startRepeat(key, event);
            else onPress(key);
          }}
          onpointerup={() => stopRepeat(key)}
          onpointercancel={() => stopRepeat(key)}
          onpointerleave={() => stopRepeat(key)}
        >
          {keyLabel(key)}
        </button>
      {/each}
    </div>

    <div class="kb-row">
      {#each ACTION_KEYS as key (key)}
        <button
          type="button"
          class="kb-key"
          aria-label={keyLabel(key)}
          onpointerdown={(event) => {
            if (repeatable(key)) startRepeat(key, event);
            else onPress(key);
          }}
          onpointerup={() => stopRepeat(key)}
          onpointercancel={() => stopRepeat(key)}
          onpointerleave={() => stopRepeat(key)}
        >
          {#if key === "backspace"}
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M20 6H9.8a2 2 0 0 0-1.5.7l-3.6 4.6a1 1 0 0 0 0 1.4l3.6 4.6a2 2 0 0 0 1.5.7H20a1.5 1.5 0 0 0 1.5-1.5v-9A1.5 1.5 0 0 0 20 6Z" />
              <path d="m12.6 9.8 4.4 4.4M17 9.8l-4.4 4.4" />
            </svg>
          {:else}
            {keyLabel(key)}
          {/if}
        </button>
      {/each}
    </div>

    <div class="kb-row combos">
      {#each COMBOS as combo (combo.keyLabel)}
        <button
          type="button"
          class="kb-key combo"
          aria-label={`${combo.modLabel} + ${combo.keyLabel}`}
          onclick={() => onCombo(combo)}
        >
          <span>{combo.modLabel}</span>
          <b>{combo.keyLabel}</b>
        </button>
      {/each}
    </div>

    <div class="kb-custom-area" aria-label="自定义快捷键">
      {#if computerShortcuts.length > 0}
        <div class="kb-custom-head">
          <span>来自电脑</span>
          <small>只读</small>
        </div>
        <div class="kb-row custom computer" aria-label="来自电脑的快捷键">
          {#each computerShortcuts as binding (binding.id)}
            <button
              type="button"
              class="kb-key custom-key computer-key"
              aria-label={binding.label ?? formatShortcut(binding)}
              title={formatShortcut(binding)}
              onclick={() => onShortcut(binding)}
            >
              <span class="kb-pc-badge" aria-hidden="true" title="来自电脑，只读">
                <svg width="9" height="9" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
                  <rect x="3" y="4" width="18" height="12" rx="2" />
                  <path d="M8 20h8M12 16v4" />
                </svg>
              </span>
              {#if binding.label}
                <b>{binding.label}</b>
                <span>{formatShortcut(binding)}</span>
              {:else}
                <b>{formatShortcut(binding)}</b>
              {/if}
            </button>
          {/each}
        </div>
      {/if}

      <div class="kb-custom-head">
        <span>本机快捷键</span>
        <small>{shortcuts.length}/{MAX_SHORTCUTS}</small>
      </div>
      <div
        class="kb-row custom local"
        class:empty={shortcuts.length === 0}
        aria-label="本机自定义快捷键"
      >
        {#each shortcuts as binding (binding.id)}
          <button
            type="button"
            class="kb-key custom-key"
            aria-label={binding.label ?? formatShortcut(binding)}
            title={formatShortcut(binding)}
            onclick={() => onShortcut(binding)}
          >
            {#if binding.label}
              <b>{binding.label}</b>
              <span>{formatShortcut(binding)}</span>
            {:else}
              <b>{formatShortcut(binding)}</b>
            {/if}
          </button>
        {/each}
        {#if shortcuts.length === 0}
          <button
            type="button"
            class="kb-key custom-edit"
            aria-label="添加自定义快捷键"
            onclick={onEditShortcuts}
          >
            <span>＋</span>
            <b>自定义快捷键</b>
          </button>
        {:else}
          <button
            type="button"
            class="kb-key custom-edit"
            aria-label="编辑自定义快捷键"
            onclick={onEditShortcuts}
          >
            <span>＋</span>
            <b>自定义</b>
          </button>
        {/if}
      </div>
    </div>
  </div>
</section>
