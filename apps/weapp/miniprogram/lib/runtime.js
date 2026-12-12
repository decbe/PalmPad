/**
 * Pre-bundle runtime for the PalmPad mini program.
 *
 * Real devices lack TextEncoder/TextDecoder/btoa/atob and a synchronous
 * crypto.getRandomValues. @noble reads `globalThis.crypto` when it loads, so
 * this file must run before `require('./palmpad.js')`:
 *
 *   const runtime = require('./lib/runtime.js');
 *   runtime.install();
 *   const core = require('./lib/palmpad.js');
 *   runtime.seed(wx).then(...);
 *
 * Randomness comes from `wx.getRandomValues` (async) into a 512 KiB pool; the
 * synchronous polyfill consumes it and refills at a low-water mark. Lane
 * nonces cost 24 B/frame, so a 256 KiB seed is roughly 100 s of continuous
 * pointer traffic.
 */

var root =
  typeof globalThis !== "undefined"
    ? globalThis
    : typeof global !== "undefined"
      ? global
      : this;

var POOL_SIZE = 512 * 1024;
var INITIAL_FILL = 256 * 1024;
var REFILL_AT = 64 * 1024;
var REFILL_CHUNK = 256 * 1024;

var pool = new Uint8Array(POOL_SIZE);
var poolStart = 0;
var poolEnd = 0;
var wxRef = null;
var seeded = false;
var pendingRefill = false;
var waiting = null;
var installedCrypto = false;

/* ---------- UTF-8 ---------- */

function encodeUtf8(input) {
  var text = String(input);
  var out = [];
  for (var index = 0; index < text.length; index += 1) {
    var code = text.charCodeAt(index);
    if (code >= 0xd800 && code <= 0xdbff && index + 1 < text.length) {
      var next = text.charCodeAt(index + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        index += 1;
      }
    }
    if (code < 0x80) {
      out.push(code);
    } else if (code < 0x800) {
      out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
    } else if (code < 0x10000) {
      out.push(
        0xe0 | (code >> 12),
        0x80 | ((code >> 6) & 0x3f),
        0x80 | (code & 0x3f),
      );
    } else {
      out.push(
        0xf0 | (code >> 18),
        0x80 | ((code >> 12) & 0x3f),
        0x80 | ((code >> 6) & 0x3f),
        0x80 | (code & 0x3f),
      );
    }
  }
  return new Uint8Array(out);
}

function decodeUtf8(bytes) {
  var out = "";
  var index = 0;
  while (index < bytes.length) {
    var first = bytes[index];
    index += 1;
    var code = 0xfffd;
    if (first < 0x80) {
      code = first;
    } else if (first >= 0xc2 && first <= 0xdf && index < bytes.length) {
      code = ((first & 0x1f) << 6) | (bytes[index] & 0x3f);
      index += 1;
    } else if (first >= 0xe0 && first <= 0xef && index + 1 < bytes.length) {
      code =
        ((first & 0x0f) << 12) |
        ((bytes[index] & 0x3f) << 6) |
        (bytes[index + 1] & 0x3f);
      index += 2;
    } else if (first >= 0xf0 && first <= 0xf4 && index + 2 < bytes.length) {
      code =
        ((first & 0x07) << 18) |
        ((bytes[index] & 0x3f) << 12) |
        ((bytes[index + 1] & 0x3f) << 6) |
        (bytes[index + 2] & 0x3f);
      index += 3;
    }
    if (code > 0xffff) {
      code -= 0x10000;
      out += String.fromCharCode(
        0xd800 + (code >> 10),
        0xdc00 + (code & 0x3ff),
      );
    } else {
      out += String.fromCharCode(code);
    }
  }
  return out;
}

function TextEncoderPolyfill() {}
TextEncoderPolyfill.prototype.encoding = "utf-8";
TextEncoderPolyfill.prototype.encode = function (input) {
  return encodeUtf8(input);
};

function TextDecoderPolyfill() {}
TextDecoderPolyfill.prototype.encoding = "utf-8";
TextDecoderPolyfill.prototype.decode = function (input) {
  if (input === undefined || input === null) return "";
  var bytes =
    input instanceof Uint8Array
      ? input
      : input instanceof ArrayBuffer
        ? new Uint8Array(input)
        : new Uint8Array(input.buffer || input);
  return decodeUtf8(bytes);
};

/* ---------- base64 ---------- */

var BASE64 =
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

