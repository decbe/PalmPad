const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

const SCOPES = [
  ["text", "文本"],
  ["pointer", "指针/键盘"],
  ["files", "文件"],
  ["audio", "音频"],
  ["apps", "应用"],
  ["commands", "命令"],
];

const TAB_META = {
  overview: {
    title: "概览与配对",
    sub: "手机扫码即可加密连接，在此实时查看网络与输入注入状态。",
  },
  devices: {
    title: "设备管理",
    sub: "查看已配对设备在线状态、控制权归属，并细粒度管理每项权限。",
  },
  settings: {
    title: "触控与显示",
    sub: "调校文本上屏策略、触控板手感与桌面输入 HUD 的位置/开关，并实时预览手机遥测 HUD。",
  },
  apps: {
    title: "应用快捷方式",
    sub: "挑选最多 12 个常用应用展示在手机主页顶部，点击即刻唤醒窗口。",
  },
  audit: {
    title: "诊断与审计",
    sub: "查看输入引擎、数据存储路径以及安全审计日志轮转与导出。",
  },
};

const POINTER_PRESETS = {
  precision: { sensitivity: 1.15, acceleration: 0.15, inertia: 0 },
  balanced: { sensitivity: 1.6, acceleration: 0.35, inertia: 0 },
  fast: { sensitivity: 2.35, acceleration: 0.75, inertia: 0.25 },
};

const $ = (id) => document.getElementById(id);

let pairingAddresses = [];
let pairingIndex = 0;
let pairingUrl = "";
let devices = [];
let apps = { selected: [], discovered: [] };
let appsView = "all";
let pendingRevoke = null;
let ttlSeconds = 120;
let ttlTimer = null;
let settingsStatusTimer = null;
let inputHudMoving = false;
let inputHudPosition = null;

function showError(error) {
  const message = error ? String(error) : "";
  $("error").textContent = message;
  $("error-banner").hidden = !message;
  $("dot").style.background = message ? "var(--danger)" : "var(--ok)";
  $("sidebar-status").textContent = message ? "运行异常" : "服务运行中";
}

/* ---------- 导航与主题 ---------- */

function switchTab(tab) {
  const meta = TAB_META[tab] || TAB_META.overview;
  $("page-title").textContent = meta.title;
  $("page-sub").textContent = meta.sub;
  for (const button of document.querySelectorAll(".nav-item")) {
    const active = button.dataset.tab === tab;
    button.classList.toggle("active", active);
    button.setAttribute("aria-selected", active ? "true" : "false");
  }
  for (const panel of document.querySelectorAll(".tab-panel")) {
    const active = panel.dataset.panel === tab;
    panel.hidden = !active;
    panel.classList.toggle("active", active);
  }
}

function applyTheme(theme) {
  const next = theme === "dark" || theme === "light" ? theme : "auto";
  if (next === "auto") {
    document.documentElement.removeAttribute("data-theme");
  } else {
    document.documentElement.setAttribute("data-theme", next);
  }
  const labels = { auto: "主题：自动", dark: "主题：深色", light: "主题：浅色" };
  $("theme-label").textContent = labels[next];
  try {
    localStorage.setItem("palmpad.desktop.theme", next);
  } catch {
    // Ignore storage errors.
  }
}

function cycleTheme() {
  const current = document.documentElement.getAttribute("data-theme") || "auto";
  const order = ["auto", "dark", "light"];
  const next = order[(order.indexOf(current) + 1) % order.length];
  applyTheme(next);
}

/* ---------- 配对与状态 ---------- */

function resetTtlCountdown() {
  ttlSeconds = 120;
  updateTtlDisplay();
  if (ttlTimer) clearInterval(ttlTimer);
  ttlTimer = setInterval(() => {
    if (ttlSeconds > 0) {
      ttlSeconds -= 1;
      updateTtlDisplay();
    }
  }, 1000);
}

