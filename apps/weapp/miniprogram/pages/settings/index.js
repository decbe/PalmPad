const app = getApp();

Page({
  data: {
    snapshot: null,
    bootError: "",
    statusBarHeight: 24,
    volume: 80,
  },

  onLoad() {
    this.unsubscribe = null;
    this.measureChrome();
    app.onSession((session, error) => {
      if (error) {
        this.setData({ bootError: error });
        return;
      }
      this.session = session;
      this.unsubscribe = session.subscribe((snapshot) => {
        this.setData({
          snapshot,
          volume: Math.round((snapshot.prefs.volume || 0.8) * 100),
        });
      });
    });
  },

  onUnload() {
    if (this.unsubscribe) this.unsubscribe();
  },

  measureChrome() {
    let info = {};
    try {
      info = wx.getWindowInfo ? wx.getWindowInfo() : wx.getSystemInfoSync();
    } catch (error) {
      info = {};
    }
    this.setData({ statusBarHeight: info.statusBarHeight || 24 });
  },

  onBack() {
    wx.navigateBack({
      fail: () => wx.reLaunch({ url: "/pages/home/index" }),
    });
  },

  onHaptics(event) {
    if (this.session) this.session.setHaptics(Boolean(event.detail.value));
  },

  onVolume(event) {
    const volume = Number(event.detail.value) / 100;
    this.setData({ volume: Number(event.detail.value) });
    if (this.session) this.session.setVolume(volume);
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
    if (!this.session) return;
    this.session.disconnect();
    wx.showToast({ title: "已断开", icon: "none" });
  },

  onToggleAudio() {
    if (this.session) this.session.toggleAudio();
  },

  onCopyDiagnostics() {
    const snapshot = this.data.snapshot;
    if (!snapshot) return;
    const lines = [
      "PalmPad 微信小程序诊断",
      `基础库: ${snapshot.sdkVersion}`,
      `本机 IP: ${snapshot.localIp || "未知"}`,
      `设备: ${snapshot.deviceName}`,
      `电脑: ${snapshot.server ? `${snapshot.server.name} ${snapshot.server.host}:${snapshot.server.port} fp=${snapshot.server.fp}` : "未连接"}`,
      `实时音频: ${snapshot.capabilities.webAudio ? "支持" : "不支持"}`,
      `UDP 发现: ${snapshot.capabilities.udp ? "支持" : "不支持"}`,
      `TextEncoder: ${snapshot.capabilities.textEncoder ? "支持" : "缺失"}`,
      `BigInt: ${snapshot.capabilities.bigint ? "支持" : "缺失"}`,
      `最近错误: ${snapshot.error || "无"}`,
    ];
    wx.setClipboardData({ data: lines.join("\n") });
  },

  onOpenHome() {
    wx.reLaunch({ url: "/pages/home/index" });
  },
});