function btoaPolyfill(input) {
  var text = String(input);
  var out = "";
  for (var index = 0; index < text.length; index += 3) {
    var a = text.charCodeAt(index);
    var hasB = index + 1 < text.length;
    var hasC = index + 2 < text.length;
    var b = hasB ? text.charCodeAt(index + 1) : 0;
    var c = hasC ? text.charCodeAt(index + 2) : 0;
    if (a > 255 || b > 255 || c > 255) {
      throw new Error("btoa: invalid character");
    }
    var triple = (a << 16) | (b << 8) | c;
    out += BASE64[(triple >> 18) & 63];
    out += BASE64[(triple >> 12) & 63];
    out += hasB ? BASE64[(triple >> 6) & 63] : "=";
    out += hasC ? BASE64[triple & 63] : "=";
  }
  return out;
}

function atobPolyfill(input) {
  var text = String(input).replace(/=+$/, "");
  var out = "";
  var bits = 0;
  var accumulator = 0;
  for (var index = 0; index < text.length; index += 1) {
    var value = BASE64.indexOf(text.charAt(index));
    if (value < 0) throw new Error("atob: invalid character");
    accumulator = (accumulator << 6) | value;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out += String.fromCharCode((accumulator >> bits) & 0xff);
    }
  }
  return out;
}

/* ---------- synchronous CSPRNG pool ---------- */

function fillFromWx() {
  if (!wxRef || pendingRefill) return;
  var remaining = poolEnd - poolStart;
  if (remaining > REFILL_AT) return;
  if (poolStart > 0) {
    pool.copyWithin(0, poolStart, poolEnd);
    poolEnd -= poolStart;
    poolStart = 0;
  }
  var space = pool.length - poolEnd;
  if (space < REFILL_AT) return;
  var length = Math.min(REFILL_CHUNK, space);
  if (length <= 0) return;
  if (typeof wxRef.getRandomValues !== "function") {
    if (waiting) {
      var missing = waiting;
      waiting = null;
      missing.reject(new Error("当前微信版本缺少安全随机数接口"));
    }
    return;
  }
  pendingRefill = true;
  try {
    wxRef.getRandomValues({
      length: length,
      success: function (result) {
        pendingRefill = false;
        try {
          var bytes = new Uint8Array(result.randomValues);
          var writable = Math.min(bytes.length, pool.length - poolEnd);
          pool.set(bytes.subarray(0, writable), poolEnd);
          poolEnd += writable;
          seeded = true;
          if (waiting) {
            var done = waiting;
            waiting = null;
            done.resolve();
          }
        } catch (error) {
          if (waiting) {
            var failed = waiting;
            waiting = null;
            failed.reject(error);
          }
        }
      },
      fail: function () {
        pendingRefill = false;
        if (waiting) {
          var failed = waiting;
          waiting = null;
          failed.reject(new Error("获取安全随机数失败"));
        }
      },
    });
  } catch (error) {
    pendingRefill = false;
    if (waiting) {
      var failed = waiting;
      waiting = null;
      failed.reject(error);
    }
  }
}

function installCrypto() {
  if (root.crypto && typeof root.crypto.getRandomValues === "function") {
    return;
  }
  root.crypto = {
    getRandomValues: function (view) {
      if (!view || typeof view.byteLength !== "number") {
        throw new TypeError("crypto.getRandomValues requires an ArrayBufferView");
      }
      var need = view.byteLength;
      if (poolEnd - poolStart < need) {
        throw new Error("安全随机数池已耗尽，请重新打开 PalmPad");
      }
      var target = new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
      target.set(pool.subarray(poolStart, poolStart + need));
      poolStart += need;
      fillFromWx();
      return view;
    },
  };
  installedCrypto = true;
}

function install() {
  if (typeof root.TextEncoder === "undefined") {
    root.TextEncoder = TextEncoderPolyfill;
  }
  if (typeof root.TextDecoder === "undefined") {
    root.TextDecoder = TextDecoderPolyfill;
  }
  if (typeof root.btoa === "undefined") root.btoa = btoaPolyfill;
  if (typeof root.atob === "undefined") root.atob = atobPolyfill;
  installCrypto();
}

/**
 * Seed the synchronous pool. Resolves immediately when the runtime already has
 * a native crypto.getRandomValues (DevTools / Node tests).
 */
function seed(wx) {
  wxRef = wx;
  if (!installedCrypto) return Promise.resolve();
  if (seeded) return Promise.resolve();
  if (waiting) return waiting.promise;
  var promise = new Promise(function (resolve, reject) {
    waiting = { resolve: resolve, reject: reject, promise: null };
  });
  waiting.promise = promise;
  fillFromWx();
  return promise;
}

module.exports = {
  install: install,
  seed: seed,
  encodeUtf8: encodeUtf8,
  decodeUtf8: decodeUtf8,
};