function updateTtlDisplay() {
  const fill = $("ttl-fill");
  const text = $("ttl-text");
  const pct = Math.max(0, Math.min(100, (ttlSeconds / 120) * 100));
  fill.style.width = `${pct}%`;
  fill.classList.toggle("expired", ttlSeconds === 0);
  text.textContent = ttlSeconds > 0 ? `${ttlSeconds}s` : "已过期";
}

async function refreshPairing() {
  try {
    const info = await invoke("pairing_info");
    renderPairingAddresses(info.addresses, info.url, info.qr_svg);
    $("bind").textContent = info.bind;
    $("paths").textContent = `下载：${info.downloads} ｜ 共享：${info.share} ｜ 审计：${info.audit}`;
    const inputText = `${info.input || "未知"}${info.input_detail ? `（${info.input_detail}）` : ""}`;
    $("input-name").textContent = `输入注入：${inputText}`;
    $("stat-input").textContent = info.input || "未知";
    $("input-warning").textContent = info.input_warning || "";
    $("input-warning").hidden = !info.input_warning;
    resetTtlCountdown();
    void refreshDiscovery();
    showError("");
  } catch (error) {
    showError(error);
  }
}

async function refreshDiscovery() {
  try {
    const info = await invoke("discovery_info");
    const transports = [info.mdns ? "mDNS" : null, info.beacon ? "UDP 广播" : null].filter(Boolean);
    $("stat-discovery").textContent = transports.length ? transports.join(" + ") : "未开启";
    $("discovery").textContent = transports.length
      ? `端口 ${info.port} · ${info.name || "PalmPad"}`
      : info.errors?.length
        ? info.errors.join("；")
        : "仅支持扫码或手动地址连接";
  } catch {
    // Older shell without discovery_info: ignore.
  }
}

function renderPairingAddresses(addresses, fallbackUrl, fallbackQr) {
  const previousHost = pairingAddresses[pairingIndex]?.host;
  const list = (Array.isArray(addresses) ? addresses : []).filter(
    (address) => address && typeof address.url === "string" && address.url,
  );
  if (!list.length && fallbackUrl) {
    list.push({ host: "", port: "", url: fallbackUrl, qr_svg: fallbackQr || "" });
  }
  pairingAddresses = list;
  const preserved = previousHost ? list.findIndex((address) => address.host === previousHost) : -1;
  pairingIndex = preserved >= 0 ? preserved : 0;

  const wrap = $("pair-address-wrap");
  const select = $("pair-address");
  select.innerHTML = "";
  if (list.length > 1) {
    for (const [index, address] of list.entries()) {
      const option = document.createElement("option");
      option.value = String(index);
      option.textContent = address.port
        ? `${address.host}:${address.port}`
        : address.host || address.url;
      select.append(option);
    }
    wrap.hidden = false;
  } else {
    wrap.hidden = true;
  }
  applyPairingAddress(pairingIndex);
}

function applyPairingAddress(index) {
  if (!pairingAddresses.length) {
    pairingUrl = "";
    $("qr").textContent = "二维码生成失败";
    return;
  }
  pairingIndex = Math.max(0, Math.min(index, pairingAddresses.length - 1));
  const address = pairingAddresses[pairingIndex];
  pairingUrl = address.url;
  $("qr").innerHTML = address.qr_svg || "二维码生成失败";
  if (pairingAddresses.length > 1) {
    $("pair-address").value = String(pairingIndex);
  }
}

async function refreshInputStats() {
  try {
    const stats = await invoke("input_stats");
    const errors = stats.pointer_errors ? `，注入失败 ${stats.pointer_errors}` : "";
    const text = `指针事件 ${stats.pointer_frames}${errors}`;
    $("input-stats").textContent = text;
    $("stat-input-frames").textContent = text;
  } catch {
    // Ignore when command unavailable.
  }
}

/* ---------- 设备管理 ---------- */

