/**
 * PalmPad mini program entry.
 *
 * Order matters: runtime.install() must run before the bundle is required so
 * @noble captures the polyfilled crypto object; runtime.seed() fills the
 * synchronous random pool before the first identity key is generated.
 */

const runtime = require("./lib/runtime.js");
runtime.install();
const core = require("./lib/palmpad.js");

App({
  globalData: {
    session: null,
    error: null,
    waiters: [],
  },

  onLaunch() {
    const app = this;
    runtime
      .seed(wx)
      .then(() => {
        const session = new core.MiniSession(wx);
        app.globalData.session = session;
        try {
          wx.onNetworkStatusChange &&
            wx.onNetworkStatusChange((result) =>
              session.onNetworkChange(result.isConnected),
            );
          wx.onAudioInterruptionBegin &&
            wx.onAudioInterruptionBegin(() => session.suspendAudio());
          wx.onAudioInterruptionEnd &&
            wx.onAudioInterruptionEnd(() => session.resumeAudio());
        } catch (error) {
          // Older base libraries may not expose these; the session still works.
        }
        return session.init();
      })
      .then(() => app.notify())
      .catch((error) => {
        app.globalData.error =
          error && error.message ? error.message : String(error);
        app.notify();
      });
  },

  onSession(callback) {
    const session = this.globalData.session;
    if (session) {
      callback(session, null);
      return;
    }
    if (this.globalData.error) {
      callback(null, this.globalData.error);
      return;
    }
    this.globalData.waiters.push(callback);
  },

  notify() {
    const session = this.globalData.session;
    const error = this.globalData.error;
    const waiters = this.globalData.waiters;
    this.globalData.waiters = [];
    for (const callback of waiters) callback(session, error);
  },

  onShow() {
    if (this.globalData.session) this.globalData.session.onAppShow();
  },

  onHide() {
    if (this.globalData.session) this.globalData.session.onAppHide();
  },
});
