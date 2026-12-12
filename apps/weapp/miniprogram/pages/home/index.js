const core = require("../../lib/palmpad.js");

const app = getApp();

const HISTORY_FONT_PX = { s: 12, m: 14, l: 17 };
const FINGER_INTERVAL_MS = 33;
const COACH_MS = 4000;

function systemTheme() {
  try {
    const info = wx.getAppBaseInfo ? wx.getAppBaseInfo() : wx.getSystemInfoSync();
    return info && info.theme === "dark" ? "dark" : "light";
  } catch (error) {
    return "light";
  }
}

/** Every icon is the PWA's Lucide geometry, pre-rasterized in the same tone. */
function iconSet(theme) {
  const t = theme === "dark" ? "dark" : "light";
  const icon = (name) => `/assets/icons/${name}.png`;
  return {
    chevronDown: icon(`chevron-down-muted-${t}`),
    chevronRight: icon(`chevron-right-muted-${t}`),
    chevronLeft: icon(`chevron-left-ink2-${t}`),
    volumeOnActive: icon(`volume-on-accent-${t}`),
    volumeOff: icon(`volume-off-ink2-${t}`),
    apps: icon(`apps-ink2-${t}`),
    computer: icon(`computer-ink2-${t}`),
    shield: icon(`shield-ink2-${t}`),
    hand: icon(`hand-ink2-${t}`),
    handOn: icon("hand-white"),
    backspace: icon(`backspace-ink2-${t}`),
    backspaceKey: icon(`backspace-ink-${t}`),
    enter: icon(`enter-ink2-${t}`),
    xMuted: icon(`x-muted-${t}`),
    x: icon(`x-ink2-${t}`),
    plus: icon(`plus-ink2-${t}`),
    plusActive: icon(`plus-accent-${t}`),
    send: icon("send-white"),
    keyboard: icon(`keyboard-ink2-${t}`),
    keyboardActive: icon(`keyboard-accent-${t}`),
    mic: icon(`mic-ink2-${t}`),
    micActive: icon(`mic-accent-${t}`),
    clock: icon(`clock-ink2-${t}`),
    field: icon(`field-ink2-${t}`),
    bolt: icon(`bolt-ink2-${t}`),
    boltActive: icon(`bolt-accent-${t}`),
    refresh: icon(`refresh-ink2-${t}`),
    logo: icon("brand-logo"),
  };
}

function appLetter(app) {
  const name = typeof app === "string" ? app.trim() : "";
  return (name[0] || "A").toUpperCase();
}