function formatTime(seconds) {
  if (!seconds) return "未知";
  return new Date(seconds * 1000).toLocaleString();
}

function formatId(id) {
  return id.length > 12 ? `${id.slice(0, 8)}…` : id;
}

function updateSummary() {
  const online = devices.filter((device) => device.online && !device.revoked);
  const control = devices.find((device) => device.controlling && !device.revoked);

  $("count-total").textContent = `${devices.length} 台已配对`;
  $("count-online").textContent = `${online.length} 台在线`;
  $("count-lease").textContent = `控制中：${control ? control.name : "无"}`;
  $("count-online").classList.toggle("active", online.length > 0);
  $("count-lease").classList.toggle("active", Boolean(control));

  $("stat-online").textContent = String(online.length);
  $("stat-total").textContent = `共 ${devices.length} 台已配对`;
  $("stat-control").textContent = control ? control.name : "空闲";
  $("nav-badge-devices").textContent = String(online.length);

  const topPill = $("top-lease-pill");
  topPill.textContent = control ? `控制中：${control.name}` : "控制中：无";
  topPill.classList.toggle("active", Boolean(control));
}

function scopeCheckboxes(device, host) {
  const chosen = new Set(device.scopes);
  const row = document.createElement("div");
  row.className = "scopes";

  for (const [key, label] of SCOPES) {
    const wrapper = document.createElement("label");
    wrapper.className = "scope";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = chosen.has(key);
    box.disabled = device.revoked;
    box.dataset.scope = key;
    box.addEventListener("change", async () => {
      const selected = SCOPES.filter(([name]) => {
        const input = host.querySelector(`input[data-scope="${name}"]`);
        return input && input.checked && !input.disabled;
      }).map(([name]) => name);
      box.disabled = true;
      try {
        const saved = await invoke("set_scopes", { id: device.id, scopes: selected });
        devices = devices.map((item) => (item.id === saved.id ? saved : item));
        renderDevices();
        showError("");
      } catch (error) {
        showError(error);
        await refreshDevices();
      }
    });
    wrapper.append(box, document.createTextNode(label));
    row.append(wrapper);
  }
  return row;
}

function askRevoke(device) {
  pendingRevoke = device;
  $("confirm-title").textContent = `撤销 ${device.name}？`;
  $("confirm-body").textContent = device.online
    ? "该设备当前在线，撤销后它的会话会在下一帧被断开，需要重新扫码配对才能再连。"
    : "撤销后该设备需要重新扫码配对才能再连。";
  $("confirm").hidden = false;
}

function statusChip(text, className) {
  const chip = document.createElement("span");
  chip.className = `status ${className}`;
  chip.textContent = text;
  return chip;
}

function renderDevice(device) {
  const card = document.createElement("div");
  card.className = "device";
  card.classList.toggle("revoked", device.revoked);
  card.classList.toggle("online", device.online && !device.revoked);
  card.dataset.id = device.id;

  const head = document.createElement("div");
  head.className = "device-head";

  const left = document.createElement("div");
  left.className = "device-ident";

  const avatar = document.createElement("div");
  avatar.className = "device-avatar";
  avatar.innerHTML =
    '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M11 18h2"/></svg>';

  const identCopy = document.createElement("div");
  const titleRow = document.createElement("div");
  titleRow.className = "device-name-row";
  const name = document.createElement("div");
  name.className = "device-name";
  name.textContent = device.name;
  titleRow.append(name);
  if (device.revoked) {
    titleRow.append(statusChip("已撤销", "chip-revoked"));
  } else {
    titleRow.append(
      statusChip(device.online ? "在线" : "离线", device.online ? "chip-online" : "chip-offline"),
    );
    if (device.controlling) titleRow.append(statusChip("控制中", "chip-lease"));
  }
  const meta = document.createElement("div");
  meta.className = "device-meta";
  meta.textContent = `ID ${formatId(device.id)} · 最近 ${formatTime(device.last_seen)} · ${device.scopes.length} 项权限`;
  identCopy.append(titleRow, meta);
  left.append(avatar, identCopy);

  const actions = document.createElement("div");
  actions.className = "device-actions";
  const revoke = document.createElement("button");
  revoke.type = "button";
  revoke.className = "danger compact";
  revoke.textContent = "撤销";
  revoke.disabled = device.revoked;
  revoke.addEventListener("click", () => askRevoke(device));
  actions.append(revoke);

  head.append(left, actions);
  card.append(head, scopeCheckboxes(device, card));
  return card;
}

