<script lang="ts">
  import { onDestroy, untrack } from "svelte";
  import {
    MAX_LABEL_LENGTH,
    MAX_SHORTCUTS,
    SHORTCUT_KEY_GROUPS,
    SHORTCUT_MODIFIERS,
    formatShortcut,
    isShortcutKey,
    nextShortcutId,
    normalizeShortcutMods,
    sanitizeShortcutLabel,
    type ShortcutBinding,
    type ShortcutModifierName,
    type ShortcutModifiers,
  } from "../lib/shortcuts";

  interface Props {
    shortcuts: ShortcutBinding[];
    onSave: (shortcuts: ShortcutBinding[]) => void;
    onClose: () => void;
  }

  let { shortcuts, onSave, onClose }: Props = $props();

  interface EditForm {
    index: number | null;
    id: string;
    label: string;
    key: string;
    mods: ShortcutModifiers;
  }

  interface Template {
    label: string;
    key: string;
    mods: ShortcutModifiers;
  }

  const TEMPLATES: Template[] = [
    { label: "终端新标签", key: "t", mods: { ctrl: true, alt: false, shift: true, meta: false } },
    { label: "关闭窗口", key: "f4", mods: { ctrl: false, alt: true, shift: false, meta: false } },
    { label: "关闭标签", key: "w", mods: { ctrl: true, alt: false, shift: false, meta: false } },
    { label: "显示桌面", key: "d", mods: { ctrl: false, alt: false, shift: false, meta: true } },
    { label: "页内查找", key: "f", mods: { ctrl: true, alt: false, shift: false, meta: false } },
  ];

  // The sheet is mounted per open; snapshot the local list once as its draft.
  let draft = $state<ShortcutBinding[]>(
    untrack(() => shortcuts.map((item) => ({ ...item, mods: { ...item.mods } }))),
  );
  let form = $state<EditForm | null>(null);
  let activeGroup = $state(0);
  let formError = $state("");
  let undoSnapshot = $state<ShortcutBinding[] | null>(null);
  let undoTimer: ReturnType<typeof setTimeout> | null = null;

  const canConfirm = $derived(form !== null && isShortcutKey(form.key));
  const preview = $derived(
    form && isShortcutKey(form.key)
      ? formatShortcut({ key: form.key, mods: form.mods })
      : "",
  );
  const previewKeys = $derived(preview ? preview.split(" + ") : []);

  onDestroy(() => {
    if (undoTimer) clearTimeout(undoTimer);
  });

  function startAdd(): void {
    if (draft.length >= MAX_SHORTCUTS) return;
    activeGroup = 0;
    formError = "";
    form = {
      index: null,
      id: nextShortcutId(draft.map((item) => item.id)),
      label: "",
      key: "",
      mods: { ctrl: true, alt: false, shift: false, meta: false },
    };
  }

  function startEdit(index: number): void {
    const item = draft[index];
    if (!item) return;
    const groupIndex = SHORTCUT_KEY_GROUPS.findIndex((group) =>
      group.keys.some((option) => option.key === item.key),
    );
    activeGroup = Math.max(0, groupIndex);
    formError = "";
    form = {
      index,
      id: item.id,
      label: item.label ?? "",
      key: item.key,
      mods: { ...item.mods },
    };
  }

  function toggleMod(name: ShortcutModifierName): void {
    if (!form) return;
    form.mods[name] = !form.mods[name];
    formError = "";
  }

  function applyTemplate(template: Template): void {
    if (!form) return;
    form.key = template.key;
    form.mods = { ...template.mods };
    formError = "";
  }

  function pickKey(key: string): void {
    if (!form) return;
    form.key = key;
    formError = "";
  }

  function confirmForm(): void {
    if (!form || !isShortcutKey(form.key)) return;
    const mods = normalizeShortcutMods(form.mods);
    const duplicate = draft.some(
      (item, index) =>
        index !== form?.index &&
        item.key === form?.key &&
        item.mods.ctrl === mods.ctrl &&
        item.mods.alt === mods.alt &&
        item.mods.shift === mods.shift &&
        item.mods.meta === mods.meta,
    );
    if (duplicate) {
      formError = "已存在相同的快捷键组合";
      return;
    }
    const label = sanitizeShortcutLabel(form.label);
    const binding: ShortcutBinding = {
      id: form.id,
      key: form.key,
      mods,
    };
    if (label) binding.label = label;
    if (form.index === null) {
      draft = [...draft, binding];
    } else {
      const target = form.index;
      draft = draft.map((item, index) => (index === target ? binding : item));
    }
    form = null;
    formError = "";
  }

  function removeAt(index: number): void {
    const target = draft[index];
    if (!target) return;
    undoSnapshot = draft.map((item) => ({ ...item, mods: { ...item.mods } }));
    draft = draft.filter((_, itemIndex) => itemIndex !== index);
    if (undoTimer) clearTimeout(undoTimer);
    undoTimer = setTimeout(() => {
      undoSnapshot = null;
      undoTimer = null;
    }, 3500);
  }

  function undoRemove(): void {
    if (!undoSnapshot) return;
    draft = undoSnapshot;
    undoSnapshot = null;
    if (undoTimer) clearTimeout(undoTimer);
    undoTimer = null;
  }

  function removeFromForm(): void {
    if (!form || form.index === null) return;
    removeAt(form.index);
    form = null;
  }

  function save(): void {
    onSave(
      draft.map((item) => ({
        ...item,
        ...(item.label ? { label: item.label } : {}),
        mods: { ...item.mods },
      })),
    );
  }

  function onKeydown(event: KeyboardEvent): void {
    if (event.key !== "Escape") return;
    event.preventDefault();
    if (form) form = null;
    else onClose();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="shortcuts-sheet" role="dialog" aria-modal="true" aria-label="自定义快捷键">
  <header class="shortcuts-head">
    {#if form}
      <button
        type="button"
        class="icon-btn"
        onclick={() => (form = null)}
        aria-label="返回列表"
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m15 18-6-6 6-6" />
        </svg>
      </button>
      <div class="shortcuts-head-text">
        <h2>{form.index === null ? "添加快捷键" : "编辑快捷键"}</h2>
        <p class="shortcuts-sub">按组合键发送到电脑，不叠加键盘里粘滞的修饰键</p>
      </div>
    {:else}
      <div class="shortcuts-head-text">
        <h2>自定义快捷键</h2>
        <p class="shortcuts-sub">仅保存在手机浏览器 · {draft.length}/{MAX_SHORTCUTS}</p>
      </div>
      <button
        type="button"
        class="icon-btn"
        onclick={onClose}
        aria-label="关闭"
      >
        <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="m6 6 12 12M18 6 6 18" />
        </svg>
      </button>
    {/if}
  </header>

  {#if form}
    <form
      class="shortcut-form"
      onsubmit={(event) => {
        event.preventDefault();
        confirmForm();
      }}
    >
      <div class="shortcut-form-scroll">
        <div class="shortcut-preview" class:empty={!preview}>
          {#if previewKeys.length > 0}
            <span class="keycap-row">
              {#each previewKeys as part, index (index)}
                {#if index > 0}<span class="keycap-plus">+</span>{/if}
                <kbd class="keycap">{part}</kbd>
              {/each}
            </span>
          {:else}
            选择按键后预览组合键
          {/if}
        </div>

        <div class="shortcut-templates">
          <span class="shortcut-field-label">常用模板</span>
          <div class="template-chips">
            {#each TEMPLATES as template (template.label)}
              <button
                type="button"
                class="template-chip"
                title={formatShortcut({ key: template.key, mods: template.mods })}
                onclick={() => applyTemplate(template)}
              >
                {template.label}
              </button>
            {/each}
          </div>
        </div>

        <label class="shortcut-field">
          <span>标签（可选）</span>
          <input
            class="shortcut-input"
            type="text"
            maxlength={MAX_LABEL_LENGTH}
            placeholder="例如 Orca 语音"
            autocomplete="off"
            autocapitalize="off"
            spellcheck="false"
            bind:value={form.label}
          />
        </label>

        <fieldset class="shortcut-field">
          <legend>修饰键</legend>
          <div class="mod-grid">
            {#each SHORTCUT_MODIFIERS as mod (mod.key)}
              <button
                type="button"
                class="mod-toggle"
                class:on={form.mods[mod.key]}
                aria-pressed={form.mods[mod.key]}
                onclick={() => toggleMod(mod.key)}
              >
                {mod.label}
              </button>
            {/each}
          </div>
        </fieldset>

        <div class="shortcut-field">
          <span class="shortcut-field-label">目标键</span>
          <div class="key-group-tabs" role="tablist" aria-label="按键分类">
            {#each SHORTCUT_KEY_GROUPS as group, index (group.group)}
              <button
                type="button"
                class="key-group-tab"
                class:active={activeGroup === index}
                role="tab"
                aria-selected={activeGroup === index}
                onclick={() => (activeGroup = index)}
              >
                {group.group}
              </button>
            {/each}
          </div>
          <div class="keycap-grid" role="group" aria-label={`${SHORTCUT_KEY_GROUPS[activeGroup]?.group ?? ""}按键`}>
            {#each SHORTCUT_KEY_GROUPS[activeGroup]?.keys ?? [] as option (option.key)}
              <button
                type="button"
                class="keycap-btn"
                class:selected={form.key === option.key}
                aria-pressed={form.key === option.key}
                onclick={() => pickKey(option.key)}
              >
                {option.label}
              </button>
            {/each}
          </div>
        </div>

        {#if formError}
          <p class="shortcut-form-error" role="alert">{formError}</p>
        {/if}
      </div>

      <div class="shortcuts-foot">
        {#if form.index !== null}
          <button type="button" class="ghost-btn danger" onclick={removeFromForm}>
            删除
          </button>
        {/if}
        <button type="button" class="ghost-btn" onclick={() => (form = null)}>
          返回
        </button>
        <button type="submit" class="primary" disabled={!canConfirm}>
          确定
        </button>
      </div>
    </form>
  {:else}
    <div class="shortcut-list">
      {#if draft.length === 0}
        <p class="shortcuts-empty">
          还没有自定义快捷键。<br />
          添加一条映射，例如 Ctrl + E，就能在键盘抽屉里一键发送。
        </p>
      {:else}
        {#each draft as item, index (item.id)}
          <div class="shortcut-row">
            <button
              type="button"
              class="shortcut-open"
              onclick={() => startEdit(index)}
            >
              <span class="shortcut-name">{item.label ?? formatShortcut(item)}</span>
              <span class="shortcut-combo">{formatShortcut(item)}</span>
            </button>
            <button
              type="button"
              class="shortcut-delete"
              aria-label={`删除 ${item.label ?? formatShortcut(item)}`}
              onclick={() => removeAt(index)}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M4 7h16M9 7V5h6v2M7 7l1 12h8l1-12M10 11v5M14 11v5" />
              </svg>
            </button>
          </div>
        {/each}
      {/if}

      <button
        type="button"
        class="shortcut-add"
        disabled={draft.length >= MAX_SHORTCUTS}
        onclick={startAdd}
      >
        {draft.length >= MAX_SHORTCUTS ? "已达上限" : "添加快捷键"}
      </button>
    </div>

    {#if undoSnapshot}
      <div class="shortcut-undo-toast" role="status" aria-live="polite">
        <span>已删除快捷键</span>
        <button type="button" onclick={undoRemove}>撤销</button>
      </div>
    {/if}

    <div class="shortcuts-foot">
      <button type="button" class="ghost-btn" onclick={onClose}>取消</button>
      <button type="button" class="primary" onclick={save}>保存</button>
    </div>
  {/if}
</div>