Page({
  data: {
    theme: "light",
    ic: iconSet("light"),
    safeTop: 20,
    navBottom: 64,
    topbarTop: 26,
    topbarRight: 10,
    kbHeight: 0,
    composerH: 198,

    connected: false,
    phase: "idle",
    statusText: "未连接",
    serverName: "PalmPad",
    serverHost: "",
    sas: "",
    formattedSas: "",
    error: "",
    warning: "",
    leaseBlocked: false,
    canForget: false,
    connectingKey: "",

    devices: [],
    scanning: false,
    manualOpen: false,
    manualHost: "",
    manualToken: "",

    text: "",
    textTrim: false,
    sending: false,
    autoSend: true,
    composerPanel: null,
    keyboard: { mods: [], edges: [], actions: [], combos: [] },
    voiceOn: false,
    voiceBusy: false,

    padTouched: false,
    dragLocked: false,
    fingerShow: false,
    fingerTwo: false,
    fingerX: 0,
    fingerY: 0,
    ripples: [],
    railActive: false,
    coach: false,

    hudMode: "off",
    showStripHud: false,
    hudOpacity: 0.22,
    hudOpacityStrip: 0.74,
    hudFields: [],
    hudMain: "",
    hudVars: "",

    history: [],
    historyStrip: [],
    historyFontPx: 14,
    historyOpen: false,
    selectedHistory: null,
    copied: false,

    apps: [],
    appsOpen: false,
    appBusy: "",

    audioOn: false,
    audioBusy: false,
    file: null,

    prefs: {
      theme: "auto",
      scrollRail: true,
      haptics: true,
      historyFont: "m",
      volume: 0.8,
    },
    latencyText: "—",
    inputBackend: "",

    sheet: null,
    sheetScrollTop: 0,
  },

  onLoad() {
    this.session = null;
    this.snapshot = null;
    this.unsubscribe = null;
    this.rawDevices = [];
    this.historyRaw = [];
    this.selectedId = null;
    this.keyboardMods = { ctrl: false, alt: false, shift: false };
    this.systemTheme = systemTheme();
    this.dragLocked = false;
    this.railLastY = 0;
    this.railFraction = 0;
    this.lastFingerAt = 0;
    this.padStartAt = 0;
    this.padMoved = false;
    this.lastPadPoint = null;
    this.coachDismissed = false;
    this.lastToast = null;
    this.manualInitialized = false;
    this.manualTouched = false;
    this.rippleId = 0;
    this.copiedTimer = null;
    this.appBusyTimer = null;
    this.coachTimer = null;
    this.voiceManager = null;
    this.voiceBase = "";
    this.voiceHadText = false;
    this.pageUnloaded = false;

    this.setData({ theme: this.systemTheme, ic: iconSet(this.systemTheme) });
    this.applySystemChrome(this.systemTheme);
    this.initLayout();
    this.initKeyboard();

    this.onThemeChange = ({ theme }) => {
      this.systemTheme = theme === "dark" ? "dark" : "light";
      this.applyTheme();
    };
    this.onKeyboardHeight = (event) => {
      this.setData({ kbHeight: event.height || 0 });
      setTimeout(() => this.measureComposer(), 60);
    };
    if (wx.onThemeChange) wx.onThemeChange(this.onThemeChange);
    if (wx.onKeyboardHeightChange) wx.onKeyboardHeightChange(this.onKeyboardHeight);

    this.historyTimer = setInterval(() => this.refreshRelativeTimes(), 30000);

    app.onSession((session, error) => {
      if (error) {
        this.setData({ error, statusText: "启动失败" });
        return;
      }
      this.session = session;
      this.unsubscribe = session.subscribe((snapshot) => this.onSnapshot(snapshot));
      session.startDiscovery().catch(() => {});
    });
  },

  onHide() {
    if (this.data.voiceOn) this.stopVoice();
  },

  onUnload() {
    if (this.data.voiceOn) this.stopVoice();
    this.pageUnloaded = true;
    this.voiceManager = null;
    if (this.unsubscribe) this.unsubscribe();
    if (this.historyTimer) clearInterval(this.historyTimer);
    if (this.coachTimer) clearTimeout(this.coachTimer);
    if (this.copiedTimer) clearTimeout(this.copiedTimer);
    if (this.appBusyTimer) clearTimeout(this.appBusyTimer);
    if (wx.offThemeChange) wx.offThemeChange(this.onThemeChange);
    if (wx.offKeyboardHeightChange) wx.offKeyboardHeightChange(this.onKeyboardHeight);
    if (this.session) this.session.keepScreenOn(false);
  },

  onShareAppMessage() {
    return { title: "PalmPad：手机即触控板", path: "/pages/home/index" };
  },

  initLayout() {
    let info = {};
    try {
      info = wx.getWindowInfo ? wx.getWindowInfo() : wx.getSystemInfoSync();
    } catch (error) {
      // Keep defaults.
    }
    let menu = null;
    try {
      menu = wx.getMenuButtonBoundingClientRect
        ? wx.getMenuButtonBoundingClientRect()
        : null;
    } catch (error) {
      // No capsule (some DevTools configurations).
    }
    const safeTop = info.statusBarHeight || 20;
    let right = 10;
    if (menu && menu.left > 0 && info.windowWidth) {
      right = info.windowWidth - menu.left + 8;
    }
    // Keep the floating pills on the capsule's centre line, and keep
    // full-screen headers below the capsule instead of under it.
    const topbarTop = menu && menu.top
      ? Math.max(safeTop, menu.top - 4)
      : safeTop + 6;
    const navBottom = menu && menu.bottom
      ? menu.bottom
      : safeTop + 44;
    this.windowHeight = info.windowHeight || 667;
    this.setData({
      safeTop,
      navBottom,
      topbarTop,
      topbarRight: right,
    });
  },

  initKeyboard() {
    const mods = core.MOD_KEYS.map((item) => ({
      key: item.key,
      label: item.label,
      active: false,
    }));
    const edges = core.EDGE_KEYS.map((key) => ({ key, label: core.keyLabel(key) }));
    const actions = core.ACTION_KEYS.map((key) => ({ key, label: core.keyLabel(key) }));
    const combos = core.COMBOS.map((combo) => ({
      key: combo.key,
      modLabel: combo.modLabel,
      keyLabel: combo.keyLabel,
      ctrl: !!combo.ctrl,
      alt: !!combo.alt,
      shift: !!combo.shift,
    }));
    this.setData({ keyboard: { mods, edges, actions, combos } });
  },

  // ---------- snapshot ----------

  onSnapshot(snapshot) {
    this.snapshot = snapshot;
    this.applyTheme();

    const connected = snapshot.phase === "connected";
    const wasConnected = this.data.connected;
    const prefs = snapshot.prefs;
    const historyFontPx = HISTORY_FONT_PX[prefs.historyFont] || 14;
    this.rawDevices = snapshot.discovered;
    this.historyRaw = snapshot.history || [];

    const devices = (snapshot.discovered || []).map((device) => ({
      key: device.key,
      name: device.name || "PalmPad",
      paired: !!device.paired,
      reachable: !!device.reachable,
      addrText:
        core.formatAddress(device.host, device.port) +
        (device.fp ? ` · ${device.fp}` : ""),
    }));

    const history = this.mapHistory(this.historyRaw);
    const rows = this.historyRows(historyFontPx);
    const telemetry = snapshot.telemetry;
    const file = this.mapFile(snapshot.file);

    if (!this.manualInitialized && snapshot.servers && snapshot.servers.length) {
      this.manualInitialized = true;
      if (!this.data.manualHost) {
        this.setData({
          manualHost: core.formatAddress(
            snapshot.servers[0].host,
            snapshot.servers[0].port,
          ),
        });
      }
    }

    this.setData({
      connected,
      phase: snapshot.phase,
      statusText: this.statusText(snapshot.phase),
      serverName: snapshot.server ? snapshot.server.name : "PalmPad",
      serverHost: snapshot.server
        ? core.formatAddress(snapshot.server.host, snapshot.server.port)
        : "",
      sas: snapshot.sas || "",
      formattedSas:
        snapshot.sas && snapshot.sas.length === 6
          ? `${snapshot.sas.slice(0, 3)} ${snapshot.sas.slice(3)}`
          : snapshot.sas || "",
      error: snapshot.error || "",
      warning: snapshot.warning || "",
      leaseBlocked: !!snapshot.leaseBlocked,
      canForget: !!snapshot.server || (snapshot.servers || []).length > 0,
      connectingKey:
        snapshot.phase === "connecting" && snapshot.server
          ? snapshot.server.pk
          : "",
      devices,
      manualOpen: this.manualTouched
        ? this.data.manualOpen
        : !devices.length && snapshot.phase !== "connecting",
      scanning:
        snapshot.phase === "discovering" ? this.data.scanning : false,
      autoSend: snapshot.autoSend,
      prefs,
      apps: (snapshot.apps || []).map((item) => ({
        id: item.id,
        name: item.name,
        icon: item.icon || "",
        letter: appLetter(item.name),
      })),
      history,
      historyStrip: history.slice(0, rows),
      historyFontPx,
      selectedHistory: this.selectedId
        ? history.find((item) => item.id === this.selectedId) || null
        : null,
      hudMode: snapshot.hud.mode,
      showStripHud: connected && snapshot.hud.mode === "strip",
      hudOpacity: snapshot.hud.opacity,
      hudOpacityStrip: Math.min(1, snapshot.hud.opacity + 0.52),
      hudFields: snapshot.hudFields || [],
      hudMain: core.formatMain(telemetry),
      hudVars: core.formatVars(telemetry),
      audioOn: snapshot.audio.on,
      audioBusy: snapshot.audio.state === "starting",
      file,
      latencyText:
        telemetry && telemetry.latencyMs !== null
          ? `${Math.round(telemetry.latencyMs)}ms`
          : "—",
      inputBackend: (telemetry && telemetry.inputBackend) || "",
    });

    if (connected && !wasConnected) {
      this.session.keepScreenOn(true);
      this.showCoach();
      setTimeout(() => this.measureComposer(), 80);
    } else if (!connected && wasConnected) {
      this.dragLocked = false;
      this.session.keepScreenOn(false);
      this.setData({ dragLocked: false, padTouched: false });
    }

    if (file) this.measureComposerSoon();

    if (snapshot.toast) {
      if (snapshot.toast !== this.lastToast && wx.showToast) {
        this.lastToast = snapshot.toast;
        wx.showToast({ title: snapshot.toast, icon: "none", duration: 2000 });
      }
    } else {
      this.lastToast = null;
    }
  },

  mapHistory(entries) {
    return (entries || []).map((entry) => {
      const appLabel = core.displayApp(entry.app);
      return {
        id: String(entry.id),
        app: entry.app,
        title: entry.title || "",
        text: entry.text,
        device: entry.device || "",
        appLabel,
        avatar: appLabel.slice(0, 1),
        relative: core.relativeTime(entry.at),
        timeFull: core.fullTime(entry.at),
        statusLabel: core.statusLabel(entry.status),
        failed: entry.status === "failed",
      };
    });
  },

  mapFile(file) {
    if (!file) return null;
    const percent =
      file.size > 0 ? Math.min(100, Math.round((file.sent / file.size) * 100)) : 0;
    let label = "";
    if (file.state === "uploading") label = `发送中 ${percent}%`;
    else if (file.state === "done") label = "已发送到电脑";
    else if (file.state === "cancelled") label = "已取消";
    else label = file.detail || "发送失败";
    return {
      name: file.name,
      state: file.state,
      percent,
      label,
    };
  },

  historyRows(fontPx) {
    const rowHeight = fontPx * 1.35 + 20;
    const available = (this.windowHeight || 700) * 0.32;
    return Math.max(2, Math.min(6, Math.floor(available / rowHeight)));
  },

  refreshRelativeTimes() {
    if (!this.historyRaw.length) return;
    const history = this.mapHistory(this.historyRaw);
    const rows = this.historyRows(this.data.historyFontPx);
    this.setData({
      history,
      historyStrip: history.slice(0, rows),
      selectedHistory: this.selectedId
        ? history.find((item) => item.id === this.selectedId) || null
        : null,
    });
  },

  statusText(phase) {
    if (phase === "discovering") return "发现中…";
    if (phase === "connecting") return "连接中…";
    if (phase === "pairing") return "确认配对码";
    if (phase === "connected") return "已连接";
    if (phase === "closed") return "已断开";
    return "未连接";
  },

  applyTheme() {
    const mode = (this.snapshot && this.snapshot.prefs.theme) || "auto";
    const theme = mode === "auto" ? this.systemTheme : mode;
    if (theme !== this.data.theme) {
      this.setData({ theme, ic: iconSet(theme) });
      this.applySystemChrome(theme);
    }
  },

  applySystemChrome(theme) {
    if (!wx.setNavigationBarColor) return;
    try {
      wx.setNavigationBarColor({
        frontColor: theme === "dark" ? "#ffffff" : "#000000",
        backgroundColor: theme === "dark" ? "#0b0b0c" : "#f5f5f7",
        animation: { duration: 0 },
      });
    } catch (error) {
      // Custom navigation still works without the status-bar tint.
    }
  },

  showCoach() {
    if (this.coachDismissed) return;
    this.setData({ coach: true });
    if (this.coachTimer) clearTimeout(this.coachTimer);
    this.coachTimer = setTimeout(() => this.setData({ coach: false }), COACH_MS);
  },

  dismissCoach() {
    this.coachDismissed = true;
    if (this.coachTimer) clearTimeout(this.coachTimer);
    if (this.data.coach) this.setData({ coach: false });
  },

  // ---------- setup ----------

  chooseDevice(event) {
    const device = this.rawDevices[Number(event.currentTarget.dataset.index)];
    if (device && this.session) this.session.connectDevice(device);
  },

  scanQr() {
    if (!wx.scanCode) {
      this.setData({ error: "当前微信版本不支持扫码" });
      return;
    }
    wx.scanCode({
      onlyFromCamera: true,
      success: (result) => {
        if (this.session) this.session.pairText(result.result);
      },
      fail: () => {},
    });
  },

  async scanLan() {
    if (!this.session) return;
    this.setData({ scanning: true });
    try {
      await this.session.startDiscovery();
    } finally {
      this.setData({ scanning: false });
    }
  },

  toggleManual() {
    this.manualTouched = true;
    this.setData({ manualOpen: !this.data.manualOpen });
  },

  onHostInput(event) {
    this.setData({ manualHost: event.detail.value });
  },

  onTokenInput(event) {
    this.setData({ manualToken: event.detail.value });
  },

  connectManual() {
    if (!this.session) return;
    const raw = (this.data.manualHost || "").trim();
    const parsed = raw ? core.splitHostPort(raw) : { host: "", port: core.DEFAULT_PORT };
    if (!parsed.host) {
      this.setData({ error: "请先填写电脑地址，例如 192.168.1.20:12000" });
      return;
    }
    this.session.pair({
      host: parsed.host,
      port: parsed.port,
      token: (this.data.manualToken || "").trim() || undefined,
    });
  },

  cancelPairing() {
    if (this.session) this.session.disconnect();
  },

  takeControl() {
    this.setData({ error: "", warning: "", leaseBlocked: false });
    if (this.session) this.session.takeControl();
  },

  clearPairingConfirm() {
    if (!this.data.canForget) return;
    const forget = () => this.clearPairing();
    if (!wx.showModal) {
      forget();
      return;
    }
    wx.showModal({
      title: "清除配对信息？",
      content: "下次使用需要重新扫码或在电脑上确认配对码。",
      confirmText: "清除",
      success: (result) => {
        if (result.confirm) forget();
      },
    });
  },

  clearPairing() {
    if (!this.session || !this.snapshot) return;
    const current = this.snapshot.server;
    if (current) {
      this.session.forgetServer(current.pk);
    } else {
      for (const server of this.snapshot.servers || []) {
        this.session.forgetServer(server.pk);
      }
    }
    this.setData({ error: "", warning: "", leaseBlocked: false, sheet: null });
  },

  // ---------- session sheet ----------

  openSession() {
    if (this.data.voiceOn) this.stopVoice();
    this.setData({ sheet: "session", sheetScrollTop: 0, composerPanel: null });
  },

  openError() {
    if (!wx.showActionSheet) return;
    const items = [];
    if (this.data.leaseBlocked) items.push("接管控制权");
    items.push("重新连接", "清除配对");
    wx.showActionSheet({
      itemList: items,
      success: (result) => {
        let index = result.tapIndex;
        if (this.data.leaseBlocked) {
          if (index === 0) {
            this.takeControl();
            return;
          }
          index -= 1;
        }
        if (index === 0) this.retryConnection();
        else if (index === 1) this.clearPairingConfirm();
      },
    });
  },

  closeSheet() {
    // Bump the scroll position while hidden so the next open scrolls to top.
    this.setData({ sheet: null, sheetScrollTop: 1 });
  },

  setTheme(event) {
    if (this.session) this.session.setTheme(event.currentTarget.dataset.theme);
  },

  setHistoryFont(event) {
    if (this.session) this.session.setHistoryFont(event.currentTarget.dataset.font);
  },

  toggleScrollRail() {
    if (this.session) this.session.setScrollRail(!this.data.prefs.scrollRail);
  },

  toggleHaptics() {
    if (this.session) this.session.setHaptics(!this.data.prefs.haptics);
  },

  disconnectSession() {
    const disconnect = () => {
      if (this.session) this.session.disconnect();
      this.setData({ sheet: null, error: "", warning: "", leaseBlocked: false });
    };
    if (!wx.showModal) {
      disconnect();
      return;
    }
    wx.showModal({
      title: "断开连接？",
      content: "将停止触控和音频，可以随时重新连接。",
      success: (result) => {
        if (result.confirm) disconnect();
      },
    });
  },

  retryConnection() {
    if (this.session) this.session.retry();
    this.setData({ sheet: null });
  },

  openHistoryFromSheet() {
    this.selectedId = null;
    this.setData({ sheet: null, historyOpen: true, selectedHistory: null });
    if (this.session) this.session.requestHistory();
  },

  // ---------- apps ----------

  openApps() {
    if (this.data.voiceOn) this.stopVoice();
    this.setData({ appsOpen: true, composerPanel: null });
  },

  closeApps() {
    this.setData({ appsOpen: false });
  },

  activateApp(event) {
    if (!this.session || this.data.appBusy) return;
    const id = event.currentTarget.dataset.id;
    this.setData({ appBusy: id, appsOpen: false });
    this.session.activateApp(id);
    if (this.appBusyTimer) clearTimeout(this.appBusyTimer);
    this.appBusyTimer = setTimeout(() => this.setData({ appBusy: "" }), 1800);
  },

  // ---------- history ----------

  openHistory() {
    if (this.data.voiceOn) this.stopVoice();
    this.selectedId = null;
    this.setData({ historyOpen: true, selectedHistory: null, composerPanel: null });
    if (this.session) this.session.requestHistory();
    this.measureComposerSoon();
  },

  closeHistory() {
    this.selectedId = null;
    this.setData({ historyOpen: false, selectedHistory: null });
  },

  refreshHistory() {
    if (this.session) this.session.requestHistory();
  },

  selectHistory(event) {
    const id = String(event.currentTarget.dataset.id);
    const selected = this.data.history.find((item) => item.id === id) || null;
    this.selectedId = id;
    this.setData({ selectedHistory: selected });
  },

  backHistory() {
    this.selectedId = null;
    this.setData({ selectedHistory: null });
  },

  copyHistory() {
    const item = this.data.selectedHistory;
    if (!item || !wx.setClipboardData) return;
    wx.setClipboardData({
      data: item.text,
      success: () => {
        this.setData({ copied: true });
        if (this.copiedTimer) clearTimeout(this.copiedTimer);
        this.copiedTimer = setTimeout(() => this.setData({ copied: false }), 1400);
      },
    });
  },

  // ---------- audio / file ----------

  toggleAudio() {
    if (this.session) this.session.toggleAudio();
  },

  async pickFile() {
    if (!this.session) return;
    this.setData({ composerPanel: null });
    await this.session.chooseFile();
    this.measureComposerSoon();
  },

  cancelFile() {
    if (this.session) this.session.cancelUpload();
  },

  clearFile() {
    if (this.session) this.session.clearFile();
  },

  toggleAutoSend() {
    if (this.session) this.session.setAutoSend(!this.data.autoSend);
  },

  // ---------- touchpad ----------

  padPoint(touch) {
    return { x: touch.clientX, y: touch.clientY };
  },

  onPadStart(event) {
    if (!this.session) return;
    this.dismissCoach();
    this.padStartAt = Date.now();
    this.padMoved = false;
    const touches = event.touches || [];
    this.setData({
      padTouched: true,
      fingerTwo: touches.length > 1,
      fingerShow: touches.length > 0,
    });
    let first = null;
    for (const touch of event.changedTouches || []) {
      const point = this.padPoint(touch);
      if (!first) first = point;
      this.lastPadPoint = point;
      this.session.padDown(touch.identifier, point.x, point.y);
    }
    if (first) {
      this.lastFingerAt = Date.now();
      this.setData({
        fingerShow: true,
        fingerX: first.x,
        fingerY: first.y,
        fingerTwo: touches.length > 1,
      });
    }
  },

  onPadMove(event) {
    if (!this.session) return;
    for (const touch of event.changedTouches || []) {
      const point = this.padPoint(touch);
      if (this.lastPadPoint) {
        const distance = Math.hypot(
          point.x - this.lastPadPoint.x,
          point.y - this.lastPadPoint.y,
        );
        if (distance > 8) this.padMoved = true;
      }
      this.lastPadPoint = point;
      this.session.padMove(touch.identifier, point.x, point.y);
    }
    this.updateFinger(event);
  },

  onPadEnd(event) {
    if (!this.session) return;
    const remaining = event.touches || [];
    for (const touch of event.changedTouches || []) {
      this.session.padUp(touch.identifier);
    }
    if (
      !this.padMoved &&
      this.lastPadPoint &&
      Date.now() - this.padStartAt < 320 &&
      remaining.length === 0
    ) {
      this.addRipple(this.lastPadPoint.x, this.lastPadPoint.y, "left");
    }
    this.setData({
      fingerShow: remaining.length > 0,
      fingerTwo: remaining.length > 1,
    });
    if (remaining.length === 0) this.lastPadPoint = null;
  },

  onPadCancel() {
    if (this.session) this.session.padCancel();
    this.setData({ fingerShow: false, fingerTwo: false });
    this.lastPadPoint = null;
  },

  updateFinger(event) {
    const touches = event.touches || [];
    if (!touches.length) return;
    const now = Date.now();
    if (now - this.lastFingerAt < FINGER_INTERVAL_MS) return;
    this.lastFingerAt = now;
    const point = this.padPoint(touches[0]);
    this.setData({
      fingerShow: true,
      fingerX: point.x,
      fingerY: point.y,
      fingerTwo: touches.length > 1,
    });
  },

  addRipple(x, y, kind) {
    this.rippleId += 1;
    const ripple = { id: this.rippleId, x, y, kind };
    const next = this.data.ripples.concat(ripple).slice(-4);
    this.setData({ ripples: next });
    setTimeout(() => {
      this.setData({
        ripples: this.data.ripples.filter((item) => item.id !== ripple.id),
      });
    }, 480);
  },

  onRailStart(event) {
    const touch = (event.touches || [])[0];
    if (!touch) return;
    this.railLastY = touch.clientY;
    this.railFraction = 0;
    this.setData({ railActive: true });
  },

  onRailMove(event) {
    const touch = (event.touches || [])[0];
    if (!touch || !this.session) return;
    const delta = (this.railLastY - touch.clientY) * 4 + this.railFraction;
    const step = Math.trunc(delta);
    this.railFraction = delta - step;
    this.railLastY = touch.clientY;
    if (step !== 0) this.session.scrollBy(step);
  },

  onRailEnd() {
    this.setData({ railActive: false });
    this.railFraction = 0;
  },

  toggleDrag() {
    if (!this.session) return;
    this.dragLocked = !this.dragLocked;
    this.session.setDragLock(this.dragLocked);
    this.setData({ dragLocked: this.dragLocked });
    this.feedback(this.dragLocked ? "拖拽中 · 再点结束" : "拖拽结束");
  },

  pressBackspace() {
    if (!this.session) return;
    this.session.key("backspace", this.modifiers());
    this.feedback("⌫");
  },

  pressEnter() {
    if (!this.session) return;
    this.session.key("enter", this.modifiers());
    this.feedback("Enter");
  },

  modifiers() {
    return {
      ctrl: this.keyboardMods.ctrl,
      alt: this.keyboardMods.alt,
      shift: this.keyboardMods.shift,
    };
  },

  feedback(text) {
    if (wx.showToast) wx.showToast({ title: text, icon: "none", duration: 900 });
  },

  // ---------- voice input (WechatSI plugin) ----------

  setupVoice() {
    if (this.voiceManager) return true;
    if (typeof requirePlugin !== "function") {
      this.voiceUnavailable("当前环境不支持语音识别，请在真机微信中使用。");
      return false;
    }
    try {
      const plugin = requirePlugin("WechatSI");
      const manager = plugin.getRecordRecognitionManager();
      manager.onStart = () => {
        if (this.pageUnloaded) return;
        if (wx.vibrateShort) wx.vibrateShort({ type: "light" });
        this.setData({ voiceOn: true, voiceBusy: false });
        this.measureComposerSoon();
      };
      manager.onRecognize = (res) => {
        if (this.pageUnloaded) return;
        const result = (res && res.result) || "";
        if (!result || !this.data.voiceOn) return;
        this.voiceHadText = true;
        this.applyVoiceText(result);
      };
      manager.onStop = (res) => {
        if (this.pageUnloaded) return;
        const result = (res && res.result) || "";
        if (result) this.applyVoiceText(result);
        const heard = this.voiceHadText || !!result;
        this.voiceBase = "";
        this.voiceHadText = false;
        this.setData({ voiceOn: false, voiceBusy: false });
        this.measureComposerSoon();
        if (wx.vibrateShort) wx.vibrateShort({ type: "light" });
        if (!heard) this.feedback("没有识别到语音");
      };
      manager.onError = (res) => {
        if (this.pageUnloaded) return;
        const code = res && res.retcode;
        // -30011/-30012 only mean start-while-running or stop-while-idle.
        if (code !== -30011 && code !== -30012) {
          this.feedback(this.voiceErrorText(code, res && res.msg));
        }
        this.voiceBase = "";
        this.voiceHadText = false;
        this.setData({ voiceOn: false, voiceBusy: false });
        this.measureComposerSoon();
      };
      this.voiceManager = manager;
      return true;
    } catch (error) {
      console.warn("WechatSI unavailable", error);
      this.voiceUnavailable(
        "语音输入未启用。请先在微信公众平台「设置 → 第三方设置 → 插件管理」添加“微信同声传译”插件，再重新编译。",
      );
      return false;
    }
  },

  voiceErrorText(code, msg) {
    switch (code) {
      case -30001:
        return "录音失败，请检查麦克风";
      case -30002:
        return "录音被中断";
      case -30003:
        return "录音数据发送失败";
      case -30004:
        return "网络异常，未取到识别结果";
      case -30005:
        return "语音识别服务异常";
      case -30006:
        return "识别超时，请重试";
      case -30008:
        return "网络异常，请检查网络";
      case -30010:
        return "语音服务鉴权失败";
      case -40001:
        return "操作太频繁，请稍后再试";
      default:
        return msg ? String(msg).slice(0, 40) : "语音识别失败";
    }
  },

  voiceUnavailable(message) {
    if (wx.showModal) {
      wx.showModal({
        title: "语音输入不可用",
        content: message,
        showCancel: false,
        confirmText: "知道了",
      });
    } else {
      this.feedback(message);
    }
  },

  ensureMicPermission(callback) {
    if (!wx.getSetting || !wx.authorize) {
      callback();
      return;
    }
    const requestScope = () => this.requestMicScope(callback);
    // Proactively show the privacy agreement when the build enables it.
    // If the API or the configured guide is missing, still try the scope.
    if (wx.requirePrivacyAuthorize) {
      wx.requirePrivacyAuthorize({ success: requestScope, fail: requestScope });
    } else {
      requestScope();
    }
  },

  requestMicScope(callback) {
    wx.getSetting({
      success: (res) => {
        const state = (res.authSetting || {})["scope.record"];
        if (state === true) {
          callback();
          return;
        }
        if (state === false) {
          this.openMicSettings();
          return;
        }
        wx.authorize({
          scope: "scope.record",
          success: () => callback(),
          fail: () => this.openMicSettings(),
        });
      },
      fail: () => callback(),
    });
  },

  openMicSettings() {
    if (!wx.showModal) {
      this.feedback("需要麦克风权限");
      return;
    }
    wx.showModal({
      title: "需要麦克风权限",
      content: "语音输入需要使用麦克风。请在设置中允许“麦克风”后重试。",
      confirmText: "去设置",
      success: (res) => {
        if (!res.confirm || !wx.openSetting) return;
        wx.openSetting({
          success: (state) => {
            if (state.authSetting && state.authSetting["scope.record"]) {
              this.startVoice();
            }
          },
        });
      },
    });
  },

  toggleVoice() {
    if (this.data.voiceBusy) return;
    if (this.data.voiceOn) {
      this.stopVoice();
      return;
    }
    if (!this.setupVoice()) return;
    this.ensureMicPermission(() => this.startVoice());
  },

  startVoice() {
    if (!this.voiceManager) return;
    this.voiceBase = this.data.text || "";
    this.voiceHadText = false;
    this.setData({ voiceBusy: true, composerPanel: null });
    try {
      this.voiceManager.start({ duration: 60000, lang: "zh_CN" });
    } catch (error) {
      this.voiceBase = "";
      this.setData({ voiceOn: false, voiceBusy: false });
      this.feedback("无法启动录音");
    }
  },

  stopVoice() {
    if (!this.voiceManager || !this.data.voiceOn) return;
    this.setData({ voiceBusy: true });
    try {
      this.voiceManager.stop();
    } catch (error) {
      this.voiceBase = "";
      this.voiceHadText = false;
      this.setData({ voiceOn: false, voiceBusy: false });
    }
  },

  applyVoiceText(result) {
    let text = this.voiceBase || "";
    if (text && !/\s$/.test(text)) text += " ";
    text += result;
    this.setData({ text, textTrim: text.trim().length > 0 });
  },

  // ---------- composer ----------

  onInput(event) {
    const text = event.detail.value;
    this.setData({ text, textTrim: text.trim().length > 0 });
  },

  onComposerFocus() {
    if (this.data.composerPanel !== null) this.setData({ composerPanel: null });
    this.measureComposerSoon();
  },

  onSendConfirm() {
    this.sendFromComposer();
  },

  async sendFromComposer() {
    if (this.data.voiceOn) {
      this.stopVoice();
      return;
    }
    if (this.data.sending || !this.session) return;
    const text = this.data.text.trim();
    if (!text) return;
    this.setData({ sending: true });
    try {
      const result = await this.session.sendText(text, this.data.autoSend);
      if (result && result.status !== "failed") {
        this.setData({ text: "", textTrim: false });
      }
    } finally {
      this.setData({ sending: false });
    }
  },

  clearDraft() {
    this.setData({ text: "", textTrim: false });
  },

  openToolsMenu() {
    if (this.data.voiceOn) this.stopVoice();
    if (!this.session || !wx.showActionSheet) return;
    const items = [
      "发送记录",
      "发送文件",
      this.data.autoSend ? "切换为手动发送" : "切换为自动发送",
    ];
    wx.showActionSheet({
      itemList: items,
      success: (result) => {
        if (result.tapIndex === 0) this.openHistory();
        else if (result.tapIndex === 1) this.pickFile();
        else if (result.tapIndex === 2) this.toggleAutoSend();
      },
    });
  },

  toggleKeyboard() {
    this.openPanel(
      this.data.composerPanel === "keyboard" ? null : "keyboard",
    );
  },

  closeKeyboard() {
    this.openPanel(null);
  },

  openPanel(panel) {
    if (panel && this.data.voiceOn) this.stopVoice();
    if (panel && wx.hideKeyboard) {
      try {
        wx.hideKeyboard();
      } catch (error) {
        // Some DevTools builds do not expose hideKeyboard.
      }
    }
    this.setData({ composerPanel: panel });
    this.measureComposerSoon();
  },

  toggleMod(event) {
    const key = event.currentTarget.dataset.key;
    if (key === "ctrl" || key === "alt" || key === "shift") {
      this.keyboardMods[key] = !this.keyboardMods[key];
      const mods = this.data.keyboard.mods.map((item) => ({
        ...item,
        active: this.keyboardMods[item.key],
      }));
      this.setData({ keyboard: { ...this.data.keyboard, mods } });
    }
  },

  pressKey(event) {
    if (!this.session) return;
    const key = event.currentTarget.dataset.key;
    this.session.key(key, this.modifiers());
    this.feedback(core.keyLabel(key));
  },

  pressCombo(event) {
    if (!this.session) return;
    const combo = this.data.keyboard.combos[Number(event.currentTarget.dataset.index)];
    if (!combo) return;
    this.session.key(combo.key, {
      ctrl: !!combo.ctrl,
      alt: !!combo.alt,
      shift: !!combo.shift,
    });
    this.feedback(`${combo.modLabel} + ${combo.keyLabel}`);
  },

  measureComposerSoon() {
    setTimeout(() => this.measureComposer(), 60);
  },

  measureComposer() {
    wx.createSelectorQuery()
      .select("#composerShell")
      .boundingClientRect((rect) => {
        if (rect && rect.height) {
          this.setData({ composerH: Math.round(rect.height) });
        }
      })
      .exec();
  },
});