function matchesFilter(device, needle) {
  if (!needle) return true;
  return (
    device.name.toLowerCase().includes(needle) ||
    device.id.toLowerCase().includes(needle)
  );
}

function renderDevices() {
  const host = $("devices");
  const needle = $("device-filter").value.trim().toLowerCase();
  const visible = devices.filter((device) => matchesFilter(device, needle));
  host.innerHTML = "";
  if (devices.length === 0) {
    host.innerHTML = '<p class="muted">还没有设备。回到「概览配对」用手机扫码后就会出现在这里。</p>';
    return;
  }
  if (visible.length === 0) {
    host.innerHTML = `<p class="muted">没有匹配 “${$("device-filter").value.trim()}” 的设备。</p>`;
    return;
  }
  for (const device of visible) host.append(renderDevice(device));
}

async function refreshDevices() {
  try {
    devices = await invoke("list_devices");
    updateSummary();
    renderDevices();
    showError("");
  } catch (error) {
    showError(error);
  }
}

/* ---------- 设置与 HUD 预览 ---------- */

function settingsSaved() {
  $("settings-status").textContent = "✓ 已同步至在线设备";
  if (settingsStatusTimer) clearTimeout(settingsStatusTimer);
  settingsStatusTimer = setTimeout(() => {
    $("settings-status").textContent = "";
  }, 1800);
}

function fmt(value) {
  return Number(value)
    .toFixed(2)
    .replace(/\.?0+$/, "");
}

function renderPointerLabels() {
  $("pointer-sensitivity-value").textContent = fmt($("pointer-sensitivity").value);
  $("pointer-acceleration-value").textContent = fmt($("pointer-acceleration").value);
  $("pointer-inertia-value").textContent = fmt($("pointer-inertia").value);
  syncPresetHighlight();
}

function syncPresetHighlight() {
  const s = Number($("pointer-sensitivity").value);
  const a = Number($("pointer-acceleration").value);
  const i = Number($("pointer-inertia").value);
  for (const btn of document.querySelectorAll(".preset-btn")) {
    const p = POINTER_PRESETS[btn.dataset.preset];
    const match =
      p &&
      Math.abs(p.sensitivity - s) < 0.03 &&
      Math.abs(p.acceleration - a) < 0.03 &&
      Math.abs(p.inertia - i) < 0.03;
    btn.classList.toggle("active", Boolean(match));
  }
}

function renderHudPreview() {
  const mode = $("hud-mode").value;
  const opacity = Number($("hud-opacity").value) / 100;
  $("hud-opacity-value").textContent = `${$("hud-opacity").value}%`;
  const phone = $("hud-preview-phone");
  phone.classList.toggle("is-strip", mode === "strip");
  phone.classList.toggle("is-off", mode === "off");
  phone.style.setProperty("--preview-opacity", String(opacity));
  $("hud-preview-strip").style.opacity = String(Math.min(1, opacity + 0.55));
}

function pointerPayload() {
  return {
    sensitivity: Number($("pointer-sensitivity").value),
    acceleration: Number($("pointer-acceleration").value),
    inertia: Number($("pointer-inertia").value),
    gestures: $("pointer-gestures").checked,
  };
}

async function savePointer() {
  try {
    await invoke("set_pointer", pointerPayload());
    settingsSaved();
    showError("");
  } catch (error) {
    showError(error);
  }
}

