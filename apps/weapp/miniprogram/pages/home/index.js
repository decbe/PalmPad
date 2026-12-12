const core = require("../../lib/palmpad.js");

const app = getApp();

function statusOf(snapshot) {
  if (!snapshot) return { text: "启动中", dot: "warn" };
  switch (snapshot.phase) {
    case "connected":
      return { text: snapshot.server ? snapshot.server.name : "已连接", dot: "on" };
    case "pairing":
      return { text: "确认配对码", dot: "warn" };
    case "connecting":
      return { text: "连接中…", dot: "warn" };
    case "discovering":
      return { text: "发现中…", dot: "warn" };
    default:
      return { text: "未连接", dot: "bad" };
  }
}

Page({
  data: {
    snapshot: null,
    phase: "idle",
    connected: false,
    pairing: false,
    bootError: "",
    statusText: "启动中",
    statusDot: "warn",
    text: "",
    sending: false,
    padUsed: false,
    padRect: { left: 0, top: 0, width: 0, height: 0 },
    statusBarHeight: 24,
    capsuleRight: 16,
    keyboardHeight: 0,
    showManual: false,
    manualHost: "",
    manualPort: "12000",
    manualToken: "",
    showApps: false,
    showHistory: false,
    showKeyboard: false,
    showDiagnostics: false,
    filePercent: 0,
    keyboard: {
      mods: [],
      edge: [],
      actions: [],
      combos: [],
      labels: {},
      active: {},
    },
  },

  onLoad() {
    this.unsubscribe = null;
    this.keyboardMods = { ctrl: false, alt: false, shift: false };
    this.prepareKeyboard();
    this.measureChrome();
    wx.onWindowResize &&
      wx.onWindowResize(() => {
        this.measureChrome();
        this.queryPad();
      });
    if (wx.onKeyboardHeightChange) {
      wx.onKeyboardHeightChange((result) => {
        this.setData({ keyboardHeight: result.height || 0 });
        this.queryPad();
      });
    }
    app.onSession((session, error) => {
      if (error) {
        this.setData({ bootError: error });
        return;
      }
      this.session = session;
      this.unsubscribe = session.subscribe((snapshot) => this.onSnapshot(snapshot));
      session.startDiscovery();
    });
  },

  onShow() {
    this.queryPad();
  },

  onUnload() {
    if (this.unsubscribe) this.unsubscribe();
    wx.offWindowResize && wx.offWindowResize();
    wx.offKeyboardHeightChange && wx.offKeyboardHeightChange();
    wx.setKeepScreenOn && wx.setKeepScreenOn({ keepScreenOn: false });
  },

  onShareAppMessage() {
    return {
      title: "PalmPad：手机即触控板",
      path: "/pages/home/index",
    };
  },

  prepareKeyboard() {
    const labels = {};
    for (const key of core.EDGE_KEYS.concat(core.ACTION_KEYS)) {
      labels[key] = core.keyLabel(key);
    }
    this.setData({
      keyboard: {
        mods: core.MOD_KEYS,
        edge: core.EDGE_KEYS,
        actions: core.ACTION_KEYS,
        combos: core.COMBOS,
        labels,
        active: {},
      },
    });
  },

  measureChrome() {
    let info = {};
    try {
      info = wx.getWindowInfo ? wx.getWindowInfo() : wx.getSystemInfoSync();
    } catch (error) {
      info = {};
    }
    let capsuleRight = 16;
    try {
      const menu = wx.getMenuButtonBoundingClientRect
        ? wx.getMenuButtonBoundingClientRect()
        : null;
      if (menu && info.windowWidth) {
        capsuleRight = Math.max(16, info.windowWidth - menu.left + 8);
      }
    } catch (error) {
      capsuleRight = 16;
    }
    this.setData({
      statusBarHeight: info.statusBarHeight || 24,
      capsuleRight,
    });
  },

  queryPad() {
    if (!this.data.connected) return;
    wx.createSelectorQuery()
      .in(this)
      .select("#pad")
      .boundingClientRect((rect) => {
        if (!rect) return;
        this.setData({
          padRect: {
            left: rect.left,
            top: rect.top,
            width: rect.width,
            height: rect.height,
          },
        });
      })
      .exec();
  },

  onSnapshot(snapshot) {
    const phase = snapshot.phase;
    const connected = phase === "connected";
    const pairing = phase === "pairing";
    const status = statusOf(snapshot);
    const apps = (snapshot.apps || []).map((item) => ({
      ...item,
      initial: (item.name || "?").slice(0, 1),
    }));
    const history = (snapshot.history || []).map((item) => ({
      ...item,
      when: core.relativeTime(item.at),
      appLabel: core.displayApp(item.app || ""),
    }));
    const filePercent =
      snapshot.file && snapshot.file.size > 0
        ? Math.min(100, Math.round((snapshot.file.sent / snapshot.file.size) * 100))
        : 0;
    this.setData({
      snapshot: { ...snapshot, apps, history },
      phase,
      connected,
      pairing,
      statusText: status.text,
      statusDot: status.dot,
      filePercent,
    });
    if (connected && this.lastConnected !== true) {
      this.lastConnected = true;
      wx.setKeepScreenOn && wx.setKeepScreenOn({ keepScreenOn: true });
      setTimeout(() => this.queryPad(), 50);
    } else if (!connected && this.lastConnected === true) {
      this.lastConnected = false;
      wx.setKeepScreenOn && wx.setKeepScreenOn({ keepScreenOn: false });
    }
  },

  /* ---------- setup ---------- */

  onScan() {
    if (!this.session) return;
    wx.scanCode({
      onlyFromCamera: false,
      success: (result) => {
        this.session.pairText(result.result);
      },
      fail: (error) => {
        const message = error && error.errMsg ? error.errMsg : "";
        if (message.indexOf("cancel") >= 0) return;
        wx.showToast({ title: "扫码失败", icon: "none" });
      },
    });
  },

  onDiscover() {
    if (this.session) this.session.startDiscovery();
  },

  onConnectDevice(event) {
    if (!this.session || !this.data.snapshot) return;
    const key = event.currentTarget.dataset.key;
    const device = this.data.snapshot.discovered.find((item) => item.key === key);
    if (device) this.session.connectDevice(device);
  },

  onToggleManual() {
    this.setData({ showManual: !this.data.showManual });
  },

  onManualHost(event) {
    this.setData({ manualHost: event.detail.value });
  },

  onManualPort(event) {
    this.setData({ manualPort: event.detail.value });
  },

  onManualToken(event) {
    this.setData({ manualToken: event.detail.value });
  },

  onManualConnect() {
    if (!this.session) return;
    const host = (this.data.manualHost || "").trim();
    const port = Number(this.data.manualPort || 12000);
    if (!host || !Number.isInteger(port) || port <= 0 || port > 65535) {
      wx.showToast({ title: "请输入正确的 IP 和端口", icon: "none" });
      return;
    }
    this.session.pair({
      host,
      port,
      token: (this.data.manualToken || "").trim() || undefined,
    });
  },

  onCancelPairing() {
    if (this.session) this.session.disconnect();
  },

  onForget(event) {
    const pk = event.currentTarget.dataset.pk;
    wx.showModal({
      title: "忘记这台电脑？",
      content: "下次使用需要重新扫码或确认配对码。",
      success: (result) => {
        if (result.confirm && this.session) this.session.forgetServer(pk);
      },
    });
  },

  onDisconnect() {
    wx.showModal({
      title: "断开连接？",
      success: (result) => {
        if (result.confirm && this.session) this.session.disconnect();
      },
    });
  },

  /* ---------- touchpad ---------- */

  padPoint(touch) {
    const rect = this.data.padRect;
    return {
      x: touch.clientX - rect.left,
      y: touch.clientY - rect.top,
    };
  },

  onPadStart(event) {
    if (!this.session) return;
    if (!this.data.padUsed) this.setData({ padUsed: true });
    for (const touch of event.changedTouches) {
      const point = this.padPoint(touch);
      this.session.padDown(touch.identifier, point.x, point.y);
    }
  },

  onPadMove(event) {
    if (!this.session) return;
    for (const touch of event.changedTouches) {
      const point = this.padPoint(touch);
      this.session.padMove(touch.identifier, point.x, point.y);
    }
  },

  onPadEnd(event) {
    if (!this.session) return;
    for (const touch of event.changedTouches) {
      this.session.padUp(touch.identifier);
    }
  },

  onPadCancel() {
    if (this.session) this.session.padCancel();
  },

  /* ---------- composer ---------- */

  onInput(event) {
    this.setData({ text: event.detail.value });
  },

  onSend() {
    if (!this.session || this.data.sending) return;
    const body = (this.data.text || "").trim();
    if (!body) return;
    this.setData({ sending: true });
    this.session
      .sendText(body)
      .then((result) => {
        this.setData({ sending: false });
        if (result && result.status !== "failed") {
          this.setData({ text: "" });
        } else if (result && result.detail) {
          wx.showToast({ title: result.detail, icon: "none" });
        }
      })
      .catch(() => this.setData({ sending: false }));
  },

  onPaste() {
    wx.getClipboardData({
      success: (result) => {
        if (result.data) this.setData({ text: result.data });
      },
      fail: () => wx.showToast({ title: "无法读取剪贴板", icon: "none" }),
    });
  },

  onToggleAutoSend() {
    if (!this.session || !this.data.snapshot) return;
    this.session.setAutoSend(!this.data.snapshot.autoSend);
  },

  /* ---------- apps / history / keyboard ---------- */

  onOpenApps() {
    this.setData({ showApps: true });
  },

  onCloseApps() {
    this.setData({ showApps: false });
  },

  onActivateApp(event) {
    if (!this.session) return;
    this.session.activateApp(event.currentTarget.dataset.id);
    this.setData({ showApps: false });
  },

  onOpenHistory() {
    if (this.session) this.session.requestHistory();
    this.setData({ showHistory: true });
  },

  onCloseHistory() {
    this.setData({ showHistory: false });
  },

  onCopyHistory(event) {
    wx.setClipboardData({ data: event.currentTarget.dataset.text || "" });
  },

  onResendHistory(event) {
    this.setData({
      text: event.currentTarget.dataset.text || "",
      showHistory: false,
    });
  },

  onToggleKeyboard() {
    this.setData({ showKeyboard: !this.data.showKeyboard });
  },

  onCloseKeyboard() {
    this.setData({ showKeyboard: false });
  },

  activeMods() {
    return {
      ctrl: Boolean(this.keyboardMods.ctrl),
      alt: Boolean(this.keyboardMods.alt),
      shift: Boolean(this.keyboardMods.shift),
    };
  },

  onModDown(event) {
    const key = event.currentTarget.dataset.key;
    if (!this.session || !this.keyboardMods.hasOwnProperty(key)) return;
    if (this.keyboardMods[key]) return;
    this.keyboardMods[key] = true;
    this.session.key(key, {}, "down");
    this.setData({ "keyboard.active": { ...this.keyboardMods } });
  },

  onModUp(event) {
    const key = event.currentTarget.dataset.key;
    if (!this.session || !this.keyboardMods.hasOwnProperty(key)) return;
    if (!this.keyboardMods[key]) return;
    this.keyboardMods[key] = false;
    this.session.key(key, {}, "up");
    this.setData({ "keyboard.active": { ...this.keyboardMods } });
  },

  onKey(event) {
    if (!this.session) return;
    this.session.key(event.currentTarget.dataset.key, this.activeMods());
  },

  onCombo(event) {
    if (!this.session) return;
    const key = event.currentTarget.dataset.key;
    const combo = this.data.keyboard.combos.find((item) => item.key === key);
    if (!combo) return;
    this.session.key(combo.key, {
      ctrl: Boolean(combo.ctrl),
      alt: Boolean(combo.alt),
      shift: Boolean(combo.shift),
    });
  },

  /* ---------- audio / files / settings ---------- */

  onToggleAudio() {
    if (this.session) this.session.toggleAudio();
  },

  onChooseFile() {
    if (this.session) this.session.chooseFile();
  },

  onClearFile() {
    if (this.session) this.session.clearFile();
  },

  onCancelFile() {
    if (this.session) this.session.cancelUpload();
  },

  onOpenSettings() {
    wx.navigateTo({ url: "/pages/settings/index" });
  },

  onOpenDiagnostics() {
    this.setData({ showDiagnostics: true });
  },

  onCloseDiagnostics() {
    this.setData({ showDiagnostics: false });
  },
});