async function saveHud() {
  const mode = $("hud-mode").value;
  const opacity = Number($("hud-opacity").value) / 100;
  try {
    await invoke("set_hud", { mode, opacity });
    settingsSaved();
    showError("");
  } catch (error) {
    showError(error);
  }
}

/* 桌面输入 HUD：开关、拖动定位与恢复默认位置 */

function renderInputHudState() {
  const enabled = $("input-hud-enabled").checked;
  $("input-hud-move").disabled = !enabled;
  $("input-hud-move").textContent = inputHudMoving ? "完成调整" : "调整位置…";
  $("input-hud-move").classList.toggle("active", inputHudMoving);
  $("input-hud-reset").disabled = !enabled || inputHudPosition === null;
  $("input-hud-state").textContent = inputHudPosition
    ? `自定义位置 · ${inputHudPosition.x}, ${inputHudPosition.y}`
    : "默认位置 · 主屏底部居中";
}

function applyInputHud(result) {
  if (result && typeof result === "object") {
    $("input-hud-enabled").checked = Boolean(result.enabled);
    inputHudPosition = result.position || null;
  }
  renderInputHudState();
}

async function setInputHudEnabled(enabled) {
  try {
    const result = await invoke("set_input_hud", { enabled });
    if (!enabled) inputHudMoving = false;
    applyInputHud(result);
    settingsSaved();
    showError("");
  } catch (error) {
    showError(error);
    $("input-hud-enabled").checked = !enabled;
    renderInputHudState();
  }
}

async function toggleInputHudMove() {
  try {
    if (inputHudMoving) {
      applyInputHud(await invoke("end_input_hud_move"));
      settingsSaved();
    } else {
      await invoke("begin_input_hud_move");
      inputHudMoving = true;
      $("settings-status").textContent = "拖动 HUD 到目标位置，再点「完成调整」";
    }
    renderInputHudState();
    showError("");
  } catch (error) {
    showError(error);
    inputHudMoving = false;
    renderInputHudState();
  }
}

async function resetInputHudPosition() {
  try {
    applyInputHud(await invoke("reset_input_hud_position"));
    settingsSaved();
    showError("");
  } catch (error) {
    showError(error);
  }
}

function applySettings(settings) {
  $("insert-mode").value = settings.insert_mode;
  $("send-mode").value = settings.send_mode;
  $("hud-mode").value = settings.hud.mode;
  $("hud-opacity").value = Math.round(settings.hud.opacity * 100);
  $("input-hud-enabled").checked = settings.input_hud.enabled;
  inputHudPosition = settings.input_hud.position || null;
  $("pointer-sensitivity").value = settings.pointer.sensitivity;
  $("pointer-acceleration").value = settings.pointer.acceleration;
  $("pointer-inertia").value = settings.pointer.inertia;
  $("pointer-gestures").checked = settings.pointer.gestures;
  renderPointerLabels();
  renderHudPreview();
  renderInputHudState();
}

async function initSettings() {
  try {
    applySettings(await invoke("ui_settings"));
  } catch (error) {
    showError(error);
    return;
  }

  $("insert-mode").addEventListener("change", async (event) => {
    try {
      await invoke("set_insert_mode", { mode: event.target.value });
      settingsSaved();
      showError("");
    } catch (error) {
      showError(error);
    }
  });

  $("send-mode").addEventListener("change", async (event) => {
    try {
      await invoke("set_send_mode", { mode: event.target.value });
      settingsSaved();
      showError("");
    } catch (error) {
      showError(error);
    }
  });

  $("hud-mode").addEventListener("change", () => {
    renderHudPreview();
    void saveHud();
  });
  $("hud-opacity").addEventListener("input", renderHudPreview);
  $("hud-opacity").addEventListener("change", saveHud);

  $("input-hud-enabled").addEventListener("change", (event) => {
    void setInputHudEnabled(event.target.checked);
  });
  $("input-hud-move").addEventListener("click", () => void toggleInputHudMove());
  $("input-hud-reset").addEventListener("click", () => void resetInputHudPosition());

  // The tray menu can toggle the desktop HUD while this page is open.
  await listen("input-hud-changed", (event) => {
    const state = event.payload || {};
    if (!state.enabled) inputHudMoving = false;
    applyInputHud(state);
  });

  for (const id of ["pointer-sensitivity", "pointer-acceleration", "pointer-inertia"]) {
    $(id).addEventListener("input", renderPointerLabels);
    $(id).addEventListener("change", savePointer);
  }
  $("pointer-gestures").addEventListener("change", savePointer);

  for (const btn of document.querySelectorAll(".preset-btn")) {
    btn.addEventListener("click", () => {
      const preset = POINTER_PRESETS[btn.dataset.preset];
      if (!preset) return;
      $("pointer-sensitivity").value = preset.sensitivity;
      $("pointer-acceleration").value = preset.acceleration;
      $("pointer-inertia").value = preset.inertia;
      renderPointerLabels();
      void savePointer();
    });
  }
}

/* ---------- 应用快捷方式 ---------- */

/// Host icons arrive as small PNG/SVG data URIs; anything else is ignored.
const APP_ICON_URI = /^data:image\/(png|svg\+xml|webp|jpeg);base64,[\w+/]+={0,2}$/;

function appIcon(value) {
  return typeof value === "string" && value.length <= 512 * 1024 && APP_ICON_URI.test(value)
    ? value
    : "";
}

async function refreshApps() {
  try {
    apps = await invoke("list_apps");
    renderApps();
    showError("");
  } catch (error) {
    showError(error);
  }
}

function renderApps() {
  const host = $("apps");
  const needle = $("apps-filter").value.trim().toLowerCase();
  const chosen = new Set(apps.selected);
  const visible = apps.discovered.filter((app) => {
    if (appsView === "selected" && !chosen.has(app.id)) return false;
    return (
      !needle ||
      app.name.toLowerCase().includes(needle) ||
      app.id.toLowerCase().includes(needle)
    );
  });

  host.innerHTML = "";
  $("apps-note").textContent = `${apps.selected.length} / 12 个已选 · 共 ${apps.discovered.length} 个可用`;
  $("nav-badge-apps").textContent = `${apps.selected.length}/12`;
  $("apps-quota-fill").style.width = `${Math.min(100, (apps.selected.length / 12) * 100)}%`;

  if (apps.discovered.length === 0) {
    host.innerHTML =
      '<p class="muted">没有发现可启动的应用。桌面文件应位于 XDG 的 applications 目录。</p>';
    return;
  }
  if (visible.length === 0) {
    host.innerHTML =
      appsView === "selected" && !needle
        ? '<p class="muted">尚未选择任何应用，切回「全部」挑选常用程序吧。</p>'
        : `<p class="muted">没有匹配 “${$("apps-filter").value.trim()}” 的应用。</p>`;
    return;
  }

  for (const app of visible) {
    const label = document.createElement("label");
    label.className = "app-pick";
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = chosen.has(app.id);
    box.dataset.id = app.id;
    box.addEventListener("change", () => void toggleAppSelection(app.id, box.checked));

    const badge = document.createElement("span");
    badge.className = "app-badge";
    const icon = appIcon(app.icon);
    if (icon) {
      badge.classList.add("has-icon");
      const img = document.createElement("img");
      img.src = icon;
      img.alt = "";
      img.decoding = "async";
      img.addEventListener("error", () => {
        badge.classList.remove("has-icon");
        img.remove();
        badge.textContent = (app.name.trim()[0] || "A").toUpperCase();
      });
      badge.append(img);
    } else {
      badge.textContent = (app.name.trim()[0] || "A").toUpperCase();
    }

    const textCol = document.createElement("span");
    textCol.className = "app-text";
    const name = document.createElement("span");
    name.className = "app-name";
    name.textContent = app.name;
    const id = document.createElement("span");
    id.className = "app-id";
    id.textContent = app.id;
    textCol.append(name, id);

    label.append(box, badge, textCol);
    host.append(label);
  }
}

async function toggleAppSelection(appId, checked) {
  const next = new Set(apps.selected);
  if (checked) {
    if (next.size >= 12 && !next.has(appId)) {
      renderApps();
      showError("最多只能固定 12 个应用快捷方式，请先取消一个后再添加。");
      return;
    }
    next.add(appId);
  } else {
    next.delete(appId);
  }
  await saveApps([...next]);
}

async function saveApps(ids) {
  try {
    const saved = await invoke("set_app_shortcuts", { ids });
    apps.selected = saved.selected;
    renderApps();
    showError("");
  } catch (error) {
    showError(error);
    await refreshApps();
  }
}

/* ---------- 审计日志 ---------- */

function formatBytes(bytes) {
  if (!bytes) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return unit === 0 ? `${bytes} B` : `${value.toFixed(1)} ${units[unit]}`;
}

async function refreshAudit() {
  try {
    const state = await invoke("audit_state");
    if (!state.enabled) {
      $("audit-summary").textContent = "审计日志未启用。";
      return;
    }
    const total = state.segments.reduce((sum, segment) => sum + (segment.bytes || 0), 0);
    const rotation = state.max_bytes
      ? `每 ${formatBytes(state.max_bytes)} 轮转，保留 ${state.keep} 份`
      : `不自动轮转（保留 ${state.keep} 份）`;
    $("audit-summary").textContent =
      `${state.path}\n${state.segments.length} 个文件 · 共 ${formatBytes(total)} · ${rotation}`;
  } catch (error) {
    showError(error);
  }
}

async function exportAudit() {
  $("audit-note").textContent = "";
  try {
    const result = await invoke("export_audit");
    $("audit-note").textContent =
      `已导出 ${result.lines} 行（${formatBytes(result.bytes)}，${result.files} 个文件）到 ${result.path}`;
    showError("");
    await refreshAudit();
  } catch (error) {
    showError(error);
  }
}

async function rotateAudit() {
  $("audit-note").textContent = "";
  try {
    const result = await invoke("rotate_audit");
    $("audit-note").textContent = result.rotated
      ? `已轮转：${result.rotated}`
      : "没有可轮转的内容（日志为空）。";
    showError("");
    await refreshAudit();
  } catch (error) {
    showError(error);
  }
}

/* ---------- 发送历史 ---------- */

function historyTime(ms) {
  const date = new Date(ms);
  const pad = (value) => String(value).padStart(2, "0");
  return `${date.getMonth() + 1}/${date.getDate()} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

async function refreshHistory() {
  try {
    const state = await invoke("history_state", { limit: 20 });
    $("history-limit").value = String(state.limit);
    const box = $("history-entries");
    box.replaceChildren();
    if (!state.enabled) {
      const note = document.createElement("p");
      note.className = "muted";
      note.textContent = "发送历史已关闭：手机发出的文字不会保存在电脑上。";
      box.append(note);
      return;
    }
    if (!state.entries.length) {
      const note = document.createElement("p");
      note.className = "muted";
      note.textContent = "还没有记录。";
      box.append(note);
      return;
    }
    for (const entry of state.entries) {
      const row = document.createElement("div");
      row.className = "history-entry";
      const meta = document.createElement("p");
      meta.className = "history-entry-meta";
      meta.textContent = `${entry.app || "未知应用"} · ${entry.device || "手机"} · ${historyTime(entry.at)}`;
      const body = document.createElement("p");
      body.className = "history-entry-text";
      body.textContent = entry.text;
      row.append(meta, body);
      box.append(row);
    }
  } catch (error) {
    showError(error);
  }
}

async function clearHistory() {
  const confirmed = window.confirm("清空电脑上保存的全部发送历史？此操作不可撤销。");
  if (!confirmed) return;
  try {
    await invoke("clear_history");
    $("history-note").textContent = "已清空全部发送历史。";
    showError("");
    await refreshHistory();
  } catch (error) {
    showError(error);
  }
}

async function setHistoryLimit() {
  const limit = Number($("history-limit").value);
  try {
    await invoke("set_history_limit", { limit });
    $("history-note").textContent =
      limit === 0 ? "已关闭发送历史，现有记录已清空。" : `保留最近 ${limit} 条发送记录。`;
    showError("");
    await refreshHistory();
  } catch (error) {
    showError(error);
  }
}

/* ---------- 模态弹窗 ---------- */

function showPending(request) {
  $("pending-name").textContent = `${request.name} 请求建立加密连接`;
  $("pending-sas").textContent = request.sas;
  $("modal").hidden = false;
}

async function decide(approved) {
  $("modal").hidden = true;
  try {
    await invoke("pairing_decision", { approved });
    await refreshDevices();
  } catch (error) {
    showError(error);
  }
}

async function confirmRevoke() {
  $("confirm").hidden = true;
  const device = pendingRevoke;
  pendingRevoke = null;
  if (!device) return;
  try {
    await invoke("revoke_device", { id: device.id });
    await refreshDevices();
  } catch (error) {
    showError(error);
  }
}

/* ---------- 事件绑定与初始化 ---------- */

for (const button of document.querySelectorAll(".nav-item")) {
  button.addEventListener("click", () => switchTab(button.dataset.tab));
}

for (const button of document.querySelectorAll(".seg-btn")) {
  button.addEventListener("click", () => {
    appsView = button.dataset.appsView || "all";
    for (const item of document.querySelectorAll(".seg-btn")) {
      item.classList.toggle("active", item === button);
    }
    renderApps();
  });
}

$("theme-toggle").addEventListener("click", cycleTheme);
try {
  applyTheme(localStorage.getItem("palmpad.desktop.theme") || "auto");
} catch {
  applyTheme("auto");
}

$("pair-address").addEventListener("change", (event) => {
  applyPairingAddress(Number(event.target.value));
});
$("refresh-pairing").addEventListener("click", refreshPairing);
$("refresh-devices").addEventListener("click", refreshDevices);
$("device-filter").addEventListener("input", renderDevices);
$("open-page").addEventListener("click", () => {
  if (pairingUrl) {
    invoke("open_browser", { url: pairingUrl }).catch(showError);
  }
});
$("approve").addEventListener("click", () => decide(true));
$("deny").addEventListener("click", () => decide(false));
$("confirm-yes").addEventListener("click", confirmRevoke);
$("confirm-no").addEventListener("click", () => {
  pendingRevoke = null;
  $("confirm").hidden = true;
});

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && !$("confirm").hidden) {
    pendingRevoke = null;
    $("confirm").hidden = true;
  }
});

$("refresh-apps").addEventListener("click", refreshApps);
$("apps-filter").addEventListener("input", renderApps);
$("refresh-audit").addEventListener("click", refreshAudit);
$("export-audit").addEventListener("click", exportAudit);
$("rotate-audit").addEventListener("click", rotateAudit);
$("refresh-history").addEventListener("click", refreshHistory);
$("clear-history").addEventListener("click", clearHistory);
$("history-limit").addEventListener("change", setHistoryLimit);

listen("pairing-request", (event) => showPending(event.payload));

refreshPairing();
refreshDevices();
void initSettings();
refreshApps();
refreshAudit();
refreshHistory();
refreshInputStats();
setInterval(refreshDevices, 4000);
setInterval(refreshInputStats, 4000);
setInterval(async () => {
  const pending = await invoke("pending_pairing");
  if (pending) showPending(pending);
}, 3000);
