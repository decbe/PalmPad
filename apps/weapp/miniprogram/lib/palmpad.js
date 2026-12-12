"use strict";
var __create = Object.create;
var __defProp = Object.defineProperty;
var __getOwnPropDesc = Object.getOwnPropertyDescriptor;
var __getOwnPropNames = Object.getOwnPropertyNames;
var __getProtoOf = Object.getPrototypeOf;
var __hasOwnProp = Object.prototype.hasOwnProperty;
var __defNormalProp = (obj, key, value) => key in obj ? __defProp(obj, key, { enumerable: true, configurable: true, writable: true, value }) : obj[key] = value;
var __commonJS = (cb, mod2) => function __require() {
  return mod2 || (0, cb[__getOwnPropNames(cb)[0]])((mod2 = { exports: {} }).exports, mod2), mod2.exports;
};
var __export = (target, all) => {
  for (var name in all)
    __defProp(target, name, { get: all[name], enumerable: true });
};
var __copyProps = (to, from, except, desc) => {
  if (from && typeof from === "object" || typeof from === "function") {
    for (let key of __getOwnPropNames(from))
      if (!__hasOwnProp.call(to, key) && key !== except)
        __defProp(to, key, { get: () => from[key], enumerable: !(desc = __getOwnPropDesc(from, key)) || desc.enumerable });
  }
  return to;
};
var __toESM = (mod2, isNodeMode, target) => (target = mod2 != null ? __create(__getProtoOf(mod2)) : {}, __copyProps(
  // If the importer is in node compatibility mode or this is not an ESM
  // file that has been converted to a CommonJS file using a Babel-
  // compatible transform (i.e. "__esModule" has not been set), then set
  // "default" to the CommonJS "module.exports" for node compatibility.
  isNodeMode || !mod2 || !mod2.__esModule ? __defProp(target, "default", { value: mod2, enumerable: true }) : target,
  mod2
));
var __toCommonJS = (mod2) => __copyProps(__defProp({}, "__esModule", { value: true }), mod2);
var __publicField = (obj, key, value) => __defNormalProp(obj, typeof key !== "symbol" ? key + "" : key, value);

// web/node_modules/@msgpack/msgpack/dist.cjs/utils/utf8.cjs
var require_utf8 = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/utils/utf8.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.utf8Count = utf8Count;
    exports.utf8EncodeJs = utf8EncodeJs;
    exports.utf8EncodeTE = utf8EncodeTE;
    exports.utf8Encode = utf8Encode;
    exports.utf8DecodeJs = utf8DecodeJs;
    exports.utf8DecodeTD = utf8DecodeTD;
    exports.utf8Decode = utf8Decode;
    function utf8Count(str) {
      const strLength = str.length;
      let byteLength = 0;
      let pos = 0;
      while (pos < strLength) {
        let value = str.charCodeAt(pos++);
        if ((value & 4294967168) === 0) {
          byteLength++;
          continue;
        } else if ((value & 4294965248) === 0) {
          byteLength += 2;
        } else {
          if (value >= 55296 && value <= 56319) {
            if (pos < strLength) {
              const extra = str.charCodeAt(pos);
              if ((extra & 64512) === 56320) {
                ++pos;
                value = ((value & 1023) << 10) + (extra & 1023) + 65536;
              }
            }
          }
          if ((value & 4294901760) === 0) {
            byteLength += 3;
          } else {
            byteLength += 4;
          }
        }
      }
      return byteLength;
    }
    function utf8EncodeJs(str, output, outputOffset) {
      const strLength = str.length;
      let offset = outputOffset;
      let pos = 0;
      while (pos < strLength) {
        let value = str.charCodeAt(pos++);
        if ((value & 4294967168) === 0) {
          output[offset++] = value;
          continue;
        } else if ((value & 4294965248) === 0) {
          output[offset++] = value >> 6 & 31 | 192;
        } else {
          if (value >= 55296 && value <= 56319) {
            if (pos < strLength) {
              const extra = str.charCodeAt(pos);
              if ((extra & 64512) === 56320) {
                ++pos;
                value = ((value & 1023) << 10) + (extra & 1023) + 65536;
              }
            }
          }
          if ((value & 4294901760) === 0) {
            output[offset++] = value >> 12 & 15 | 224;
            output[offset++] = value >> 6 & 63 | 128;
          } else {
            output[offset++] = value >> 18 & 7 | 240;
            output[offset++] = value >> 12 & 63 | 128;
            output[offset++] = value >> 6 & 63 | 128;
          }
        }
        output[offset++] = value & 63 | 128;
      }
    }
    var sharedTextEncoder = new TextEncoder();
    var TEXT_ENCODER_THRESHOLD = 50;
    function utf8EncodeTE(str, output, outputOffset) {
      sharedTextEncoder.encodeInto(str, output.subarray(outputOffset));
    }
    function utf8Encode(str, output, outputOffset) {
      if (str.length > TEXT_ENCODER_THRESHOLD) {
        utf8EncodeTE(str, output, outputOffset);
      } else {
        utf8EncodeJs(str, output, outputOffset);
      }
    }
    var CHUNK_SIZE = 4096;
    function utf8DecodeJs(bytes, inputOffset, byteLength) {
      let offset = inputOffset;
      const end = offset + byteLength;
      const units = [];
      let result = "";
      while (offset < end) {
        const byte1 = bytes[offset++];
        if ((byte1 & 128) === 0) {
          units.push(byte1);
        } else if ((byte1 & 224) === 192) {
          const byte2 = bytes[offset++] & 63;
          units.push((byte1 & 31) << 6 | byte2);
        } else if ((byte1 & 240) === 224) {
          const byte2 = bytes[offset++] & 63;
          const byte3 = bytes[offset++] & 63;
          units.push((byte1 & 31) << 12 | byte2 << 6 | byte3);
        } else if ((byte1 & 248) === 240) {
          const byte2 = bytes[offset++] & 63;
          const byte3 = bytes[offset++] & 63;
          const byte4 = bytes[offset++] & 63;
          let unit = (byte1 & 7) << 18 | byte2 << 12 | byte3 << 6 | byte4;
          if (unit > 65535) {
            unit -= 65536;
            units.push(unit >>> 10 & 1023 | 55296);
            unit = 56320 | unit & 1023;
          }
          units.push(unit);
        } else {
          units.push(byte1);
        }
        if (units.length >= CHUNK_SIZE) {
          result += String.fromCharCode(...units);
          units.length = 0;
        }
      }
      if (units.length > 0) {
        result += String.fromCharCode(...units);
      }
      return result;
    }
    var sharedTextDecoder = new TextDecoder();
    var TEXT_DECODER_THRESHOLD = 200;
    function utf8DecodeTD(bytes, inputOffset, byteLength) {
      const stringBytes = bytes.subarray(inputOffset, inputOffset + byteLength);
      return sharedTextDecoder.decode(stringBytes);
    }
    function utf8Decode(bytes, inputOffset, byteLength) {
      if (byteLength > TEXT_DECODER_THRESHOLD) {
        return utf8DecodeTD(bytes, inputOffset, byteLength);
      } else {
        return utf8DecodeJs(bytes, inputOffset, byteLength);
      }
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/ExtData.cjs
var require_ExtData = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/ExtData.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.ExtData = void 0;
    var ExtData = class {
      constructor(type, data) {
        __publicField(this, "type");
        __publicField(this, "data");
        this.type = type;
        this.data = data;
      }
    };
    exports.ExtData = ExtData;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/DecodeError.cjs
var require_DecodeError = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/DecodeError.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.DecodeError = void 0;
    var DecodeError = class _DecodeError extends Error {
      constructor(message) {
        super(message);
        const proto = Object.create(_DecodeError.prototype);
        Object.setPrototypeOf(this, proto);
        Object.defineProperty(this, "name", {
          configurable: true,
          enumerable: false,
          value: _DecodeError.name
        });
      }
    };
    exports.DecodeError = DecodeError;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/utils/int.cjs
var require_int = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/utils/int.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.UINT32_MAX = void 0;
    exports.setUint64 = setUint64;
    exports.setInt64 = setInt64;
    exports.getInt64 = getInt64;
    exports.getUint64 = getUint64;
    exports.UINT32_MAX = 4294967295;
    function setUint64(view, offset, value) {
      const high = value / 4294967296;
      const low = value;
      view.setUint32(offset, high);
      view.setUint32(offset + 4, low);
    }
    function setInt64(view, offset, value) {
      const high = Math.floor(value / 4294967296);
      const low = value;
      view.setUint32(offset, high);
      view.setUint32(offset + 4, low);
    }
    function getInt64(view, offset) {
      const high = view.getInt32(offset);
      const low = view.getUint32(offset + 4);
      return high * 4294967296 + low;
    }
    function getUint64(view, offset) {
      const high = view.getUint32(offset);
      const low = view.getUint32(offset + 4);
      return high * 4294967296 + low;
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/timestamp.cjs
var require_timestamp = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/timestamp.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.timestampExtension = exports.EXT_TIMESTAMP = void 0;
    exports.encodeTimeSpecToTimestamp = encodeTimeSpecToTimestamp;
    exports.encodeDateToTimeSpec = encodeDateToTimeSpec;
    exports.encodeTimestampExtension = encodeTimestampExtension;
    exports.decodeTimestampToTimeSpec = decodeTimestampToTimeSpec;
    exports.decodeTimestampExtension = decodeTimestampExtension;
    var DecodeError_ts_1 = require_DecodeError();
    var int_ts_1 = require_int();
    exports.EXT_TIMESTAMP = -1;
    var TIMESTAMP32_MAX_SEC = 4294967296 - 1;
    var TIMESTAMP64_MAX_SEC = 17179869184 - 1;
    function encodeTimeSpecToTimestamp({ sec, nsec }) {
      if (sec >= 0 && nsec >= 0 && sec <= TIMESTAMP64_MAX_SEC) {
        if (nsec === 0 && sec <= TIMESTAMP32_MAX_SEC) {
          const rv = new Uint8Array(4);
          const view = new DataView(rv.buffer);
          view.setUint32(0, sec);
          return rv;
        } else {
          const secHigh = sec / 4294967296;
          const secLow = sec & 4294967295;
          const rv = new Uint8Array(8);
          const view = new DataView(rv.buffer);
          view.setUint32(0, nsec << 2 | secHigh & 3);
          view.setUint32(4, secLow);
          return rv;
        }
      } else {
        const rv = new Uint8Array(12);
        const view = new DataView(rv.buffer);
        view.setUint32(0, nsec);
        (0, int_ts_1.setInt64)(view, 4, sec);
        return rv;
      }
    }
    function encodeDateToTimeSpec(date) {
      const msec = date.getTime();
      const sec = Math.floor(msec / 1e3);
      const nsec = (msec - sec * 1e3) * 1e6;
      const nsecInSec = Math.floor(nsec / 1e9);
      return {
        sec: sec + nsecInSec,
        nsec: nsec - nsecInSec * 1e9
      };
    }
    function encodeTimestampExtension(object) {
      if (object instanceof Date) {
        const timeSpec = encodeDateToTimeSpec(object);
        return encodeTimeSpecToTimestamp(timeSpec);
      } else {
        return null;
      }
    }
    function decodeTimestampToTimeSpec(data) {
      const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
      switch (data.byteLength) {
        case 4: {
          const sec = view.getUint32(0);
          const nsec = 0;
          return { sec, nsec };
        }
        case 8: {
          const nsec30AndSecHigh2 = view.getUint32(0);
          const secLow32 = view.getUint32(4);
          const sec = (nsec30AndSecHigh2 & 3) * 4294967296 + secLow32;
          const nsec = nsec30AndSecHigh2 >>> 2;
          return { sec, nsec };
        }
        case 12: {
          const sec = (0, int_ts_1.getInt64)(view, 4);
          const nsec = view.getUint32(0);
          return { sec, nsec };
        }
        default:
          throw new DecodeError_ts_1.DecodeError(`Unrecognized data size for timestamp (expected 4, 8, or 12): ${data.length}`);
      }
    }
    function decodeTimestampExtension(data) {
      const timeSpec = decodeTimestampToTimeSpec(data);
      return new Date(timeSpec.sec * 1e3 + timeSpec.nsec / 1e6);
    }
    exports.timestampExtension = {
      type: exports.EXT_TIMESTAMP,
      encode: encodeTimestampExtension,
      decode: decodeTimestampExtension
    };
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/ExtensionCodec.cjs
var require_ExtensionCodec = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/ExtensionCodec.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.ExtensionCodec = void 0;
    var ExtData_ts_1 = require_ExtData();
    var timestamp_ts_1 = require_timestamp();
    var _ExtensionCodec = class _ExtensionCodec {
      constructor() {
        // ensures ExtensionCodecType<X> matches ExtensionCodec<X>
        // this will make type errors a lot more clear
        // eslint-disable-next-line @typescript-eslint/naming-convention
        __publicField(this, "__brand");
        // built-in extensions
        __publicField(this, "builtInEncoders", []);
        __publicField(this, "builtInDecoders", []);
        // custom extensions
        __publicField(this, "encoders", []);
        __publicField(this, "decoders", []);
        this.register(timestamp_ts_1.timestampExtension);
      }
      register({ type, encode: encode2, decode: decode4 }) {
        if (type >= 0) {
          this.encoders[type] = encode2;
          this.decoders[type] = decode4;
        } else {
          const index = -1 - type;
          this.builtInEncoders[index] = encode2;
          this.builtInDecoders[index] = decode4;
        }
      }
      tryToEncode(object, context) {
        for (let i = 0; i < this.builtInEncoders.length; i++) {
          const encodeExt = this.builtInEncoders[i];
          if (encodeExt != null) {
            const data = encodeExt(object, context);
            if (data != null) {
              const type = -1 - i;
              return new ExtData_ts_1.ExtData(type, data);
            }
          }
        }
        for (let i = 0; i < this.encoders.length; i++) {
          const encodeExt = this.encoders[i];
          if (encodeExt != null) {
            const data = encodeExt(object, context);
            if (data != null) {
              const type = i;
              return new ExtData_ts_1.ExtData(type, data);
            }
          }
        }
        if (object instanceof ExtData_ts_1.ExtData) {
          return object;
        }
        return null;
      }
      decode(data, type, context) {
        const decodeExt = type < 0 ? this.builtInDecoders[-1 - type] : this.decoders[type];
        if (decodeExt) {
          return decodeExt(data, type, context);
        } else {
          return new ExtData_ts_1.ExtData(type, data);
        }
      }
    };
    __publicField(_ExtensionCodec, "defaultCodec", new _ExtensionCodec());
    var ExtensionCodec = _ExtensionCodec;
    exports.ExtensionCodec = ExtensionCodec;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/utils/typedArrays.cjs
var require_typedArrays = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/utils/typedArrays.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.ensureUint8Array = ensureUint8Array;
    function isArrayBufferLike(buffer) {
      return buffer instanceof ArrayBuffer || typeof SharedArrayBuffer !== "undefined" && buffer instanceof SharedArrayBuffer;
    }
    function ensureUint8Array(buffer) {
      if (buffer instanceof Uint8Array) {
        return buffer;
      } else if (ArrayBuffer.isView(buffer)) {
        return new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
      } else if (isArrayBufferLike(buffer)) {
        return new Uint8Array(buffer);
      } else {
        return Uint8Array.from(buffer);
      }
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/Encoder.cjs
var require_Encoder = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/Encoder.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.Encoder = exports.DEFAULT_INITIAL_BUFFER_SIZE = exports.DEFAULT_MAX_DEPTH = void 0;
    var utf8_ts_1 = require_utf8();
    var ExtensionCodec_ts_1 = require_ExtensionCodec();
    var int_ts_1 = require_int();
    var typedArrays_ts_1 = require_typedArrays();
    exports.DEFAULT_MAX_DEPTH = 100;
    exports.DEFAULT_INITIAL_BUFFER_SIZE = 2048;
    var Encoder = class _Encoder {
      constructor(options) {
        __publicField(this, "extensionCodec");
        __publicField(this, "context");
        __publicField(this, "useBigInt64");
        __publicField(this, "maxDepth");
        __publicField(this, "initialBufferSize");
        __publicField(this, "sortKeys");
        __publicField(this, "forceFloat32");
        __publicField(this, "ignoreUndefined");
        __publicField(this, "forceIntegerToFloat");
        __publicField(this, "pos");
        __publicField(this, "view");
        __publicField(this, "bytes");
        __publicField(this, "entered", false);
        this.extensionCodec = options?.extensionCodec ?? ExtensionCodec_ts_1.ExtensionCodec.defaultCodec;
        this.context = options?.context;
        this.useBigInt64 = options?.useBigInt64 ?? false;
        this.maxDepth = options?.maxDepth ?? exports.DEFAULT_MAX_DEPTH;
        this.initialBufferSize = options?.initialBufferSize ?? exports.DEFAULT_INITIAL_BUFFER_SIZE;
        this.sortKeys = options?.sortKeys ?? false;
        this.forceFloat32 = options?.forceFloat32 ?? false;
        this.ignoreUndefined = options?.ignoreUndefined ?? false;
        this.forceIntegerToFloat = options?.forceIntegerToFloat ?? false;
        this.pos = 0;
        this.view = new DataView(new ArrayBuffer(this.initialBufferSize));
        this.bytes = new Uint8Array(this.view.buffer);
      }
      clone() {
        return new _Encoder({
          extensionCodec: this.extensionCodec,
          context: this.context,
          useBigInt64: this.useBigInt64,
          maxDepth: this.maxDepth,
          initialBufferSize: this.initialBufferSize,
          sortKeys: this.sortKeys,
          forceFloat32: this.forceFloat32,
          ignoreUndefined: this.ignoreUndefined,
          forceIntegerToFloat: this.forceIntegerToFloat
        });
      }
      reinitializeState() {
        this.pos = 0;
      }
      /**
       * This is almost equivalent to {@link Encoder#encode}, but it returns an reference of the encoder's internal buffer and thus much faster than {@link Encoder#encode}.
       *
       * @returns Encodes the object and returns a shared reference the encoder's internal buffer.
       */
      encodeSharedRef(object) {
        if (this.entered) {
          const instance = this.clone();
          return instance.encodeSharedRef(object);
        }
        try {
          this.entered = true;
          this.reinitializeState();
          this.doEncode(object, 1);
          return this.bytes.subarray(0, this.pos);
        } finally {
          this.entered = false;
        }
      }
      /**
       * @returns Encodes the object and returns a copy of the encoder's internal buffer.
       */
      encode(object) {
        if (this.entered) {
          const instance = this.clone();
          return instance.encode(object);
        }
        try {
          this.entered = true;
          this.reinitializeState();
          this.doEncode(object, 1);
          return this.bytes.slice(0, this.pos);
        } finally {
          this.entered = false;
        }
      }
      doEncode(object, depth) {
        if (depth > this.maxDepth) {
          throw new Error(`Too deep objects in depth ${depth}`);
        }
        if (object == null) {
          this.encodeNil();
        } else if (typeof object === "boolean") {
          this.encodeBoolean(object);
        } else if (typeof object === "number") {
          if (!this.forceIntegerToFloat) {
            this.encodeNumber(object);
          } else {
            this.encodeNumberAsFloat(object);
          }
        } else if (typeof object === "string") {
          this.encodeString(object);
        } else if (this.useBigInt64 && typeof object === "bigint") {
          this.encodeBigInt64(object);
        } else {
          this.encodeObject(object, depth);
        }
      }
      ensureBufferSizeToWrite(sizeToWrite) {
        const requiredSize = this.pos + sizeToWrite;
        if (this.view.byteLength < requiredSize) {
          this.resizeBuffer(requiredSize * 2);
        }
      }
      resizeBuffer(newSize) {
        const newBuffer = new ArrayBuffer(newSize);
        const newBytes = new Uint8Array(newBuffer);
        const newView = new DataView(newBuffer);
        newBytes.set(this.bytes);
        this.view = newView;
        this.bytes = newBytes;
      }
      encodeNil() {
        this.writeU8(192);
      }
      encodeBoolean(object) {
        if (object === false) {
          this.writeU8(194);
        } else {
          this.writeU8(195);
        }
      }
      encodeNumber(object) {
        if (!this.forceIntegerToFloat && Number.isSafeInteger(object)) {
          if (object >= 0) {
            if (object < 128) {
              this.writeU8(object);
            } else if (object < 256) {
              this.writeU8(204);
              this.writeU8(object);
            } else if (object < 65536) {
              this.writeU8(205);
              this.writeU16(object);
            } else if (object < 4294967296) {
              this.writeU8(206);
              this.writeU32(object);
            } else if (!this.useBigInt64) {
              this.writeU8(207);
              this.writeU64(object);
            } else {
              this.encodeNumberAsFloat(object);
            }
          } else {
            if (object >= -32) {
              this.writeU8(224 | object + 32);
            } else if (object >= -128) {
              this.writeU8(208);
              this.writeI8(object);
            } else if (object >= -32768) {
              this.writeU8(209);
              this.writeI16(object);
            } else if (object >= -2147483648) {
              this.writeU8(210);
              this.writeI32(object);
            } else if (!this.useBigInt64) {
              this.writeU8(211);
              this.writeI64(object);
            } else {
              this.encodeNumberAsFloat(object);
            }
          }
        } else {
          this.encodeNumberAsFloat(object);
        }
      }
      encodeNumberAsFloat(object) {
        if (this.forceFloat32) {
          this.writeU8(202);
          this.writeF32(object);
        } else {
          this.writeU8(203);
          this.writeF64(object);
        }
      }
      encodeBigInt64(object) {
        if (object >= BigInt(0)) {
          this.writeU8(207);
          this.writeBigUint64(object);
        } else {
          this.writeU8(211);
          this.writeBigInt64(object);
        }
      }
      writeStringHeader(byteLength) {
        if (byteLength < 32) {
          this.writeU8(160 + byteLength);
        } else if (byteLength < 256) {
          this.writeU8(217);
          this.writeU8(byteLength);
        } else if (byteLength < 65536) {
          this.writeU8(218);
          this.writeU16(byteLength);
        } else if (byteLength < 4294967296) {
          this.writeU8(219);
          this.writeU32(byteLength);
        } else {
          throw new Error(`Too long string: ${byteLength} bytes in UTF-8`);
        }
      }
      encodeString(object) {
        const maxHeaderSize = 1 + 4;
        const byteLength = (0, utf8_ts_1.utf8Count)(object);
        this.ensureBufferSizeToWrite(maxHeaderSize + byteLength);
        this.writeStringHeader(byteLength);
        (0, utf8_ts_1.utf8Encode)(object, this.bytes, this.pos);
        this.pos += byteLength;
      }
      encodeObject(object, depth) {
        const ext = this.extensionCodec.tryToEncode(object, this.context);
        if (ext != null) {
          this.encodeExtension(ext);
        } else if (Array.isArray(object)) {
          this.encodeArray(object, depth);
        } else if (ArrayBuffer.isView(object)) {
          this.encodeBinary(object);
        } else if (typeof object === "object") {
          this.encodeMap(object, depth);
        } else {
          throw new Error(`Unrecognized object: ${Object.prototype.toString.apply(object)}`);
        }
      }
      encodeBinary(object) {
        const size = object.byteLength;
        if (size < 256) {
          this.writeU8(196);
          this.writeU8(size);
        } else if (size < 65536) {
          this.writeU8(197);
          this.writeU16(size);
        } else if (size < 4294967296) {
          this.writeU8(198);
          this.writeU32(size);
        } else {
          throw new Error(`Too large binary: ${size}`);
        }
        const bytes = (0, typedArrays_ts_1.ensureUint8Array)(object);
        this.writeU8a(bytes);
      }
      encodeArray(object, depth) {
        const size = object.length;
        if (size < 16) {
          this.writeU8(144 + size);
        } else if (size < 65536) {
          this.writeU8(220);
          this.writeU16(size);
        } else if (size < 4294967296) {
          this.writeU8(221);
          this.writeU32(size);
        } else {
          throw new Error(`Too large array: ${size}`);
        }
        for (const item of object) {
          this.doEncode(item, depth + 1);
        }
      }
      countWithoutUndefined(object, keys) {
        let count = 0;
        for (const key of keys) {
          if (object[key] !== void 0) {
            count++;
          }
        }
        return count;
      }
      encodeMap(object, depth) {
        const keys = Object.keys(object);
        if (this.sortKeys) {
          keys.sort();
        }
        const size = this.ignoreUndefined ? this.countWithoutUndefined(object, keys) : keys.length;
        if (size < 16) {
          this.writeU8(128 + size);
        } else if (size < 65536) {
          this.writeU8(222);
          this.writeU16(size);
        } else if (size < 4294967296) {
          this.writeU8(223);
          this.writeU32(size);
        } else {
          throw new Error(`Too large map object: ${size}`);
        }
        for (const key of keys) {
          const value = object[key];
          if (!(this.ignoreUndefined && value === void 0)) {
            this.encodeString(key);
            this.doEncode(value, depth + 1);
          }
        }
      }
      encodeExtension(ext) {
        if (typeof ext.data === "function") {
          const data = ext.data(this.pos + 6);
          const size2 = data.length;
          if (size2 >= 4294967296) {
            throw new Error(`Too large extension object: ${size2}`);
          }
          this.writeU8(201);
          this.writeU32(size2);
          this.writeI8(ext.type);
          this.writeU8a(data);
          return;
        }
        const size = ext.data.length;
        if (size === 1) {
          this.writeU8(212);
        } else if (size === 2) {
          this.writeU8(213);
        } else if (size === 4) {
          this.writeU8(214);
        } else if (size === 8) {
          this.writeU8(215);
        } else if (size === 16) {
          this.writeU8(216);
        } else if (size < 256) {
          this.writeU8(199);
          this.writeU8(size);
        } else if (size < 65536) {
          this.writeU8(200);
          this.writeU16(size);
        } else if (size < 4294967296) {
          this.writeU8(201);
          this.writeU32(size);
        } else {
          throw new Error(`Too large extension object: ${size}`);
        }
        this.writeI8(ext.type);
        this.writeU8a(ext.data);
      }
      writeU8(value) {
        this.ensureBufferSizeToWrite(1);
        this.view.setUint8(this.pos, value);
        this.pos++;
      }
      writeU8a(values) {
        const size = values.length;
        this.ensureBufferSizeToWrite(size);
        this.bytes.set(values, this.pos);
        this.pos += size;
      }
      writeI8(value) {
        this.ensureBufferSizeToWrite(1);
        this.view.setInt8(this.pos, value);
        this.pos++;
      }
      writeU16(value) {
        this.ensureBufferSizeToWrite(2);
        this.view.setUint16(this.pos, value);
        this.pos += 2;
      }
      writeI16(value) {
        this.ensureBufferSizeToWrite(2);
        this.view.setInt16(this.pos, value);
        this.pos += 2;
      }
      writeU32(value) {
        this.ensureBufferSizeToWrite(4);
        this.view.setUint32(this.pos, value);
        this.pos += 4;
      }
      writeI32(value) {
        this.ensureBufferSizeToWrite(4);
        this.view.setInt32(this.pos, value);
        this.pos += 4;
      }
      writeF32(value) {
        this.ensureBufferSizeToWrite(4);
        this.view.setFloat32(this.pos, value);
        this.pos += 4;
      }
      writeF64(value) {
        this.ensureBufferSizeToWrite(8);
        this.view.setFloat64(this.pos, value);
        this.pos += 8;
      }
      writeU64(value) {
        this.ensureBufferSizeToWrite(8);
        (0, int_ts_1.setUint64)(this.view, this.pos, value);
        this.pos += 8;
      }
      writeI64(value) {
        this.ensureBufferSizeToWrite(8);
        (0, int_ts_1.setInt64)(this.view, this.pos, value);
        this.pos += 8;
      }
      writeBigUint64(value) {
        this.ensureBufferSizeToWrite(8);
        this.view.setBigUint64(this.pos, value);
        this.pos += 8;
      }
      writeBigInt64(value) {
        this.ensureBufferSizeToWrite(8);
        this.view.setBigInt64(this.pos, value);
        this.pos += 8;
      }
    };
    exports.Encoder = Encoder;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/encode.cjs
var require_encode = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/encode.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.encode = encode2;
    var Encoder_ts_1 = require_Encoder();
    function encode2(value, options) {
      const encoder = new Encoder_ts_1.Encoder(options);
      return encoder.encodeSharedRef(value);
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/utils/prettyByte.cjs
var require_prettyByte = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/utils/prettyByte.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.prettyByte = prettyByte;
    function prettyByte(byte) {
      return `${byte < 0 ? "-" : ""}0x${Math.abs(byte).toString(16).padStart(2, "0")}`;
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/CachedKeyDecoder.cjs
var require_CachedKeyDecoder = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/CachedKeyDecoder.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.CachedKeyDecoder = void 0;
    var utf8_ts_1 = require_utf8();
    var DEFAULT_MAX_KEY_LENGTH = 16;
    var DEFAULT_MAX_LENGTH_PER_KEY = 16;
    var CachedKeyDecoder = class {
      constructor(maxKeyLength = DEFAULT_MAX_KEY_LENGTH, maxLengthPerKey = DEFAULT_MAX_LENGTH_PER_KEY) {
        __publicField(this, "hit", 0);
        __publicField(this, "miss", 0);
        __publicField(this, "caches");
        __publicField(this, "maxKeyLength");
        __publicField(this, "maxLengthPerKey");
        this.maxKeyLength = maxKeyLength;
        this.maxLengthPerKey = maxLengthPerKey;
        this.caches = [];
        for (let i = 0; i < this.maxKeyLength; i++) {
          this.caches.push([]);
        }
      }
      canBeCached(byteLength) {
        return byteLength > 0 && byteLength <= this.maxKeyLength;
      }
      find(bytes, inputOffset, byteLength) {
        const records = this.caches[byteLength - 1];
        FIND_CHUNK: for (const record of records) {
          const recordBytes = record.bytes;
          for (let j = 0; j < byteLength; j++) {
            if (recordBytes[j] !== bytes[inputOffset + j]) {
              continue FIND_CHUNK;
            }
          }
          return record.str;
        }
        return null;
      }
      store(bytes, value) {
        const records = this.caches[bytes.length - 1];
        const record = { bytes, str: value };
        if (records.length >= this.maxLengthPerKey) {
          records[Math.random() * records.length | 0] = record;
        } else {
          records.push(record);
        }
      }
      decode(bytes, inputOffset, byteLength) {
        const cachedValue = this.find(bytes, inputOffset, byteLength);
        if (cachedValue != null) {
          this.hit++;
          return cachedValue;
        }
        this.miss++;
        const str = (0, utf8_ts_1.utf8DecodeJs)(bytes, inputOffset, byteLength);
        const slicedCopyOfBytes = Uint8Array.prototype.slice.call(bytes, inputOffset, inputOffset + byteLength);
        this.store(slicedCopyOfBytes, str);
        return str;
      }
    };
    exports.CachedKeyDecoder = CachedKeyDecoder;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/Decoder.cjs
var require_Decoder = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/Decoder.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.Decoder = void 0;
    var prettyByte_ts_1 = require_prettyByte();
    var ExtensionCodec_ts_1 = require_ExtensionCodec();
    var int_ts_1 = require_int();
    var utf8_ts_1 = require_utf8();
    var typedArrays_ts_1 = require_typedArrays();
    var CachedKeyDecoder_ts_1 = require_CachedKeyDecoder();
    var DecodeError_ts_1 = require_DecodeError();
    var STATE_ARRAY = "array";
    var STATE_MAP_KEY = "map_key";
    var STATE_MAP_VALUE = "map_value";
    var mapKeyConverter = (key) => {
      if (typeof key === "string" || typeof key === "number") {
        return key;
      }
      throw new DecodeError_ts_1.DecodeError("The type of key must be string or number but " + typeof key);
    };
    var StackPool = class {
      constructor() {
        __publicField(this, "stack", []);
        __publicField(this, "stackHeadPosition", -1);
      }
      get length() {
        return this.stackHeadPosition + 1;
      }
      top() {
        return this.stack[this.stackHeadPosition];
      }
      pushArrayState(size) {
        const state = this.getUninitializedStateFromPool();
        state.type = STATE_ARRAY;
        state.position = 0;
        state.size = size;
        state.array = new Array(size);
      }
      pushMapState(size) {
        const state = this.getUninitializedStateFromPool();
        state.type = STATE_MAP_KEY;
        state.readCount = 0;
        state.size = size;
        state.map = {};
      }
      getUninitializedStateFromPool() {
        this.stackHeadPosition++;
        if (this.stackHeadPosition === this.stack.length) {
          const partialState = {
            type: void 0,
            size: 0,
            array: void 0,
            position: 0,
            readCount: 0,
            map: void 0,
            key: null
          };
          this.stack.push(partialState);
        }
        return this.stack[this.stackHeadPosition];
      }
      release(state) {
        const topStackState = this.stack[this.stackHeadPosition];
        if (topStackState !== state) {
          throw new Error("Invalid stack state. Released state is not on top of the stack.");
        }
        if (state.type === STATE_ARRAY) {
          const partialState = state;
          partialState.size = 0;
          partialState.array = void 0;
          partialState.position = 0;
          partialState.type = void 0;
        }
        if (state.type === STATE_MAP_KEY || state.type === STATE_MAP_VALUE) {
          const partialState = state;
          partialState.size = 0;
          partialState.map = void 0;
          partialState.readCount = 0;
          partialState.type = void 0;
        }
        this.stackHeadPosition--;
      }
      reset() {
        this.stack.length = 0;
        this.stackHeadPosition = -1;
      }
    };
    var HEAD_BYTE_REQUIRED = -1;
    var EMPTY_VIEW = new DataView(new ArrayBuffer(0));
    var EMPTY_BYTES = new Uint8Array(EMPTY_VIEW.buffer);
    try {
      EMPTY_VIEW.getInt8(0);
    } catch (e) {
      if (!(e instanceof RangeError)) {
        throw new Error("This module is not supported in the current JavaScript engine because DataView does not throw RangeError on out-of-bounds access");
      }
    }
    var MORE_DATA = new RangeError("Insufficient data");
    var sharedCachedKeyDecoder = new CachedKeyDecoder_ts_1.CachedKeyDecoder();
    var Decoder = class _Decoder {
      constructor(options) {
        __publicField(this, "extensionCodec");
        __publicField(this, "context");
        __publicField(this, "useBigInt64");
        __publicField(this, "rawStrings");
        __publicField(this, "maxStrLength");
        __publicField(this, "maxBinLength");
        __publicField(this, "maxArrayLength");
        __publicField(this, "maxMapLength");
        __publicField(this, "maxExtLength");
        __publicField(this, "keyDecoder");
        __publicField(this, "mapKeyConverter");
        __publicField(this, "totalPos", 0);
        __publicField(this, "pos", 0);
        __publicField(this, "view", EMPTY_VIEW);
        __publicField(this, "bytes", EMPTY_BYTES);
        __publicField(this, "headByte", HEAD_BYTE_REQUIRED);
        __publicField(this, "stack", new StackPool());
        __publicField(this, "entered", false);
        this.extensionCodec = options?.extensionCodec ?? ExtensionCodec_ts_1.ExtensionCodec.defaultCodec;
        this.context = options?.context;
        this.useBigInt64 = options?.useBigInt64 ?? false;
        this.rawStrings = options?.rawStrings ?? false;
        this.maxStrLength = options?.maxStrLength ?? int_ts_1.UINT32_MAX;
        this.maxBinLength = options?.maxBinLength ?? int_ts_1.UINT32_MAX;
        this.maxArrayLength = options?.maxArrayLength ?? int_ts_1.UINT32_MAX;
        this.maxMapLength = options?.maxMapLength ?? int_ts_1.UINT32_MAX;
        this.maxExtLength = options?.maxExtLength ?? int_ts_1.UINT32_MAX;
        this.keyDecoder = options?.keyDecoder !== void 0 ? options.keyDecoder : sharedCachedKeyDecoder;
        this.mapKeyConverter = options?.mapKeyConverter ?? mapKeyConverter;
      }
      clone() {
        return new _Decoder({
          extensionCodec: this.extensionCodec,
          context: this.context,
          useBigInt64: this.useBigInt64,
          rawStrings: this.rawStrings,
          maxStrLength: this.maxStrLength,
          maxBinLength: this.maxBinLength,
          maxArrayLength: this.maxArrayLength,
          maxMapLength: this.maxMapLength,
          maxExtLength: this.maxExtLength,
          keyDecoder: this.keyDecoder
        });
      }
      reinitializeState() {
        this.totalPos = 0;
        this.headByte = HEAD_BYTE_REQUIRED;
        this.stack.reset();
      }
      setBuffer(buffer) {
        const bytes = (0, typedArrays_ts_1.ensureUint8Array)(buffer);
        this.bytes = bytes;
        this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        this.pos = 0;
      }
      appendBuffer(buffer) {
        if (this.headByte === HEAD_BYTE_REQUIRED && !this.hasRemaining(1)) {
          this.setBuffer(buffer);
        } else {
          const remainingData = this.bytes.subarray(this.pos);
          const newData = (0, typedArrays_ts_1.ensureUint8Array)(buffer);
          const newBuffer = new Uint8Array(remainingData.length + newData.length);
          newBuffer.set(remainingData);
          newBuffer.set(newData, remainingData.length);
          this.setBuffer(newBuffer);
        }
      }
      hasRemaining(size) {
        return this.view.byteLength - this.pos >= size;
      }
      createExtraByteError(posToShow) {
        const { view, pos } = this;
        return new RangeError(`Extra ${view.byteLength - pos} of ${view.byteLength} byte(s) found at buffer[${posToShow}]`);
      }
      /**
       * @throws {@link DecodeError}
       * @throws {@link RangeError}
       */
      decode(buffer) {
        if (this.entered) {
          const instance = this.clone();
          return instance.decode(buffer);
        }
        try {
          this.entered = true;
          this.reinitializeState();
          this.setBuffer(buffer);
          const object = this.doDecodeSync();
          if (this.hasRemaining(1)) {
            throw this.createExtraByteError(this.pos);
          }
          return object;
        } finally {
          this.entered = false;
        }
      }
      *decodeMulti(buffer) {
        if (this.entered) {
          const instance = this.clone();
          yield* instance.decodeMulti(buffer);
          return;
        }
        try {
          this.entered = true;
          this.reinitializeState();
          this.setBuffer(buffer);
          while (this.hasRemaining(1)) {
            yield this.doDecodeSync();
          }
        } finally {
          this.entered = false;
        }
      }
      async decodeAsync(stream) {
        if (this.entered) {
          const instance = this.clone();
          return instance.decodeAsync(stream);
        }
        try {
          this.entered = true;
          let decoded = false;
          let object;
          for await (const buffer of stream) {
            if (decoded) {
              this.entered = false;
              throw this.createExtraByteError(this.totalPos);
            }
            this.appendBuffer(buffer);
            try {
              object = this.doDecodeSync();
              decoded = true;
            } catch (e) {
              if (!(e instanceof RangeError)) {
                throw e;
              }
            }
            this.totalPos += this.pos;
          }
          if (decoded) {
            if (this.hasRemaining(1)) {
              throw this.createExtraByteError(this.totalPos);
            }
            return object;
          }
          const { headByte, pos, totalPos } = this;
          throw new RangeError(`Insufficient data in parsing ${(0, prettyByte_ts_1.prettyByte)(headByte)} at ${totalPos} (${pos} in the current buffer)`);
        } finally {
          this.entered = false;
        }
      }
      decodeArrayStream(stream) {
        return this.decodeMultiAsync(stream, true);
      }
      decodeStream(stream) {
        return this.decodeMultiAsync(stream, false);
      }
      async *decodeMultiAsync(stream, isArray) {
        if (this.entered) {
          const instance = this.clone();
          yield* instance.decodeMultiAsync(stream, isArray);
          return;
        }
        try {
          this.entered = true;
          let isArrayHeaderRequired = isArray;
          let arrayItemsLeft = -1;
          for await (const buffer of stream) {
            if (isArray && arrayItemsLeft === 0) {
              throw this.createExtraByteError(this.totalPos);
            }
            this.appendBuffer(buffer);
            if (isArrayHeaderRequired) {
              arrayItemsLeft = this.readArraySize();
              isArrayHeaderRequired = false;
              this.complete();
            }
            try {
              while (true) {
                yield this.doDecodeSync();
                if (--arrayItemsLeft === 0) {
                  break;
                }
              }
            } catch (e) {
              if (!(e instanceof RangeError)) {
                throw e;
              }
            }
            this.totalPos += this.pos;
          }
        } finally {
          this.entered = false;
        }
      }
      doDecodeSync() {
        DECODE: while (true) {
          const headByte = this.readHeadByte();
          let object;
          if (headByte >= 224) {
            object = headByte - 256;
          } else if (headByte < 192) {
            if (headByte < 128) {
              object = headByte;
            } else if (headByte < 144) {
              const size = headByte - 128;
              if (size !== 0) {
                this.pushMapState(size);
                this.complete();
                continue DECODE;
              } else {
                object = {};
              }
            } else if (headByte < 160) {
              const size = headByte - 144;
              if (size !== 0) {
                this.pushArrayState(size);
                this.complete();
                continue DECODE;
              } else {
                object = [];
              }
            } else {
              const byteLength = headByte - 160;
              object = this.decodeString(byteLength, 0);
            }
          } else if (headByte === 192) {
            object = null;
          } else if (headByte === 194) {
            object = false;
          } else if (headByte === 195) {
            object = true;
          } else if (headByte === 202) {
            object = this.readF32();
          } else if (headByte === 203) {
            object = this.readF64();
          } else if (headByte === 204) {
            object = this.readU8();
          } else if (headByte === 205) {
            object = this.readU16();
          } else if (headByte === 206) {
            object = this.readU32();
          } else if (headByte === 207) {
            if (this.useBigInt64) {
              object = this.readU64AsBigInt();
            } else {
              object = this.readU64();
            }
          } else if (headByte === 208) {
            object = this.readI8();
          } else if (headByte === 209) {
            object = this.readI16();
          } else if (headByte === 210) {
            object = this.readI32();
          } else if (headByte === 211) {
            if (this.useBigInt64) {
              object = this.readI64AsBigInt();
            } else {
              object = this.readI64();
            }
          } else if (headByte === 217) {
            const byteLength = this.lookU8();
            object = this.decodeString(byteLength, 1);
          } else if (headByte === 218) {
            const byteLength = this.lookU16();
            object = this.decodeString(byteLength, 2);
          } else if (headByte === 219) {
            const byteLength = this.lookU32();
            object = this.decodeString(byteLength, 4);
          } else if (headByte === 220) {
            const size = this.readU16();
            if (size !== 0) {
              this.pushArrayState(size);
              this.complete();
              continue DECODE;
            } else {
              object = [];
            }
          } else if (headByte === 221) {
            const size = this.readU32();
            if (size !== 0) {
              this.pushArrayState(size);
              this.complete();
              continue DECODE;
            } else {
              object = [];
            }
          } else if (headByte === 222) {
            const size = this.readU16();
            if (size !== 0) {
              this.pushMapState(size);
              this.complete();
              continue DECODE;
            } else {
              object = {};
            }
          } else if (headByte === 223) {
            const size = this.readU32();
            if (size !== 0) {
              this.pushMapState(size);
              this.complete();
              continue DECODE;
            } else {
              object = {};
            }
          } else if (headByte === 196) {
            const size = this.lookU8();
            object = this.decodeBinary(size, 1);
          } else if (headByte === 197) {
            const size = this.lookU16();
            object = this.decodeBinary(size, 2);
          } else if (headByte === 198) {
            const size = this.lookU32();
            object = this.decodeBinary(size, 4);
          } else if (headByte === 212) {
            object = this.decodeExtension(1, 0);
          } else if (headByte === 213) {
            object = this.decodeExtension(2, 0);
          } else if (headByte === 214) {
            object = this.decodeExtension(4, 0);
          } else if (headByte === 215) {
            object = this.decodeExtension(8, 0);
          } else if (headByte === 216) {
            object = this.decodeExtension(16, 0);
          } else if (headByte === 199) {
            const size = this.lookU8();
            object = this.decodeExtension(size, 1);
          } else if (headByte === 200) {
            const size = this.lookU16();
            object = this.decodeExtension(size, 2);
          } else if (headByte === 201) {
            const size = this.lookU32();
            object = this.decodeExtension(size, 4);
          } else {
            throw new DecodeError_ts_1.DecodeError(`Unrecognized type byte: ${(0, prettyByte_ts_1.prettyByte)(headByte)}`);
          }
          this.complete();
          const stack = this.stack;
          while (stack.length > 0) {
            const state = stack.top();
            if (state.type === STATE_ARRAY) {
              state.array[state.position] = object;
              state.position++;
              if (state.position === state.size) {
                object = state.array;
                stack.release(state);
              } else {
                continue DECODE;
              }
            } else if (state.type === STATE_MAP_KEY) {
              if (object === "__proto__") {
                throw new DecodeError_ts_1.DecodeError("The key __proto__ is not allowed");
              }
              state.key = this.mapKeyConverter(object);
              state.type = STATE_MAP_VALUE;
              continue DECODE;
            } else {
              state.map[state.key] = object;
              state.readCount++;
              if (state.readCount === state.size) {
                object = state.map;
                stack.release(state);
              } else {
                state.key = null;
                state.type = STATE_MAP_KEY;
                continue DECODE;
              }
            }
          }
          return object;
        }
      }
      readHeadByte() {
        if (this.headByte === HEAD_BYTE_REQUIRED) {
          this.headByte = this.readU8();
        }
        return this.headByte;
      }
      complete() {
        this.headByte = HEAD_BYTE_REQUIRED;
      }
      readArraySize() {
        const headByte = this.readHeadByte();
        switch (headByte) {
          case 220:
            return this.readU16();
          case 221:
            return this.readU32();
          default: {
            if (headByte < 160) {
              return headByte - 144;
            } else {
              throw new DecodeError_ts_1.DecodeError(`Unrecognized array type byte: ${(0, prettyByte_ts_1.prettyByte)(headByte)}`);
            }
          }
        }
      }
      pushMapState(size) {
        if (size > this.maxMapLength) {
          throw new DecodeError_ts_1.DecodeError(`Max length exceeded: map length (${size}) > maxMapLengthLength (${this.maxMapLength})`);
        }
        this.stack.pushMapState(size);
      }
      pushArrayState(size) {
        if (size > this.maxArrayLength) {
          throw new DecodeError_ts_1.DecodeError(`Max length exceeded: array length (${size}) > maxArrayLength (${this.maxArrayLength})`);
        }
        this.stack.pushArrayState(size);
      }
      decodeString(byteLength, headerOffset) {
        if (!this.rawStrings || this.stateIsMapKey()) {
          return this.decodeUtf8String(byteLength, headerOffset);
        }
        return this.decodeBinary(byteLength, headerOffset);
      }
      /**
       * @throws {@link RangeError}
       */
      decodeUtf8String(byteLength, headerOffset) {
        if (byteLength > this.maxStrLength) {
          throw new DecodeError_ts_1.DecodeError(`Max length exceeded: UTF-8 byte length (${byteLength}) > maxStrLength (${this.maxStrLength})`);
        }
        if (this.bytes.byteLength < this.pos + headerOffset + byteLength) {
          throw MORE_DATA;
        }
        const offset = this.pos + headerOffset;
        let object;
        if (this.stateIsMapKey() && this.keyDecoder?.canBeCached(byteLength)) {
          object = this.keyDecoder.decode(this.bytes, offset, byteLength);
        } else {
          object = (0, utf8_ts_1.utf8Decode)(this.bytes, offset, byteLength);
        }
        this.pos += headerOffset + byteLength;
        return object;
      }
      stateIsMapKey() {
        if (this.stack.length > 0) {
          const state = this.stack.top();
          return state.type === STATE_MAP_KEY;
        }
        return false;
      }
      /**
       * @throws {@link RangeError}
       */
      decodeBinary(byteLength, headOffset) {
        if (byteLength > this.maxBinLength) {
          throw new DecodeError_ts_1.DecodeError(`Max length exceeded: bin length (${byteLength}) > maxBinLength (${this.maxBinLength})`);
        }
        if (!this.hasRemaining(byteLength + headOffset)) {
          throw MORE_DATA;
        }
        const offset = this.pos + headOffset;
        const object = this.bytes.subarray(offset, offset + byteLength);
        this.pos += headOffset + byteLength;
        return object;
      }
      decodeExtension(size, headOffset) {
        if (size > this.maxExtLength) {
          throw new DecodeError_ts_1.DecodeError(`Max length exceeded: ext length (${size}) > maxExtLength (${this.maxExtLength})`);
        }
        const extType = this.view.getInt8(this.pos + headOffset);
        const data = this.decodeBinary(
          size,
          headOffset + 1
          /* extType */
        );
        return this.extensionCodec.decode(data, extType, this.context);
      }
      lookU8() {
        return this.view.getUint8(this.pos);
      }
      lookU16() {
        return this.view.getUint16(this.pos);
      }
      lookU32() {
        return this.view.getUint32(this.pos);
      }
      readU8() {
        const value = this.view.getUint8(this.pos);
        this.pos++;
        return value;
      }
      readI8() {
        const value = this.view.getInt8(this.pos);
        this.pos++;
        return value;
      }
      readU16() {
        const value = this.view.getUint16(this.pos);
        this.pos += 2;
        return value;
      }
      readI16() {
        const value = this.view.getInt16(this.pos);
        this.pos += 2;
        return value;
      }
      readU32() {
        const value = this.view.getUint32(this.pos);
        this.pos += 4;
        return value;
      }
      readI32() {
        const value = this.view.getInt32(this.pos);
        this.pos += 4;
        return value;
      }
      readU64() {
        const value = (0, int_ts_1.getUint64)(this.view, this.pos);
        this.pos += 8;
        return value;
      }
      readI64() {
        const value = (0, int_ts_1.getInt64)(this.view, this.pos);
        this.pos += 8;
        return value;
      }
      readU64AsBigInt() {
        const value = this.view.getBigUint64(this.pos);
        this.pos += 8;
        return value;
      }
      readI64AsBigInt() {
        const value = this.view.getBigInt64(this.pos);
        this.pos += 8;
        return value;
      }
      readF32() {
        const value = this.view.getFloat32(this.pos);
        this.pos += 4;
        return value;
      }
      readF64() {
        const value = this.view.getFloat64(this.pos);
        this.pos += 8;
        return value;
      }
    };
    exports.Decoder = Decoder;
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/decode.cjs
var require_decode = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/decode.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.decode = decode4;
    exports.decodeMulti = decodeMulti;
    var Decoder_ts_1 = require_Decoder();
    function decode4(buffer, options) {
      const decoder = new Decoder_ts_1.Decoder(options);
      return decoder.decode(buffer);
    }
    function decodeMulti(buffer, options) {
      const decoder = new Decoder_ts_1.Decoder(options);
      return decoder.decodeMulti(buffer);
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/utils/stream.cjs
var require_stream = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/utils/stream.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.isAsyncIterable = isAsyncIterable;
    exports.asyncIterableFromStream = asyncIterableFromStream;
    exports.ensureAsyncIterable = ensureAsyncIterable;
    function isAsyncIterable(object) {
      return object[Symbol.asyncIterator] != null;
    }
    async function* asyncIterableFromStream(stream) {
      const reader = stream.getReader();
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) {
            return;
          }
          yield value;
        }
      } finally {
        reader.releaseLock();
      }
    }
    function ensureAsyncIterable(streamLike) {
      if (isAsyncIterable(streamLike)) {
        return streamLike;
      } else {
        return asyncIterableFromStream(streamLike);
      }
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/decodeAsync.cjs
var require_decodeAsync = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/decodeAsync.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.decodeAsync = decodeAsync;
    exports.decodeArrayStream = decodeArrayStream;
    exports.decodeMultiStream = decodeMultiStream;
    var Decoder_ts_1 = require_Decoder();
    var stream_ts_1 = require_stream();
    async function decodeAsync(streamLike, options) {
      const stream = (0, stream_ts_1.ensureAsyncIterable)(streamLike);
      const decoder = new Decoder_ts_1.Decoder(options);
      return decoder.decodeAsync(stream);
    }
    function decodeArrayStream(streamLike, options) {
      const stream = (0, stream_ts_1.ensureAsyncIterable)(streamLike);
      const decoder = new Decoder_ts_1.Decoder(options);
      return decoder.decodeArrayStream(stream);
    }
    function decodeMultiStream(streamLike, options) {
      const stream = (0, stream_ts_1.ensureAsyncIterable)(streamLike);
      const decoder = new Decoder_ts_1.Decoder(options);
      return decoder.decodeStream(stream);
    }
  }
});

// web/node_modules/@msgpack/msgpack/dist.cjs/index.cjs
var require_dist = __commonJS({
  "web/node_modules/@msgpack/msgpack/dist.cjs/index.cjs"(exports) {
    "use strict";
    Object.defineProperty(exports, "__esModule", { value: true });
    exports.decodeTimestampExtension = exports.encodeTimestampExtension = exports.decodeTimestampToTimeSpec = exports.encodeTimeSpecToTimestamp = exports.encodeDateToTimeSpec = exports.EXT_TIMESTAMP = exports.ExtData = exports.ExtensionCodec = exports.Encoder = exports.DecodeError = exports.Decoder = exports.decodeMultiStream = exports.decodeArrayStream = exports.decodeAsync = exports.decodeMulti = exports.decode = exports.encode = void 0;
    var encode_ts_1 = require_encode();
    Object.defineProperty(exports, "encode", { enumerable: true, get: function() {
      return encode_ts_1.encode;
    } });
    var decode_ts_1 = require_decode();
    Object.defineProperty(exports, "decode", { enumerable: true, get: function() {
      return decode_ts_1.decode;
    } });
    Object.defineProperty(exports, "decodeMulti", { enumerable: true, get: function() {
      return decode_ts_1.decodeMulti;
    } });
    var decodeAsync_ts_1 = require_decodeAsync();
    Object.defineProperty(exports, "decodeAsync", { enumerable: true, get: function() {
      return decodeAsync_ts_1.decodeAsync;
    } });
    Object.defineProperty(exports, "decodeArrayStream", { enumerable: true, get: function() {
      return decodeAsync_ts_1.decodeArrayStream;
    } });
    Object.defineProperty(exports, "decodeMultiStream", { enumerable: true, get: function() {
      return decodeAsync_ts_1.decodeMultiStream;
    } });
    var Decoder_ts_1 = require_Decoder();
    Object.defineProperty(exports, "Decoder", { enumerable: true, get: function() {
      return Decoder_ts_1.Decoder;
    } });
    var DecodeError_ts_1 = require_DecodeError();
    Object.defineProperty(exports, "DecodeError", { enumerable: true, get: function() {
      return DecodeError_ts_1.DecodeError;
    } });
    var Encoder_ts_1 = require_Encoder();
    Object.defineProperty(exports, "Encoder", { enumerable: true, get: function() {
      return Encoder_ts_1.Encoder;
    } });
    var ExtensionCodec_ts_1 = require_ExtensionCodec();
    Object.defineProperty(exports, "ExtensionCodec", { enumerable: true, get: function() {
      return ExtensionCodec_ts_1.ExtensionCodec;
    } });
    var ExtData_ts_1 = require_ExtData();
    Object.defineProperty(exports, "ExtData", { enumerable: true, get: function() {
      return ExtData_ts_1.ExtData;
    } });
    var timestamp_ts_1 = require_timestamp();
    Object.defineProperty(exports, "EXT_TIMESTAMP", { enumerable: true, get: function() {
      return timestamp_ts_1.EXT_TIMESTAMP;
    } });
    Object.defineProperty(exports, "encodeDateToTimeSpec", { enumerable: true, get: function() {
      return timestamp_ts_1.encodeDateToTimeSpec;
    } });
    Object.defineProperty(exports, "encodeTimeSpecToTimestamp", { enumerable: true, get: function() {
      return timestamp_ts_1.encodeTimeSpecToTimestamp;
    } });
    Object.defineProperty(exports, "decodeTimestampToTimeSpec", { enumerable: true, get: function() {
      return timestamp_ts_1.decodeTimestampToTimeSpec;
    } });
    Object.defineProperty(exports, "encodeTimestampExtension", { enumerable: true, get: function() {
      return timestamp_ts_1.encodeTimestampExtension;
    } });
    Object.defineProperty(exports, "decodeTimestampExtension", { enumerable: true, get: function() {
      return timestamp_ts_1.decodeTimestampExtension;
    } });
  }
});

// web/src/weapp/index.ts
var index_exports = {};
__export(index_exports, {
  ACTION_KEYS: () => ACTION_KEYS,
  COMBOS: () => COMBOS,
  DEFAULT_HUD: () => DEFAULT_HUD,
  DEFAULT_POINTER: () => DEFAULT_POINTER,
  DEFAULT_PORT: () => DEFAULT_PORT,
  DISCOVER_PORT: () => DISCOVER_PORT,
  DISCOVER_REQUEST: () => DISCOVER_REQUEST,
  EDGE_KEYS: () => EDGE_KEYS,
  KIND_PCM_S16LE: () => KIND_PCM_S16LE,
  MINI_CAPABILITIES: () => MINI_CAPABILITIES,
  MOD_KEYS: () => MOD_KEYS,
  MiniAudio: () => MiniAudio,
  MiniSession: () => MiniSession,
  PCM_CODEC: () => PCM_CODEC,
  PointerMotion: () => PointerMotion,
  TouchpadTracker: () => TouchpadTracker,
  WxSocket: () => WxSocket,
  audioAvailable: () => audioAvailable,
  deviceName: () => deviceName,
  discover: () => discover,
  displayApp: () => displayApp,
  formatAddress: () => formatAddress,
  formatFields: () => formatFields,
  formatMain: () => formatMain,
  formatVars: () => formatVars,
  fromBase64Url: () => fromBase64Url,
  fullTime: () => fullTime,
  isModifier: () => isModifier,
  keyLabel: () => keyLabel,
  localIp: () => localIp,
  parsePairing: () => parsePairing,
  probeHealth: () => probeHealth,
  relativeTime: () => relativeTime,
  sanitizeHud: () => sanitizeHud,
  sanitizePointer: () => sanitizePointer,
  sdkVersion: () => sdkVersion,
  shortFingerprint: () => shortFingerprint,
  socketFactory: () => socketFactory,
  splitHostPort: () => splitHostPort,
  statusLabel: () => statusLabel,
  storage: () => storage,
  toBase64Url: () => toBase64Url,
  wxFileSource: () => wxFileSource
});
module.exports = __toCommonJS(index_exports);

// web/node_modules/@noble/hashes/esm/crypto.js
var crypto2 = typeof globalThis === "object" && "crypto" in globalThis ? globalThis.crypto : void 0;

// web/node_modules/@noble/hashes/esm/utils.js
function isBytes(a) {
  return a instanceof Uint8Array || ArrayBuffer.isView(a) && a.constructor.name === "Uint8Array";
}
function anumber(n) {
  if (!Number.isSafeInteger(n) || n < 0)
    throw new Error("positive integer expected, got " + n);
}
function abytes(b, ...lengths) {
  if (!isBytes(b))
    throw new Error("Uint8Array expected");
  if (lengths.length > 0 && !lengths.includes(b.length))
    throw new Error("Uint8Array expected of length " + lengths + ", got length=" + b.length);
}
function ahash(h) {
  if (typeof h !== "function" || typeof h.create !== "function")
    throw new Error("Hash should be wrapped by utils.createHasher");
  anumber(h.outputLen);
  anumber(h.blockLen);
}
function aexists(instance, checkFinished = true) {
  if (instance.destroyed)
    throw new Error("Hash instance has been destroyed");
  if (checkFinished && instance.finished)
    throw new Error("Hash#digest() has already been called");
}
function aoutput(out, instance) {
  abytes(out);
  const min = instance.outputLen;
  if (out.length < min) {
    throw new Error("digestInto() expects output buffer of length at least " + min);
  }
}
function u8(arr) {
  return new Uint8Array(arr.buffer, arr.byteOffset, arr.byteLength);
}
function u32(arr) {
  return new Uint32Array(arr.buffer, arr.byteOffset, Math.floor(arr.byteLength / 4));
}
function clean(...arrays) {
  for (let i = 0; i < arrays.length; i++) {
    arrays[i].fill(0);
  }
}
function createView(arr) {
  return new DataView(arr.buffer, arr.byteOffset, arr.byteLength);
}
function rotr(word, shift) {
  return word << 32 - shift | word >>> shift;
}
var isLE = /* @__PURE__ */ (() => new Uint8Array(new Uint32Array([287454020]).buffer)[0] === 68)();
function byteSwap(word) {
  return word << 24 & 4278190080 | word << 8 & 16711680 | word >>> 8 & 65280 | word >>> 24 & 255;
}
var swap8IfBE = isLE ? (n) => n : (n) => byteSwap(n);
function byteSwap32(arr) {
  for (let i = 0; i < arr.length; i++) {
    arr[i] = byteSwap(arr[i]);
  }
  return arr;
}
var swap32IfBE = isLE ? (u) => u : byteSwap32;
function utf8ToBytes(str) {
  if (typeof str !== "string")
    throw new Error("string expected");
  return new Uint8Array(new TextEncoder().encode(str));
}
function toBytes(data) {
  if (typeof data === "string")
    data = utf8ToBytes(data);
  abytes(data);
  return data;
}
var Hash = class {
};
function createHasher(hashCons) {
  const hashC = (msg) => hashCons().update(toBytes(msg)).digest();
  const tmp = hashCons();
  hashC.outputLen = tmp.outputLen;
  hashC.blockLen = tmp.blockLen;
  hashC.create = () => hashCons();
  return hashC;
}
function createOptHasher(hashCons) {
  const hashC = (msg, opts) => hashCons(opts).update(toBytes(msg)).digest();
  const tmp = hashCons({});
  hashC.outputLen = tmp.outputLen;
  hashC.blockLen = tmp.blockLen;
  hashC.create = (opts) => hashCons(opts);
  return hashC;
}
function createXOFer(hashCons) {
  const hashC = (msg, opts) => hashCons(opts).update(toBytes(msg)).digest();
  const tmp = hashCons({});
  hashC.outputLen = tmp.outputLen;
  hashC.blockLen = tmp.blockLen;
  hashC.create = (opts) => hashCons(opts);
  return hashC;
}
function randomBytes(bytesLength = 32) {
  if (crypto2 && typeof crypto2.getRandomValues === "function") {
    return crypto2.getRandomValues(new Uint8Array(bytesLength));
  }
  if (crypto2 && typeof crypto2.randomBytes === "function") {
    return Uint8Array.from(crypto2.randomBytes(bytesLength));
  }
  throw new Error("crypto.getRandomValues must be defined");
}

// web/node_modules/@noble/hashes/esm/_md.js
function setBigUint64(view, byteOffset, value, isLE3) {
  if (typeof view.setBigUint64 === "function")
    return view.setBigUint64(byteOffset, value, isLE3);
  const _32n3 = BigInt(32);
  const _u32_max = BigInt(4294967295);
  const wh = Number(value >> _32n3 & _u32_max);
  const wl = Number(value & _u32_max);
  const h = isLE3 ? 4 : 0;
  const l = isLE3 ? 0 : 4;
  view.setUint32(byteOffset + h, wh, isLE3);
  view.setUint32(byteOffset + l, wl, isLE3);
}
function Chi(a, b, c) {
  return a & b ^ ~a & c;
}
function Maj(a, b, c) {
  return a & b ^ a & c ^ b & c;
}
var HashMD = class extends Hash {
  constructor(blockLen, outputLen, padOffset, isLE3) {
    super();
    this.finished = false;
    this.length = 0;
    this.pos = 0;
    this.destroyed = false;
    this.blockLen = blockLen;
    this.outputLen = outputLen;
    this.padOffset = padOffset;
    this.isLE = isLE3;
    this.buffer = new Uint8Array(blockLen);
    this.view = createView(this.buffer);
  }
  update(data) {
    aexists(this);
    data = toBytes(data);
    abytes(data);
    const { view, buffer, blockLen } = this;
    const len = data.length;
    for (let pos = 0; pos < len; ) {
      const take = Math.min(blockLen - this.pos, len - pos);
      if (take === blockLen) {
        const dataView = createView(data);
        for (; blockLen <= len - pos; pos += blockLen)
          this.process(dataView, pos);
        continue;
      }
      buffer.set(data.subarray(pos, pos + take), this.pos);
      this.pos += take;
      pos += take;
      if (this.pos === blockLen) {
        this.process(view, 0);
        this.pos = 0;
      }
    }
    this.length += data.length;
    this.roundClean();
    return this;
  }
  digestInto(out) {
    aexists(this);
    aoutput(out, this);
    this.finished = true;
    const { buffer, view, blockLen, isLE: isLE3 } = this;
    let { pos } = this;
    buffer[pos++] = 128;
    clean(this.buffer.subarray(pos));
    if (this.padOffset > blockLen - pos) {
      this.process(view, 0);
      pos = 0;
    }
    for (let i = pos; i < blockLen; i++)
      buffer[i] = 0;
    setBigUint64(view, blockLen - 8, BigInt(this.length * 8), isLE3);
    this.process(view, 0);
    const oview = createView(out);
    const len = this.outputLen;
    if (len % 4)
      throw new Error("_sha2: outputLen should be aligned to 32bit");
    const outLen = len / 4;
    const state = this.get();
    if (outLen > state.length)
      throw new Error("_sha2: outputLen bigger than state");
    for (let i = 0; i < outLen; i++)
      oview.setUint32(4 * i, state[i], isLE3);
  }
  digest() {
    const { buffer, outputLen } = this;
    this.digestInto(buffer);
    const res = buffer.slice(0, outputLen);
    this.destroy();
    return res;
  }
  _cloneInto(to) {
    to || (to = new this.constructor());
    to.set(...this.get());
    const { blockLen, buffer, length, finished, destroyed, pos } = this;
    to.destroyed = destroyed;
    to.finished = finished;
    to.length = length;
    to.pos = pos;
    if (length % blockLen)
      to.buffer.set(buffer);
    return to;
  }
  clone() {
    return this._cloneInto();
  }
};
var SHA256_IV = /* @__PURE__ */ Uint32Array.from([
  1779033703,
  3144134277,
  1013904242,
  2773480762,
  1359893119,
  2600822924,
  528734635,
  1541459225
]);

// web/node_modules/@noble/hashes/esm/_u64.js
var U32_MASK64 = /* @__PURE__ */ BigInt(2 ** 32 - 1);
var _32n = /* @__PURE__ */ BigInt(32);
function fromBig(n, le = false) {
  if (le)
    return { h: Number(n & U32_MASK64), l: Number(n >> _32n & U32_MASK64) };
  return { h: Number(n >> _32n & U32_MASK64) | 0, l: Number(n & U32_MASK64) | 0 };
}

// web/node_modules/@noble/hashes/esm/_blake.js
var BSIGMA = /* @__PURE__ */ Uint8Array.from([
  0,
  1,
  2,
  3,
  4,
  5,
  6,
  7,
  8,
  9,
  10,
  11,
  12,
  13,
  14,
  15,
  14,
  10,
  4,
  8,
  9,
  15,
  13,
  6,
  1,
  12,
  0,
  2,
  11,
  7,
  5,
  3,
  11,
  8,
  12,
  0,
  5,
  2,
  15,
  13,
  10,
  14,
  3,
  6,
  7,
  1,
  9,
  4,
  7,
  9,
  3,
  1,
  13,
  12,
  11,
  14,
  2,
  6,
  5,
  10,
  4,
  0,
  15,
  8,
  9,
  0,
  5,
  7,
  2,
  4,
  10,
  15,
  14,
  1,
  11,
  12,
  6,
  8,
  3,
  13,
  2,
  12,
  6,
  10,
  0,
  11,
  8,
  3,
  4,
  13,
  7,
  5,
  15,
  14,
  1,
  9,
  12,
  5,
  1,
  15,
  14,
  13,
  4,
  10,
  0,
  7,
  6,
  3,
  9,
  2,
  8,
  11,
  13,
  11,
  7,
  14,
  12,
  1,
  3,
  9,
  5,
  0,
  15,
  4,
  8,
  6,
  2,
  10,
  6,
  15,
  14,
  9,
  11,
  3,
  0,
  8,
  12,
  2,
  13,
  7,
  1,
  4,
  10,
  5,
  10,
  2,
  8,
  4,
  7,
  6,
  1,
  5,
  15,
  11,
  9,
  14,
  3,
  12,
  13,
  0,
  0,
  1,
  2,
  3,
  4,
  5,
  6,
  7,
  8,
  9,
  10,
  11,
  12,
  13,
  14,
  15,
  14,
  10,
  4,
  8,
  9,
  15,
  13,
  6,
  1,
  12,
  0,
  2,
  11,
  7,
  5,
  3,
  // Blake1, unused in others
  11,
  8,
  12,
  0,
  5,
  2,
  15,
  13,
  10,
  14,
  3,
  6,
  7,
  1,
  9,
  4,
  7,
  9,
  3,
  1,
  13,
  12,
  11,
  14,
  2,
  6,
  5,
  10,
  4,
  0,
  15,
  8,
  9,
  0,
  5,
  7,
  2,
  4,
  10,
  15,
  14,
  1,
  11,
  12,
  6,
  8,
  3,
  13,
  2,
  12,
  6,
  10,
  0,
  11,
  8,
  3,
  4,
  13,
  7,
  5,
  15,
  14,
  1,
  9
]);
function G1s(a, b, c, d, x) {
  a = a + b + x | 0;
  d = rotr(d ^ a, 16);
  c = c + d | 0;
  b = rotr(b ^ c, 12);
  return { a, b, c, d };
}
function G2s(a, b, c, d, x) {
  a = a + b + x | 0;
  d = rotr(d ^ a, 8);
  c = c + d | 0;
  b = rotr(b ^ c, 7);
  return { a, b, c, d };
}

// web/node_modules/@noble/hashes/esm/blake2.js
function checkBlake2Opts(outputLen, opts = {}, keyLen, saltLen, persLen) {
  anumber(keyLen);
  if (outputLen < 0 || outputLen > keyLen)
    throw new Error("outputLen bigger than keyLen");
  const { key, salt, personalization } = opts;
  if (key !== void 0 && (key.length < 1 || key.length > keyLen))
    throw new Error("key length must be undefined or 1.." + keyLen);
  if (salt !== void 0 && salt.length !== saltLen)
    throw new Error("salt must be undefined or " + saltLen);
  if (personalization !== void 0 && personalization.length !== persLen)
    throw new Error("personalization must be undefined or " + persLen);
}
var BLAKE2 = class extends Hash {
  constructor(blockLen, outputLen) {
    super();
    this.finished = false;
    this.destroyed = false;
    this.length = 0;
    this.pos = 0;
    anumber(blockLen);
    anumber(outputLen);
    this.blockLen = blockLen;
    this.outputLen = outputLen;
    this.buffer = new Uint8Array(blockLen);
    this.buffer32 = u32(this.buffer);
  }
  update(data) {
    aexists(this);
    data = toBytes(data);
    abytes(data);
    const { blockLen, buffer, buffer32 } = this;
    const len = data.length;
    const offset = data.byteOffset;
    const buf = data.buffer;
    for (let pos = 0; pos < len; ) {
      if (this.pos === blockLen) {
        swap32IfBE(buffer32);
        this.compress(buffer32, 0, false);
        swap32IfBE(buffer32);
        this.pos = 0;
      }
      const take = Math.min(blockLen - this.pos, len - pos);
      const dataOffset = offset + pos;
      if (take === blockLen && !(dataOffset % 4) && pos + take < len) {
        const data32 = new Uint32Array(buf, dataOffset, Math.floor((len - pos) / 4));
        swap32IfBE(data32);
        for (let pos32 = 0; pos + blockLen < len; pos32 += buffer32.length, pos += blockLen) {
          this.length += blockLen;
          this.compress(data32, pos32, false);
        }
        swap32IfBE(data32);
        continue;
      }
      buffer.set(data.subarray(pos, pos + take), this.pos);
      this.pos += take;
      this.length += take;
      pos += take;
    }
    return this;
  }
  digestInto(out) {
    aexists(this);
    aoutput(out, this);
    const { pos, buffer32 } = this;
    this.finished = true;
    clean(this.buffer.subarray(pos));
    swap32IfBE(buffer32);
    this.compress(buffer32, 0, true);
    swap32IfBE(buffer32);
    const out32 = u32(out);
    this.get().forEach((v, i) => out32[i] = swap8IfBE(v));
  }
  digest() {
    const { buffer, outputLen } = this;
    this.digestInto(buffer);
    const res = buffer.slice(0, outputLen);
    this.destroy();
    return res;
  }
  _cloneInto(to) {
    const { buffer, length, finished, destroyed, outputLen, pos } = this;
    to || (to = new this.constructor({ dkLen: outputLen }));
    to.set(...this.get());
    to.buffer.set(buffer);
    to.destroyed = destroyed;
    to.finished = finished;
    to.length = length;
    to.pos = pos;
    to.outputLen = outputLen;
    return to;
  }
  clone() {
    return this._cloneInto();
  }
};
function compress(s, offset, msg, rounds, v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15) {
  let j = 0;
  for (let i = 0; i < rounds; i++) {
    ({ a: v0, b: v4, c: v8, d: v12 } = G1s(v0, v4, v8, v12, msg[offset + s[j++]]));
    ({ a: v0, b: v4, c: v8, d: v12 } = G2s(v0, v4, v8, v12, msg[offset + s[j++]]));
    ({ a: v1, b: v5, c: v9, d: v13 } = G1s(v1, v5, v9, v13, msg[offset + s[j++]]));
    ({ a: v1, b: v5, c: v9, d: v13 } = G2s(v1, v5, v9, v13, msg[offset + s[j++]]));
    ({ a: v2, b: v6, c: v10, d: v14 } = G1s(v2, v6, v10, v14, msg[offset + s[j++]]));
    ({ a: v2, b: v6, c: v10, d: v14 } = G2s(v2, v6, v10, v14, msg[offset + s[j++]]));
    ({ a: v3, b: v7, c: v11, d: v15 } = G1s(v3, v7, v11, v15, msg[offset + s[j++]]));
    ({ a: v3, b: v7, c: v11, d: v15 } = G2s(v3, v7, v11, v15, msg[offset + s[j++]]));
    ({ a: v0, b: v5, c: v10, d: v15 } = G1s(v0, v5, v10, v15, msg[offset + s[j++]]));
    ({ a: v0, b: v5, c: v10, d: v15 } = G2s(v0, v5, v10, v15, msg[offset + s[j++]]));
    ({ a: v1, b: v6, c: v11, d: v12 } = G1s(v1, v6, v11, v12, msg[offset + s[j++]]));
    ({ a: v1, b: v6, c: v11, d: v12 } = G2s(v1, v6, v11, v12, msg[offset + s[j++]]));
    ({ a: v2, b: v7, c: v8, d: v13 } = G1s(v2, v7, v8, v13, msg[offset + s[j++]]));
    ({ a: v2, b: v7, c: v8, d: v13 } = G2s(v2, v7, v8, v13, msg[offset + s[j++]]));
    ({ a: v3, b: v4, c: v9, d: v14 } = G1s(v3, v4, v9, v14, msg[offset + s[j++]]));
    ({ a: v3, b: v4, c: v9, d: v14 } = G2s(v3, v4, v9, v14, msg[offset + s[j++]]));
  }
  return { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15 };
}
var B2S_IV = SHA256_IV;
var BLAKE2s = class extends BLAKE2 {
  constructor(opts = {}) {
    const olen = opts.dkLen === void 0 ? 32 : opts.dkLen;
    super(64, olen);
    this.v0 = B2S_IV[0] | 0;
    this.v1 = B2S_IV[1] | 0;
    this.v2 = B2S_IV[2] | 0;
    this.v3 = B2S_IV[3] | 0;
    this.v4 = B2S_IV[4] | 0;
    this.v5 = B2S_IV[5] | 0;
    this.v6 = B2S_IV[6] | 0;
    this.v7 = B2S_IV[7] | 0;
    checkBlake2Opts(olen, opts, 32, 8, 8);
    let { key, personalization, salt } = opts;
    let keyLength = 0;
    if (key !== void 0) {
      key = toBytes(key);
      keyLength = key.length;
    }
    this.v0 ^= this.outputLen | keyLength << 8 | 1 << 16 | 1 << 24;
    if (salt !== void 0) {
      salt = toBytes(salt);
      const slt = u32(salt);
      this.v4 ^= swap8IfBE(slt[0]);
      this.v5 ^= swap8IfBE(slt[1]);
    }
    if (personalization !== void 0) {
      personalization = toBytes(personalization);
      const pers = u32(personalization);
      this.v6 ^= swap8IfBE(pers[0]);
      this.v7 ^= swap8IfBE(pers[1]);
    }
    if (key !== void 0) {
      abytes(key);
      const tmp = new Uint8Array(this.blockLen);
      tmp.set(key);
      this.update(tmp);
    }
  }
  get() {
    const { v0, v1, v2, v3, v4, v5, v6, v7 } = this;
    return [v0, v1, v2, v3, v4, v5, v6, v7];
  }
  // prettier-ignore
  set(v0, v1, v2, v3, v4, v5, v6, v7) {
    this.v0 = v0 | 0;
    this.v1 = v1 | 0;
    this.v2 = v2 | 0;
    this.v3 = v3 | 0;
    this.v4 = v4 | 0;
    this.v5 = v5 | 0;
    this.v6 = v6 | 0;
    this.v7 = v7 | 0;
  }
  compress(msg, offset, isLast) {
    const { h, l } = fromBig(BigInt(this.length));
    const { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15 } = compress(BSIGMA, offset, msg, 10, this.v0, this.v1, this.v2, this.v3, this.v4, this.v5, this.v6, this.v7, B2S_IV[0], B2S_IV[1], B2S_IV[2], B2S_IV[3], l ^ B2S_IV[4], h ^ B2S_IV[5], isLast ? ~B2S_IV[6] : B2S_IV[6], B2S_IV[7]);
    this.v0 ^= v0 ^ v8;
    this.v1 ^= v1 ^ v9;
    this.v2 ^= v2 ^ v10;
    this.v3 ^= v3 ^ v11;
    this.v4 ^= v4 ^ v12;
    this.v5 ^= v5 ^ v13;
    this.v6 ^= v6 ^ v14;
    this.v7 ^= v7 ^ v15;
  }
  destroy() {
    this.destroyed = true;
    clean(this.buffer32);
    this.set(0, 0, 0, 0, 0, 0, 0, 0);
  }
};
var blake2s = /* @__PURE__ */ createOptHasher((opts) => new BLAKE2s(opts));

// web/node_modules/@noble/hashes/esm/blake3.js
var B3_Flags = {
  CHUNK_START: 1,
  CHUNK_END: 2,
  PARENT: 4,
  ROOT: 8,
  KEYED_HASH: 16,
  DERIVE_KEY_CONTEXT: 32,
  DERIVE_KEY_MATERIAL: 64
};
var B3_IV = SHA256_IV.slice();
var B3_SIGMA = /* @__PURE__ */ (() => {
  const Id = Array.from({ length: 16 }, (_, i) => i);
  const permute = (arr) => [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8].map((i) => arr[i]);
  const res = [];
  for (let i = 0, v = Id; i < 7; i++, v = permute(v))
    res.push(...v);
  return Uint8Array.from(res);
})();
var BLAKE3 = class _BLAKE3 extends BLAKE2 {
  constructor(opts = {}, flags = 0) {
    super(64, opts.dkLen === void 0 ? 32 : opts.dkLen);
    this.chunkPos = 0;
    this.chunksDone = 0;
    this.flags = 0 | 0;
    this.stack = [];
    this.posOut = 0;
    this.bufferOut32 = new Uint32Array(16);
    this.chunkOut = 0;
    this.enableXOF = true;
    const { key, context } = opts;
    const hasContext = context !== void 0;
    if (key !== void 0) {
      if (hasContext)
        throw new Error('Only "key" or "context" can be specified at same time');
      const k = Uint8Array.from(toBytes(key));
      abytes(k, 32);
      this.IV = u32(k);
      swap32IfBE(this.IV);
      this.flags = flags | B3_Flags.KEYED_HASH;
    } else if (hasContext) {
      const ctx = toBytes(context);
      const contextKey = new _BLAKE3({ dkLen: 32 }, B3_Flags.DERIVE_KEY_CONTEXT).update(ctx).digest();
      this.IV = u32(contextKey);
      swap32IfBE(this.IV);
      this.flags = flags | B3_Flags.DERIVE_KEY_MATERIAL;
    } else {
      this.IV = B3_IV.slice();
      this.flags = flags;
    }
    this.state = this.IV.slice();
    this.bufferOut = u8(this.bufferOut32);
  }
  // Unused
  get() {
    return [];
  }
  set() {
  }
  b2Compress(counter, flags, buf, bufPos = 0) {
    const { state: s, pos } = this;
    const { h, l } = fromBig(BigInt(counter), true);
    const { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15 } = compress(B3_SIGMA, bufPos, buf, 7, s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], B3_IV[0], B3_IV[1], B3_IV[2], B3_IV[3], h, l, pos, flags);
    s[0] = v0 ^ v8;
    s[1] = v1 ^ v9;
    s[2] = v2 ^ v10;
    s[3] = v3 ^ v11;
    s[4] = v4 ^ v12;
    s[5] = v5 ^ v13;
    s[6] = v6 ^ v14;
    s[7] = v7 ^ v15;
  }
  compress(buf, bufPos = 0, isLast = false) {
    let flags = this.flags;
    if (!this.chunkPos)
      flags |= B3_Flags.CHUNK_START;
    if (this.chunkPos === 15 || isLast)
      flags |= B3_Flags.CHUNK_END;
    if (!isLast)
      this.pos = this.blockLen;
    this.b2Compress(this.chunksDone, flags, buf, bufPos);
    this.chunkPos += 1;
    if (this.chunkPos === 16 || isLast) {
      let chunk = this.state;
      this.state = this.IV.slice();
      for (let last, chunks = this.chunksDone + 1; isLast || !(chunks & 1); chunks >>= 1) {
        if (!(last = this.stack.pop()))
          break;
        this.buffer32.set(last, 0);
        this.buffer32.set(chunk, 8);
        this.pos = this.blockLen;
        this.b2Compress(0, this.flags | B3_Flags.PARENT, this.buffer32, 0);
        chunk = this.state;
        this.state = this.IV.slice();
      }
      this.chunksDone++;
      this.chunkPos = 0;
      this.stack.push(chunk);
    }
    this.pos = 0;
  }
  _cloneInto(to) {
    to = super._cloneInto(to);
    const { IV, flags, state, chunkPos, posOut, chunkOut, stack, chunksDone } = this;
    to.state.set(state.slice());
    to.stack = stack.map((i) => Uint32Array.from(i));
    to.IV.set(IV);
    to.flags = flags;
    to.chunkPos = chunkPos;
    to.chunksDone = chunksDone;
    to.posOut = posOut;
    to.chunkOut = chunkOut;
    to.enableXOF = this.enableXOF;
    to.bufferOut32.set(this.bufferOut32);
    return to;
  }
  destroy() {
    this.destroyed = true;
    clean(this.state, this.buffer32, this.IV, this.bufferOut32);
    clean(...this.stack);
  }
  // Same as b2Compress, but doesn't modify state and returns 16 u32 array (instead of 8)
  b2CompressOut() {
    const { state: s, pos, flags, buffer32, bufferOut32: out32 } = this;
    const { h, l } = fromBig(BigInt(this.chunkOut++));
    swap32IfBE(buffer32);
    const { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15 } = compress(B3_SIGMA, 0, buffer32, 7, s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7], B3_IV[0], B3_IV[1], B3_IV[2], B3_IV[3], l, h, pos, flags);
    out32[0] = v0 ^ v8;
    out32[1] = v1 ^ v9;
    out32[2] = v2 ^ v10;
    out32[3] = v3 ^ v11;
    out32[4] = v4 ^ v12;
    out32[5] = v5 ^ v13;
    out32[6] = v6 ^ v14;
    out32[7] = v7 ^ v15;
    out32[8] = s[0] ^ v8;
    out32[9] = s[1] ^ v9;
    out32[10] = s[2] ^ v10;
    out32[11] = s[3] ^ v11;
    out32[12] = s[4] ^ v12;
    out32[13] = s[5] ^ v13;
    out32[14] = s[6] ^ v14;
    out32[15] = s[7] ^ v15;
    swap32IfBE(buffer32);
    swap32IfBE(out32);
    this.posOut = 0;
  }
  finish() {
    if (this.finished)
      return;
    this.finished = true;
    clean(this.buffer.subarray(this.pos));
    let flags = this.flags | B3_Flags.ROOT;
    if (this.stack.length) {
      flags |= B3_Flags.PARENT;
      swap32IfBE(this.buffer32);
      this.compress(this.buffer32, 0, true);
      swap32IfBE(this.buffer32);
      this.chunksDone = 0;
      this.pos = this.blockLen;
    } else {
      flags |= (!this.chunkPos ? B3_Flags.CHUNK_START : 0) | B3_Flags.CHUNK_END;
    }
    this.flags = flags;
    this.b2CompressOut();
  }
  writeInto(out) {
    aexists(this, false);
    abytes(out);
    this.finish();
    const { blockLen, bufferOut } = this;
    for (let pos = 0, len = out.length; pos < len; ) {
      if (this.posOut >= blockLen)
        this.b2CompressOut();
      const take = Math.min(blockLen - this.posOut, len - pos);
      out.set(bufferOut.subarray(this.posOut, this.posOut + take), pos);
      this.posOut += take;
      pos += take;
    }
    return out;
  }
  xofInto(out) {
    if (!this.enableXOF)
      throw new Error("XOF is not possible after digest call");
    return this.writeInto(out);
  }
  xof(bytes) {
    anumber(bytes);
    return this.xofInto(new Uint8Array(bytes));
  }
  digestInto(out) {
    aoutput(out, this);
    if (this.finished)
      throw new Error("digest() was already called");
    this.enableXOF = false;
    this.writeInto(out);
    this.destroy();
    return out;
  }
  digest() {
    return this.digestInto(new Uint8Array(this.outputLen));
  }
};
var blake3 = /* @__PURE__ */ createXOFer((opts) => new BLAKE3(opts));

// web/src/lib/media.ts
var MEDIA_HEADER_LEN = 15;
function decodeMediaFrame(frame) {
  if (frame.length < MEDIA_HEADER_LEN) {
    throw new Error(`media frame too short: ${frame.length}`);
  }
  const view = new DataView(frame.buffer, frame.byteOffset, frame.byteLength);
  return {
    kind: frame[0],
    stream: frame[1],
    seq: view.getUint32(2, false),
    // 8-byte timestamps exceed the safe integer range only after year 285000.
    ptsMs: Number(view.getBigUint64(6, false)),
    flags: frame[14],
    payload: frame.subarray(MEDIA_HEADER_LEN)
  };
}
function mediaUrl(controlUrl) {
  return controlUrl.replace(/\/ws\/control$/, "/ws/media");
}

// web/src/lib/fast.ts
var KIND_FAST_POINTER = 1;
var FAST_POINTER_LEN = 10;
function clamp16(value) {
  const rounded = Math.round(value);
  return Math.max(-32768, Math.min(32767, rounded));
}
function encodePointer(seq, dx, dy, buttons = 0, mods = 0) {
  const out = new Uint8Array(FAST_POINTER_LEN);
  const view = new DataView(out.buffer);
  out[0] = KIND_FAST_POINTER;
  view.setUint32(1, seq >>> 0, false);
  view.setInt16(5, clamp16(dx), false);
  view.setInt16(7, clamp16(dy), false);
  out[9] = buttons & 7 | (mods & 15) << 3;
  return out;
}

// web/src/lib/history.ts
function displayApp(app) {
  const trimmed = app.trim().replace(/\.exe$/i, "");
  if (!trimmed) return "未知应用";
  const parts = trimmed.split(".");
  const name = parts.length > 1 && /^[a-z]{2,4}$/.test(parts[0]) ? parts[parts.length - 1] : trimmed;
  return name.split(/[-_.\s]+/).filter(Boolean).map((word) => /[A-Z]/.test(word) ? word : word.charAt(0).toUpperCase() + word.slice(1)).join(" ");
}
function sameDay(a, b) {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}
function clock(date) {
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${hours}:${minutes}`;
}
function relativeTime(at, now = Date.now()) {
  if (!Number.isFinite(at) || at <= 0) return "";
  const date = new Date(at);
  const current = new Date(now);
  const diff = Math.max(0, now - at);
  if (diff < 6e4) return "刚刚";
  if (diff < 36e5) return `${Math.floor(diff / 6e4)} 分钟前`;
  if (sameDay(date, current)) return clock(date);
  const yesterday = new Date(current);
  yesterday.setDate(current.getDate() - 1);
  if (sameDay(date, yesterday)) return "昨天";
  if (date.getFullYear() === current.getFullYear()) {
    return `${date.getMonth() + 1}月${date.getDate()}日`;
  }
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()}`;
}
function fullTime(at) {
  const date = new Date(at);
  const pad2 = (value) => String(value).padStart(2, "0");
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()} ${pad2(
    date.getHours()
  )}:${pad2(date.getMinutes())}`;
}
function statusLabel(status) {
  if (status === "command") return "已执行指令";
  if (status === "failed") return "未送达";
  return "已上屏";
}
function toHistoryItem(raw) {
  if (!raw || typeof raw !== "object") return null;
  const record = raw;
  const text = typeof record.text === "string" ? record.text : "";
  const id = Number(record.id);
  if (!text || !Number.isFinite(id)) return null;
  const status = record.status === "command" || record.status === "failed" ? record.status : "inserted";
  const at = Number(record.at);
  const title = typeof record.title === "string" && record.title ? record.title : void 0;
  const device = typeof record.device === "string" && record.device ? record.device : void 0;
  return {
    id,
    app: typeof record.app === "string" ? record.app : "",
    title,
    text,
    status,
    at: Number.isFinite(at) && at > 0 ? at : Date.now(),
    device
  };
}
function parseHistoryList(raw) {
  if (!Array.isArray(raw)) return [];
  return raw.map(toHistoryItem).filter((item) => item !== null);
}

// web/src/lib/textTarget.ts
function optionalString(value) {
  return typeof value === "string" && value.length > 0 ? value : void 0;
}
function optionalText(value) {
  return typeof value === "string" ? value : void 0;
}
function textTargetStatus(value) {
  switch (value) {
    case "bound":
    case "needs_focus":
    case "unsupported":
    case "busy":
    case "failed":
      return value;
    default:
      return "failed";
  }
}
function textSyncState(value) {
  switch (value) {
    case "syncing":
    case "paused_focus":
    case "paused_caret":
    case "paused_conflict":
    case "paused_unsupported":
    case "target_lost":
    case "ended":
      return value;
    default:
      return "ended";
  }
}
function parseTextTarget(message) {
  const raw = message.target && typeof message.target === "object" ? message.target : null;
  return {
    request: String(message.request ?? ""),
    draft: String(message.draft ?? ""),
    status: textTargetStatus(message.status),
    liveId: optionalString(message.live_id),
    target: raw ? {
      app: String(raw.app ?? ""),
      title: optionalString(raw.title),
      role: optionalString(raw.role),
      label: optionalString(raw.label),
      value: optionalText(raw.value),
      secure: raw.secure === true,
      live: raw.live === true,
      readable: raw.readable === true,
      caretAtEnd: raw.caret_at_end === true,
      hasSelection: raw.has_selection === true
    } : void 0,
    detail: typeof message.detail === "string" ? message.detail : null
  };
}
function parseTextFieldList(message) {
  const fields = Array.isArray(message.fields) ? message.fields : [];
  return {
    request: String(message.request ?? ""),
    app: String(message.app ?? ""),
    title: optionalString(message.title),
    fields: fields.map((entry) => {
      const value = entry;
      return {
        id: String(value.id ?? ""),
        role: String(value.role ?? ""),
        label: optionalString(value.label),
        value: optionalText(value.value),
        focused: value.focused === true,
        secure: value.secure === true
      };
    }),
    detail: typeof message.detail === "string" ? message.detail : null
  };
}
function parseTextSync(message) {
  return {
    liveId: String(message.live_id ?? ""),
    state: textSyncState(message.state),
    detail: typeof message.detail === "string" ? message.detail : null
  };
}
function parseTextTargetValue(message) {
  return {
    liveId: String(message.live_id ?? ""),
    text: typeof message.text === "string" ? message.text : "",
    at: Number(message.at ?? 0)
  };
}

// web/node_modules/@noble/ciphers/esm/utils.js
function isBytes2(a) {
  return a instanceof Uint8Array || ArrayBuffer.isView(a) && a.constructor.name === "Uint8Array";
}
function abool(b) {
  if (typeof b !== "boolean")
    throw new Error(`boolean expected, not ${b}`);
}
function anumber2(n) {
  if (!Number.isSafeInteger(n) || n < 0)
    throw new Error("positive integer expected, got " + n);
}
function abytes2(b, ...lengths) {
  if (!isBytes2(b))
    throw new Error("Uint8Array expected");
  if (lengths.length > 0 && !lengths.includes(b.length))
    throw new Error("Uint8Array expected of length " + lengths + ", got length=" + b.length);
}
function aexists2(instance, checkFinished = true) {
  if (instance.destroyed)
    throw new Error("Hash instance has been destroyed");
  if (checkFinished && instance.finished)
    throw new Error("Hash#digest() has already been called");
}
function aoutput2(out, instance) {
  abytes2(out);
  const min = instance.outputLen;
  if (out.length < min) {
    throw new Error("digestInto() expects output buffer of length at least " + min);
  }
}
function u322(arr) {
  return new Uint32Array(arr.buffer, arr.byteOffset, Math.floor(arr.byteLength / 4));
}
function clean2(...arrays) {
  for (let i = 0; i < arrays.length; i++) {
    arrays[i].fill(0);
  }
}
function createView2(arr) {
  return new DataView(arr.buffer, arr.byteOffset, arr.byteLength);
}
var isLE2 = /* @__PURE__ */ (() => new Uint8Array(new Uint32Array([287454020]).buffer)[0] === 68)();
function utf8ToBytes2(str) {
  if (typeof str !== "string")
    throw new Error("string expected");
  return new Uint8Array(new TextEncoder().encode(str));
}
function toBytes2(data) {
  if (typeof data === "string")
    data = utf8ToBytes2(data);
  else if (isBytes2(data))
    data = copyBytes(data);
  else
    throw new Error("Uint8Array expected, got " + typeof data);
  return data;
}
function checkOpts(defaults, opts) {
  if (opts == null || typeof opts !== "object")
    throw new Error("options must be defined");
  const merged = Object.assign(defaults, opts);
  return merged;
}
function equalBytes(a, b) {
  if (a.length !== b.length)
    return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++)
    diff |= a[i] ^ b[i];
  return diff === 0;
}
var wrapCipher = /* @__NO_SIDE_EFFECTS__ */ (params, constructor) => {
  function wrappedCipher(key, ...args) {
    abytes2(key);
    if (!isLE2)
      throw new Error("Non little-endian hardware is not yet supported");
    if (params.nonceLength !== void 0) {
      const nonce = args[0];
      if (!nonce)
        throw new Error("nonce / iv required");
      if (params.varSizeNonce)
        abytes2(nonce);
      else
        abytes2(nonce, params.nonceLength);
    }
    const tagl = params.tagLength;
    if (tagl && args[1] !== void 0) {
      abytes2(args[1]);
    }
    const cipher = constructor(key, ...args);
    const checkOutput = (fnLength, output) => {
      if (output !== void 0) {
        if (fnLength !== 2)
          throw new Error("cipher output not supported");
        abytes2(output);
      }
    };
    let called = false;
    const wrCipher = {
      encrypt(data, output) {
        if (called)
          throw new Error("cannot encrypt() twice with same key + nonce");
        called = true;
        abytes2(data);
        checkOutput(cipher.encrypt.length, output);
        return cipher.encrypt(data, output);
      },
      decrypt(data, output) {
        abytes2(data);
        if (tagl && data.length < tagl)
          throw new Error("invalid ciphertext length: smaller than tagLength=" + tagl);
        checkOutput(cipher.decrypt.length, output);
        return cipher.decrypt(data, output);
      }
    };
    return wrCipher;
  }
  Object.assign(wrappedCipher, params);
  return wrappedCipher;
};
function getOutput(expectedLength, out, onlyAligned = true) {
  if (out === void 0)
    return new Uint8Array(expectedLength);
  if (out.length !== expectedLength)
    throw new Error("invalid output length, expected " + expectedLength + ", got: " + out.length);
  if (onlyAligned && !isAligned32(out))
    throw new Error("invalid output, must be aligned");
  return out;
}
function setBigUint642(view, byteOffset, value, isLE3) {
  if (typeof view.setBigUint64 === "function")
    return view.setBigUint64(byteOffset, value, isLE3);
  const _32n3 = BigInt(32);
  const _u32_max = BigInt(4294967295);
  const wh = Number(value >> _32n3 & _u32_max);
  const wl = Number(value & _u32_max);
  const h = isLE3 ? 4 : 0;
  const l = isLE3 ? 0 : 4;
  view.setUint32(byteOffset + h, wh, isLE3);
  view.setUint32(byteOffset + l, wl, isLE3);
}
function u64Lengths(dataLength, aadLength, isLE3) {
  abool(isLE3);
  const num = new Uint8Array(16);
  const view = createView2(num);
  setBigUint642(view, 0, BigInt(aadLength), isLE3);
  setBigUint642(view, 8, BigInt(dataLength), isLE3);
  return num;
}
function isAligned32(bytes) {
  return bytes.byteOffset % 4 === 0;
}
function copyBytes(bytes) {
  return Uint8Array.from(bytes);
}

// web/node_modules/@noble/ciphers/esm/_arx.js
var _utf8ToBytes = (str) => Uint8Array.from(str.split("").map((c) => c.charCodeAt(0)));
var sigma16 = _utf8ToBytes("expand 16-byte k");
var sigma32 = _utf8ToBytes("expand 32-byte k");
var sigma16_32 = u322(sigma16);
var sigma32_32 = u322(sigma32);
function rotl(a, b) {
  return a << b | a >>> 32 - b;
}
function isAligned322(b) {
  return b.byteOffset % 4 === 0;
}
var BLOCK_LEN = 64;
var BLOCK_LEN32 = 16;
var MAX_COUNTER = 2 ** 32 - 1;
var U32_EMPTY = new Uint32Array();
function runCipher(core, sigma, key, nonce, data, output, counter, rounds) {
  const len = data.length;
  const block = new Uint8Array(BLOCK_LEN);
  const b32 = u322(block);
  const isAligned = isAligned322(data) && isAligned322(output);
  const d32 = isAligned ? u322(data) : U32_EMPTY;
  const o32 = isAligned ? u322(output) : U32_EMPTY;
  for (let pos = 0; pos < len; counter++) {
    core(sigma, key, nonce, b32, counter, rounds);
    if (counter >= MAX_COUNTER)
      throw new Error("arx: counter overflow");
    const take = Math.min(BLOCK_LEN, len - pos);
    if (isAligned && take === BLOCK_LEN) {
      const pos32 = pos / 4;
      if (pos % 4 !== 0)
        throw new Error("arx: invalid block position");
      for (let j = 0, posj; j < BLOCK_LEN32; j++) {
        posj = pos32 + j;
        o32[posj] = d32[posj] ^ b32[j];
      }
      pos += BLOCK_LEN;
      continue;
    }
    for (let j = 0, posj; j < take; j++) {
      posj = pos + j;
      output[posj] = data[posj] ^ block[j];
    }
    pos += take;
  }
}
function createCipher(core, opts) {
  const { allowShortKeys, extendNonceFn, counterLength, counterRight, rounds } = checkOpts({ allowShortKeys: false, counterLength: 8, counterRight: false, rounds: 20 }, opts);
  if (typeof core !== "function")
    throw new Error("core must be a function");
  anumber2(counterLength);
  anumber2(rounds);
  abool(counterRight);
  abool(allowShortKeys);
  return (key, nonce, data, output, counter = 0) => {
    abytes2(key);
    abytes2(nonce);
    abytes2(data);
    const len = data.length;
    if (output === void 0)
      output = new Uint8Array(len);
    abytes2(output);
    anumber2(counter);
    if (counter < 0 || counter >= MAX_COUNTER)
      throw new Error("arx: counter overflow");
    if (output.length < len)
      throw new Error(`arx: output (${output.length}) is shorter than data (${len})`);
    const toClean = [];
    let l = key.length;
    let k;
    let sigma;
    if (l === 32) {
      toClean.push(k = copyBytes(key));
      sigma = sigma32_32;
    } else if (l === 16 && allowShortKeys) {
      k = new Uint8Array(32);
      k.set(key);
      k.set(key, 16);
      sigma = sigma16_32;
      toClean.push(k);
    } else {
      throw new Error(`arx: invalid 32-byte key, got length=${l}`);
    }
    if (!isAligned322(nonce))
      toClean.push(nonce = copyBytes(nonce));
    const k32 = u322(k);
    if (extendNonceFn) {
      if (nonce.length !== 24)
        throw new Error(`arx: extended nonce must be 24 bytes`);
      extendNonceFn(sigma, k32, u322(nonce.subarray(0, 16)), k32);
      nonce = nonce.subarray(16);
    }
    const nonceNcLen = 16 - counterLength;
    if (nonceNcLen !== nonce.length)
      throw new Error(`arx: nonce must be ${nonceNcLen} or 16 bytes`);
    if (nonceNcLen !== 12) {
      const nc = new Uint8Array(12);
      nc.set(nonce, counterRight ? 0 : 12 - nonce.length);
      nonce = nc;
      toClean.push(nonce);
    }
    const n32 = u322(nonce);
    runCipher(core, sigma, k32, n32, data, output, counter, rounds);
    clean2(...toClean);
    return output;
  };
}

// web/node_modules/@noble/ciphers/esm/_poly1305.js
var u8to16 = (a, i) => a[i++] & 255 | (a[i++] & 255) << 8;
var Poly1305 = class {
  constructor(key) {
    this.blockLen = 16;
    this.outputLen = 16;
    this.buffer = new Uint8Array(16);
    this.r = new Uint16Array(10);
    this.h = new Uint16Array(10);
    this.pad = new Uint16Array(8);
    this.pos = 0;
    this.finished = false;
    key = toBytes2(key);
    abytes2(key, 32);
    const t0 = u8to16(key, 0);
    const t1 = u8to16(key, 2);
    const t2 = u8to16(key, 4);
    const t3 = u8to16(key, 6);
    const t4 = u8to16(key, 8);
    const t5 = u8to16(key, 10);
    const t6 = u8to16(key, 12);
    const t7 = u8to16(key, 14);
    this.r[0] = t0 & 8191;
    this.r[1] = (t0 >>> 13 | t1 << 3) & 8191;
    this.r[2] = (t1 >>> 10 | t2 << 6) & 7939;
    this.r[3] = (t2 >>> 7 | t3 << 9) & 8191;
    this.r[4] = (t3 >>> 4 | t4 << 12) & 255;
    this.r[5] = t4 >>> 1 & 8190;
    this.r[6] = (t4 >>> 14 | t5 << 2) & 8191;
    this.r[7] = (t5 >>> 11 | t6 << 5) & 8065;
    this.r[8] = (t6 >>> 8 | t7 << 8) & 8191;
    this.r[9] = t7 >>> 5 & 127;
    for (let i = 0; i < 8; i++)
      this.pad[i] = u8to16(key, 16 + 2 * i);
  }
  process(data, offset, isLast = false) {
    const hibit = isLast ? 0 : 1 << 11;
    const { h, r } = this;
    const r0 = r[0];
    const r1 = r[1];
    const r2 = r[2];
    const r3 = r[3];
    const r4 = r[4];
    const r5 = r[5];
    const r6 = r[6];
    const r7 = r[7];
    const r8 = r[8];
    const r9 = r[9];
    const t0 = u8to16(data, offset + 0);
    const t1 = u8to16(data, offset + 2);
    const t2 = u8to16(data, offset + 4);
    const t3 = u8to16(data, offset + 6);
    const t4 = u8to16(data, offset + 8);
    const t5 = u8to16(data, offset + 10);
    const t6 = u8to16(data, offset + 12);
    const t7 = u8to16(data, offset + 14);
    let h0 = h[0] + (t0 & 8191);
    let h1 = h[1] + ((t0 >>> 13 | t1 << 3) & 8191);
    let h2 = h[2] + ((t1 >>> 10 | t2 << 6) & 8191);
    let h3 = h[3] + ((t2 >>> 7 | t3 << 9) & 8191);
    let h4 = h[4] + ((t3 >>> 4 | t4 << 12) & 8191);
    let h5 = h[5] + (t4 >>> 1 & 8191);
    let h6 = h[6] + ((t4 >>> 14 | t5 << 2) & 8191);
    let h7 = h[7] + ((t5 >>> 11 | t6 << 5) & 8191);
    let h8 = h[8] + ((t6 >>> 8 | t7 << 8) & 8191);
    let h9 = h[9] + (t7 >>> 5 | hibit);
    let c = 0;
    let d0 = c + h0 * r0 + h1 * (5 * r9) + h2 * (5 * r8) + h3 * (5 * r7) + h4 * (5 * r6);
    c = d0 >>> 13;
    d0 &= 8191;
    d0 += h5 * (5 * r5) + h6 * (5 * r4) + h7 * (5 * r3) + h8 * (5 * r2) + h9 * (5 * r1);
    c += d0 >>> 13;
    d0 &= 8191;
    let d1 = c + h0 * r1 + h1 * r0 + h2 * (5 * r9) + h3 * (5 * r8) + h4 * (5 * r7);
    c = d1 >>> 13;
    d1 &= 8191;
    d1 += h5 * (5 * r6) + h6 * (5 * r5) + h7 * (5 * r4) + h8 * (5 * r3) + h9 * (5 * r2);
    c += d1 >>> 13;
    d1 &= 8191;
    let d2 = c + h0 * r2 + h1 * r1 + h2 * r0 + h3 * (5 * r9) + h4 * (5 * r8);
    c = d2 >>> 13;
    d2 &= 8191;
    d2 += h5 * (5 * r7) + h6 * (5 * r6) + h7 * (5 * r5) + h8 * (5 * r4) + h9 * (5 * r3);
    c += d2 >>> 13;
    d2 &= 8191;
    let d3 = c + h0 * r3 + h1 * r2 + h2 * r1 + h3 * r0 + h4 * (5 * r9);
    c = d3 >>> 13;
    d3 &= 8191;
    d3 += h5 * (5 * r8) + h6 * (5 * r7) + h7 * (5 * r6) + h8 * (5 * r5) + h9 * (5 * r4);
    c += d3 >>> 13;
    d3 &= 8191;
    let d4 = c + h0 * r4 + h1 * r3 + h2 * r2 + h3 * r1 + h4 * r0;
    c = d4 >>> 13;
    d4 &= 8191;
    d4 += h5 * (5 * r9) + h6 * (5 * r8) + h7 * (5 * r7) + h8 * (5 * r6) + h9 * (5 * r5);
    c += d4 >>> 13;
    d4 &= 8191;
    let d5 = c + h0 * r5 + h1 * r4 + h2 * r3 + h3 * r2 + h4 * r1;
    c = d5 >>> 13;
    d5 &= 8191;
    d5 += h5 * r0 + h6 * (5 * r9) + h7 * (5 * r8) + h8 * (5 * r7) + h9 * (5 * r6);
    c += d5 >>> 13;
    d5 &= 8191;
    let d6 = c + h0 * r6 + h1 * r5 + h2 * r4 + h3 * r3 + h4 * r2;
    c = d6 >>> 13;
    d6 &= 8191;
    d6 += h5 * r1 + h6 * r0 + h7 * (5 * r9) + h8 * (5 * r8) + h9 * (5 * r7);
    c += d6 >>> 13;
    d6 &= 8191;
    let d7 = c + h0 * r7 + h1 * r6 + h2 * r5 + h3 * r4 + h4 * r3;
    c = d7 >>> 13;
    d7 &= 8191;
    d7 += h5 * r2 + h6 * r1 + h7 * r0 + h8 * (5 * r9) + h9 * (5 * r8);
    c += d7 >>> 13;
    d7 &= 8191;
    let d8 = c + h0 * r8 + h1 * r7 + h2 * r6 + h3 * r5 + h4 * r4;
    c = d8 >>> 13;
    d8 &= 8191;
    d8 += h5 * r3 + h6 * r2 + h7 * r1 + h8 * r0 + h9 * (5 * r9);
    c += d8 >>> 13;
    d8 &= 8191;
    let d9 = c + h0 * r9 + h1 * r8 + h2 * r7 + h3 * r6 + h4 * r5;
    c = d9 >>> 13;
    d9 &= 8191;
    d9 += h5 * r4 + h6 * r3 + h7 * r2 + h8 * r1 + h9 * r0;
    c += d9 >>> 13;
    d9 &= 8191;
    c = (c << 2) + c | 0;
    c = c + d0 | 0;
    d0 = c & 8191;
    c = c >>> 13;
    d1 += c;
    h[0] = d0;
    h[1] = d1;
    h[2] = d2;
    h[3] = d3;
    h[4] = d4;
    h[5] = d5;
    h[6] = d6;
    h[7] = d7;
    h[8] = d8;
    h[9] = d9;
  }
  finalize() {
    const { h, pad: pad2 } = this;
    const g = new Uint16Array(10);
    let c = h[1] >>> 13;
    h[1] &= 8191;
    for (let i = 2; i < 10; i++) {
      h[i] += c;
      c = h[i] >>> 13;
      h[i] &= 8191;
    }
    h[0] += c * 5;
    c = h[0] >>> 13;
    h[0] &= 8191;
    h[1] += c;
    c = h[1] >>> 13;
    h[1] &= 8191;
    h[2] += c;
    g[0] = h[0] + 5;
    c = g[0] >>> 13;
    g[0] &= 8191;
    for (let i = 1; i < 10; i++) {
      g[i] = h[i] + c;
      c = g[i] >>> 13;
      g[i] &= 8191;
    }
    g[9] -= 1 << 13;
    let mask = (c ^ 1) - 1;
    for (let i = 0; i < 10; i++)
      g[i] &= mask;
    mask = ~mask;
    for (let i = 0; i < 10; i++)
      h[i] = h[i] & mask | g[i];
    h[0] = (h[0] | h[1] << 13) & 65535;
    h[1] = (h[1] >>> 3 | h[2] << 10) & 65535;
    h[2] = (h[2] >>> 6 | h[3] << 7) & 65535;
    h[3] = (h[3] >>> 9 | h[4] << 4) & 65535;
    h[4] = (h[4] >>> 12 | h[5] << 1 | h[6] << 14) & 65535;
    h[5] = (h[6] >>> 2 | h[7] << 11) & 65535;
    h[6] = (h[7] >>> 5 | h[8] << 8) & 65535;
    h[7] = (h[8] >>> 8 | h[9] << 5) & 65535;
    let f = h[0] + pad2[0];
    h[0] = f & 65535;
    for (let i = 1; i < 8; i++) {
      f = (h[i] + pad2[i] | 0) + (f >>> 16) | 0;
      h[i] = f & 65535;
    }
    clean2(g);
  }
  update(data) {
    aexists2(this);
    data = toBytes2(data);
    abytes2(data);
    const { buffer, blockLen } = this;
    const len = data.length;
    for (let pos = 0; pos < len; ) {
      const take = Math.min(blockLen - this.pos, len - pos);
      if (take === blockLen) {
        for (; blockLen <= len - pos; pos += blockLen)
          this.process(data, pos);
        continue;
      }
      buffer.set(data.subarray(pos, pos + take), this.pos);
      this.pos += take;
      pos += take;
      if (this.pos === blockLen) {
        this.process(buffer, 0, false);
        this.pos = 0;
      }
    }
    return this;
  }
  destroy() {
    clean2(this.h, this.r, this.buffer, this.pad);
  }
  digestInto(out) {
    aexists2(this);
    aoutput2(out, this);
    this.finished = true;
    const { buffer, h } = this;
    let { pos } = this;
    if (pos) {
      buffer[pos++] = 1;
      for (; pos < 16; pos++)
        buffer[pos] = 0;
      this.process(buffer, 0, true);
    }
    this.finalize();
    let opos = 0;
    for (let i = 0; i < 8; i++) {
      out[opos++] = h[i] >>> 0;
      out[opos++] = h[i] >>> 8;
    }
    return out;
  }
  digest() {
    const { buffer, outputLen } = this;
    this.digestInto(buffer);
    const res = buffer.slice(0, outputLen);
    this.destroy();
    return res;
  }
};
function wrapConstructorWithKey(hashCons) {
  const hashC = (msg, key) => hashCons(key).update(toBytes2(msg)).digest();
  const tmp = hashCons(new Uint8Array(32));
  hashC.outputLen = tmp.outputLen;
  hashC.blockLen = tmp.blockLen;
  hashC.create = (key) => hashCons(key);
  return hashC;
}
var poly1305 = wrapConstructorWithKey((key) => new Poly1305(key));

// web/node_modules/@noble/ciphers/esm/chacha.js
function chachaCore(s, k, n, out, cnt, rounds = 20) {
  let y00 = s[0], y01 = s[1], y02 = s[2], y03 = s[3], y04 = k[0], y05 = k[1], y06 = k[2], y07 = k[3], y08 = k[4], y09 = k[5], y10 = k[6], y11 = k[7], y12 = cnt, y13 = n[0], y14 = n[1], y15 = n[2];
  let x00 = y00, x01 = y01, x02 = y02, x03 = y03, x04 = y04, x05 = y05, x06 = y06, x07 = y07, x08 = y08, x09 = y09, x10 = y10, x11 = y11, x12 = y12, x13 = y13, x14 = y14, x15 = y15;
  for (let r = 0; r < rounds; r += 2) {
    x00 = x00 + x04 | 0;
    x12 = rotl(x12 ^ x00, 16);
    x08 = x08 + x12 | 0;
    x04 = rotl(x04 ^ x08, 12);
    x00 = x00 + x04 | 0;
    x12 = rotl(x12 ^ x00, 8);
    x08 = x08 + x12 | 0;
    x04 = rotl(x04 ^ x08, 7);
    x01 = x01 + x05 | 0;
    x13 = rotl(x13 ^ x01, 16);
    x09 = x09 + x13 | 0;
    x05 = rotl(x05 ^ x09, 12);
    x01 = x01 + x05 | 0;
    x13 = rotl(x13 ^ x01, 8);
    x09 = x09 + x13 | 0;
    x05 = rotl(x05 ^ x09, 7);
    x02 = x02 + x06 | 0;
    x14 = rotl(x14 ^ x02, 16);
    x10 = x10 + x14 | 0;
    x06 = rotl(x06 ^ x10, 12);
    x02 = x02 + x06 | 0;
    x14 = rotl(x14 ^ x02, 8);
    x10 = x10 + x14 | 0;
    x06 = rotl(x06 ^ x10, 7);
    x03 = x03 + x07 | 0;
    x15 = rotl(x15 ^ x03, 16);
    x11 = x11 + x15 | 0;
    x07 = rotl(x07 ^ x11, 12);
    x03 = x03 + x07 | 0;
    x15 = rotl(x15 ^ x03, 8);
    x11 = x11 + x15 | 0;
    x07 = rotl(x07 ^ x11, 7);
    x00 = x00 + x05 | 0;
    x15 = rotl(x15 ^ x00, 16);
    x10 = x10 + x15 | 0;
    x05 = rotl(x05 ^ x10, 12);
    x00 = x00 + x05 | 0;
    x15 = rotl(x15 ^ x00, 8);
    x10 = x10 + x15 | 0;
    x05 = rotl(x05 ^ x10, 7);
    x01 = x01 + x06 | 0;
    x12 = rotl(x12 ^ x01, 16);
    x11 = x11 + x12 | 0;
    x06 = rotl(x06 ^ x11, 12);
    x01 = x01 + x06 | 0;
    x12 = rotl(x12 ^ x01, 8);
    x11 = x11 + x12 | 0;
    x06 = rotl(x06 ^ x11, 7);
    x02 = x02 + x07 | 0;
    x13 = rotl(x13 ^ x02, 16);
    x08 = x08 + x13 | 0;
    x07 = rotl(x07 ^ x08, 12);
    x02 = x02 + x07 | 0;
    x13 = rotl(x13 ^ x02, 8);
    x08 = x08 + x13 | 0;
    x07 = rotl(x07 ^ x08, 7);
    x03 = x03 + x04 | 0;
    x14 = rotl(x14 ^ x03, 16);
    x09 = x09 + x14 | 0;
    x04 = rotl(x04 ^ x09, 12);
    x03 = x03 + x04 | 0;
    x14 = rotl(x14 ^ x03, 8);
    x09 = x09 + x14 | 0;
    x04 = rotl(x04 ^ x09, 7);
  }
  let oi = 0;
  out[oi++] = y00 + x00 | 0;
  out[oi++] = y01 + x01 | 0;
  out[oi++] = y02 + x02 | 0;
  out[oi++] = y03 + x03 | 0;
  out[oi++] = y04 + x04 | 0;
  out[oi++] = y05 + x05 | 0;
  out[oi++] = y06 + x06 | 0;
  out[oi++] = y07 + x07 | 0;
  out[oi++] = y08 + x08 | 0;
  out[oi++] = y09 + x09 | 0;
  out[oi++] = y10 + x10 | 0;
  out[oi++] = y11 + x11 | 0;
  out[oi++] = y12 + x12 | 0;
  out[oi++] = y13 + x13 | 0;
  out[oi++] = y14 + x14 | 0;
  out[oi++] = y15 + x15 | 0;
}
function hchacha(s, k, i, o32) {
  let x00 = s[0], x01 = s[1], x02 = s[2], x03 = s[3], x04 = k[0], x05 = k[1], x06 = k[2], x07 = k[3], x08 = k[4], x09 = k[5], x10 = k[6], x11 = k[7], x12 = i[0], x13 = i[1], x14 = i[2], x15 = i[3];
  for (let r = 0; r < 20; r += 2) {
    x00 = x00 + x04 | 0;
    x12 = rotl(x12 ^ x00, 16);
    x08 = x08 + x12 | 0;
    x04 = rotl(x04 ^ x08, 12);
    x00 = x00 + x04 | 0;
    x12 = rotl(x12 ^ x00, 8);
    x08 = x08 + x12 | 0;
    x04 = rotl(x04 ^ x08, 7);
    x01 = x01 + x05 | 0;
    x13 = rotl(x13 ^ x01, 16);
    x09 = x09 + x13 | 0;
    x05 = rotl(x05 ^ x09, 12);
    x01 = x01 + x05 | 0;
    x13 = rotl(x13 ^ x01, 8);
    x09 = x09 + x13 | 0;
    x05 = rotl(x05 ^ x09, 7);
    x02 = x02 + x06 | 0;
    x14 = rotl(x14 ^ x02, 16);
    x10 = x10 + x14 | 0;
    x06 = rotl(x06 ^ x10, 12);
    x02 = x02 + x06 | 0;
    x14 = rotl(x14 ^ x02, 8);
    x10 = x10 + x14 | 0;
    x06 = rotl(x06 ^ x10, 7);
    x03 = x03 + x07 | 0;
    x15 = rotl(x15 ^ x03, 16);
    x11 = x11 + x15 | 0;
    x07 = rotl(x07 ^ x11, 12);
    x03 = x03 + x07 | 0;
    x15 = rotl(x15 ^ x03, 8);
    x11 = x11 + x15 | 0;
    x07 = rotl(x07 ^ x11, 7);
    x00 = x00 + x05 | 0;
    x15 = rotl(x15 ^ x00, 16);
    x10 = x10 + x15 | 0;
    x05 = rotl(x05 ^ x10, 12);
    x00 = x00 + x05 | 0;
    x15 = rotl(x15 ^ x00, 8);
    x10 = x10 + x15 | 0;
    x05 = rotl(x05 ^ x10, 7);
    x01 = x01 + x06 | 0;
    x12 = rotl(x12 ^ x01, 16);
    x11 = x11 + x12 | 0;
    x06 = rotl(x06 ^ x11, 12);
    x01 = x01 + x06 | 0;
    x12 = rotl(x12 ^ x01, 8);
    x11 = x11 + x12 | 0;
    x06 = rotl(x06 ^ x11, 7);
    x02 = x02 + x07 | 0;
    x13 = rotl(x13 ^ x02, 16);
    x08 = x08 + x13 | 0;
    x07 = rotl(x07 ^ x08, 12);
    x02 = x02 + x07 | 0;
    x13 = rotl(x13 ^ x02, 8);
    x08 = x08 + x13 | 0;
    x07 = rotl(x07 ^ x08, 7);
    x03 = x03 + x04 | 0;
    x14 = rotl(x14 ^ x03, 16);
    x09 = x09 + x14 | 0;
    x04 = rotl(x04 ^ x09, 12);
    x03 = x03 + x04 | 0;
    x14 = rotl(x14 ^ x03, 8);
    x09 = x09 + x14 | 0;
    x04 = rotl(x04 ^ x09, 7);
  }
  let oi = 0;
  o32[oi++] = x00;
  o32[oi++] = x01;
  o32[oi++] = x02;
  o32[oi++] = x03;
  o32[oi++] = x12;
  o32[oi++] = x13;
  o32[oi++] = x14;
  o32[oi++] = x15;
}
var chacha20 = /* @__PURE__ */ createCipher(chachaCore, {
  counterRight: false,
  counterLength: 4,
  allowShortKeys: false
});
var xchacha20 = /* @__PURE__ */ createCipher(chachaCore, {
  counterRight: false,
  counterLength: 8,
  extendNonceFn: hchacha,
  allowShortKeys: false
});
var ZEROS16 = /* @__PURE__ */ new Uint8Array(16);
var updatePadded = (h, msg) => {
  h.update(msg);
  const left = msg.length % 16;
  if (left)
    h.update(ZEROS16.subarray(left));
};
var ZEROS32 = /* @__PURE__ */ new Uint8Array(32);
function computeTag(fn, key, nonce, data, AAD) {
  const authKey = fn(key, nonce, ZEROS32);
  const h = poly1305.create(authKey);
  if (AAD)
    updatePadded(h, AAD);
  updatePadded(h, data);
  const num = u64Lengths(data.length, AAD ? AAD.length : 0, true);
  h.update(num);
  const res = h.digest();
  clean2(authKey, num);
  return res;
}
var _poly1305_aead = (xorStream) => (key, nonce, AAD) => {
  const tagLength = 16;
  return {
    encrypt(plaintext, output) {
      const plength = plaintext.length;
      output = getOutput(plength + tagLength, output, false);
      output.set(plaintext);
      const oPlain = output.subarray(0, -tagLength);
      xorStream(key, nonce, oPlain, oPlain, 1);
      const tag = computeTag(xorStream, key, nonce, oPlain, AAD);
      output.set(tag, plength);
      clean2(tag);
      return output;
    },
    decrypt(ciphertext, output) {
      output = getOutput(ciphertext.length - tagLength, output, false);
      const data = ciphertext.subarray(0, -tagLength);
      const passedTag = ciphertext.subarray(-tagLength);
      const tag = computeTag(xorStream, key, nonce, data, AAD);
      if (!equalBytes(passedTag, tag))
        throw new Error("invalid tag");
      output.set(ciphertext.subarray(0, -tagLength));
      xorStream(key, nonce, output, output, 1);
      clean2(tag);
      return output;
    }
  };
};
var chacha20poly1305 = /* @__PURE__ */ wrapCipher({ blockSize: 64, nonceLength: 12, tagLength: 16 }, _poly1305_aead(chacha20));
var xchacha20poly1305 = /* @__PURE__ */ wrapCipher({ blockSize: 64, nonceLength: 24, tagLength: 16 }, _poly1305_aead(xchacha20));

// web/node_modules/@noble/hashes/esm/hmac.js
var HMAC = class extends Hash {
  constructor(hash2, _key) {
    super();
    this.finished = false;
    this.destroyed = false;
    ahash(hash2);
    const key = toBytes(_key);
    this.iHash = hash2.create();
    if (typeof this.iHash.update !== "function")
      throw new Error("Expected instance of class which extends utils.Hash");
    this.blockLen = this.iHash.blockLen;
    this.outputLen = this.iHash.outputLen;
    const blockLen = this.blockLen;
    const pad2 = new Uint8Array(blockLen);
    pad2.set(key.length > blockLen ? hash2.create().update(key).digest() : key);
    for (let i = 0; i < pad2.length; i++)
      pad2[i] ^= 54;
    this.iHash.update(pad2);
    this.oHash = hash2.create();
    for (let i = 0; i < pad2.length; i++)
      pad2[i] ^= 54 ^ 92;
    this.oHash.update(pad2);
    clean(pad2);
  }
  update(buf) {
    aexists(this);
    this.iHash.update(buf);
    return this;
  }
  digestInto(out) {
    aexists(this);
    abytes(out, this.outputLen);
    this.finished = true;
    this.iHash.digestInto(out);
    this.oHash.update(out);
    this.oHash.digestInto(out);
    this.destroy();
  }
  digest() {
    const out = new Uint8Array(this.oHash.outputLen);
    this.digestInto(out);
    return out;
  }
  _cloneInto(to) {
    to || (to = Object.create(Object.getPrototypeOf(this), {}));
    const { oHash, iHash, finished, destroyed, blockLen, outputLen } = this;
    to = to;
    to.finished = finished;
    to.destroyed = destroyed;
    to.blockLen = blockLen;
    to.outputLen = outputLen;
    to.oHash = oHash._cloneInto(to.oHash);
    to.iHash = iHash._cloneInto(to.iHash);
    return to;
  }
  clone() {
    return this._cloneInto();
  }
  destroy() {
    this.destroyed = true;
    this.oHash.destroy();
    this.iHash.destroy();
  }
};
var hmac = (hash2, key, message) => new HMAC(hash2, key).update(message).digest();
hmac.create = (hash2, key) => new HMAC(hash2, key);

// web/node_modules/@noble/hashes/esm/hkdf.js
function extract(hash2, ikm, salt) {
  ahash(hash2);
  if (salt === void 0)
    salt = new Uint8Array(hash2.outputLen);
  return hmac(hash2, toBytes(salt), toBytes(ikm));
}
var HKDF_COUNTER = /* @__PURE__ */ Uint8Array.from([0]);
var EMPTY_BUFFER = /* @__PURE__ */ Uint8Array.of();
function expand(hash2, prk, info, length = 32) {
  ahash(hash2);
  anumber(length);
  const olen = hash2.outputLen;
  if (length > 255 * olen)
    throw new Error("Length should be <= 255*HashLen");
  const blocks = Math.ceil(length / olen);
  if (info === void 0)
    info = EMPTY_BUFFER;
  const okm = new Uint8Array(blocks * olen);
  const HMAC2 = hmac.create(hash2, prk);
  const HMACTmp = HMAC2._cloneInto();
  const T = new Uint8Array(HMAC2.outputLen);
  for (let counter = 0; counter < blocks; counter++) {
    HKDF_COUNTER[0] = counter + 1;
    HMACTmp.update(counter === 0 ? EMPTY_BUFFER : T).update(info).update(HKDF_COUNTER).digestInto(T);
    okm.set(T, olen * counter);
    HMAC2._cloneInto(HMACTmp);
  }
  HMAC2.destroy();
  HMACTmp.destroy();
  clean(T, HKDF_COUNTER);
  return okm.slice(0, length);
}
var hkdf = (hash2, ikm, salt, info, length) => expand(hash2, extract(hash2, ikm, salt), info, length);

// web/node_modules/@noble/hashes/esm/sha2.js
var SHA256_K = /* @__PURE__ */ Uint32Array.from([
  1116352408,
  1899447441,
  3049323471,
  3921009573,
  961987163,
  1508970993,
  2453635748,
  2870763221,
  3624381080,
  310598401,
  607225278,
  1426881987,
  1925078388,
  2162078206,
  2614888103,
  3248222580,
  3835390401,
  4022224774,
  264347078,
  604807628,
  770255983,
  1249150122,
  1555081692,
  1996064986,
  2554220882,
  2821834349,
  2952996808,
  3210313671,
  3336571891,
  3584528711,
  113926993,
  338241895,
  666307205,
  773529912,
  1294757372,
  1396182291,
  1695183700,
  1986661051,
  2177026350,
  2456956037,
  2730485921,
  2820302411,
  3259730800,
  3345764771,
  3516065817,
  3600352804,
  4094571909,
  275423344,
  430227734,
  506948616,
  659060556,
  883997877,
  958139571,
  1322822218,
  1537002063,
  1747873779,
  1955562222,
  2024104815,
  2227730452,
  2361852424,
  2428436474,
  2756734187,
  3204031479,
  3329325298
]);
var SHA256_W = /* @__PURE__ */ new Uint32Array(64);
var SHA256 = class extends HashMD {
  constructor(outputLen = 32) {
    super(64, outputLen, 8, false);
    this.A = SHA256_IV[0] | 0;
    this.B = SHA256_IV[1] | 0;
    this.C = SHA256_IV[2] | 0;
    this.D = SHA256_IV[3] | 0;
    this.E = SHA256_IV[4] | 0;
    this.F = SHA256_IV[5] | 0;
    this.G = SHA256_IV[6] | 0;
    this.H = SHA256_IV[7] | 0;
  }
  get() {
    const { A, B, C, D, E, F, G, H } = this;
    return [A, B, C, D, E, F, G, H];
  }
  // prettier-ignore
  set(A, B, C, D, E, F, G, H) {
    this.A = A | 0;
    this.B = B | 0;
    this.C = C | 0;
    this.D = D | 0;
    this.E = E | 0;
    this.F = F | 0;
    this.G = G | 0;
    this.H = H | 0;
  }
  process(view, offset) {
    for (let i = 0; i < 16; i++, offset += 4)
      SHA256_W[i] = view.getUint32(offset, false);
    for (let i = 16; i < 64; i++) {
      const W15 = SHA256_W[i - 15];
      const W2 = SHA256_W[i - 2];
      const s0 = rotr(W15, 7) ^ rotr(W15, 18) ^ W15 >>> 3;
      const s1 = rotr(W2, 17) ^ rotr(W2, 19) ^ W2 >>> 10;
      SHA256_W[i] = s1 + SHA256_W[i - 7] + s0 + SHA256_W[i - 16] | 0;
    }
    let { A, B, C, D, E, F, G, H } = this;
    for (let i = 0; i < 64; i++) {
      const sigma1 = rotr(E, 6) ^ rotr(E, 11) ^ rotr(E, 25);
      const T1 = H + sigma1 + Chi(E, F, G) + SHA256_K[i] + SHA256_W[i] | 0;
      const sigma0 = rotr(A, 2) ^ rotr(A, 13) ^ rotr(A, 22);
      const T2 = sigma0 + Maj(A, B, C) | 0;
      H = G;
      G = F;
      F = E;
      E = D + T1 | 0;
      D = C;
      C = B;
      B = A;
      A = T1 + T2 | 0;
    }
    A = A + this.A | 0;
    B = B + this.B | 0;
    C = C + this.C | 0;
    D = D + this.D | 0;
    E = E + this.E | 0;
    F = F + this.F | 0;
    G = G + this.G | 0;
    H = H + this.H | 0;
    this.set(A, B, C, D, E, F, G, H);
  }
  roundClean() {
    clean(SHA256_W);
  }
  destroy() {
    this.set(0, 0, 0, 0, 0, 0, 0, 0);
    clean(this.buffer);
  }
};
var sha256 = /* @__PURE__ */ createHasher(() => new SHA256());

// web/node_modules/@noble/hashes/esm/sha256.js
var sha2562 = sha256;

// web/src/lib/bytes.ts
function concat(...parts) {
  const total = parts.reduce((n, part) => n + part.length, 0);
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}
function utf8(text) {
  return new TextEncoder().encode(text);
}
function hex(bytes) {
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
function fromHex(text) {
  if (text.length % 2 !== 0) throw new Error("odd hex length");
  const out = new Uint8Array(text.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    const byte = Number.parseInt(text.slice(i * 2, i * 2 + 2), 16);
    if (Number.isNaN(byte)) throw new Error("invalid hex");
    out[i] = byte;
  }
  return out;
}
function isZero(bytes) {
  return bytes.every((b) => b === 0);
}
function toArrayBuffer(bytes) {
  return bytes.buffer.slice(
    bytes.byteOffset,
    bytes.byteOffset + bytes.byteLength
  );
}
function toBase64Url(bytes) {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
function fromBase64Url(text) {
  const base64 = text.replace(/-/g, "+").replace(/_/g, "/");
  const padded = base64 + "=".repeat((4 - base64.length % 4) % 4);
  const binary = atob(padded);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) out[i] = binary.charCodeAt(i);
  return out;
}

// web/src/lib/lane.ts
var SEQ_LEN = 8;
var NONCE_LEN = 24;
var LaneCipher = class _LaneCipher {
  constructor(handshakeHash, label, direction) {
    __publicField(this, "key");
    __publicField(this, "txSeq", 0n);
    __publicField(this, "rxSeq", 0n);
    this.key = hkdf(
      sha2562,
      handshakeHash,
      utf8("palmpad-noise-v1"),
      utf8(`${label}/${direction}`),
      32
    );
  }
  static forPeer(handshakeHash, label, outgoing) {
    const incoming = outgoing === "i2r" ? "r2i" : "i2r";
    return {
      tx: new _LaneCipher(handshakeHash, label, outgoing),
      rx: new _LaneCipher(handshakeHash, label, incoming)
    };
  }
  seal(plaintext) {
    const seq = seqBytes(this.txSeq);
    const nonce = randomBytes(NONCE_LEN);
    const ciphertext = xchacha20poly1305(this.key, nonce, seq).encrypt(
      plaintext
    );
    this.txSeq += 1n;
    return concat(seq, nonce, ciphertext);
  }
  open(frame) {
    if (frame.length < SEQ_LEN + NONCE_LEN + 16) {
      throw new Error("lane frame is too short");
    }
    const seq = frame.subarray(0, SEQ_LEN);
    const actual = readSeq(seq);
    if (actual !== this.rxSeq) {
      throw new Error(`unexpected lane seq ${actual}, want ${this.rxSeq}`);
    }
    const nonce = frame.subarray(SEQ_LEN, SEQ_LEN + NONCE_LEN);
    const ciphertext = frame.subarray(SEQ_LEN + NONCE_LEN);
    const plaintext = xchacha20poly1305(this.key, nonce, seq).decrypt(
      ciphertext
    );
    this.rxSeq += 1n;
    return plaintext;
  }
};
function seqBytes(seq) {
  const out = new Uint8Array(SEQ_LEN);
  const view = new DataView(out.buffer);
  view.setBigUint64(0, seq, false);
  return out;
}
function readSeq(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, SEQ_LEN);
  return view.getBigUint64(0, false);
}

// web/node_modules/@noble/curves/node_modules/@noble/hashes/esm/crypto.js
var crypto3 = typeof globalThis === "object" && "crypto" in globalThis ? globalThis.crypto : void 0;

// web/node_modules/@noble/curves/node_modules/@noble/hashes/esm/utils.js
function isBytes3(a) {
  return a instanceof Uint8Array || ArrayBuffer.isView(a) && a.constructor.name === "Uint8Array";
}
function anumber3(n) {
  if (!Number.isSafeInteger(n) || n < 0)
    throw new Error("positive integer expected, got " + n);
}
function abytes3(b, ...lengths) {
  if (!isBytes3(b))
    throw new Error("Uint8Array expected");
  if (lengths.length > 0 && !lengths.includes(b.length))
    throw new Error("Uint8Array expected of length " + lengths + ", got length=" + b.length);
}
function aexists3(instance, checkFinished = true) {
  if (instance.destroyed)
    throw new Error("Hash instance has been destroyed");
  if (checkFinished && instance.finished)
    throw new Error("Hash#digest() has already been called");
}
function aoutput3(out, instance) {
  abytes3(out);
  const min = instance.outputLen;
  if (out.length < min) {
    throw new Error("digestInto() expects output buffer of length at least " + min);
  }
}
function clean3(...arrays) {
  for (let i = 0; i < arrays.length; i++) {
    arrays[i].fill(0);
  }
}
function createView3(arr) {
  return new DataView(arr.buffer, arr.byteOffset, arr.byteLength);
}
var hasHexBuiltin = /* @__PURE__ */ (() => (
  // @ts-ignore
  typeof Uint8Array.from([]).toHex === "function" && typeof Uint8Array.fromHex === "function"
))();
var hexes = /* @__PURE__ */ Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, "0"));
function bytesToHex(bytes) {
  abytes3(bytes);
  if (hasHexBuiltin)
    return bytes.toHex();
  let hex2 = "";
  for (let i = 0; i < bytes.length; i++) {
    hex2 += hexes[bytes[i]];
  }
  return hex2;
}
var asciis = { _0: 48, _9: 57, A: 65, F: 70, a: 97, f: 102 };
function asciiToBase16(ch) {
  if (ch >= asciis._0 && ch <= asciis._9)
    return ch - asciis._0;
  if (ch >= asciis.A && ch <= asciis.F)
    return ch - (asciis.A - 10);
  if (ch >= asciis.a && ch <= asciis.f)
    return ch - (asciis.a - 10);
  return;
}
function hexToBytes(hex2) {
  if (typeof hex2 !== "string")
    throw new Error("hex string expected, got " + typeof hex2);
  if (hasHexBuiltin)
    return Uint8Array.fromHex(hex2);
  const hl = hex2.length;
  const al = hl / 2;
  if (hl % 2)
    throw new Error("hex string expected, got unpadded hex of length " + hl);
  const array = new Uint8Array(al);
  for (let ai = 0, hi = 0; ai < al; ai++, hi += 2) {
    const n1 = asciiToBase16(hex2.charCodeAt(hi));
    const n2 = asciiToBase16(hex2.charCodeAt(hi + 1));
    if (n1 === void 0 || n2 === void 0) {
      const char = hex2[hi] + hex2[hi + 1];
      throw new Error('hex string expected, got non-hex character "' + char + '" at index ' + hi);
    }
    array[ai] = n1 * 16 + n2;
  }
  return array;
}
function utf8ToBytes3(str) {
  if (typeof str !== "string")
    throw new Error("string expected");
  return new Uint8Array(new TextEncoder().encode(str));
}
function toBytes3(data) {
  if (typeof data === "string")
    data = utf8ToBytes3(data);
  abytes3(data);
  return data;
}
function concatBytes(...arrays) {
  let sum = 0;
  for (let i = 0; i < arrays.length; i++) {
    const a = arrays[i];
    abytes3(a);
    sum += a.length;
  }
  const res = new Uint8Array(sum);
  for (let i = 0, pad2 = 0; i < arrays.length; i++) {
    const a = arrays[i];
    res.set(a, pad2);
    pad2 += a.length;
  }
  return res;
}
var Hash3 = class {
};
function createHasher2(hashCons) {
  const hashC = (msg) => hashCons().update(toBytes3(msg)).digest();
  const tmp = hashCons();
  hashC.outputLen = tmp.outputLen;
  hashC.blockLen = tmp.blockLen;
  hashC.create = () => hashCons();
  return hashC;
}
function randomBytes2(bytesLength = 32) {
  if (crypto3 && typeof crypto3.getRandomValues === "function") {
    return crypto3.getRandomValues(new Uint8Array(bytesLength));
  }
  if (crypto3 && typeof crypto3.randomBytes === "function") {
    return Uint8Array.from(crypto3.randomBytes(bytesLength));
  }
  throw new Error("crypto.getRandomValues must be defined");
}

// web/node_modules/@noble/curves/node_modules/@noble/hashes/esm/_md.js
function setBigUint643(view, byteOffset, value, isLE3) {
  if (typeof view.setBigUint64 === "function")
    return view.setBigUint64(byteOffset, value, isLE3);
  const _32n3 = BigInt(32);
  const _u32_max = BigInt(4294967295);
  const wh = Number(value >> _32n3 & _u32_max);
  const wl = Number(value & _u32_max);
  const h = isLE3 ? 4 : 0;
  const l = isLE3 ? 0 : 4;
  view.setUint32(byteOffset + h, wh, isLE3);
  view.setUint32(byteOffset + l, wl, isLE3);
}
var HashMD2 = class extends Hash3 {
  constructor(blockLen, outputLen, padOffset, isLE3) {
    super();
    this.finished = false;
    this.length = 0;
    this.pos = 0;
    this.destroyed = false;
    this.blockLen = blockLen;
    this.outputLen = outputLen;
    this.padOffset = padOffset;
    this.isLE = isLE3;
    this.buffer = new Uint8Array(blockLen);
    this.view = createView3(this.buffer);
  }
  update(data) {
    aexists3(this);
    data = toBytes3(data);
    abytes3(data);
    const { view, buffer, blockLen } = this;
    const len = data.length;
    for (let pos = 0; pos < len; ) {
      const take = Math.min(blockLen - this.pos, len - pos);
      if (take === blockLen) {
        const dataView = createView3(data);
        for (; blockLen <= len - pos; pos += blockLen)
          this.process(dataView, pos);
        continue;
      }
      buffer.set(data.subarray(pos, pos + take), this.pos);
      this.pos += take;
      pos += take;
      if (this.pos === blockLen) {
        this.process(view, 0);
        this.pos = 0;
      }
    }
    this.length += data.length;
    this.roundClean();
    return this;
  }
  digestInto(out) {
    aexists3(this);
    aoutput3(out, this);
    this.finished = true;
    const { buffer, view, blockLen, isLE: isLE3 } = this;
    let { pos } = this;
    buffer[pos++] = 128;
    clean3(this.buffer.subarray(pos));
    if (this.padOffset > blockLen - pos) {
      this.process(view, 0);
      pos = 0;
    }
    for (let i = pos; i < blockLen; i++)
      buffer[i] = 0;
    setBigUint643(view, blockLen - 8, BigInt(this.length * 8), isLE3);
    this.process(view, 0);
    const oview = createView3(out);
    const len = this.outputLen;
    if (len % 4)
      throw new Error("_sha2: outputLen should be aligned to 32bit");
    const outLen = len / 4;
    const state = this.get();
    if (outLen > state.length)
      throw new Error("_sha2: outputLen bigger than state");
    for (let i = 0; i < outLen; i++)
      oview.setUint32(4 * i, state[i], isLE3);
  }
  digest() {
    const { buffer, outputLen } = this;
    this.digestInto(buffer);
    const res = buffer.slice(0, outputLen);
    this.destroy();
    return res;
  }
  _cloneInto(to) {
    to || (to = new this.constructor());
    to.set(...this.get());
    const { blockLen, buffer, length, finished, destroyed, pos } = this;
    to.destroyed = destroyed;
    to.finished = finished;
    to.length = length;
    to.pos = pos;
    if (length % blockLen)
      to.buffer.set(buffer);
    return to;
  }
  clone() {
    return this._cloneInto();
  }
};
var SHA512_IV2 = /* @__PURE__ */ Uint32Array.from([
  1779033703,
  4089235720,
  3144134277,
  2227873595,
  1013904242,
  4271175723,
  2773480762,
  1595750129,
  1359893119,
  2917565137,
  2600822924,
  725511199,
  528734635,
  4215389547,
  1541459225,
  327033209
]);

// web/node_modules/@noble/curves/node_modules/@noble/hashes/esm/_u64.js
var U32_MASK642 = /* @__PURE__ */ BigInt(2 ** 32 - 1);
var _32n2 = /* @__PURE__ */ BigInt(32);
function fromBig2(n, le = false) {
  if (le)
    return { h: Number(n & U32_MASK642), l: Number(n >> _32n2 & U32_MASK642) };
  return { h: Number(n >> _32n2 & U32_MASK642) | 0, l: Number(n & U32_MASK642) | 0 };
}
function split(lst, le = false) {
  const len = lst.length;
  let Ah = new Uint32Array(len);
  let Al = new Uint32Array(len);
  for (let i = 0; i < len; i++) {
    const { h, l } = fromBig2(lst[i], le);
    [Ah[i], Al[i]] = [h, l];
  }
  return [Ah, Al];
}
var shrSH = (h, _l, s) => h >>> s;
var shrSL = (h, l, s) => h << 32 - s | l >>> s;
var rotrSH2 = (h, l, s) => h >>> s | l << 32 - s;
var rotrSL2 = (h, l, s) => h << 32 - s | l >>> s;
var rotrBH2 = (h, l, s) => h << 64 - s | l >>> s - 32;
var rotrBL2 = (h, l, s) => h >>> s - 32 | l << 64 - s;
function add2(Ah, Al, Bh, Bl) {
  const l = (Al >>> 0) + (Bl >>> 0);
  return { h: Ah + Bh + (l / 2 ** 32 | 0) | 0, l: l | 0 };
}
var add3L2 = (Al, Bl, Cl) => (Al >>> 0) + (Bl >>> 0) + (Cl >>> 0);
var add3H2 = (low, Ah, Bh, Ch) => Ah + Bh + Ch + (low / 2 ** 32 | 0) | 0;
var add4L = (Al, Bl, Cl, Dl) => (Al >>> 0) + (Bl >>> 0) + (Cl >>> 0) + (Dl >>> 0);
var add4H = (low, Ah, Bh, Ch, Dh) => Ah + Bh + Ch + Dh + (low / 2 ** 32 | 0) | 0;
var add5L = (Al, Bl, Cl, Dl, El) => (Al >>> 0) + (Bl >>> 0) + (Cl >>> 0) + (Dl >>> 0) + (El >>> 0);
var add5H = (low, Ah, Bh, Ch, Dh, Eh) => Ah + Bh + Ch + Dh + Eh + (low / 2 ** 32 | 0) | 0;

// web/node_modules/@noble/curves/node_modules/@noble/hashes/esm/sha2.js
var K512 = /* @__PURE__ */ (() => split([
  "0x428a2f98d728ae22",
  "0x7137449123ef65cd",
  "0xb5c0fbcfec4d3b2f",
  "0xe9b5dba58189dbbc",
  "0x3956c25bf348b538",
  "0x59f111f1b605d019",
  "0x923f82a4af194f9b",
  "0xab1c5ed5da6d8118",
  "0xd807aa98a3030242",
  "0x12835b0145706fbe",
  "0x243185be4ee4b28c",
  "0x550c7dc3d5ffb4e2",
  "0x72be5d74f27b896f",
  "0x80deb1fe3b1696b1",
  "0x9bdc06a725c71235",
  "0xc19bf174cf692694",
  "0xe49b69c19ef14ad2",
  "0xefbe4786384f25e3",
  "0x0fc19dc68b8cd5b5",
  "0x240ca1cc77ac9c65",
  "0x2de92c6f592b0275",
  "0x4a7484aa6ea6e483",
  "0x5cb0a9dcbd41fbd4",
  "0x76f988da831153b5",
  "0x983e5152ee66dfab",
  "0xa831c66d2db43210",
  "0xb00327c898fb213f",
  "0xbf597fc7beef0ee4",
  "0xc6e00bf33da88fc2",
  "0xd5a79147930aa725",
  "0x06ca6351e003826f",
  "0x142929670a0e6e70",
  "0x27b70a8546d22ffc",
  "0x2e1b21385c26c926",
  "0x4d2c6dfc5ac42aed",
  "0x53380d139d95b3df",
  "0x650a73548baf63de",
  "0x766a0abb3c77b2a8",
  "0x81c2c92e47edaee6",
  "0x92722c851482353b",
  "0xa2bfe8a14cf10364",
  "0xa81a664bbc423001",
  "0xc24b8b70d0f89791",
  "0xc76c51a30654be30",
  "0xd192e819d6ef5218",
  "0xd69906245565a910",
  "0xf40e35855771202a",
  "0x106aa07032bbd1b8",
  "0x19a4c116b8d2d0c8",
  "0x1e376c085141ab53",
  "0x2748774cdf8eeb99",
  "0x34b0bcb5e19b48a8",
  "0x391c0cb3c5c95a63",
  "0x4ed8aa4ae3418acb",
  "0x5b9cca4f7763e373",
  "0x682e6ff3d6b2b8a3",
  "0x748f82ee5defb2fc",
  "0x78a5636f43172f60",
  "0x84c87814a1f0ab72",
  "0x8cc702081a6439ec",
  "0x90befffa23631e28",
  "0xa4506cebde82bde9",
  "0xbef9a3f7b2c67915",
  "0xc67178f2e372532b",
  "0xca273eceea26619c",
  "0xd186b8c721c0c207",
  "0xeada7dd6cde0eb1e",
  "0xf57d4f7fee6ed178",
  "0x06f067aa72176fba",
  "0x0a637dc5a2c898a6",
  "0x113f9804bef90dae",
  "0x1b710b35131c471b",
  "0x28db77f523047d84",
  "0x32caab7b40c72493",
  "0x3c9ebe0a15c9bebc",
  "0x431d67c49c100d4c",
  "0x4cc5d4becb3e42b6",
  "0x597f299cfc657e2a",
  "0x5fcb6fab3ad6faec",
  "0x6c44198c4a475817"
].map((n) => BigInt(n))))();
var SHA512_Kh = /* @__PURE__ */ (() => K512[0])();
var SHA512_Kl = /* @__PURE__ */ (() => K512[1])();
var SHA512_W_H = /* @__PURE__ */ new Uint32Array(80);
var SHA512_W_L = /* @__PURE__ */ new Uint32Array(80);
var SHA512 = class extends HashMD2 {
  constructor(outputLen = 64) {
    super(128, outputLen, 16, false);
    this.Ah = SHA512_IV2[0] | 0;
    this.Al = SHA512_IV2[1] | 0;
    this.Bh = SHA512_IV2[2] | 0;
    this.Bl = SHA512_IV2[3] | 0;
    this.Ch = SHA512_IV2[4] | 0;
    this.Cl = SHA512_IV2[5] | 0;
    this.Dh = SHA512_IV2[6] | 0;
    this.Dl = SHA512_IV2[7] | 0;
    this.Eh = SHA512_IV2[8] | 0;
    this.El = SHA512_IV2[9] | 0;
    this.Fh = SHA512_IV2[10] | 0;
    this.Fl = SHA512_IV2[11] | 0;
    this.Gh = SHA512_IV2[12] | 0;
    this.Gl = SHA512_IV2[13] | 0;
    this.Hh = SHA512_IV2[14] | 0;
    this.Hl = SHA512_IV2[15] | 0;
  }
  // prettier-ignore
  get() {
    const { Ah, Al, Bh, Bl, Ch, Cl, Dh, Dl, Eh, El, Fh, Fl, Gh, Gl, Hh, Hl } = this;
    return [Ah, Al, Bh, Bl, Ch, Cl, Dh, Dl, Eh, El, Fh, Fl, Gh, Gl, Hh, Hl];
  }
  // prettier-ignore
  set(Ah, Al, Bh, Bl, Ch, Cl, Dh, Dl, Eh, El, Fh, Fl, Gh, Gl, Hh, Hl) {
    this.Ah = Ah | 0;
    this.Al = Al | 0;
    this.Bh = Bh | 0;
    this.Bl = Bl | 0;
    this.Ch = Ch | 0;
    this.Cl = Cl | 0;
    this.Dh = Dh | 0;
    this.Dl = Dl | 0;
    this.Eh = Eh | 0;
    this.El = El | 0;
    this.Fh = Fh | 0;
    this.Fl = Fl | 0;
    this.Gh = Gh | 0;
    this.Gl = Gl | 0;
    this.Hh = Hh | 0;
    this.Hl = Hl | 0;
  }
  process(view, offset) {
    for (let i = 0; i < 16; i++, offset += 4) {
      SHA512_W_H[i] = view.getUint32(offset);
      SHA512_W_L[i] = view.getUint32(offset += 4);
    }
    for (let i = 16; i < 80; i++) {
      const W15h = SHA512_W_H[i - 15] | 0;
      const W15l = SHA512_W_L[i - 15] | 0;
      const s0h = rotrSH2(W15h, W15l, 1) ^ rotrSH2(W15h, W15l, 8) ^ shrSH(W15h, W15l, 7);
      const s0l = rotrSL2(W15h, W15l, 1) ^ rotrSL2(W15h, W15l, 8) ^ shrSL(W15h, W15l, 7);
      const W2h = SHA512_W_H[i - 2] | 0;
      const W2l = SHA512_W_L[i - 2] | 0;
      const s1h = rotrSH2(W2h, W2l, 19) ^ rotrBH2(W2h, W2l, 61) ^ shrSH(W2h, W2l, 6);
      const s1l = rotrSL2(W2h, W2l, 19) ^ rotrBL2(W2h, W2l, 61) ^ shrSL(W2h, W2l, 6);
      const SUMl = add4L(s0l, s1l, SHA512_W_L[i - 7], SHA512_W_L[i - 16]);
      const SUMh = add4H(SUMl, s0h, s1h, SHA512_W_H[i - 7], SHA512_W_H[i - 16]);
      SHA512_W_H[i] = SUMh | 0;
      SHA512_W_L[i] = SUMl | 0;
    }
    let { Ah, Al, Bh, Bl, Ch, Cl, Dh, Dl, Eh, El, Fh, Fl, Gh, Gl, Hh, Hl } = this;
    for (let i = 0; i < 80; i++) {
      const sigma1h = rotrSH2(Eh, El, 14) ^ rotrSH2(Eh, El, 18) ^ rotrBH2(Eh, El, 41);
      const sigma1l = rotrSL2(Eh, El, 14) ^ rotrSL2(Eh, El, 18) ^ rotrBL2(Eh, El, 41);
      const CHIh = Eh & Fh ^ ~Eh & Gh;
      const CHIl = El & Fl ^ ~El & Gl;
      const T1ll = add5L(Hl, sigma1l, CHIl, SHA512_Kl[i], SHA512_W_L[i]);
      const T1h = add5H(T1ll, Hh, sigma1h, CHIh, SHA512_Kh[i], SHA512_W_H[i]);
      const T1l = T1ll | 0;
      const sigma0h = rotrSH2(Ah, Al, 28) ^ rotrBH2(Ah, Al, 34) ^ rotrBH2(Ah, Al, 39);
      const sigma0l = rotrSL2(Ah, Al, 28) ^ rotrBL2(Ah, Al, 34) ^ rotrBL2(Ah, Al, 39);
      const MAJh = Ah & Bh ^ Ah & Ch ^ Bh & Ch;
      const MAJl = Al & Bl ^ Al & Cl ^ Bl & Cl;
      Hh = Gh | 0;
      Hl = Gl | 0;
      Gh = Fh | 0;
      Gl = Fl | 0;
      Fh = Eh | 0;
      Fl = El | 0;
      ({ h: Eh, l: El } = add2(Dh | 0, Dl | 0, T1h | 0, T1l | 0));
      Dh = Ch | 0;
      Dl = Cl | 0;
      Ch = Bh | 0;
      Cl = Bl | 0;
      Bh = Ah | 0;
      Bl = Al | 0;
      const All = add3L2(T1l, sigma0l, MAJl);
      Ah = add3H2(All, T1h, sigma0h, MAJh);
      Al = All | 0;
    }
    ({ h: Ah, l: Al } = add2(this.Ah | 0, this.Al | 0, Ah | 0, Al | 0));
    ({ h: Bh, l: Bl } = add2(this.Bh | 0, this.Bl | 0, Bh | 0, Bl | 0));
    ({ h: Ch, l: Cl } = add2(this.Ch | 0, this.Cl | 0, Ch | 0, Cl | 0));
    ({ h: Dh, l: Dl } = add2(this.Dh | 0, this.Dl | 0, Dh | 0, Dl | 0));
    ({ h: Eh, l: El } = add2(this.Eh | 0, this.El | 0, Eh | 0, El | 0));
    ({ h: Fh, l: Fl } = add2(this.Fh | 0, this.Fl | 0, Fh | 0, Fl | 0));
    ({ h: Gh, l: Gl } = add2(this.Gh | 0, this.Gl | 0, Gh | 0, Gl | 0));
    ({ h: Hh, l: Hl } = add2(this.Hh | 0, this.Hl | 0, Hh | 0, Hl | 0));
    this.set(Ah, Al, Bh, Bl, Ch, Cl, Dh, Dl, Eh, El, Fh, Fl, Gh, Gl, Hh, Hl);
  }
  roundClean() {
    clean3(SHA512_W_H, SHA512_W_L);
  }
  destroy() {
    clean3(this.buffer);
    this.set(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
  }
};
var sha512 = /* @__PURE__ */ createHasher2(() => new SHA512());

// web/node_modules/@noble/curves/esm/utils.js
var _0n = /* @__PURE__ */ BigInt(0);
var _1n = /* @__PURE__ */ BigInt(1);
function _abool2(value, title = "") {
  if (typeof value !== "boolean") {
    const prefix = title && `"${title}"`;
    throw new Error(prefix + "expected boolean, got type=" + typeof value);
  }
  return value;
}
function _abytes2(value, length, title = "") {
  const bytes = isBytes3(value);
  const len = value?.length;
  const needsLen = length !== void 0;
  if (!bytes || needsLen && len !== length) {
    const prefix = title && `"${title}" `;
    const ofLen = needsLen ? ` of length ${length}` : "";
    const got = bytes ? `length=${len}` : `type=${typeof value}`;
    throw new Error(prefix + "expected Uint8Array" + ofLen + ", got " + got);
  }
  return value;
}
function hexToNumber(hex2) {
  if (typeof hex2 !== "string")
    throw new Error("hex string expected, got " + typeof hex2);
  return hex2 === "" ? _0n : BigInt("0x" + hex2);
}
function bytesToNumberBE(bytes) {
  return hexToNumber(bytesToHex(bytes));
}
function bytesToNumberLE(bytes) {
  abytes3(bytes);
  return hexToNumber(bytesToHex(Uint8Array.from(bytes).reverse()));
}
function numberToBytesBE(n, len) {
  return hexToBytes(n.toString(16).padStart(len * 2, "0"));
}
function numberToBytesLE(n, len) {
  return numberToBytesBE(n, len).reverse();
}
function ensureBytes(title, hex2, expectedLength) {
  let res;
  if (typeof hex2 === "string") {
    try {
      res = hexToBytes(hex2);
    } catch (e) {
      throw new Error(title + " must be hex string or Uint8Array, cause: " + e);
    }
  } else if (isBytes3(hex2)) {
    res = Uint8Array.from(hex2);
  } else {
    throw new Error(title + " must be hex string or Uint8Array");
  }
  const len = res.length;
  if (typeof expectedLength === "number" && len !== expectedLength)
    throw new Error(title + " of length " + expectedLength + " expected, got " + len);
  return res;
}
function equalBytes2(a, b) {
  if (a.length !== b.length)
    return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++)
    diff |= a[i] ^ b[i];
  return diff === 0;
}
function copyBytes2(bytes) {
  return Uint8Array.from(bytes);
}
var isPosBig = (n) => typeof n === "bigint" && _0n <= n;
function inRange(n, min, max) {
  return isPosBig(n) && isPosBig(min) && isPosBig(max) && min <= n && n < max;
}
function aInRange(title, n, min, max) {
  if (!inRange(n, min, max))
    throw new Error("expected valid " + title + ": " + min + " <= n < " + max + ", got " + n);
}
function bitLen(n) {
  let len;
  for (len = 0; n > _0n; n >>= _1n, len += 1)
    ;
  return len;
}
var bitMask = (n) => (_1n << BigInt(n)) - _1n;
function _validateObject(object, fields, optFields = {}) {
  if (!object || typeof object !== "object")
    throw new Error("expected valid options object");
  function checkField(fieldName, expectedType, isOpt) {
    const val = object[fieldName];
    if (isOpt && val === void 0)
      return;
    const current = typeof val;
    if (current !== expectedType || val === null)
      throw new Error(`param "${fieldName}" is invalid: expected ${expectedType}, got ${current}`);
  }
  Object.entries(fields).forEach(([k, v]) => checkField(k, v, false));
  Object.entries(optFields).forEach(([k, v]) => checkField(k, v, true));
}
var notImplemented = () => {
  throw new Error("not implemented");
};
function memoized(fn) {
  const map = /* @__PURE__ */ new WeakMap();
  return (arg, ...args) => {
    const val = map.get(arg);
    if (val !== void 0)
      return val;
    const computed = fn(arg, ...args);
    map.set(arg, computed);
    return computed;
  };
}

// web/node_modules/@noble/curves/esm/abstract/modular.js
var _0n2 = BigInt(0);
var _1n2 = BigInt(1);
var _2n = /* @__PURE__ */ BigInt(2);
var _3n = /* @__PURE__ */ BigInt(3);
var _4n = /* @__PURE__ */ BigInt(4);
var _5n = /* @__PURE__ */ BigInt(5);
var _7n = /* @__PURE__ */ BigInt(7);
var _8n = /* @__PURE__ */ BigInt(8);
var _9n = /* @__PURE__ */ BigInt(9);
var _16n = /* @__PURE__ */ BigInt(16);
function mod(a, b) {
  const result = a % b;
  return result >= _0n2 ? result : b + result;
}
function pow2(x, power, modulo) {
  let res = x;
  while (power-- > _0n2) {
    res *= res;
    res %= modulo;
  }
  return res;
}
function invert(number, modulo) {
  if (number === _0n2)
    throw new Error("invert: expected non-zero number");
  if (modulo <= _0n2)
    throw new Error("invert: expected positive modulus, got " + modulo);
  let a = mod(number, modulo);
  let b = modulo;
  let x = _0n2, y = _1n2, u = _1n2, v = _0n2;
  while (a !== _0n2) {
    const q = b / a;
    const r = b % a;
    const m = x - u * q;
    const n = y - v * q;
    b = a, a = r, x = u, y = v, u = m, v = n;
  }
  const gcd = b;
  if (gcd !== _1n2)
    throw new Error("invert: does not exist");
  return mod(x, modulo);
}
function assertIsSquare(Fp2, root, n) {
  if (!Fp2.eql(Fp2.sqr(root), n))
    throw new Error("Cannot find square root");
}
function sqrt3mod4(Fp2, n) {
  const p1div4 = (Fp2.ORDER + _1n2) / _4n;
  const root = Fp2.pow(n, p1div4);
  assertIsSquare(Fp2, root, n);
  return root;
}
function sqrt5mod8(Fp2, n) {
  const p5div8 = (Fp2.ORDER - _5n) / _8n;
  const n2 = Fp2.mul(n, _2n);
  const v = Fp2.pow(n2, p5div8);
  const nv = Fp2.mul(n, v);
  const i = Fp2.mul(Fp2.mul(nv, _2n), v);
  const root = Fp2.mul(nv, Fp2.sub(i, Fp2.ONE));
  assertIsSquare(Fp2, root, n);
  return root;
}
function sqrt9mod16(P) {
  const Fp_ = Field(P);
  const tn = tonelliShanks(P);
  const c1 = tn(Fp_, Fp_.neg(Fp_.ONE));
  const c2 = tn(Fp_, c1);
  const c3 = tn(Fp_, Fp_.neg(c1));
  const c4 = (P + _7n) / _16n;
  return (Fp2, n) => {
    let tv1 = Fp2.pow(n, c4);
    let tv2 = Fp2.mul(tv1, c1);
    const tv3 = Fp2.mul(tv1, c2);
    const tv4 = Fp2.mul(tv1, c3);
    const e1 = Fp2.eql(Fp2.sqr(tv2), n);
    const e2 = Fp2.eql(Fp2.sqr(tv3), n);
    tv1 = Fp2.cmov(tv1, tv2, e1);
    tv2 = Fp2.cmov(tv4, tv3, e2);
    const e3 = Fp2.eql(Fp2.sqr(tv2), n);
    const root = Fp2.cmov(tv1, tv2, e3);
    assertIsSquare(Fp2, root, n);
    return root;
  };
}
function tonelliShanks(P) {
  if (P < _3n)
    throw new Error("sqrt is not defined for small field");
  let Q = P - _1n2;
  let S = 0;
  while (Q % _2n === _0n2) {
    Q /= _2n;
    S++;
  }
  let Z = _2n;
  const _Fp = Field(P);
  while (FpLegendre(_Fp, Z) === 1) {
    if (Z++ > 1e3)
      throw new Error("Cannot find square root: probably non-prime P");
  }
  if (S === 1)
    return sqrt3mod4;
  let cc = _Fp.pow(Z, Q);
  const Q1div2 = (Q + _1n2) / _2n;
  return function tonelliSlow(Fp2, n) {
    if (Fp2.is0(n))
      return n;
    if (FpLegendre(Fp2, n) !== 1)
      throw new Error("Cannot find square root");
    let M = S;
    let c = Fp2.mul(Fp2.ONE, cc);
    let t = Fp2.pow(n, Q);
    let R = Fp2.pow(n, Q1div2);
    while (!Fp2.eql(t, Fp2.ONE)) {
      if (Fp2.is0(t))
        return Fp2.ZERO;
      let i = 1;
      let t_tmp = Fp2.sqr(t);
      while (!Fp2.eql(t_tmp, Fp2.ONE)) {
        i++;
        t_tmp = Fp2.sqr(t_tmp);
        if (i === M)
          throw new Error("Cannot find square root");
      }
      const exponent = _1n2 << BigInt(M - i - 1);
      const b = Fp2.pow(c, exponent);
      M = i;
      c = Fp2.sqr(b);
      t = Fp2.mul(t, c);
      R = Fp2.mul(R, b);
    }
    return R;
  };
}
function FpSqrt(P) {
  if (P % _4n === _3n)
    return sqrt3mod4;
  if (P % _8n === _5n)
    return sqrt5mod8;
  if (P % _16n === _9n)
    return sqrt9mod16(P);
  return tonelliShanks(P);
}
var isNegativeLE = (num, modulo) => (mod(num, modulo) & _1n2) === _1n2;
var FIELD_FIELDS = [
  "create",
  "isValid",
  "is0",
  "neg",
  "inv",
  "sqrt",
  "sqr",
  "eql",
  "add",
  "sub",
  "mul",
  "pow",
  "div",
  "addN",
  "subN",
  "mulN",
  "sqrN"
];
function validateField(field) {
  const initial = {
    ORDER: "bigint",
    MASK: "bigint",
    BYTES: "number",
    BITS: "number"
  };
  const opts = FIELD_FIELDS.reduce((map, val) => {
    map[val] = "function";
    return map;
  }, initial);
  _validateObject(field, opts);
  return field;
}
function FpPow(Fp2, num, power) {
  if (power < _0n2)
    throw new Error("invalid exponent, negatives unsupported");
  if (power === _0n2)
    return Fp2.ONE;
  if (power === _1n2)
    return num;
  let p = Fp2.ONE;
  let d = num;
  while (power > _0n2) {
    if (power & _1n2)
      p = Fp2.mul(p, d);
    d = Fp2.sqr(d);
    power >>= _1n2;
  }
  return p;
}
function FpInvertBatch(Fp2, nums, passZero = false) {
  const inverted = new Array(nums.length).fill(passZero ? Fp2.ZERO : void 0);
  const multipliedAcc = nums.reduce((acc, num, i) => {
    if (Fp2.is0(num))
      return acc;
    inverted[i] = acc;
    return Fp2.mul(acc, num);
  }, Fp2.ONE);
  const invertedAcc = Fp2.inv(multipliedAcc);
  nums.reduceRight((acc, num, i) => {
    if (Fp2.is0(num))
      return acc;
    inverted[i] = Fp2.mul(acc, inverted[i]);
    return Fp2.mul(acc, num);
  }, invertedAcc);
  return inverted;
}
function FpLegendre(Fp2, n) {
  const p1mod2 = (Fp2.ORDER - _1n2) / _2n;
  const powered = Fp2.pow(n, p1mod2);
  const yes = Fp2.eql(powered, Fp2.ONE);
  const zero = Fp2.eql(powered, Fp2.ZERO);
  const no = Fp2.eql(powered, Fp2.neg(Fp2.ONE));
  if (!yes && !zero && !no)
    throw new Error("invalid Legendre symbol result");
  return yes ? 1 : zero ? 0 : -1;
}
function nLength(n, nBitLength) {
  if (nBitLength !== void 0)
    anumber3(nBitLength);
  const _nBitLength = nBitLength !== void 0 ? nBitLength : n.toString(2).length;
  const nByteLength = Math.ceil(_nBitLength / 8);
  return { nBitLength: _nBitLength, nByteLength };
}
function Field(ORDER, bitLenOrOpts, isLE3 = false, opts = {}) {
  if (ORDER <= _0n2)
    throw new Error("invalid field: expected ORDER > 0, got " + ORDER);
  let _nbitLength = void 0;
  let _sqrt = void 0;
  let modFromBytes = false;
  let allowedLengths = void 0;
  if (typeof bitLenOrOpts === "object" && bitLenOrOpts != null) {
    if (opts.sqrt || isLE3)
      throw new Error("cannot specify opts in two arguments");
    const _opts = bitLenOrOpts;
    if (_opts.BITS)
      _nbitLength = _opts.BITS;
    if (_opts.sqrt)
      _sqrt = _opts.sqrt;
    if (typeof _opts.isLE === "boolean")
      isLE3 = _opts.isLE;
    if (typeof _opts.modFromBytes === "boolean")
      modFromBytes = _opts.modFromBytes;
    allowedLengths = _opts.allowedLengths;
  } else {
    if (typeof bitLenOrOpts === "number")
      _nbitLength = bitLenOrOpts;
    if (opts.sqrt)
      _sqrt = opts.sqrt;
  }
  const { nBitLength: BITS, nByteLength: BYTES } = nLength(ORDER, _nbitLength);
  if (BYTES > 2048)
    throw new Error("invalid field: expected ORDER of <= 2048 bytes");
  let sqrtP;
  const f = Object.freeze({
    ORDER,
    isLE: isLE3,
    BITS,
    BYTES,
    MASK: bitMask(BITS),
    ZERO: _0n2,
    ONE: _1n2,
    allowedLengths,
    create: (num) => mod(num, ORDER),
    isValid: (num) => {
      if (typeof num !== "bigint")
        throw new Error("invalid field element: expected bigint, got " + typeof num);
      return _0n2 <= num && num < ORDER;
    },
    is0: (num) => num === _0n2,
    // is valid and invertible
    isValidNot0: (num) => !f.is0(num) && f.isValid(num),
    isOdd: (num) => (num & _1n2) === _1n2,
    neg: (num) => mod(-num, ORDER),
    eql: (lhs, rhs) => lhs === rhs,
    sqr: (num) => mod(num * num, ORDER),
    add: (lhs, rhs) => mod(lhs + rhs, ORDER),
    sub: (lhs, rhs) => mod(lhs - rhs, ORDER),
    mul: (lhs, rhs) => mod(lhs * rhs, ORDER),
    pow: (num, power) => FpPow(f, num, power),
    div: (lhs, rhs) => mod(lhs * invert(rhs, ORDER), ORDER),
    // Same as above, but doesn't normalize
    sqrN: (num) => num * num,
    addN: (lhs, rhs) => lhs + rhs,
    subN: (lhs, rhs) => lhs - rhs,
    mulN: (lhs, rhs) => lhs * rhs,
    inv: (num) => invert(num, ORDER),
    sqrt: _sqrt || ((n) => {
      if (!sqrtP)
        sqrtP = FpSqrt(ORDER);
      return sqrtP(f, n);
    }),
    toBytes: (num) => isLE3 ? numberToBytesLE(num, BYTES) : numberToBytesBE(num, BYTES),
    fromBytes: (bytes, skipValidation = true) => {
      if (allowedLengths) {
        if (!allowedLengths.includes(bytes.length) || bytes.length > BYTES) {
          throw new Error("Field.fromBytes: expected " + allowedLengths + " bytes, got " + bytes.length);
        }
        const padded = new Uint8Array(BYTES);
        padded.set(bytes, isLE3 ? 0 : padded.length - bytes.length);
        bytes = padded;
      }
      if (bytes.length !== BYTES)
        throw new Error("Field.fromBytes: expected " + BYTES + " bytes, got " + bytes.length);
      let scalar = isLE3 ? bytesToNumberLE(bytes) : bytesToNumberBE(bytes);
      if (modFromBytes)
        scalar = mod(scalar, ORDER);
      if (!skipValidation) {
        if (!f.isValid(scalar))
          throw new Error("invalid field element: outside of range 0..ORDER");
      }
      return scalar;
    },
    // TODO: we don't need it here, move out to separate fn
    invertBatch: (lst) => FpInvertBatch(f, lst),
    // We can't move this out because Fp6, Fp12 implement it
    // and it's unclear what to return in there.
    cmov: (a, b, c) => c ? b : a
  });
  return Object.freeze(f);
}

// web/node_modules/@noble/curves/esm/abstract/curve.js
var _0n3 = BigInt(0);
var _1n3 = BigInt(1);
function negateCt(condition, item) {
  const neg = item.negate();
  return condition ? neg : item;
}
function normalizeZ(c, points) {
  const invertedZs = FpInvertBatch(c.Fp, points.map((p) => p.Z));
  return points.map((p, i) => c.fromAffine(p.toAffine(invertedZs[i])));
}
function validateW(W, bits) {
  if (!Number.isSafeInteger(W) || W <= 0 || W > bits)
    throw new Error("invalid window size, expected [1.." + bits + "], got W=" + W);
}
function calcWOpts(W, scalarBits) {
  validateW(W, scalarBits);
  const windows = Math.ceil(scalarBits / W) + 1;
  const windowSize = 2 ** (W - 1);
  const maxNumber = 2 ** W;
  const mask = bitMask(W);
  const shiftBy = BigInt(W);
  return { windows, windowSize, mask, maxNumber, shiftBy };
}
function calcOffsets(n, window, wOpts) {
  const { windowSize, mask, maxNumber, shiftBy } = wOpts;
  let wbits = Number(n & mask);
  let nextN = n >> shiftBy;
  if (wbits > windowSize) {
    wbits -= maxNumber;
    nextN += _1n3;
  }
  const offsetStart = window * windowSize;
  const offset = offsetStart + Math.abs(wbits) - 1;
  const isZero2 = wbits === 0;
  const isNeg = wbits < 0;
  const isNegF = window % 2 !== 0;
  const offsetF = offsetStart;
  return { nextN, offset, isZero: isZero2, isNeg, isNegF, offsetF };
}
function validateMSMPoints(points, c) {
  if (!Array.isArray(points))
    throw new Error("array expected");
  points.forEach((p, i) => {
    if (!(p instanceof c))
      throw new Error("invalid point at index " + i);
  });
}
function validateMSMScalars(scalars, field) {
  if (!Array.isArray(scalars))
    throw new Error("array of scalars expected");
  scalars.forEach((s, i) => {
    if (!field.isValid(s))
      throw new Error("invalid scalar at index " + i);
  });
}
var pointPrecomputes = /* @__PURE__ */ new WeakMap();
var pointWindowSizes = /* @__PURE__ */ new WeakMap();
function getW(P) {
  return pointWindowSizes.get(P) || 1;
}
function assert0(n) {
  if (n !== _0n3)
    throw new Error("invalid wNAF");
}
var wNAF = class {
  // Parametrized with a given Point class (not individual point)
  constructor(Point, bits) {
    this.BASE = Point.BASE;
    this.ZERO = Point.ZERO;
    this.Fn = Point.Fn;
    this.bits = bits;
  }
  // non-const time multiplication ladder
  _unsafeLadder(elm, n, p = this.ZERO) {
    let d = elm;
    while (n > _0n3) {
      if (n & _1n3)
        p = p.add(d);
      d = d.double();
      n >>= _1n3;
    }
    return p;
  }
  /**
   * Creates a wNAF precomputation window. Used for caching.
   * Default window size is set by `utils.precompute()` and is equal to 8.
   * Number of precomputed points depends on the curve size:
   * 2^(𝑊−1) * (Math.ceil(𝑛 / 𝑊) + 1), where:
   * - 𝑊 is the window size
   * - 𝑛 is the bitlength of the curve order.
   * For a 256-bit curve and window size 8, the number of precomputed points is 128 * 33 = 4224.
   * @param point Point instance
   * @param W window size
   * @returns precomputed point tables flattened to a single array
   */
  precomputeWindow(point, W) {
    const { windows, windowSize } = calcWOpts(W, this.bits);
    const points = [];
    let p = point;
    let base = p;
    for (let window = 0; window < windows; window++) {
      base = p;
      points.push(base);
      for (let i = 1; i < windowSize; i++) {
        base = base.add(p);
        points.push(base);
      }
      p = base.double();
    }
    return points;
  }
  /**
   * Implements ec multiplication using precomputed tables and w-ary non-adjacent form.
   * More compact implementation:
   * https://github.com/paulmillr/noble-secp256k1/blob/47cb1669b6e506ad66b35fe7d76132ae97465da2/index.ts#L502-L541
   * @returns real and fake (for const-time) points
   */
  wNAF(W, precomputes, n) {
    if (!this.Fn.isValid(n))
      throw new Error("invalid scalar");
    let p = this.ZERO;
    let f = this.BASE;
    const wo = calcWOpts(W, this.bits);
    for (let window = 0; window < wo.windows; window++) {
      const { nextN, offset, isZero: isZero2, isNeg, isNegF, offsetF } = calcOffsets(n, window, wo);
      n = nextN;
      if (isZero2) {
        f = f.add(negateCt(isNegF, precomputes[offsetF]));
      } else {
        p = p.add(negateCt(isNeg, precomputes[offset]));
      }
    }
    assert0(n);
    return { p, f };
  }
  /**
   * Implements ec unsafe (non const-time) multiplication using precomputed tables and w-ary non-adjacent form.
   * @param acc accumulator point to add result of multiplication
   * @returns point
   */
  wNAFUnsafe(W, precomputes, n, acc = this.ZERO) {
    const wo = calcWOpts(W, this.bits);
    for (let window = 0; window < wo.windows; window++) {
      if (n === _0n3)
        break;
      const { nextN, offset, isZero: isZero2, isNeg } = calcOffsets(n, window, wo);
      n = nextN;
      if (isZero2) {
        continue;
      } else {
        const item = precomputes[offset];
        acc = acc.add(isNeg ? item.negate() : item);
      }
    }
    assert0(n);
    return acc;
  }
  getPrecomputes(W, point, transform) {
    let comp = pointPrecomputes.get(point);
    if (!comp) {
      comp = this.precomputeWindow(point, W);
      if (W !== 1) {
        if (typeof transform === "function")
          comp = transform(comp);
        pointPrecomputes.set(point, comp);
      }
    }
    return comp;
  }
  cached(point, scalar, transform) {
    const W = getW(point);
    return this.wNAF(W, this.getPrecomputes(W, point, transform), scalar);
  }
  unsafe(point, scalar, transform, prev) {
    const W = getW(point);
    if (W === 1)
      return this._unsafeLadder(point, scalar, prev);
    return this.wNAFUnsafe(W, this.getPrecomputes(W, point, transform), scalar, prev);
  }
  // We calculate precomputes for elliptic curve point multiplication
  // using windowed method. This specifies window size and
  // stores precomputed values. Usually only base point would be precomputed.
  createCache(P, W) {
    validateW(W, this.bits);
    pointWindowSizes.set(P, W);
    pointPrecomputes.delete(P);
  }
  hasCache(elm) {
    return getW(elm) !== 1;
  }
};
function pippenger(c, fieldN, points, scalars) {
  validateMSMPoints(points, c);
  validateMSMScalars(scalars, fieldN);
  const plength = points.length;
  const slength = scalars.length;
  if (plength !== slength)
    throw new Error("arrays of points and scalars must have equal length");
  const zero = c.ZERO;
  const wbits = bitLen(BigInt(plength));
  let windowSize = 1;
  if (wbits > 12)
    windowSize = wbits - 3;
  else if (wbits > 4)
    windowSize = wbits - 2;
  else if (wbits > 0)
    windowSize = 2;
  const MASK = bitMask(windowSize);
  const buckets = new Array(Number(MASK) + 1).fill(zero);
  const lastBits = Math.floor((fieldN.BITS - 1) / windowSize) * windowSize;
  let sum = zero;
  for (let i = lastBits; i >= 0; i -= windowSize) {
    buckets.fill(zero);
    for (let j = 0; j < slength; j++) {
      const scalar = scalars[j];
      const wbits2 = Number(scalar >> BigInt(i) & MASK);
      buckets[wbits2] = buckets[wbits2].add(points[j]);
    }
    let resI = zero;
    for (let j = buckets.length - 1, sumI = zero; j > 0; j--) {
      sumI = sumI.add(buckets[j]);
      resI = resI.add(sumI);
    }
    sum = sum.add(resI);
    if (i !== 0)
      for (let j = 0; j < windowSize; j++)
        sum = sum.double();
  }
  return sum;
}
function createField(order, field, isLE3) {
  if (field) {
    if (field.ORDER !== order)
      throw new Error("Field.ORDER must match order: Fp == p, Fn == n");
    validateField(field);
    return field;
  } else {
    return Field(order, { isLE: isLE3 });
  }
}
function _createCurveFields(type, CURVE, curveOpts = {}, FpFnLE) {
  if (FpFnLE === void 0)
    FpFnLE = type === "edwards";
  if (!CURVE || typeof CURVE !== "object")
    throw new Error(`expected valid ${type} CURVE object`);
  for (const p of ["p", "n", "h"]) {
    const val = CURVE[p];
    if (!(typeof val === "bigint" && val > _0n3))
      throw new Error(`CURVE.${p} must be positive bigint`);
  }
  const Fp2 = createField(CURVE.p, curveOpts.Fp, FpFnLE);
  const Fn2 = createField(CURVE.n, curveOpts.Fn, FpFnLE);
  const _b = type === "weierstrass" ? "b" : "d";
  const params = ["Gx", "Gy", "a", _b];
  for (const p of params) {
    if (!Fp2.isValid(CURVE[p]))
      throw new Error(`CURVE.${p} must be valid field element of CURVE.Fp`);
  }
  CURVE = Object.freeze(Object.assign({}, CURVE));
  return { CURVE, Fp: Fp2, Fn: Fn2 };
}

// web/node_modules/@noble/curves/esm/abstract/edwards.js
var _0n4 = BigInt(0);
var _1n4 = BigInt(1);
var _2n2 = BigInt(2);
var _8n2 = BigInt(8);
function isEdValidXY(Fp2, CURVE, x, y) {
  const x2 = Fp2.sqr(x);
  const y2 = Fp2.sqr(y);
  const left = Fp2.add(Fp2.mul(CURVE.a, x2), y2);
  const right = Fp2.add(Fp2.ONE, Fp2.mul(CURVE.d, Fp2.mul(x2, y2)));
  return Fp2.eql(left, right);
}
function edwards(params, extraOpts = {}) {
  const validated = _createCurveFields("edwards", params, extraOpts, extraOpts.FpFnLE);
  const { Fp: Fp2, Fn: Fn2 } = validated;
  let CURVE = validated.CURVE;
  const { h: cofactor } = CURVE;
  _validateObject(extraOpts, {}, { uvRatio: "function" });
  const MASK = _2n2 << BigInt(Fn2.BYTES * 8) - _1n4;
  const modP = (n) => Fp2.create(n);
  const uvRatio2 = extraOpts.uvRatio || ((u, v) => {
    try {
      return { isValid: true, value: Fp2.sqrt(Fp2.div(u, v)) };
    } catch (e) {
      return { isValid: false, value: _0n4 };
    }
  });
  if (!isEdValidXY(Fp2, CURVE, CURVE.Gx, CURVE.Gy))
    throw new Error("bad curve params: generator point");
  function acoord(title, n, banZero = false) {
    const min = banZero ? _1n4 : _0n4;
    aInRange("coordinate " + title, n, min, MASK);
    return n;
  }
  function aextpoint(other) {
    if (!(other instanceof Point))
      throw new Error("ExtendedPoint expected");
  }
  const toAffineMemo = memoized((p, iz) => {
    const { X, Y, Z } = p;
    const is0 = p.is0();
    if (iz == null)
      iz = is0 ? _8n2 : Fp2.inv(Z);
    const x = modP(X * iz);
    const y = modP(Y * iz);
    const zz = Fp2.mul(Z, iz);
    if (is0)
      return { x: _0n4, y: _1n4 };
    if (zz !== _1n4)
      throw new Error("invZ was invalid");
    return { x, y };
  });
  const assertValidMemo = memoized((p) => {
    const { a, d } = CURVE;
    if (p.is0())
      throw new Error("bad point: ZERO");
    const { X, Y, Z, T } = p;
    const X2 = modP(X * X);
    const Y2 = modP(Y * Y);
    const Z2 = modP(Z * Z);
    const Z4 = modP(Z2 * Z2);
    const aX2 = modP(X2 * a);
    const left = modP(Z2 * modP(aX2 + Y2));
    const right = modP(Z4 + modP(d * modP(X2 * Y2)));
    if (left !== right)
      throw new Error("bad point: equation left != right (1)");
    const XY = modP(X * Y);
    const ZT = modP(Z * T);
    if (XY !== ZT)
      throw new Error("bad point: equation left != right (2)");
    return true;
  });
  class Point {
    constructor(X, Y, Z, T) {
      this.X = acoord("x", X);
      this.Y = acoord("y", Y);
      this.Z = acoord("z", Z, true);
      this.T = acoord("t", T);
      Object.freeze(this);
    }
    static CURVE() {
      return CURVE;
    }
    static fromAffine(p) {
      if (p instanceof Point)
        throw new Error("extended point not allowed");
      const { x, y } = p || {};
      acoord("x", x);
      acoord("y", y);
      return new Point(x, y, _1n4, modP(x * y));
    }
    // Uses algo from RFC8032 5.1.3.
    static fromBytes(bytes, zip215 = false) {
      const len = Fp2.BYTES;
      const { a, d } = CURVE;
      bytes = copyBytes2(_abytes2(bytes, len, "point"));
      _abool2(zip215, "zip215");
      const normed = copyBytes2(bytes);
      const lastByte = bytes[len - 1];
      normed[len - 1] = lastByte & ~128;
      const y = bytesToNumberLE(normed);
      const max = zip215 ? MASK : Fp2.ORDER;
      aInRange("point.y", y, _0n4, max);
      const y2 = modP(y * y);
      const u = modP(y2 - _1n4);
      const v = modP(d * y2 - a);
      let { isValid, value: x } = uvRatio2(u, v);
      if (!isValid)
        throw new Error("bad point: invalid y coordinate");
      const isXOdd = (x & _1n4) === _1n4;
      const isLastByteOdd = (lastByte & 128) !== 0;
      if (!zip215 && x === _0n4 && isLastByteOdd)
        throw new Error("bad point: x=0 and x_0=1");
      if (isLastByteOdd !== isXOdd)
        x = modP(-x);
      return Point.fromAffine({ x, y });
    }
    static fromHex(bytes, zip215 = false) {
      return Point.fromBytes(ensureBytes("point", bytes), zip215);
    }
    get x() {
      return this.toAffine().x;
    }
    get y() {
      return this.toAffine().y;
    }
    precompute(windowSize = 8, isLazy = true) {
      wnaf.createCache(this, windowSize);
      if (!isLazy)
        this.multiply(_2n2);
      return this;
    }
    // Useful in fromAffine() - not for fromBytes(), which always created valid points.
    assertValidity() {
      assertValidMemo(this);
    }
    // Compare one point to another.
    equals(other) {
      aextpoint(other);
      const { X: X1, Y: Y1, Z: Z1 } = this;
      const { X: X2, Y: Y2, Z: Z2 } = other;
      const X1Z2 = modP(X1 * Z2);
      const X2Z1 = modP(X2 * Z1);
      const Y1Z2 = modP(Y1 * Z2);
      const Y2Z1 = modP(Y2 * Z1);
      return X1Z2 === X2Z1 && Y1Z2 === Y2Z1;
    }
    is0() {
      return this.equals(Point.ZERO);
    }
    negate() {
      return new Point(modP(-this.X), this.Y, this.Z, modP(-this.T));
    }
    // Fast algo for doubling Extended Point.
    // https://hyperelliptic.org/EFD/g1p/auto-twisted-extended.html#doubling-dbl-2008-hwcd
    // Cost: 4M + 4S + 1*a + 6add + 1*2.
    double() {
      const { a } = CURVE;
      const { X: X1, Y: Y1, Z: Z1 } = this;
      const A = modP(X1 * X1);
      const B = modP(Y1 * Y1);
      const C = modP(_2n2 * modP(Z1 * Z1));
      const D = modP(a * A);
      const x1y1 = X1 + Y1;
      const E = modP(modP(x1y1 * x1y1) - A - B);
      const G = D + B;
      const F = G - C;
      const H = D - B;
      const X3 = modP(E * F);
      const Y3 = modP(G * H);
      const T3 = modP(E * H);
      const Z3 = modP(F * G);
      return new Point(X3, Y3, Z3, T3);
    }
    // Fast algo for adding 2 Extended Points.
    // https://hyperelliptic.org/EFD/g1p/auto-twisted-extended.html#addition-add-2008-hwcd
    // Cost: 9M + 1*a + 1*d + 7add.
    add(other) {
      aextpoint(other);
      const { a, d } = CURVE;
      const { X: X1, Y: Y1, Z: Z1, T: T1 } = this;
      const { X: X2, Y: Y2, Z: Z2, T: T2 } = other;
      const A = modP(X1 * X2);
      const B = modP(Y1 * Y2);
      const C = modP(T1 * d * T2);
      const D = modP(Z1 * Z2);
      const E = modP((X1 + Y1) * (X2 + Y2) - A - B);
      const F = D - C;
      const G = D + C;
      const H = modP(B - a * A);
      const X3 = modP(E * F);
      const Y3 = modP(G * H);
      const T3 = modP(E * H);
      const Z3 = modP(F * G);
      return new Point(X3, Y3, Z3, T3);
    }
    subtract(other) {
      return this.add(other.negate());
    }
    // Constant-time multiplication.
    multiply(scalar) {
      if (!Fn2.isValidNot0(scalar))
        throw new Error("invalid scalar: expected 1 <= sc < curve.n");
      const { p, f } = wnaf.cached(this, scalar, (p2) => normalizeZ(Point, p2));
      return normalizeZ(Point, [p, f])[0];
    }
    // Non-constant-time multiplication. Uses double-and-add algorithm.
    // It's faster, but should only be used when you don't care about
    // an exposed private key e.g. sig verification.
    // Does NOT allow scalars higher than CURVE.n.
    // Accepts optional accumulator to merge with multiply (important for sparse scalars)
    multiplyUnsafe(scalar, acc = Point.ZERO) {
      if (!Fn2.isValid(scalar))
        throw new Error("invalid scalar: expected 0 <= sc < curve.n");
      if (scalar === _0n4)
        return Point.ZERO;
      if (this.is0() || scalar === _1n4)
        return this;
      return wnaf.unsafe(this, scalar, (p) => normalizeZ(Point, p), acc);
    }
    // Checks if point is of small order.
    // If you add something to small order point, you will have "dirty"
    // point with torsion component.
    // Multiplies point by cofactor and checks if the result is 0.
    isSmallOrder() {
      return this.multiplyUnsafe(cofactor).is0();
    }
    // Multiplies point by curve order and checks if the result is 0.
    // Returns `false` is the point is dirty.
    isTorsionFree() {
      return wnaf.unsafe(this, CURVE.n).is0();
    }
    // Converts Extended point to default (x, y) coordinates.
    // Can accept precomputed Z^-1 - for example, from invertBatch.
    toAffine(invertedZ) {
      return toAffineMemo(this, invertedZ);
    }
    clearCofactor() {
      if (cofactor === _1n4)
        return this;
      return this.multiplyUnsafe(cofactor);
    }
    toBytes() {
      const { x, y } = this.toAffine();
      const bytes = Fp2.toBytes(y);
      bytes[bytes.length - 1] |= x & _1n4 ? 128 : 0;
      return bytes;
    }
    toHex() {
      return bytesToHex(this.toBytes());
    }
    toString() {
      return `<Point ${this.is0() ? "ZERO" : this.toHex()}>`;
    }
    // TODO: remove
    get ex() {
      return this.X;
    }
    get ey() {
      return this.Y;
    }
    get ez() {
      return this.Z;
    }
    get et() {
      return this.T;
    }
    static normalizeZ(points) {
      return normalizeZ(Point, points);
    }
    static msm(points, scalars) {
      return pippenger(Point, Fn2, points, scalars);
    }
    _setWindowSize(windowSize) {
      this.precompute(windowSize);
    }
    toRawBytes() {
      return this.toBytes();
    }
  }
  Point.BASE = new Point(CURVE.Gx, CURVE.Gy, _1n4, modP(CURVE.Gx * CURVE.Gy));
  Point.ZERO = new Point(_0n4, _1n4, _1n4, _0n4);
  Point.Fp = Fp2;
  Point.Fn = Fn2;
  const wnaf = new wNAF(Point, Fn2.BITS);
  Point.BASE.precompute(8);
  return Point;
}
var PrimeEdwardsPoint = class {
  constructor(ep) {
    this.ep = ep;
  }
  // Static methods that must be implemented by subclasses
  static fromBytes(_bytes) {
    notImplemented();
  }
  static fromHex(_hex) {
    notImplemented();
  }
  get x() {
    return this.toAffine().x;
  }
  get y() {
    return this.toAffine().y;
  }
  // Common implementations
  clearCofactor() {
    return this;
  }
  assertValidity() {
    this.ep.assertValidity();
  }
  toAffine(invertedZ) {
    return this.ep.toAffine(invertedZ);
  }
  toHex() {
    return bytesToHex(this.toBytes());
  }
  toString() {
    return this.toHex();
  }
  isTorsionFree() {
    return true;
  }
  isSmallOrder() {
    return false;
  }
  add(other) {
    this.assertSame(other);
    return this.init(this.ep.add(other.ep));
  }
  subtract(other) {
    this.assertSame(other);
    return this.init(this.ep.subtract(other.ep));
  }
  multiply(scalar) {
    return this.init(this.ep.multiply(scalar));
  }
  multiplyUnsafe(scalar) {
    return this.init(this.ep.multiplyUnsafe(scalar));
  }
  double() {
    return this.init(this.ep.double());
  }
  negate() {
    return this.init(this.ep.negate());
  }
  precompute(windowSize, isLazy) {
    return this.init(this.ep.precompute(windowSize, isLazy));
  }
  /** @deprecated use `toBytes` */
  toRawBytes() {
    return this.toBytes();
  }
};
function eddsa(Point, cHash, eddsaOpts = {}) {
  if (typeof cHash !== "function")
    throw new Error('"hash" function param is required');
  _validateObject(eddsaOpts, {}, {
    adjustScalarBytes: "function",
    randomBytes: "function",
    domain: "function",
    prehash: "function",
    mapToCurve: "function"
  });
  const { prehash } = eddsaOpts;
  const { BASE, Fp: Fp2, Fn: Fn2 } = Point;
  const randomBytes3 = eddsaOpts.randomBytes || randomBytes2;
  const adjustScalarBytes2 = eddsaOpts.adjustScalarBytes || ((bytes) => bytes);
  const domain = eddsaOpts.domain || ((data, ctx, phflag) => {
    _abool2(phflag, "phflag");
    if (ctx.length || phflag)
      throw new Error("Contexts/pre-hash are not supported");
    return data;
  });
  function modN_LE(hash2) {
    return Fn2.create(bytesToNumberLE(hash2));
  }
  function getPrivateScalar(key) {
    const len = lengths.secretKey;
    key = ensureBytes("private key", key, len);
    const hashed = ensureBytes("hashed private key", cHash(key), 2 * len);
    const head = adjustScalarBytes2(hashed.slice(0, len));
    const prefix = hashed.slice(len, 2 * len);
    const scalar = modN_LE(head);
    return { head, prefix, scalar };
  }
  function getExtendedPublicKey(secretKey) {
    const { head, prefix, scalar } = getPrivateScalar(secretKey);
    const point = BASE.multiply(scalar);
    const pointBytes = point.toBytes();
    return { head, prefix, scalar, point, pointBytes };
  }
  function getPublicKey(secretKey) {
    return getExtendedPublicKey(secretKey).pointBytes;
  }
  function hashDomainToScalar(context = Uint8Array.of(), ...msgs) {
    const msg = concatBytes(...msgs);
    return modN_LE(cHash(domain(msg, ensureBytes("context", context), !!prehash)));
  }
  function sign(msg, secretKey, options = {}) {
    msg = ensureBytes("message", msg);
    if (prehash)
      msg = prehash(msg);
    const { prefix, scalar, pointBytes } = getExtendedPublicKey(secretKey);
    const r = hashDomainToScalar(options.context, prefix, msg);
    const R = BASE.multiply(r).toBytes();
    const k = hashDomainToScalar(options.context, R, pointBytes, msg);
    const s = Fn2.create(r + k * scalar);
    if (!Fn2.isValid(s))
      throw new Error("sign failed: invalid s");
    const rs = concatBytes(R, Fn2.toBytes(s));
    return _abytes2(rs, lengths.signature, "result");
  }
  const verifyOpts = { zip215: true };
  function verify(sig, msg, publicKey, options = verifyOpts) {
    const { context, zip215 } = options;
    const len = lengths.signature;
    sig = ensureBytes("signature", sig, len);
    msg = ensureBytes("message", msg);
    publicKey = ensureBytes("publicKey", publicKey, lengths.publicKey);
    if (zip215 !== void 0)
      _abool2(zip215, "zip215");
    if (prehash)
      msg = prehash(msg);
    const mid = len / 2;
    const r = sig.subarray(0, mid);
    const s = bytesToNumberLE(sig.subarray(mid, len));
    let A, R, SB;
    try {
      A = Point.fromBytes(publicKey, zip215);
      R = Point.fromBytes(r, zip215);
      SB = BASE.multiplyUnsafe(s);
    } catch (error) {
      return false;
    }
    if (!zip215 && A.isSmallOrder())
      return false;
    const k = hashDomainToScalar(context, R.toBytes(), A.toBytes(), msg);
    const RkA = R.add(A.multiplyUnsafe(k));
    return RkA.subtract(SB).clearCofactor().is0();
  }
  const _size = Fp2.BYTES;
  const lengths = {
    secretKey: _size,
    publicKey: _size,
    signature: 2 * _size,
    seed: _size
  };
  function randomSecretKey(seed = randomBytes3(lengths.seed)) {
    return _abytes2(seed, lengths.seed, "seed");
  }
  function keygen(seed) {
    const secretKey = utils.randomSecretKey(seed);
    return { secretKey, publicKey: getPublicKey(secretKey) };
  }
  function isValidSecretKey(key) {
    return isBytes3(key) && key.length === Fn2.BYTES;
  }
  function isValidPublicKey(key, zip215) {
    try {
      return !!Point.fromBytes(key, zip215);
    } catch (error) {
      return false;
    }
  }
  const utils = {
    getExtendedPublicKey,
    randomSecretKey,
    isValidSecretKey,
    isValidPublicKey,
    /**
     * Converts ed public key to x public key. Uses formula:
     * - ed25519:
     *   - `(u, v) = ((1+y)/(1-y), sqrt(-486664)*u/x)`
     *   - `(x, y) = (sqrt(-486664)*u/v, (u-1)/(u+1))`
     * - ed448:
     *   - `(u, v) = ((y-1)/(y+1), sqrt(156324)*u/x)`
     *   - `(x, y) = (sqrt(156324)*u/v, (1+u)/(1-u))`
     */
    toMontgomery(publicKey) {
      const { y } = Point.fromBytes(publicKey);
      const size = lengths.publicKey;
      const is25519 = size === 32;
      if (!is25519 && size !== 57)
        throw new Error("only defined for 25519 and 448");
      const u = is25519 ? Fp2.div(_1n4 + y, _1n4 - y) : Fp2.div(y - _1n4, y + _1n4);
      return Fp2.toBytes(u);
    },
    toMontgomerySecret(secretKey) {
      const size = lengths.secretKey;
      _abytes2(secretKey, size);
      const hashed = cHash(secretKey.subarray(0, size));
      return adjustScalarBytes2(hashed).subarray(0, size);
    },
    /** @deprecated */
    randomPrivateKey: randomSecretKey,
    /** @deprecated */
    precompute(windowSize = 8, point = Point.BASE) {
      return point.precompute(windowSize, false);
    }
  };
  return Object.freeze({
    keygen,
    getPublicKey,
    sign,
    verify,
    utils,
    Point,
    lengths
  });
}
function _eddsa_legacy_opts_to_new(c) {
  const CURVE = {
    a: c.a,
    d: c.d,
    p: c.Fp.ORDER,
    n: c.n,
    h: c.h,
    Gx: c.Gx,
    Gy: c.Gy
  };
  const Fp2 = c.Fp;
  const Fn2 = Field(CURVE.n, c.nBitLength, true);
  const curveOpts = { Fp: Fp2, Fn: Fn2, uvRatio: c.uvRatio };
  const eddsaOpts = {
    randomBytes: c.randomBytes,
    adjustScalarBytes: c.adjustScalarBytes,
    domain: c.domain,
    prehash: c.prehash,
    mapToCurve: c.mapToCurve
  };
  return { CURVE, curveOpts, hash: c.hash, eddsaOpts };
}
function _eddsa_new_output_to_legacy(c, eddsa2) {
  const Point = eddsa2.Point;
  const legacy = Object.assign({}, eddsa2, {
    ExtendedPoint: Point,
    CURVE: c,
    nBitLength: Point.Fn.BITS,
    nByteLength: Point.Fn.BYTES
  });
  return legacy;
}
function twistedEdwards(c) {
  const { CURVE, curveOpts, hash: hash2, eddsaOpts } = _eddsa_legacy_opts_to_new(c);
  const Point = edwards(CURVE, curveOpts);
  const EDDSA = eddsa(Point, hash2, eddsaOpts);
  return _eddsa_new_output_to_legacy(c, EDDSA);
}

// web/node_modules/@noble/curves/esm/abstract/montgomery.js
var _0n5 = BigInt(0);
var _1n5 = BigInt(1);
var _2n3 = BigInt(2);
function validateOpts(curve) {
  _validateObject(curve, {
    adjustScalarBytes: "function",
    powPminus2: "function"
  });
  return Object.freeze({ ...curve });
}
function montgomery(curveDef) {
  const CURVE = validateOpts(curveDef);
  const { P, type, adjustScalarBytes: adjustScalarBytes2, powPminus2, randomBytes: rand } = CURVE;
  const is25519 = type === "x25519";
  if (!is25519 && type !== "x448")
    throw new Error("invalid type");
  const randomBytes_ = rand || randomBytes2;
  const montgomeryBits = is25519 ? 255 : 448;
  const fieldLen = is25519 ? 32 : 56;
  const Gu = is25519 ? BigInt(9) : BigInt(5);
  const a24 = is25519 ? BigInt(121665) : BigInt(39081);
  const minScalar = is25519 ? BigInt("0x4000000000000000000000000000000000000000000000000000000000000000") : BigInt("0x8000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000");
  const maxAdded = is25519 ? BigInt("0x3fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff") : BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff");
  const maxScalar = minScalar + maxAdded + _1n5;
  const modP = (n) => mod(n, P);
  const GuBytes = encodeU(Gu);
  function encodeU(u) {
    return numberToBytesLE(modP(u), fieldLen);
  }
  function decodeU(u) {
    const _u = ensureBytes("u coordinate", u, fieldLen);
    if (is25519)
      _u[31] &= 127;
    return modP(bytesToNumberLE(_u));
  }
  function decodeScalar(scalar) {
    return bytesToNumberLE(adjustScalarBytes2(ensureBytes("scalar", scalar, fieldLen)));
  }
  function scalarMult(scalar, u) {
    const pu = montgomeryLadder(decodeU(u), decodeScalar(scalar));
    if (pu === _0n5)
      throw new Error("invalid private or public key received");
    return encodeU(pu);
  }
  function scalarMultBase(scalar) {
    return scalarMult(scalar, GuBytes);
  }
  function cswap(swap, x_2, x_3) {
    const dummy = modP(swap * (x_2 - x_3));
    x_2 = modP(x_2 - dummy);
    x_3 = modP(x_3 + dummy);
    return { x_2, x_3 };
  }
  function montgomeryLadder(u, scalar) {
    aInRange("u", u, _0n5, P);
    aInRange("scalar", scalar, minScalar, maxScalar);
    const k = scalar;
    const x_1 = u;
    let x_2 = _1n5;
    let z_2 = _0n5;
    let x_3 = u;
    let z_3 = _1n5;
    let swap = _0n5;
    for (let t = BigInt(montgomeryBits - 1); t >= _0n5; t--) {
      const k_t = k >> t & _1n5;
      swap ^= k_t;
      ({ x_2, x_3 } = cswap(swap, x_2, x_3));
      ({ x_2: z_2, x_3: z_3 } = cswap(swap, z_2, z_3));
      swap = k_t;
      const A = x_2 + z_2;
      const AA = modP(A * A);
      const B = x_2 - z_2;
      const BB = modP(B * B);
      const E = AA - BB;
      const C = x_3 + z_3;
      const D = x_3 - z_3;
      const DA = modP(D * A);
      const CB = modP(C * B);
      const dacb = DA + CB;
      const da_cb = DA - CB;
      x_3 = modP(dacb * dacb);
      z_3 = modP(x_1 * modP(da_cb * da_cb));
      x_2 = modP(AA * BB);
      z_2 = modP(E * (AA + modP(a24 * E)));
    }
    ({ x_2, x_3 } = cswap(swap, x_2, x_3));
    ({ x_2: z_2, x_3: z_3 } = cswap(swap, z_2, z_3));
    const z2 = powPminus2(z_2);
    return modP(x_2 * z2);
  }
  const lengths = {
    secretKey: fieldLen,
    publicKey: fieldLen,
    seed: fieldLen
  };
  const randomSecretKey = (seed = randomBytes_(fieldLen)) => {
    abytes3(seed, lengths.seed);
    return seed;
  };
  function keygen(seed) {
    const secretKey = randomSecretKey(seed);
    return { secretKey, publicKey: scalarMultBase(secretKey) };
  }
  const utils = {
    randomSecretKey,
    randomPrivateKey: randomSecretKey
  };
  return {
    keygen,
    getSharedSecret: (secretKey, publicKey) => scalarMult(secretKey, publicKey),
    getPublicKey: (secretKey) => scalarMultBase(secretKey),
    scalarMult,
    scalarMultBase,
    utils,
    GuBytes: GuBytes.slice(),
    lengths
  };
}

// web/node_modules/@noble/curves/esm/ed25519.js
var _0n6 = /* @__PURE__ */ BigInt(0);
var _1n6 = BigInt(1);
var _2n4 = BigInt(2);
var _3n2 = BigInt(3);
var _5n2 = BigInt(5);
var _8n3 = BigInt(8);
var ed25519_CURVE_p = BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffed");
var ed25519_CURVE = /* @__PURE__ */ (() => ({
  p: ed25519_CURVE_p,
  n: BigInt("0x1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed"),
  h: _8n3,
  a: BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffec"),
  d: BigInt("0x52036cee2b6ffe738cc740797779e89800700a4d4141d8ab75eb4dca135978a3"),
  Gx: BigInt("0x216936d3cd6e53fec0a4e231fdd6dc5c692cc7609525a7b2c9562d608f25d51a"),
  Gy: BigInt("0x6666666666666666666666666666666666666666666666666666666666666658")
}))();
function ed25519_pow_2_252_3(x) {
  const _10n = BigInt(10), _20n = BigInt(20), _40n = BigInt(40), _80n = BigInt(80);
  const P = ed25519_CURVE_p;
  const x2 = x * x % P;
  const b2 = x2 * x % P;
  const b4 = pow2(b2, _2n4, P) * b2 % P;
  const b5 = pow2(b4, _1n6, P) * x % P;
  const b10 = pow2(b5, _5n2, P) * b5 % P;
  const b20 = pow2(b10, _10n, P) * b10 % P;
  const b40 = pow2(b20, _20n, P) * b20 % P;
  const b80 = pow2(b40, _40n, P) * b40 % P;
  const b160 = pow2(b80, _80n, P) * b80 % P;
  const b240 = pow2(b160, _80n, P) * b80 % P;
  const b250 = pow2(b240, _10n, P) * b10 % P;
  const pow_p_5_8 = pow2(b250, _2n4, P) * x % P;
  return { pow_p_5_8, b2 };
}
function adjustScalarBytes(bytes) {
  bytes[0] &= 248;
  bytes[31] &= 127;
  bytes[31] |= 64;
  return bytes;
}
var ED25519_SQRT_M1 = /* @__PURE__ */ BigInt("19681161376707505956807079304988542015446066515923890162744021073123829784752");
function uvRatio(u, v) {
  const P = ed25519_CURVE_p;
  const v3 = mod(v * v * v, P);
  const v7 = mod(v3 * v3 * v, P);
  const pow = ed25519_pow_2_252_3(u * v7).pow_p_5_8;
  let x = mod(u * v3 * pow, P);
  const vx2 = mod(v * x * x, P);
  const root1 = x;
  const root2 = mod(x * ED25519_SQRT_M1, P);
  const useRoot1 = vx2 === u;
  const useRoot2 = vx2 === mod(-u, P);
  const noRoot = vx2 === mod(-u * ED25519_SQRT_M1, P);
  if (useRoot1)
    x = root1;
  if (useRoot2 || noRoot)
    x = root2;
  if (isNegativeLE(x, P))
    x = mod(-x, P);
  return { isValid: useRoot1 || useRoot2, value: x };
}
var Fp = /* @__PURE__ */ (() => Field(ed25519_CURVE.p, { isLE: true }))();
var Fn = /* @__PURE__ */ (() => Field(ed25519_CURVE.n, { isLE: true }))();
var ed25519Defaults = /* @__PURE__ */ (() => ({
  ...ed25519_CURVE,
  Fp,
  hash: sha512,
  adjustScalarBytes,
  // dom2
  // Ratio of u to v. Allows us to combine inversion and square root. Uses algo from RFC8032 5.1.3.
  // Constant-time, u/√v
  uvRatio
}))();
var ed25519 = /* @__PURE__ */ (() => twistedEdwards(ed25519Defaults))();
var x25519 = /* @__PURE__ */ (() => {
  const P = Fp.ORDER;
  return montgomery({
    P,
    type: "x25519",
    powPminus2: (x) => {
      const { pow_p_5_8, b2 } = ed25519_pow_2_252_3(x);
      return mod(pow2(pow_p_5_8, _3n2, P) * b2, P);
    },
    adjustScalarBytes
  });
})();
var SQRT_M1 = ED25519_SQRT_M1;
var SQRT_AD_MINUS_ONE = /* @__PURE__ */ BigInt("25063068953384623474111414158702152701244531502492656460079210482610430750235");
var INVSQRT_A_MINUS_D = /* @__PURE__ */ BigInt("54469307008909316920995813868745141605393597292927456921205312896311721017578");
var ONE_MINUS_D_SQ = /* @__PURE__ */ BigInt("1159843021668779879193775521855586647937357759715417654439879720876111806838");
var D_MINUS_ONE_SQ = /* @__PURE__ */ BigInt("40440834346308536858101042469323190826248399146238708352240133220865137265952");
var invertSqrt = (number) => uvRatio(_1n6, number);
var MAX_255B = /* @__PURE__ */ BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff");
var bytes255ToNumberLE = (bytes) => ed25519.Point.Fp.create(bytesToNumberLE(bytes) & MAX_255B);
function calcElligatorRistrettoMap(r0) {
  const { d } = ed25519_CURVE;
  const P = ed25519_CURVE_p;
  const mod2 = (n) => Fp.create(n);
  const r = mod2(SQRT_M1 * r0 * r0);
  const Ns = mod2((r + _1n6) * ONE_MINUS_D_SQ);
  let c = BigInt(-1);
  const D = mod2((c - d * r) * mod2(r + d));
  let { isValid: Ns_D_is_sq, value: s } = uvRatio(Ns, D);
  let s_ = mod2(s * r0);
  if (!isNegativeLE(s_, P))
    s_ = mod2(-s_);
  if (!Ns_D_is_sq)
    s = s_;
  if (!Ns_D_is_sq)
    c = r;
  const Nt = mod2(c * (r - _1n6) * D_MINUS_ONE_SQ - D);
  const s2 = s * s;
  const W0 = mod2((s + s) * D);
  const W1 = mod2(Nt * SQRT_AD_MINUS_ONE);
  const W2 = mod2(_1n6 - s2);
  const W3 = mod2(_1n6 + s2);
  return new ed25519.Point(mod2(W0 * W3), mod2(W2 * W1), mod2(W1 * W3), mod2(W0 * W2));
}
function ristretto255_map(bytes) {
  abytes3(bytes, 64);
  const r1 = bytes255ToNumberLE(bytes.subarray(0, 32));
  const R1 = calcElligatorRistrettoMap(r1);
  const r2 = bytes255ToNumberLE(bytes.subarray(32, 64));
  const R2 = calcElligatorRistrettoMap(r2);
  return new _RistrettoPoint(R1.add(R2));
}
var _RistrettoPoint = class __RistrettoPoint extends PrimeEdwardsPoint {
  constructor(ep) {
    super(ep);
  }
  static fromAffine(ap) {
    return new __RistrettoPoint(ed25519.Point.fromAffine(ap));
  }
  assertSame(other) {
    if (!(other instanceof __RistrettoPoint))
      throw new Error("RistrettoPoint expected");
  }
  init(ep) {
    return new __RistrettoPoint(ep);
  }
  /** @deprecated use `import { ristretto255_hasher } from '@noble/curves/ed25519.js';` */
  static hashToCurve(hex2) {
    return ristretto255_map(ensureBytes("ristrettoHash", hex2, 64));
  }
  static fromBytes(bytes) {
    abytes3(bytes, 32);
    const { a, d } = ed25519_CURVE;
    const P = ed25519_CURVE_p;
    const mod2 = (n) => Fp.create(n);
    const s = bytes255ToNumberLE(bytes);
    if (!equalBytes2(Fp.toBytes(s), bytes) || isNegativeLE(s, P))
      throw new Error("invalid ristretto255 encoding 1");
    const s2 = mod2(s * s);
    const u1 = mod2(_1n6 + a * s2);
    const u2 = mod2(_1n6 - a * s2);
    const u1_2 = mod2(u1 * u1);
    const u2_2 = mod2(u2 * u2);
    const v = mod2(a * d * u1_2 - u2_2);
    const { isValid, value: I } = invertSqrt(mod2(v * u2_2));
    const Dx = mod2(I * u2);
    const Dy = mod2(I * Dx * v);
    let x = mod2((s + s) * Dx);
    if (isNegativeLE(x, P))
      x = mod2(-x);
    const y = mod2(u1 * Dy);
    const t = mod2(x * y);
    if (!isValid || isNegativeLE(t, P) || y === _0n6)
      throw new Error("invalid ristretto255 encoding 2");
    return new __RistrettoPoint(new ed25519.Point(x, y, _1n6, t));
  }
  /**
   * Converts ristretto-encoded string to ristretto point.
   * Described in [RFC9496](https://www.rfc-editor.org/rfc/rfc9496#name-decode).
   * @param hex Ristretto-encoded 32 bytes. Not every 32-byte string is valid ristretto encoding
   */
  static fromHex(hex2) {
    return __RistrettoPoint.fromBytes(ensureBytes("ristrettoHex", hex2, 32));
  }
  static msm(points, scalars) {
    return pippenger(__RistrettoPoint, ed25519.Point.Fn, points, scalars);
  }
  /**
   * Encodes ristretto point to Uint8Array.
   * Described in [RFC9496](https://www.rfc-editor.org/rfc/rfc9496#name-encode).
   */
  toBytes() {
    let { X, Y, Z, T } = this.ep;
    const P = ed25519_CURVE_p;
    const mod2 = (n) => Fp.create(n);
    const u1 = mod2(mod2(Z + Y) * mod2(Z - Y));
    const u2 = mod2(X * Y);
    const u2sq = mod2(u2 * u2);
    const { value: invsqrt } = invertSqrt(mod2(u1 * u2sq));
    const D1 = mod2(invsqrt * u1);
    const D2 = mod2(invsqrt * u2);
    const zInv = mod2(D1 * D2 * T);
    let D;
    if (isNegativeLE(T * zInv, P)) {
      let _x = mod2(Y * SQRT_M1);
      let _y = mod2(X * SQRT_M1);
      X = _x;
      Y = _y;
      D = mod2(D1 * INVSQRT_A_MINUS_D);
    } else {
      D = D2;
    }
    if (isNegativeLE(X * zInv, P))
      Y = mod2(-Y);
    let s = mod2((Z - Y) * D);
    if (isNegativeLE(s, P))
      s = mod2(-s);
    return Fp.toBytes(s);
  }
  /**
   * Compares two Ristretto points.
   * Described in [RFC9496](https://www.rfc-editor.org/rfc/rfc9496#name-equals).
   */
  equals(other) {
    this.assertSame(other);
    const { X: X1, Y: Y1 } = this.ep;
    const { X: X2, Y: Y2 } = other.ep;
    const mod2 = (n) => Fp.create(n);
    const one = mod2(X1 * Y2) === mod2(Y1 * X2);
    const two = mod2(Y1 * Y2) === mod2(X1 * X2);
    return one || two;
  }
  is0() {
    return this.equals(__RistrettoPoint.ZERO);
  }
};
_RistrettoPoint.BASE = /* @__PURE__ */ (() => new _RistrettoPoint(ed25519.Point.BASE))();
_RistrettoPoint.ZERO = /* @__PURE__ */ (() => new _RistrettoPoint(ed25519.Point.ZERO))();
_RistrettoPoint.Fp = /* @__PURE__ */ (() => Fp)();
_RistrettoPoint.Fn = /* @__PURE__ */ (() => Fn)();

// web/src/lib/noise.ts
var PROTOCOL_XX = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
var PROTOCOL_IK = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
var HASHLEN = 32;
var DHLEN = 32;
var TAGLEN = 16;
function generateKeyPair() {
  const secretKey = randomBytes(32);
  return { secretKey, publicKey: x25519.getPublicKey(secretKey) };
}
function hash(...parts) {
  return blake2s(concat(...parts), { dkLen: HASHLEN });
}
function hkdf2(chainingKey, inputKey) {
  const tempKey = hmac(blake2s, chainingKey, inputKey);
  const first = hmac(blake2s, tempKey, new Uint8Array([1]));
  const second = hmac(blake2s, tempKey, concat(first, new Uint8Array([2])));
  return [second, first];
}
function nonceFor(counter) {
  const nonce = new Uint8Array(12);
  const view = new DataView(nonce.buffer);
  view.setUint32(4, counter >>> 0, true);
  view.setUint32(8, Math.floor(counter / 4294967296), true);
  return nonce;
}
var NoiseInitiator = class {
  constructor(pattern, local, remoteStatic, options = {}) {
    __publicField(this, "pattern");
    __publicField(this, "local");
    __publicField(this, "remoteStatic");
    __publicField(this, "prologue");
    __publicField(this, "fixedEphemeral");
    __publicField(this, "ephemeral");
    __publicField(this, "remoteEphemeral");
    __publicField(this, "rs");
    __publicField(this, "h");
    __publicField(this, "ck");
    __publicField(this, "k", null);
    __publicField(this, "n", 0);
    __publicField(this, "done", false);
    this.pattern = pattern;
    this.local = local;
    this.remoteStatic = remoteStatic;
    this.prologue = options.prologue ?? new Uint8Array(0);
    this.fixedEphemeral = options.ephemeral;
    if (pattern === "ik" && !remoteStatic) {
      throw new Error("IK needs the responder static key");
    }
    const name = utf8(pattern === "xx" ? PROTOCOL_XX : PROTOCOL_IK);
    this.h = name.length <= HASHLEN ? pad(name) : hash(name);
    this.ck = this.h;
    this.mixHash(this.prologue);
    if (pattern === "ik") this.mixHash(remoteStatic);
  }
  get finished() {
    return this.done;
  }
  get remoteStaticKey() {
    return this.rs;
  }
  /** Test-only view of the transcript state. */
  debugState() {
    return { h: this.h.slice(), ck: this.ck.slice(), k: this.k?.slice(), n: this.n };
  }
  /** XX message 1: `-> e` plus an optional cleartext payload. */
  xxFirst(payload = new Uint8Array(0)) {
    this.expect("xx");
    this.ephemeral = this.fixedEphemeral ?? generateKeyPair();
    this.mixHash(this.ephemeral.publicKey);
    const head = this.ephemeral.publicKey.slice();
    return concat(head, this.encryptWithHash(payload));
  }
  /** XX message 2: `<- e, ee, s, es` (plus an optional encrypted payload). */
  xxSecond(message) {
    this.expect("xx");
    if (message.length < DHLEN + DHLEN + TAGLEN) {
      throw new Error("XX message 2 is too short");
    }
    this.remoteEphemeral = message.subarray(0, DHLEN);
    this.mixHash(this.remoteEphemeral);
    this.mixKey(this.dh(this.ephemeral.secretKey, this.remoteEphemeral));
    this.rs = this.decryptAndHash(
      message.subarray(DHLEN, DHLEN + DHLEN + TAGLEN)
    );
    this.mixKey(this.dh(this.ephemeral.secretKey, this.rs));
    this.decryptWithHash(message.subarray(DHLEN + DHLEN + TAGLEN));
  }
  /** XX message 3: `-> s, se` (plus an optional encrypted payload). */
  xxThird(payload = new Uint8Array(0)) {
    this.expect("xx");
    const head = this.encryptAndHash(this.local.publicKey);
    this.mixKey(this.dh(this.local.secretKey, this.remoteEphemeral));
    this.done = true;
    return concat(head, this.encryptWithHash(payload));
  }
  /** IK message 1: `-> e, es, s, ss`. */
  ikFirst() {
    this.expect("ik");
    this.ephemeral = this.fixedEphemeral ?? generateKeyPair();
    this.mixHash(this.ephemeral.publicKey);
    this.mixKey(this.dh(this.ephemeral.secretKey, this.remoteStatic));
    const payload = this.encryptAndHash(this.local.publicKey);
    this.mixKey(this.dh(this.local.secretKey, this.remoteStatic));
    return concat(this.ephemeral.publicKey, payload, this.encryptWithHash(new Uint8Array(0)));
  }
  /** IK message 2: `<- e, ee, se`. */
  ikSecond(message) {
    this.expect("ik");
    if (message.length < DHLEN) {
      throw new Error("IK message 2 is too short");
    }
    this.remoteEphemeral = message.subarray(0, DHLEN);
    this.mixHash(this.remoteEphemeral);
    this.mixKey(this.dh(this.ephemeral.secretKey, this.remoteEphemeral));
    this.mixKey(this.dh(this.local.secretKey, this.remoteEphemeral));
    this.done = true;
    this.decryptWithHash(message.subarray(DHLEN));
  }
  handshakeHash() {
    if (!this.done) throw new Error("handshake is not finished");
    return this.h.slice();
  }
  /** Six digits derived from the transcript, identical to the Rust `sas()`. */
  sas() {
    const transcript = this.handshakeHash();
    const value = (transcript[0] << 24 | transcript[1] << 16 | transcript[2] << 8 | transcript[3]) >>> 0;
    return String(value % 1e6).padStart(6, "0");
  }
  expect(pattern) {
    if (this.pattern !== pattern) {
      throw new Error(`expected ${this.pattern} handshake, got ${pattern}`);
    }
  }
  mixHash(data) {
    this.h = hash(this.h, data);
  }
  mixKey(inputKey) {
    const [key, chainingKey] = hkdf2(this.ck, inputKey);
    this.ck = chainingKey;
    this.k = key;
    this.n = 0;
  }
  encryptAndHash(plaintext) {
    if (!this.k) throw new Error("cipher key is not set");
    const ciphertext = chacha20poly1305(this.k, nonceFor(this.n), this.h).encrypt(
      plaintext
    );
    this.n += 1;
    this.mixHash(ciphertext);
    return ciphertext;
  }
  /** EncryptAndHash, also used for cleartext payloads before a key exists. */
  encryptWithHash(plaintext) {
    if (!this.k) {
      this.mixHash(plaintext);
      return plaintext.slice();
    }
    return this.encryptAndHash(plaintext);
  }
  decryptWithHash(ciphertext) {
    if (!this.k) {
      this.mixHash(ciphertext);
      return ciphertext.slice();
    }
    return this.decryptAndHash(ciphertext);
  }
  decryptAndHash(ciphertext) {
    if (!this.k) throw new Error("cipher key is not set");
    const plaintext = chacha20poly1305(this.k, nonceFor(this.n), this.h).decrypt(
      ciphertext
    );
    this.n += 1;
    this.mixHash(ciphertext);
    return plaintext;
  }
  dh(secretKey, publicKey) {
    const shared = x25519.getSharedSecret(secretKey, publicKey);
    if (isZero(shared)) throw new Error("x25519 shared secret is all zero");
    return shared;
  }
};
function pad(name) {
  const out = new Uint8Array(HASHLEN);
  out.set(name);
  return out;
}

// web/src/lib/wire.ts
var import_msgpack = __toESM(require_dist(), 1);
function encodeMessage(message) {
  return (0, import_msgpack.encode)(message);
}
function decodeMessage(bytes) {
  const value = (0, import_msgpack.decode)(bytes);
  if (!value || typeof value !== "object" || typeof value.type !== "string") {
    throw new Error("wire message has no type");
  }
  return value;
}

// web/src/lib/client.ts
var PROTOCOL_VERSION = 4;
var RequestError = class extends Error {
  constructor(message, code) {
    super(message);
    this.code = code;
    this.name = "RequestError";
  }
};
var APP_ICON_URI = /^data:image\/(png|svg\+xml|webp|jpeg);base64,[\w+/]+={0,2}$/;
function appIcon(value) {
  return typeof value === "string" && value.length <= 512 * 1024 && APP_ICON_URI.test(value) ? value : void 0;
}
function blobSource(file) {
  return {
    name: file.name,
    size: file.size,
    type: file.type,
    async read(offset, length) {
      const end = Math.min(offset + length, file.size);
      return new Uint8Array(await file.slice(offset, end).arrayBuffer());
    }
  };
}
var DEFAULT_CAPABILITIES = ["text", "pointer", "audio", "files", "text_live_v1"];
var PalmpadClient = class {
  constructor() {
    __publicField(this, "ws", null);
    __publicField(this, "tx", null);
    __publicField(this, "rx", null);
    __publicField(this, "handlers", {});
    __publicField(this, "frames", []);
    __publicField(this, "waiters", []);
    __publicField(this, "failure", null);
    __publicField(this, "pendingText", /* @__PURE__ */ new Map());
    __publicField(this, "pendingTargets", /* @__PURE__ */ new Map());
    __publicField(this, "pendingFieldLists", /* @__PURE__ */ new Map());
    __publicField(this, "serverCapabilities", []);
    __publicField(this, "requestSeq", 0);
    __publicField(this, "previewSeq", 0);
    __publicField(this, "pingTimer", null);
    __publicField(this, "pingSentAt", 0);
    /** Last control-lane message, for detecting a half-open socket after resume. */
    __publicField(this, "lastReceivedAt", 0);
    __publicField(this, "closed", false);
    __publicField(this, "pointerSeq", 0);
    __publicField(this, "transfers", /* @__PURE__ */ new Map());
    __publicField(this, "downloads", /* @__PURE__ */ new Map());
    __publicField(this, "laneHash", null);
    __publicField(this, "audioTicket", null);
    __publicField(this, "session");
  }
  get deviceId() {
    return this.session?.deviceId;
  }
  get serverPublicKey() {
    return this.session?.serverPublicKey;
  }
  /** True when the host can mirror a draft into a concrete input field. */
  get supportsTextLive() {
    return this.serverCapabilities.includes("text_live_v1");
  }
  async connect(options) {
    this.handlers = options.handlers ?? {};
    this.closed = false;
    this.failure = null;
    this.frames = [];
    this.waiters = [];
    this.handlers.onState?.("connecting");
    const factory = options.socketFactory ?? ((url2) => new WebSocket(url2));
    const url = options.token ? appendQuery(options.url, "token", options.token) : options.url;
    const ws = factory(url);
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    ws.onmessage = (event) => {
      void this.onFrame(event.data);
    };
    ws.onerror = () => {
      this.fail(new Error("WebSocket error"));
    };
    ws.onclose = () => {
      this.fail(new Error("connection closed"));
      if (!this.closed) {
        this.closed = true;
        this.stopPing();
        const closed = new Error("connection closed");
        this.rejectPending(closed);
        this.abortAuxiliary(closed);
        this.handlers.onState?.("closed");
      }
    };
    await this.waitOpen(ws, options.openTimeoutMs ?? 3e3);
    this.sendPlain({
      type: "hello",
      protocol: PROTOCOL_VERSION,
      device_id: options.deviceId ?? null,
      device_name: options.deviceName ?? "Browser",
      role: options.role ?? "pwa",
      capabilities: options.capabilities ?? DEFAULT_CAPABILITIES
    });
    const serverHello = await this.nextPlain();
    if (serverHello.type !== "hello") {
      throw new Error(`expected hello, got ${String(serverHello.type)}`);
    }
    if (serverHello.protocol !== PROTOCOL_VERSION) {
      throw new Error(`server protocol ${String(serverHello.protocol)} is not supported`);
    }
    this.serverCapabilities = Array.isArray(serverHello.capabilities) ? serverHello.capabilities.filter(
      (value) => typeof value === "string"
    ) : [];
    const noise = options.deviceId && options.serverPublicKey ? await this.handshakeIk(options, serverHello) : await this.handshakeXx(options);
    const hash2 = noise.handshakeHash();
    this.laneHash = hash2;
    const lanes = LaneCipher.forPeer(hash2, "control", "i2r");
    this.tx = lanes.tx;
    this.rx = lanes.rx;
    const sas = noise.sas();
    this.handlers.onSas?.(sas);
    this.handlers.onState?.("pairing");
    const authOk = await this.nextLane();
    if (authOk.type !== "auth_ok") {
      if (authOk.type === "error") {
        const detail = authOk.message ?? authOk.code ?? "server rejected the connection";
        throw new Error(String(detail));
      }
      throw new Error(`expected auth_ok, got ${String(authOk.type)}`);
    }
    const config = await this.nextLane();
    if (config.type !== "config") {
      throw new Error(`expected config, got ${String(config.type)}`);
    }
    this.dispatch(config);
    const serverPublicKey = noise.remoteStaticKey ?? options.serverPublicKey;
    if (!serverPublicKey) throw new Error("server static key missing");
    this.session = {
      deviceId: String(authOk.device_id),
      serverPublicKey,
      sas
    };
    this.startPing();
    this.lastReceivedAt = Date.now();
    this.sendLane({ type: "config", key: "telemetry", value: "on" });
    this.sendLane({ type: "config", key: "apps", value: "on" });
    this.requestHistory(80);
    this.handlers.onState?.("connected");
    void this.readLoop();
    return this.session;
  }
  preview(id, text, options = {}) {
    if (!this.tx) return;
    this.previewSeq += 1;
    const message = {
      type: "text_preview",
      id,
      text,
      seq: this.previewSeq
    };
    if (options.liveId) message.live_id = options.liveId;
    if (options.composing === true) message.composing = true;
    this.sendLane(message);
  }
  async commit(id, text, autoSend, options = {}) {
    if (!this.tx) throw new Error("not connected");
    const existing = this.pendingText.get(id);
    if (existing) {
      clearTimeout(existing.timer);
      this.pendingText.delete(id);
    }
    const result = new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingText.delete(id);
        reject(new Error("text commit timed out"));
      }, 1e4);
      this.pendingText.set(id, { resolve, reject, timer });
    });
    this.sendLane({
      type: "text_commit",
      id,
      text,
      auto_send: autoSend,
      live_id: options.liveId ?? null,
      force: options.force === true
    });
    return result;
  }
  /**
   * Ask the host to bind a live target: the focused field by default, or a
   * field handle from a recent `requestTextFields()`.
   */
  bindText(draft, field) {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (!this.supportsTextLive) {
      return Promise.reject(new Error("the host does not support live text"));
    }
    const request = this.nextRequestId("B");
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingTargets.delete(request);
        reject(new Error("text bind timed out"));
      }, 12e3);
      this.pendingTargets.set(request, { resolve, reject, timer });
      this.sendLane({
        type: "text_bind",
        request,
        draft,
        field: field ?? null
      });
    });
  }
  /** List the editable fields of the focused window (needs the fields scope). */
  requestTextFields() {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (!this.supportsTextLive) {
      return Promise.reject(new Error("the host does not support field discovery"));
    }
    const request = this.nextRequestId("F");
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingFieldLists.delete(request);
        reject(new Error("field list timed out"));
      }, 12e3);
      this.pendingFieldLists.set(request, { resolve, reject, timer });
      this.sendLane({ type: "text_field_list", request });
    });
  }
  /** End a live session: keep what is in the field, or restore the bind value. */
  cancelText(id, liveId, restore = false) {
    if (!this.tx) return;
    this.sendLane({
      type: "text_cancel",
      id,
      live_id: liveId ?? null,
      restore
    });
  }
  nextRequestId(prefix) {
    this.requestSeq += 1;
    return `${prefix}${Date.now().toString(36)}-${this.requestSeq}`;
  }
  /** Ask for the host's recent send history (newest first). */
  requestHistory(limit = 80) {
    this.sendRemote({ type: "config", key: "history", value: { limit } });
  }
  /** Move the PC pointer. Deltas are relative and clamped to i16. */
  move(dx, dy, buttons = 0, mods = 0) {
    if (!this.tx) return;
    this.pointerSeq += 1;
    this.sendLaneBytes(encodePointer(this.pointerSeq, dx, dy, buttons, mods));
  }
  scroll(delta, horizontal = 0) {
    this.sendRemote({
      type: "mouse",
      action: "wheel",
      dx: 0,
      dy: 0,
      button: null,
      delta: Math.round(delta),
      hdelta: Math.round(horizontal)
    });
  }
  click(button = "left") {
    this.sendRemote({
      type: "mouse",
      action: "click",
      dx: 0,
      dy: 0,
      button,
      delta: 0,
      hdelta: 0
    });
  }
  /** Hold or release a button, e.g. for tap-drag. */
  mouseButton(button, down) {
    this.sendRemote({
      type: "mouse",
      action: down ? "down" : "up",
      dx: 0,
      dy: 0,
      button,
      delta: 0,
      hdelta: 0
    });
  }
  /** Pinch zoom is Ctrl+wheel, the gesture desktop apps expect. */
  zoom(steps) {
    if (!this.tx || steps === 0) return;
    this.key("ctrl", {}, "down");
    this.scroll(steps, 0);
    this.key("ctrl", {}, "up");
  }
  key(key, mods = {}, action = "press") {
    this.sendRemote({
      type: "key",
      key,
      // The protocol carries real booleans; spreading optional modifiers over
      // the defaults would otherwise encode `undefined` as unit/nil and make
      // the server reject the whole control session.
      mods: {
        ctrl: mods.ctrl === true,
        alt: mods.alt === true,
        shift: mods.shift === true,
        meta: mods.meta === true
      },
      action
    });
  }
  /** Ask the PC to raise or launch one of its registered apps. */
  activateApp(id) {
    this.sendRemote({ type: "app_activate", id });
  }
  /** Take over pointer/keyboard control from another device. */
  takeControl() {
    this.sendRemote({ type: "config", key: "control", value: "take" });
  }
  /** Give up the control lease. */
  releaseControl() {
    this.sendRemote({ type: "config", key: "control", value: "release" });
  }
  /**
   * Noise transcript, so other lanes (media) can derive their keys without a
   * second handshake.
   */
  handshakeHash() {
    return this.laneHash;
  }
  /** Milliseconds since the last control-lane message; 0 before the first. */
  idleMs(now = Date.now()) {
    return this.lastReceivedAt > 0 ? now - this.lastReceivedAt : 0;
  }
  /**
   * Close only the underlying socket so the normal `onclose` path still
   * reports `closed` and the app can reconnect. Unlike `close()`, this does
   * not mark the client as deliberately closed.
   */
  dropSocket() {
    try {
      this.ws?.close();
    } catch {
    }
  }
  /**
   * Called when the page becomes visible again. Mobile browsers can leave a
   * WebSocket half-open across a long background period; close it once so the
   * reconnect path builds a fresh session.
   */
  ensureAlive(maxIdleMs = 45e3, now = Date.now()) {
    if (this.closed || !this.ws) return false;
    if (this.idleMs(now) > maxIdleMs) {
      this.dropSocket();
      return true;
    }
    return false;
  }
  /**
   * Ask for a one-time audio ticket. The ticket upgrades `/ws/media` and the
   * server streams Opus frames (kind 0x10) of the PC's system audio.
   */
  requestAudio(bitrate = 48e3, codec) {
    if (!this.tx) return Promise.reject(new Error("not connected"));
    if (this.audioTicket) {
      return Promise.reject(new Error("audio request already pending"));
    }
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.audioTicket = null;
        reject(new Error("audio request timed out"));
      }, 5e3);
      this.audioTicket = { resolve, reject, timer };
      this.sendLane({
        type: "audio_start",
        sample_rate: 48e3,
        channels: 1,
        frame_ms: 20,
        bitrate,
        ...codec ? { codec } : {}
      });
    });
  }
  stopAudio() {
    this.sendRemote({ type: "audio_stop", stream: 1 });
  }
  /**
   * Upload a file in acknowledged chunks. The server resumes from a previous
   * partial file and verifies BLAKE3 before returning the final path.
   */
  async uploadFile(file, options = {}) {
    return this.uploadSource(blobSource(file), options);
  }
  /**
   * Upload any `FileSource` in acknowledged chunks. This is the shared path for
   * the PWA's `File` and the mini program's `wx` temp files.
   */
  async uploadSource(source, options = {}) {
    if (!this.tx) throw new Error("not connected");
    const id = options.id ?? randomId();
    const chunkSize = Math.min(
      Math.max(options.chunkSize ?? 512 * 1024, 1024),
      4 * 1024 * 1024
    );
    const total = source.size;
    const channel = new TransferChannel();
    this.transfers.set(id, channel);
    try {
      const hash2 = await hashSource(source, chunkSize);
      this.sendLane({
        type: "file_offer",
        id,
        name: source.name,
        size: total,
        mime: source.type || null,
        hash: hash2
      });
      let message = await channel.next(2e4);
      if (message.type === "file_result") return fileResult(message);
      if (message.type !== "file_accept") {
        throw new Error(`expected file_accept, got ${message.type}`);
      }
      let offset = Number(message.offset);
      if (!Number.isFinite(offset) || offset < 0 || offset > total) {
        throw new Error("server returned an invalid resume offset");
      }
      options.onProgress?.(offset, total);
      while (offset < total) {
        if (options.signal?.aborted) throw new Error("upload cancelled");
        const data = await source.read(offset, chunkSize);
        if (data.length === 0) {
          throw new Error("file source returned no data before EOF");
        }
        this.sendLane({ type: "file_chunk", id, offset, data });
        message = await channel.next(3e4);
        if (message.type === "file_result") return fileResult(message);
        if (message.type !== "file_ack") {
          throw new Error(`expected file_ack, got ${message.type}`);
        }
        offset = Number(message.offset);
        options.onProgress?.(offset, total);
      }
      this.sendLane({ type: "file_complete", id, hash: hash2 });
      message = await channel.next(18e4);
      if (message.type !== "file_result") {
        throw new Error(`expected file_result, got ${message.type}`);
      }
      return fileResult(message);
    } finally {
      this.transfers.delete(id);
    }
  }
  /**
   * List the files the PC shares for download. `path` selects a subdirectory
   * (relative to the share root); `null` is the root.
   */
  async listSharedFiles(path = null) {
    if (!this.tx) throw new Error("not connected");
    const channel = new TransferChannel();
    this.transfers.set(SHARED_LIST_ID, channel);
    try {
      this.sendLane({ type: "file_list", path });
      const message = await channel.next(15e3);
      if (message.type !== "file_list_result") {
        throw new Error(`expected file_list_result, got ${message.type}`);
      }
      if (typeof message.detail === "string" && message.detail) {
        throw new Error(message.detail);
      }
      const entries = Array.isArray(message.entries) ? message.entries : [];
      return entries.map((entry) => {
        const record = entry;
        return {
          name: String(record.name ?? ""),
          size: Number(record.size ?? 0),
          modified: Number(record.modified ?? 0),
          dir: Boolean(record.dir)
        };
      });
    } finally {
      this.transfers.delete(SHARED_LIST_ID);
    }
  }
  /**
   * Download a shared file. The server offers the size and BLAKE3, streams
   * acknowledged chunks, and the result is verified before it is returned.
   */
  async downloadFile(name, options = {}) {
    if (!this.tx) throw new Error("not connected");
    const id = randomId();
    const channel = new DownloadChannel();
    this.downloads.set(id, channel);
    try {
      this.sendLane({ type: "file_fetch", id, name, path: options.path ?? null });
      let message = await channel.next(2e4);
      if (message.type === "file_result") return downloadResult(message, null);
      if (message.type !== "file_offer") {
        throw new Error(`expected file_offer, got ${message.type}`);
      }
      const total = Number(message.size ?? 0);
      const expectedHash = String(message.hash ?? "").toLowerCase();
      const chunks = [];
      let received = 0;
      for (; ; ) {
        if (options.signal?.aborted) {
          this.sendLane({ type: "file_cancel", id });
          return { status: "cancelled", blob: null, detail: "download cancelled" };
        }
        message = await channel.next(6e4);
        if (message.type === "file_chunk") {
          const offset = Number(message.offset ?? 0);
          if (offset !== received) {
            throw new Error(`chunk offset ${offset} does not follow ${received}`);
          }
          const data = asBytes(message.data);
          chunks.push(data);
          received += data.length;
          options.onProgress?.(received, total);
          this.sendLane({ type: "file_ack", id, offset: received });
          continue;
        }
        if (message.type === "file_result") {
          if (message.status !== "done") return downloadResult(message, null);
          break;
        }
        throw new Error(`unexpected message during download: ${message.type}`);
      }
      const body = concatBytes2(chunks, received);
      const actualHash = hex(blake3(body));
      if (expectedHash && actualHash !== expectedHash) {
        return {
          status: "failed",
          blob: null,
          detail: "BLAKE3 mismatch after download"
        };
      }
      const buffer = body.buffer.slice(
        body.byteOffset,
        body.byteOffset + body.byteLength
      );
      return {
        status: "done",
        blob: new Blob([buffer], { type: "application/octet-stream" }),
        detail: null
      };
    } finally {
      this.downloads.delete(id);
    }
  }
  /** Abort an upload; the server keeps the partial file for a later resume. */
  cancelFile(id) {
    if (!this.tx) return;
    this.sendLane({ type: "file_cancel", id });
    this.transfers.get(id)?.fail(new Error("upload cancelled"));
  }
  close() {
    this.closed = true;
    this.lastReceivedAt = 0;
    this.stopPing();
    const closed = new Error("client closed");
    this.rejectPending(closed);
    this.abortAuxiliary(closed);
    this.ws?.close();
    this.ws = null;
    this.tx = null;
    this.rx = null;
    this.laneHash = null;
  }
  sendRemote(message) {
    if (!this.tx) return;
    this.sendLane(message);
  }
  /**
   * Fail everything waiting on an auxiliary request. Returns true when a
   * ticket waiter was rejected: the caller then already shows the message
   * inline, so the connection-level banner must stay quiet.
   */
  abortAuxiliary(error) {
    let consumed = false;
    for (const channel of this.downloads.values()) channel.fail(error);
    if (this.audioTicket) {
      clearTimeout(this.audioTicket.timer);
      const waiter = this.audioTicket;
      this.audioTicket = null;
      waiter.reject(error);
      consumed = true;
    }
    for (const channel of this.transfers.values()) channel.fail(error);
    return consumed;
  }
  async handshakeXx(options) {
    const noise = new NoiseInitiator("xx", options.identity);
    this.sendPlain({ type: "auth", message: noise.xxFirst() });
    const challenge = await this.nextPlain();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.xxSecond(asBytes(challenge.message));
    this.sendPlain({ type: "auth", message: noise.xxThird() });
    return noise;
  }
  async handshakeIk(options, serverHello) {
    if (serverHello.type !== "hello") throw new Error("unreachable");
    const noise = new NoiseInitiator(
      "ik",
      options.identity,
      options.serverPublicKey
    );
    this.sendPlain({ type: "auth", message: noise.ikFirst() });
    const challenge = await this.nextPlain();
    if (challenge.type !== "auth_challenge") {
      throw new Error(`expected auth_challenge, got ${String(challenge.type)}`);
    }
    noise.ikSecond(asBytes(challenge.message));
    return noise;
  }
  async readLoop() {
    for (; ; ) {
      try {
        const message = await this.nextLane();
        this.dispatch(message);
      } catch (error) {
        if (!this.closed) {
          this.handlers.onError?.(error instanceof Error ? error.message : String(error));
        }
        return;
      }
    }
  }
  dispatch(message) {
    this.lastReceivedAt = Date.now();
    switch (message.type) {
      case "text_result": {
        const id = String(message.id);
        const pending = this.pendingText.get(id);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingText.delete(id);
          const status = message.status;
          const detail = message.detail ?? null;
          const entryId = Number(message.entry_id);
          const at = Number(message.at);
          const result = {
            status,
            detail,
            app: typeof message.app === "string" && message.app.length > 0 ? message.app : void 0,
            entryId: Number.isFinite(entryId) ? entryId : void 0,
            at: Number.isFinite(at) && at > 0 ? at : void 0
          };
          pending.resolve(result);
          this.handlers.onTextResult?.({ ...result, id });
        }
        break;
      }
      case "text_target": {
        const target = parseTextTarget(message);
        const pending = this.pendingTargets.get(target.request);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingTargets.delete(target.request);
          pending.resolve(target);
        }
        this.handlers.onTextTarget?.(target);
        break;
      }
      case "text_field_list_result": {
        const list = parseTextFieldList(message);
        const pending = this.pendingFieldLists.get(list.request);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingFieldLists.delete(list.request);
          pending.resolve(list);
        }
        this.handlers.onTextFields?.(list);
        break;
      }
      case "text_sync": {
        this.handlers.onTextSync?.(parseTextSync(message));
        break;
      }
      case "text_target_value": {
        this.handlers.onTextTargetValue?.(parseTextTargetValue(message));
        break;
      }
      case "audio_ticket": {
        const ticket = {
          ticket: String(message.ticket ?? ""),
          sampleRate: Number(message.sample_rate ?? 48e3),
          channels: Number(message.channels ?? 1),
          frameMs: Number(message.frame_ms ?? 20),
          bitrate: Number(message.bitrate ?? 48e3),
          expiresMs: Number(message.expires_ms ?? 0),
          codec: typeof message.codec === "string" ? message.codec : void 0
        };
        if (this.audioTicket) {
          clearTimeout(this.audioTicket.timer);
          const waiter = this.audioTicket;
          this.audioTicket = null;
          waiter.resolve(ticket);
        }
        break;
      }
      case "file_accept":
      case "file_ack":
      case "file_result": {
        const id = String(message.id ?? "");
        this.transfers.get(id)?.push(message);
        this.downloads.get(id)?.push(message);
        break;
      }
      case "file_offer":
      case "file_chunk": {
        const id = String(message.id ?? "");
        this.downloads.get(id)?.push(message);
        break;
      }
      case "file_list_result":
        this.transfers.get(SHARED_LIST_ID)?.push(message);
        break;
      case "app_list": {
        const raw = Array.isArray(message.apps) ? message.apps : [];
        this.handlers.onApps?.(
          raw.map((app) => {
            const value = app;
            return {
              id: String(value.id ?? ""),
              name: String(value.name ?? ""),
              icon: appIcon(value.icon)
            };
          })
        );
        break;
      }
      case "history_list": {
        this.handlers.onHistory?.(parseHistoryList(message.entries));
        break;
      }
      case "config": {
        const key = String(message.key ?? "");
        this.handlers.onConfig?.(key, message.value);
        if (key === "input_warning" && typeof message.value === "string") {
          this.handlers.onWarning?.(message.value);
        }
        if (key === "app" && message.value && typeof message.value === "object") {
          const value = message.value;
          this.handlers.onAppResult?.({
            id: String(value.id ?? ""),
            status: String(value.status ?? "")
          });
        }
        break;
      }
      case "pong":
        if (this.pingSentAt > 0) {
          this.handlers.onLatency?.(Date.now() - this.pingSentAt);
          this.pingSentAt = 0;
        }
        break;
      case "error": {
        const text = String(message.message ?? message.code ?? "server error");
        const code = String(message.code ?? "");
        if (code === "superseded") this.handlers.onSuperseded?.(text);
        const error = new RequestError(text, code);
        const handledInline = this.abortAuxiliary(error);
        if (code === "lease") this.handlers.onLease?.(text);
        if (!handledInline) this.handlers.onError?.(text);
        break;
      }
      default:
        break;
    }
  }
  startPing() {
    this.stopPing();
    this.pingTimer = setInterval(() => {
      if (!this.tx) return;
      const visible = typeof document === "undefined" || document.visibilityState === "visible";
      if (visible && this.ensureAlive()) return;
      this.pingSentAt = Date.now();
      this.sendLane({ type: "ping", t: this.pingSentAt });
    }, 15e3);
  }
  stopPing() {
    if (this.pingTimer) clearInterval(this.pingTimer);
    this.pingTimer = null;
  }
  sendPlain(message) {
    this.ws?.send(toArrayBuffer(encodeMessage(message)));
  }
  sendLane(message) {
    this.sendLaneBytes(encodeMessage(message));
  }
  sendLaneBytes(bytes) {
    if (!this.tx) throw new Error("lane is not ready");
    this.ws?.send(toArrayBuffer(this.tx.seal(bytes)));
  }
  async nextPlain() {
    const message = decodeMessage(await this.nextFrame());
    if (message.type === "auth" || message.type === "auth_challenge") {
      return message;
    }
    if (message.type === "error") {
      throw new Error(String(message.message ?? "server error"));
    }
    return message;
  }
  async nextLane() {
    if (!this.rx) throw new Error("lane is not ready");
    const frame = await this.nextFrame();
    return decodeMessage(this.rx.open(frame));
  }
  nextFrame() {
    if (this.frames.length > 0) return Promise.resolve(this.frames.shift());
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      this.waiters.push({ resolve, reject });
    });
  }
  async onFrame(data) {
    let bytes;
    try {
      bytes = await asFrameBytes(data);
    } catch (error) {
      this.fail(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    const waiter = this.waiters.shift();
    if (waiter) waiter.resolve(bytes);
    else this.frames.push(bytes);
  }
  fail(error) {
    if (!this.failure) {
      this.failure = error;
      const waiters = this.waiters.splice(0);
      for (const waiter of waiters) waiter.reject(error);
    }
  }
  waitOpen(ws, timeoutMs) {
    if (ws.readyState === 1) return Promise.resolve();
    return new Promise((resolve, reject) => {
      let settled = false;
      const timer = timeoutMs > 0 ? setTimeout(() => {
        if (settled) return;
        settled = true;
        try {
          ws.close();
        } catch {
        }
        reject(new Error(`连接超时（${timeoutMs}ms）`));
      }, timeoutMs) : null;
      const finish = (opened) => {
        if (settled) return;
        settled = true;
        if (timer) clearTimeout(timer);
        if (opened) resolve();
        else reject(new Error("cannot open WebSocket"));
      };
      const previousError = ws.onerror;
      ws.onopen = () => finish(true);
      ws.onerror = (event) => {
        previousError?.(event);
        finish(false);
      };
    });
  }
  rejectPending(error) {
    for (const pending of this.pendingText.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingText.clear();
    for (const pending of this.pendingTargets.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingTargets.clear();
    for (const pending of this.pendingFieldLists.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.pendingFieldLists.clear();
  }
};
var SHARED_LIST_ID = "__share_list__";
var DownloadChannel = class {
  constructor() {
    __publicField(this, "queue", []);
    __publicField(this, "waiter", null);
    __publicField(this, "failure", null);
  }
  push(message) {
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }
  fail(error) {
    this.failure = error;
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.reject(error);
    }
  }
  next(timeoutMs) {
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift());
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiter = null;
        reject(new Error("download timed out"));
      }, timeoutMs);
      this.waiter = {
        resolve: (message) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        }
      };
    });
  }
};
function downloadResult(message, blob) {
  const status = message.status;
  return {
    status: status === "done" ? "done" : status === "cancelled" ? "cancelled" : "failed",
    blob,
    detail: typeof message.detail === "string" ? message.detail : null
  };
}
function concatBytes2(parts, total) {
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}
var TransferChannel = class {
  constructor() {
    __publicField(this, "queue", []);
    __publicField(this, "waiter", null);
    __publicField(this, "failure", null);
  }
  push(message) {
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }
  fail(error) {
    this.failure = error;
    if (this.waiter) {
      const waiter = this.waiter;
      this.waiter = null;
      waiter.reject(error);
    }
  }
  next(timeoutMs) {
    if (this.queue.length > 0) return Promise.resolve(this.queue.shift());
    if (this.failure) return Promise.reject(this.failure);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.waiter = null;
        reject(new Error("transfer timed out"));
      }, timeoutMs);
      this.waiter = {
        resolve: (message) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        }
      };
    });
  }
};
async function hashSource(source, blockSize) {
  const hasher = blake3.create();
  for (let offset = 0; offset < source.size; offset += blockSize) {
    const block = await source.read(offset, blockSize);
    if (block.length === 0) break;
    hasher.update(block);
  }
  return Array.from(hasher.digest(), (b) => b.toString(16).padStart(2, "0")).join("");
}
function fileResult(message) {
  return {
    status: message.status === "done" ? "done" : "failed",
    path: typeof message.path === "string" ? message.path : null,
    detail: typeof message.detail === "string" ? message.detail : null
  };
}
function appendQuery(url, key, value) {
  const encoded = `${encodeURIComponent(key)}=${encodeURIComponent(value)}`;
  const hashIndex = url.indexOf("#");
  const beforeHash = hashIndex >= 0 ? url.slice(0, hashIndex) : url;
  const hash2 = hashIndex >= 0 ? url.slice(hashIndex) : "";
  const separator = beforeHash.includes("?") ? "&" : "?";
  return `${beforeHash}${separator}${encoded}${hash2}`;
}
function randomId() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}
async function asFrameBytes(data) {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (typeof Blob !== "undefined" && data instanceof Blob) {
    return new Uint8Array(await data.arrayBuffer());
  }
  throw new Error("unexpected WebSocket frame type");
}
function asBytes(value) {
  if (value instanceof Uint8Array) return value;
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  throw new Error("expected binary handshake payload");
}

// web/src/lib/connection.ts
function rankTargets(found, known, pageHostname) {
  const groups = /* @__PURE__ */ new Map();
  for (const server of found) {
    const key = server.pk || `fp:${server.fp}`;
    const live = server.source !== "history" && server.source !== "manual";
    const entry = groups.get(key) ?? {
      pk: server.pk,
      fp: server.fp,
      name: server.name,
      addresses: /* @__PURE__ */ new Map(),
      sources: /* @__PURE__ */ new Set(),
      rttMs: null,
      local: false,
      reachable: false,
      nameFromLiveSource: false
    };
    if ((!entry.name || !entry.nameFromLiveSource && live) && server.name) {
      entry.name = server.name;
      entry.nameFromLiveSource = live || entry.nameFromLiveSource;
    }
    if (server.fp) entry.fp = server.fp;
    const addressKey = `${server.address.host}:${server.address.port}`;
    const previous = entry.addresses.get(addressKey);
    entry.addresses.set(addressKey, {
      host: server.address.host,
      port: server.address.port,
      local: Boolean(server.local) || Boolean(previous?.local)
    });
    entry.sources.add(server.source);
    if (server.rttMs !== void 0 && (entry.rttMs === null || server.rttMs < entry.rttMs)) {
      entry.rttMs = server.rttMs;
    }
    if (server.local) entry.local = true;
    if (live) entry.reachable = true;
    groups.set(key, entry);
  }
  const candidates = [];
  for (const group of groups.values()) {
    const saved = known.find(
      (server) => group.pk ? server.pk === group.pk : server.fp === group.fp
    );
    const addresses = [...group.addresses.values()].sort(
      (left, right) => addressOrder(left, group.local, pageHostname)
    );
    candidates.push({
      pk: group.pk,
      fp: group.fp,
      name: group.name || "PalmPad",
      addresses: addresses.map(({ host, port }) => ({ host, port })),
      paired: Boolean(saved),
      reachable: group.reachable,
      inSubnet: addresses.some((address) => address.local) || addresses.some((address) => sameSubnet(address.host, pageHostname)),
      rttMs: group.rttMs,
      lastOk: saved?.lastOk ?? 0,
      sources: [...group.sources].sort()
    });
  }
  candidates.sort((left, right) => {
    const tier = (candidate) => {
      if (candidate.paired && candidate.reachable) return 0;
      if (candidate.paired) return 1;
      if (candidate.reachable && candidate.inSubnet) return 2;
      if (candidate.reachable) return 3;
      return 4;
    };
    return tier(left) - tier(right) || right.lastOk - left.lastOk || (left.rttMs ?? Number.MAX_SAFE_INTEGER) - (right.rttMs ?? Number.MAX_SAFE_INTEGER) || left.name.localeCompare(right.name);
  });
  return candidates;
}
function pickAutoTarget(candidates) {
  const presentPaired = candidates.filter((candidate) => candidate.paired && candidate.reachable);
  if (presentPaired.length === 1) return presentPaired[0];
  if (presentPaired.length > 1) return null;
  const paired = candidates.filter((candidate) => candidate.paired);
  return paired.length === 1 ? paired[0] : null;
}
function sameSubnet(host, other) {
  const left = ipv4(host);
  const right = other ? ipv4(other) : null;
  if (!left || !right) return false;
  return left[0] === right[0] && left[1] === right[1] && left[2] === right[2];
}
function ipv4(host) {
  const parts = host.split(".");
  if (parts.length !== 4) return null;
  const numbers = parts.map(Number);
  return numbers.every((part) => Number.isInteger(part) && part >= 0 && part <= 255) ? numbers : null;
}
function addressOrder(address, anyLocal, pageHostname) {
  const local = address.local || sameSubnet(address.host, pageHostname);
  if (anyLocal && !local) return 1;
  if (local) return 0;
  const ip = ipv4(address.host);
  if (!ip) return 3;
  if (ip[0] === 127) return 5;
  if (ip[0] === 169 && ip[1] === 254) return 4;
  if (ip[0] === 10 || ip[0] === 172 && ip[1] >= 16 && ip[1] <= 31 || ip[0] === 192 && ip[1] === 168 || ip[0] === 100 && ip[1] >= 64 && ip[1] <= 127) {
    return 0;
  }
  return 2;
}

// web/src/lib/telemetry.ts
var DEFAULT_HUD = { mode: "watermark", opacity: 0.22 };
function sanitizeHud(value) {
  const record = value && typeof value === "object" ? value : {};
  const mode = record.mode === "off" || record.mode === "strip" || record.mode === "watermark" ? record.mode : DEFAULT_HUD.mode;
  const raw = Number(record.opacity);
  const opacity = Number.isFinite(raw) ? Math.min(0.6, Math.max(0.1, raw)) : DEFAULT_HUD.opacity;
  return { mode, opacity };
}
function formatMain(s) {
  const parts = [];
  if (!s.connected) {
    parts.push("未连接");
  } else {
    parts.push("已连接");
    if (s.latencyMs !== null) parts.push(`${Math.max(0, Math.round(s.latencyMs))}ms`);
  }
  if (s.audioFrames > 0) {
    let audio = `音频 ${s.audioFrames}帧/${formatBytes(s.audioBytes)}`;
    if (s.audioCoverage !== null) {
      audio += ` 覆盖${Math.round(Math.min(1, Math.max(0, s.audioCoverage)) * 100)}%`;
    }
    if (s.audioUnderruns > 0) audio += ` 欠载${s.audioUnderruns}`;
    parts.push(audio);
  }
  parts.push(`上屏 ${s.autoSend ? "自动" : "手动"}`);
  if (s.inputBackend) parts.push(`输入 ${s.inputBackend}`);
  parts.push(`指针 ${s.pointerEvents}`);
  parts.push(`按键 ${s.keyEvents}`);
  parts.push(`上屏 ${s.commits}`);
  return parts.join(" · ");
}
function formatVars(s) {
  if (!s.connected) {
    const host = s.host || "未填写地址";
    return `连接方式 ${s.paired ? "已配对身份" : "扫码 / 令牌"} · ${host}`;
  }
  const vars = [
    `PALMPAD_TEXT_MODE=${s.autoSend ? "auto" : "manual"}`,
    `PALMPAD_INPUT=${s.inputBackend || "unknown"}`,
    `PALMPAD_AUDIO=${s.audioBackend || "unknown"}`,
    `PALMPAD_AUDIO_FRAMES=${s.audioFrames}`,
    `PALMPAD_AUDIO_BYTES=${s.audioBytes}`,
    `PALMPAD_AUDIO_UNDERRUNS=${s.audioUnderruns}`
  ];
  if (s.audioCoverage !== null) {
    vars.push(
      `PALMPAD_AUDIO_COVERAGE=${s.audioCoverage.toFixed(3)}`
    );
  }
  vars.push(
    `PALMPAD_POINTER_EVENTS=${s.pointerEvents}`,
    `PALMPAD_KEY_EVENTS=${s.keyEvents}`,
    `PALMPAD_COMMITS=${s.commits}`
  );
  if (s.latencyMs !== null) {
    vars.push(`PALMPAD_LATENCY_MS=${Math.max(0, Math.round(s.latencyMs))}`);
  }
  if (s.inputDetail) vars.push(`PALMPAD_INPUT_DETAIL=${s.inputDetail}`);
  return vars.join(" ");
}
function formatFields(s) {
  const fields = [
    { label: "连接", value: s.connected ? "已连接" : "未连接" }
  ];
  if (!s.connected) return fields;
  if (s.latencyMs !== null) {
    fields.push({
      label: "延迟",
      value: `${Math.max(0, Math.round(s.latencyMs))} ms`
    });
  }
  if (s.audioFrames > 0) {
    fields.push({
      label: "音频",
      value: `${s.audioFrames} 帧 · ${formatBytes(s.audioBytes)}`
    });
    if (s.audioCoverage !== null) {
      fields.push({
        label: "覆盖",
        value: `${Math.round(Math.min(1, Math.max(0, s.audioCoverage)) * 100)}%`
      });
    }
    if (s.audioUnderruns > 0) {
      fields.push({ label: "欠载", value: String(s.audioUnderruns) });
    }
  }
  fields.push({ label: "发送", value: s.autoSend ? "自动" : "手动" });
  fields.push({ label: "指针", value: String(s.pointerEvents) });
  fields.push({
    label: "速度",
    value: `${Math.max(0, Math.round(s.pointerSpeed))} px/s`
  });
  return fields;
}
function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

// web/src/lib/pointer.ts
var DEFAULT_POINTER = {
  sensitivity: 1.6,
  acceleration: 0.35,
  inertia: 0,
  gestures: true
};
function sanitizePointer(value) {
  const record = value && typeof value === "object" ? value : {};
  const number = (key, fallback, min, max) => {
    const raw = Number(record[key]);
    return Number.isFinite(raw) ? Math.min(max, Math.max(min, raw)) : fallback;
  };
  return {
    sensitivity: number("sensitivity", DEFAULT_POINTER.sensitivity, 0.5, 3),
    acceleration: number("acceleration", DEFAULT_POINTER.acceleration, 0, 2),
    inertia: number("inertia", DEFAULT_POINTER.inertia, 0, 1.5),
    gestures: typeof record.gestures === "boolean" ? record.gestures : true
  };
}
var MAX_DELTA = 32767;
function pointerGain(speedPxPerMs, config) {
  const speed = Number.isFinite(speedPxPerMs) ? Math.max(0, speedPxPerMs) : 0;
  return config.sensitivity * (1 + config.acceleration * Math.min(speed / 1.5, 1.5));
}
var PointerMotion = class {
  constructor(config = DEFAULT_POINTER) {
    __publicField(this, "carryX", 0);
    __publicField(this, "carryY", 0);
    __publicField(this, "config");
    this.config = config;
  }
  setConfig(config) {
    this.config = config;
  }
  reset() {
    this.carryX = 0;
    this.carryY = 0;
  }
  /** Convert one finger delta into integer pointer deltas, keeping the rest. */
  step(dx, dy, speedPxPerMs) {
    if (!Number.isFinite(dx) || !Number.isFinite(dy)) {
      return { dx: 0, dy: 0 };
    }
    const gain = pointerGain(speedPxPerMs, this.config);
    const totalX = this.carryX + dx * gain;
    const totalY = this.carryY + dy * gain;
    const outX = clamp(Math.trunc(totalX));
    const outY = clamp(Math.trunc(totalY));
    this.carryX = totalX - outX;
    this.carryY = totalY - outY;
    return { dx: outX, dy: outY };
  }
};
function clamp(value) {
  return Math.max(-MAX_DELTA, Math.min(MAX_DELTA, value));
}

// web/src/lib/touchpad.ts
var TAP_SLOP = 8;
var LONG_PRESS_MS = 550;
var MULTI_TAP_SLOP = 12;
var MULTI_TAP_MS = 300;
var DOUBLE_TAP_MS = 280;
var DOUBLE_TAP_SLOP = 24;
var SCROLL_GAIN = 0.5;
var ZOOM_GAIN = 0.06;
var SWIPE_MIN = 40;
var TouchpadTracker = class {
  constructor() {
    __publicField(this, "pointers", /* @__PURE__ */ new Map());
    __publicField(this, "singleStarted", 0);
    __publicField(this, "multiStarted", 0);
    __publicField(this, "moved", 0);
    __publicField(this, "multiMoved", 0);
    __publicField(this, "maxPointers", 0);
    __publicField(this, "multiUsed", false);
    __publicField(this, "scrolled", false);
    __publicField(this, "longPressSent", false);
    __publicField(this, "scrollCarryX", 0);
    __publicField(this, "scrollCarryY", 0);
    __publicField(this, "zoomCarry", 0);
    __publicField(this, "lastAverageX", 0);
    __publicField(this, "lastAverageY", 0);
    __publicField(this, "pinchDistance", 0);
    __publicField(this, "gestureMode", "none");
    __publicField(this, "dragArmed", false);
    __publicField(this, "dragging", false);
    __publicField(this, "lastTapAt", 0);
    __publicField(this, "lastTapX", 0);
    __publicField(this, "lastTapY", 0);
    __publicField(this, "tapX", 0);
    __publicField(this, "tapY", 0);
    __publicField(this, "swipeX", 0);
    __publicField(this, "swipeY", 0);
  }
  get pointerCount() {
    return this.pointers.size;
  }
  get isDragging() {
    return this.dragging;
  }
  /** True when the gesture that just ended involved exactly one finger. */
  get wasSingle() {
    return this.maxPointers === 1;
  }
  down(id, x, y, now) {
    this.pointers.set(id, { x, y });
    if (this.pointers.size === 1) {
      this.singleStarted = now;
      this.moved = 0;
      this.longPressSent = false;
      this.multiUsed = false;
      this.scrolled = false;
      this.maxPointers = 1;
      this.multiMoved = 0;
      this.scrollCarryX = 0;
      this.scrollCarryY = 0;
      this.zoomCarry = 0;
      this.gestureMode = "none";
      this.swipeX = 0;
      this.swipeY = 0;
      this.tapX = x;
      this.tapY = y;
      this.dragArmed = !this.dragging && this.lastTapAt > 0 && now - this.lastTapAt <= DOUBLE_TAP_MS && Math.hypot(x - this.lastTapX, y - this.lastTapY) <= DOUBLE_TAP_SLOP;
      return;
    }
    if (!this.multiUsed) {
      this.multiUsed = true;
      this.multiStarted = now;
      this.multiMoved = 0;
    }
    this.maxPointers = Math.max(this.maxPointers, this.pointers.size);
    this.lastAverageX = this.averageX();
    this.lastAverageY = this.averageY();
    this.pinchDistance = this.spread();
    this.longPressSent = false;
  }
  move(id, x, y) {
    const pointer = this.pointers.get(id);
    if (!pointer) return [];
    const dx = x - pointer.x;
    const dy = y - pointer.y;
    pointer.x = x;
    pointer.y = y;
    if (this.pointers.size === 1) {
      this.moved += Math.abs(dx) + Math.abs(dy);
      const events = [];
      if (this.dragArmed && !this.dragging && this.moved > TAP_SLOP) {
        this.dragging = true;
        events.push({ kind: "button", button: "left", down: true });
      }
      if (this.dragging || !this.dragArmed) events.push({ kind: "move", dx, dy });
      return events;
    }
    if (this.pointers.size < 2) return [];
    const averageX = this.averageX();
    const averageY = this.averageY();
    const deltaX = averageX - this.lastAverageX;
    const deltaY = averageY - this.lastAverageY;
    this.lastAverageX = averageX;
    this.lastAverageY = averageY;
    const fingerTravel = Math.abs(deltaX) + Math.abs(deltaY);
    this.multiMoved += fingerTravel;
    const spread = this.spread();
    const spreadDelta = spread - this.pinchDistance;
    this.pinchDistance = spread;
    if (this.pointers.size >= 3) {
      this.swipeX += deltaX;
      this.swipeY += deltaY;
      return [];
    }
    if (this.gestureMode === "none") {
      this.gestureMode = Math.abs(spreadDelta) > 2 && Math.abs(spreadDelta) > fingerTravel * 1.5 ? "zoom" : "scroll";
    } else if (this.gestureMode === "scroll" && Math.abs(spreadDelta) > 3 && Math.abs(spreadDelta) > fingerTravel * 2) {
      this.gestureMode = "zoom";
    }
    if (this.gestureMode === "zoom") {
      this.zoomCarry += spreadDelta * ZOOM_GAIN;
      const steps = Math.trunc(this.zoomCarry);
      if (steps === 0) return [];
      this.zoomCarry -= steps;
      this.scrolled = true;
      return [{ kind: "zoom", delta: steps }];
    }
    this.scrollCarryY += deltaY * SCROLL_GAIN;
    this.scrollCarryX += deltaX * SCROLL_GAIN;
    return this.takeScroll();
  }
  up(id, now) {
    if (!this.pointers.has(id)) return [];
    this.pointers.delete(id);
    if (this.pointers.size === 1) {
      const remaining = [...this.pointers.values()][0];
      this.lastAverageX = remaining.x;
      this.lastAverageY = remaining.y;
      this.moved = 0;
      this.singleStarted = now;
      this.dragArmed = false;
      this.gestureMode = "none";
      return [];
    }
    if (this.pointers.size > 1) {
      this.lastAverageX = this.averageX();
      this.lastAverageY = this.averageY();
      this.pinchDistance = this.spread();
      return [];
    }
    if (this.dragging) {
      this.dragging = false;
      this.dragArmed = false;
      this.lastTapAt = 0;
      return [{ kind: "button", button: "left", down: false }];
    }
    if (this.maxPointers >= 3) {
      const swipe = this.swipeFor();
      if (swipe) return [swipe];
      if (this.maxPointers === 3 && now - this.multiStarted < MULTI_TAP_MS && this.multiMoved < MULTI_TAP_SLOP) {
        return [{ kind: "click", button: "middle" }];
      }
      return [];
    }
    if (this.multiUsed) {
      const duration = now - this.multiStarted;
      if (!this.scrolled && this.gestureMode === "none" && this.maxPointers === 2 && duration < MULTI_TAP_MS && this.multiMoved < MULTI_TAP_SLOP) {
        return [{ kind: "click", button: "right" }];
      }
      return [];
    }
    if (this.longPressSent) return [];
    if (now - this.singleStarted >= LONG_PRESS_MS && this.moved < TAP_SLOP) {
      return [{ kind: "click", button: "right" }];
    }
    if (this.moved < TAP_SLOP) {
      this.lastTapAt = now;
      this.lastTapX = this.tapX;
      this.lastTapY = this.tapY;
      return [{ kind: "click", button: "left" }];
    }
    return [];
  }
  /** Called by the long-press timer while a single finger is still down. */
  longPress(now) {
    if (this.pointers.size !== 1 || this.longPressSent || this.multiUsed) return [];
    if (now - this.singleStarted < LONG_PRESS_MS || this.moved >= TAP_SLOP) return [];
    this.longPressSent = true;
    return [{ kind: "click", button: "right" }];
  }
  /**
   * Drop all state without emitting a click (pointercancel). A tap-drag that
   * had already pressed the button still needs its release.
   */
  cancel() {
    const release = this.dragging ? [{ kind: "button", button: "left", down: false }] : [];
    this.dragging = false;
    this.pointers.clear();
    this.moved = 0;
    this.multiMoved = 0;
    this.multiUsed = false;
    this.scrolled = false;
    this.longPressSent = false;
    this.scrollCarryX = 0;
    this.scrollCarryY = 0;
    this.zoomCarry = 0;
    this.gestureMode = "none";
    this.dragArmed = false;
    this.lastTapAt = 0;
    return release;
  }
  takeScroll() {
    const stepsY = Math.trunc(this.scrollCarryY);
    const stepsX = Math.trunc(this.scrollCarryX);
    if (stepsX === 0 && stepsY === 0) return [];
    this.scrollCarryY -= stepsY;
    this.scrollCarryX -= stepsX;
    this.scrolled = true;
    return [{ kind: "scroll", dx: stepsX, dy: stepsY }];
  }
  swipeFor() {
    if (Math.abs(this.swipeX) < SWIPE_MIN && Math.abs(this.swipeY) < SWIPE_MIN) {
      return null;
    }
    const fingers = this.maxPointers >= 4 ? 4 : 3;
    if (Math.abs(this.swipeX) >= Math.abs(this.swipeY)) {
      return {
        kind: "swipe",
        fingers,
        direction: this.swipeX >= 0 ? "right" : "left"
      };
    }
    return {
      kind: "swipe",
      fingers,
      direction: this.swipeY >= 0 ? "down" : "up"
    };
  }
  averageX() {
    let total = 0;
    for (const pointer of this.pointers.values()) total += pointer.x;
    return this.pointers.size === 0 ? 0 : total / this.pointers.size;
  }
  averageY() {
    let total = 0;
    for (const pointer of this.pointers.values()) total += pointer.y;
    return this.pointers.size === 0 ? 0 : total / this.pointers.size;
  }
  spread() {
    if (this.pointers.size < 2) return 0;
    const [first, second] = [...this.pointers.values()];
    return Math.hypot(second.x - first.x, second.y - first.y);
  }
};

// web/src/lib/audioIntent.ts
var STORAGE_KEY = "palmpad.audio";
var VERSION = 1;
var MAX_SERVERS = 32;
function storageOrDefault(storage2) {
  if (storage2) return storage2;
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}
function parse(raw) {
  const empty = { v: VERSION, servers: {} };
  if (!raw) return empty;
  try {
    const value = JSON.parse(raw);
    if (!value || typeof value !== "object") return empty;
    const shape = value;
    if (shape.v !== VERSION || !shape.servers || typeof shape.servers !== "object") {
      return empty;
    }
    const servers = {};
    for (const [key, entry] of Object.entries(shape.servers)) {
      if (!key || !entry || typeof entry !== "object") continue;
      const candidate = entry;
      if (typeof candidate.on !== "boolean") continue;
      servers[key] = {
        on: candidate.on,
        updatedAt: typeof candidate.updatedAt === "number" && Number.isFinite(candidate.updatedAt) ? candidate.updatedAt : 0
      };
    }
    return { v: VERSION, servers };
  } catch {
    return empty;
  }
}
function write(shape, storage2) {
  const entries = Object.entries(shape.servers).sort((left, right) => right[1].updatedAt - left[1].updatedAt).slice(0, MAX_SERVERS);
  const value = { v: VERSION, servers: Object.fromEntries(entries) };
  try {
    storage2.setItem(STORAGE_KEY, JSON.stringify(value));
  } catch {
  }
}
function loadAudioIntent(serverKey, storage2) {
  const target = storageOrDefault(storage2);
  if (!target) return false;
  try {
    return parse(target.getItem(STORAGE_KEY)).servers[serverKey]?.on === true;
  } catch {
    return false;
  }
}
function saveAudioIntent(serverKey, on, storage2, now = Date.now()) {
  const target = storageOrDefault(storage2);
  if (!target) return;
  let shape;
  try {
    shape = parse(target.getItem(STORAGE_KEY));
  } catch {
    shape = { v: VERSION, servers: {} };
  }
  shape.servers[serverKey] = { on, updatedAt: now };
  write(shape, target);
}

// web/src/lib/storageLike.ts
function browserStorage() {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

// web/src/lib/servers.ts
var SERVERS_KEY = "palmpad.servers.v1";
var MAX_SERVERS2 = 20;
var DEFAULT_PORT = 12e3;
function shortFingerprint(pk) {
  return hex(sha2562(pk)).slice(0, 16).toUpperCase();
}
function loadServers(storage2) {
  const target = storage2 ?? browserStorage();
  if (!target) return [];
  try {
    const raw = target.getItem(SERVERS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed.servers)) return [];
    return parsed.servers.filter(isServer).slice(0, MAX_SERVERS2);
  } catch {
    return [];
  }
}
function saveServers(servers, storage2) {
  const target = storage2 ?? browserStorage();
  if (!target) return;
  try {
    const value = { version: 1, servers: servers.slice(0, MAX_SERVERS2) };
    target.setItem(SERVERS_KEY, JSON.stringify(value));
  } catch {
  }
}
function upsertServer(server, storage2) {
  const next = loadServers(storage2).filter((item) => item.pk !== server.pk);
  next.unshift(server);
  const trimmed = next.slice(0, MAX_SERVERS2);
  saveServers(trimmed, storage2);
  return trimmed;
}
function removeServer(pk, storage2) {
  const next = loadServers(storage2).filter((item) => item.pk !== pk);
  saveServers(next, storage2);
  return next;
}
function splitHostPort(value) {
  const text = value.trim();
  if (!text) return { host: "", port: DEFAULT_PORT };
  const withoutScheme = text.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "").split("/")[0];
  if (withoutScheme.startsWith("[")) {
    const end = withoutScheme.indexOf("]");
    if (end > 0) {
      const host = withoutScheme.slice(1, end);
      const rest = withoutScheme.slice(end + 1);
      const port = rest.startsWith(":") ? Number(rest.slice(1)) : DEFAULT_PORT;
      return { host, port: validPort(port) };
    }
  }
  const colon = withoutScheme.lastIndexOf(":");
  if (colon > 0) {
    const tail = withoutScheme.slice(colon + 1);
    if (/^\d+$/.test(tail)) {
      const port = Number(tail);
      if (validPort(port) === port) {
        return { host: withoutScheme.slice(0, colon), port };
      }
    }
  }
  return { host: withoutScheme, port: DEFAULT_PORT };
}
function formatAddress(host, port) {
  const value = host.trim().replace(/^\[|\]$/g, "");
  return `${value.includes(":") ? `[${value}]` : value}:${port}`;
}
function validPort(port) {
  return Number.isInteger(port) && port > 0 && port <= 65535 ? port : DEFAULT_PORT;
}
function isServer(value) {
  if (!value || typeof value !== "object") return false;
  const item = value;
  return typeof item.pk === "string" && item.pk.length > 0 && typeof item.fp === "string" && typeof item.name === "string" && typeof item.host === "string" && item.host.length > 0 && typeof item.port === "number" && typeof item.deviceId === "string" && item.deviceId.length > 0 && typeof item.lastOk === "number";
}

// web/src/lib/storage.ts
var STORAGE_KEY2 = "palmpad.identity.v1";
function loadState(storage2) {
  const target = storage2 ?? browserStorage();
  try {
    const raw = target?.getItem(STORAGE_KEY2);
    if (raw) {
      const parsed = JSON.parse(raw);
      const identity2 = {
        secretKey: fromHex(parsed.secretKey),
        publicKey: fromHex(parsed.publicKey)
      };
      if (identity2.secretKey.length === 32 && identity2.publicKey.length === 32) {
        return {
          identity: identity2,
          deviceId: parsed.deviceId,
          serverPublicKey: parsed.serverPublicKey ? fromHex(parsed.serverPublicKey) : void 0,
          deviceName: parsed.deviceName
        };
      }
    }
  } catch {
  }
  const identity = generateKeyPair();
  save({ identity }, storage2);
  return { identity };
}
function save(state, storage2) {
  const target = storage2 ?? browserStorage();
  if (!target) return;
  const value = {
    secretKey: hex(state.identity.secretKey),
    publicKey: hex(state.identity.publicKey),
    deviceId: state.deviceId,
    serverPublicKey: state.serverPublicKey ? hex(state.serverPublicKey) : void 0,
    deviceName: state.deviceName
  };
  try {
    target.setItem(STORAGE_KEY2, JSON.stringify(value));
  } catch {
  }
}

// web/src/weapp/transport.ts
function toArrayBuffer2(data) {
  if (data instanceof ArrayBuffer) return data;
  return data.buffer.slice(
    data.byteOffset,
    data.byteOffset + data.byteLength
  );
}
var WxSocket = class {
  constructor(task) {
    this.task = task;
    __publicField(this, "binaryType", "arraybuffer");
    __publicField(this, "readyState", 0);
    __publicField(this, "onopen", null);
    __publicField(this, "onerror", null);
    __publicField(this, "onclose", null);
    __publicField(this, "messageHandler", null);
    __publicField(this, "pendingMessages", []);
    task.onOpen(() => {
      this.readyState = 1;
      this.onopen?.({});
    });
    task.onMessage((result) => {
      const event = { data: result.data };
      if (this.messageHandler) this.messageHandler(event);
      else this.pendingMessages.push(event);
    });
    task.onError((error) => {
      this.onerror?.(error);
    });
    task.onClose((result) => {
      this.readyState = 3;
      this.onclose?.(result);
    });
  }
  get onmessage() {
    return this.messageHandler;
  }
  set onmessage(handler) {
    this.messageHandler = handler;
    if (!handler) return;
    const pending = this.pendingMessages;
    this.pendingMessages = [];
    for (const event of pending) handler(event);
  }
  send(data) {
    this.task.send({ data: toArrayBuffer2(data) });
  }
  close() {
    this.task.close({});
  }
};
function socketFactory(wx) {
  return (url) => {
    const task = wx.connectSocket({
      url,
      tcpNoDelay: true,
      perMessageDeflate: false
    });
    return new WxSocket(task);
  };
}
function storage(wx) {
  return {
    getItem(key) {
      const value = wx.getStorageSync(key);
      if (typeof value === "string") return value;
      if (value === void 0 || value === null || value === "") return null;
      return String(value);
    },
    setItem(key, value) {
      wx.setStorageSync(key, value);
    },
    removeItem(key) {
      wx.removeStorageSync(key);
    }
  };
}
function deviceName(wx) {
  const model = wx.getDeviceInfo?.().model ?? wx.getSystemInfoSync?.().model ?? "";
  return model ? `微信小程序 · ${model}` : "微信小程序";
}
function sdkVersion(wx) {
  return wx.getAppBaseInfo?.().SDKVersion ?? wx.getSystemInfoSync?.().SDKVersion ?? "unknown";
}
function localIp(wx) {
  if (!wx.getLocalIPAddress) return Promise.resolve(null);
  return new Promise((resolve) => {
    wx.getLocalIPAddress?.({
      success: (result) => resolve(result.localip || null),
      fail: () => resolve(null)
    });
  });
}

// web/src/weapp/audio.ts
var PCM_CODEC = "pcm_s16_le";
var KIND_PCM_S16LE = 17;
var PREBUFFER_FRAMES = 3;
var MAX_QUEUED_FRAMES = 12;
var FADE_IN_SECONDS = 0.02;
var RESUME_RETRY_MS = 250;
function audioAvailable(wx) {
  return typeof wx.createWebAudioContext === "function";
}
var MiniAudio = class {
  constructor(wx, onStatus) {
    this.wx = wx;
    this.onStatus = onStatus;
    __publicField(this, "context", null);
    __publicField(this, "socket", null);
    __publicField(this, "rx", null);
    __publicField(this, "pending", []);
    __publicField(this, "sources", []);
    __publicField(this, "nextStart", 0);
    __publicField(this, "lead", 0.02);
    __publicField(this, "started", false);
    __publicField(this, "sinceUnderrun", 0);
    __publicField(this, "firstFrameAt", 0);
    __publicField(this, "volume", 0.8);
    __publicField(this, "ticket", null);
    __publicField(this, "lastStatusAt", 0);
    __publicField(this, "status", {
      state: "off",
      detail: null,
      frames: 0,
      bytes: 0,
      underruns: 0,
      coverage: null
    });
  }
  get snapshot() {
    return { ...this.status };
  }
  setVolume(volume) {
    this.volume = Math.min(1, Math.max(0, volume));
  }
  /**
   * Create/resume the context synchronously from a user gesture (the audio
   * toggle or a connect tap). WeChat on iOS can leave a context created after
   * the ticket round trip permanently suspended, which plays no sound.
   */
  prime() {
    const context = this.ensureContext();
    if (!context) return;
    this.kickResume(context);
    setTimeout(() => this.kickResume(context), RESUME_RETRY_MS);
  }
  kickResume(context) {
    if (this.context !== context) return;
    if (!context.state || context.state === "running") return;
    try {
      const result = context.resume();
      if (result && typeof result.catch === "function") {
        result.catch(() => {
        });
      }
    } catch {
    }
  }
  async resumeContext(context) {
    if (!context.state || context.state === "running") return true;
    try {
      await context.resume();
    } catch {
    }
    if (!context.state || context.state === "running") return true;
    await new Promise((resolve) => setTimeout(resolve, RESUME_RETRY_MS));
    try {
      await context.resume();
    } catch {
    }
    return !context.state || context.state === "running";
  }
  recreateContext() {
    const previous = this.context;
    this.context = null;
    try {
      void previous?.close?.();
    } catch {
    }
    return this.ensureContext();
  }
  /** Create/resume the context from a user gesture (the audio toggle). */
  ensureContext() {
    if (this.context) return this.context;
    const factory = this.wx.createWebAudioContext;
    if (typeof factory !== "function") return null;
    try {
      const created = factory.call(this.wx);
      if (!created || typeof created.createBuffer !== "function") return null;
      this.context = created;
      return created;
    } catch {
      return null;
    }
  }
  async start(client, controlUrl, ticket) {
    this.stop();
    this.ticket = ticket;
    if (ticket.codec && ticket.codec !== PCM_CODEC) {
      this.fail("电脑端返回的音频编码不是 PCM，请升级电脑端");
      return;
    }
    let context = this.ensureContext();
    if (!context) {
      this.fail("当前微信版本不支持实时音频");
      return;
    }
    if (!await this.resumeContext(context)) {
      context = this.recreateContext() ?? context;
    }
    if (!await this.resumeContext(context)) {
      this.fail("音频未启动。请在手机上再点一次扬声器；若仍无声，请关闭静音键并调高媒体音量");
      return;
    }
    const hash2 = client.handshakeHash();
    if (!hash2) {
      this.fail("音频密钥尚未就绪");
      return;
    }
    this.rx = LaneCipher.forPeer(hash2, "media", "i2r").rx;
    this.firstFrameAt = 0;
    this.started = false;
    this.nextStart = 0;
    this.pending = [];
    this.status = {
      state: "starting",
      detail: null,
      frames: 0,
      bytes: 0,
      underruns: 0,
      coverage: null
    };
    this.emitStatus(true);
    const url = `${mediaUrl(controlUrl)}?ticket=${encodeURIComponent(ticket.ticket)}`;
    let socket;
    try {
      socket = socketFactory(this.wx)(url);
    } catch {
      this.fail("无法打开音频连接");
      return;
    }
    this.socket = socket;
    socket.onmessage = (event) => {
      void this.onFrame(event.data);
    };
    socket.onerror = () => {
      this.fail("音频连接出错");
    };
    socket.onclose = () => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.rx = null;
      if (this.status.state === "playing" || this.status.state === "starting") {
        this.status = { ...this.status, state: "off", detail: "音频连接已断开" };
        this.emitStatus(true);
      }
    };
  }
  stop() {
    this.release();
    if (this.status.state !== "off" || this.status.detail) {
      this.status = {
        state: "off",
        detail: null,
        frames: this.status.frames,
        bytes: this.status.bytes,
        underruns: this.status.underruns,
        coverage: null
      };
      this.emitStatus(true);
    }
  }
  release() {
    const socket = this.socket;
    this.socket = null;
    try {
      socket?.close();
    } catch {
    }
    this.rx = null;
    this.pending = [];
    for (const source of this.sources) {
      try {
        source.stop?.();
      } catch {
      }
      try {
        source.disconnect?.();
      } catch {
      }
    }
    this.sources = [];
    this.nextStart = 0;
    this.started = false;
    this.ticket = null;
  }
  emitStatus(force) {
    const now = Date.now();
    if (!force && now - this.lastStatusAt < 500) return;
    this.lastStatusAt = now;
    this.onStatus(this.snapshot);
  }
  async suspend() {
    try {
      await this.context?.suspend();
    } catch {
    }
  }
  async resume() {
    try {
      await this.context?.resume();
    } catch {
    }
  }
  async onFrame(data) {
    const rx = this.rx;
    if (!rx) return;
    if (typeof data === "string") {
      this.fail(data);
      return;
    }
    let bytes;
    if (data instanceof ArrayBuffer) {
      bytes = new Uint8Array(data);
    } else if (ArrayBuffer.isView(data)) {
      bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    } else {
      this.fail("音频帧格式不正确");
      return;
    }
    let frame;
    try {
      frame = decodeMediaFrame(rx.open(bytes));
    } catch (cause) {
      this.fail(cause instanceof Error ? cause.message : "音频解密失败");
      return;
    }
    if (frame.kind !== KIND_PCM_S16LE) {
      this.fail("电脑端仍在发送 Opus 音频，请升级电脑端");
      return;
    }
    this.status.frames += 1;
    this.status.bytes += frame.payload.length;
    if (this.firstFrameAt === 0) this.firstFrameAt = Date.now();
    this.push(frame.payload);
  }
  push(payload) {
    const context = this.context;
    const ticket = this.ticket;
    if (!context || !ticket || payload.length < 2) return;
    const channels = Math.max(1, Math.min(2, ticket.channels));
    const total = payload.length >> 1;
    const frames = Math.floor(total / channels);
    if (frames <= 0) return;
    const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
    const buffer = context.createBuffer(channels, frames, ticket.sampleRate);
    if (channels === 1) {
      const pcm = new Float32Array(frames);
      for (let index = 0; index < frames; index += 1) {
        pcm[index] = view.getInt16(index * 2, true) / 32768 * this.volume;
      }
      this.fill(buffer, pcm, 0);
    } else {
      const left = new Float32Array(frames);
      const right = new Float32Array(frames);
      for (let index = 0; index < frames; index += 1) {
        left[index] = view.getInt16(index * 4, true) / 32768 * this.volume;
        right[index] = view.getInt16(index * 4 + 2, true) / 32768 * this.volume;
      }
      this.fill(buffer, left, 0);
      this.fill(buffer, right, 1);
    }
    this.pending.push(buffer);
    if (this.started || this.pending.length >= PREBUFFER_FRAMES) this.flush();
  }
  fill(buffer, pcm, channel) {
    if (buffer.copyToChannel) {
      buffer.copyToChannel(pcm, channel, 0);
      return;
    }
    const target = buffer.getChannelData(channel);
    target.set(pcm);
  }
  flush() {
    const context = this.context;
    if (!context) return;
    while (this.pending.length > 0) {
      const buffer = this.pending.shift();
      if (!buffer) break;
      const underrun = this.started && this.nextStart < context.currentTime + 5e-3;
      if (underrun) {
        this.status.underruns += 1;
        this.lead = Math.min(0.12, this.lead + 0.015);
        this.sinceUnderrun = 0;
      } else {
        this.sinceUnderrun += 1;
        if (this.sinceUnderrun > 250) {
          this.lead = Math.max(0.02, this.lead - 2e-3);
          this.sinceUnderrun = 250;
        }
      }
      const startAt = Math.max(this.nextStart, context.currentTime + this.lead);
      const gap = startAt - this.nextStart > FADE_IN_SECONDS;
      if (underrun || gap) this.fadeIn(buffer, startAt);
      const source = context.createBufferSource();
      source.buffer = buffer;
      source.connect(context.destination);
      source.start(startAt);
      const duration = typeof buffer.duration === "number" && Number.isFinite(buffer.duration) ? buffer.duration : (this.ticket?.frameMs ?? 20) / 1e3;
      this.nextStart = startAt + duration;
      this.started = true;
      this.sources.push(source);
      source.onended = () => {
        const index = this.sources.indexOf(source);
        if (index >= 0) this.sources.splice(index, 1);
        try {
          source.disconnect?.();
        } catch {
        }
      };
      while (this.sources.length > MAX_QUEUED_FRAMES) {
        const oldest = this.sources.shift();
        try {
          oldest?.stop?.();
        } catch {
        }
      }
    }
    if (this.nextStart < context.currentTime) this.nextStart = context.currentTime;
    const wasPlaying = this.status.state === "playing";
    this.status.state = "playing";
    this.status.detail = null;
    this.status.coverage = this.coverage();
    this.emitStatus(!wasPlaying);
  }
  /** Scale the first samples of a frame instead of relying on GainNode. */
  fadeIn(buffer, startAt) {
    const context = this.context;
    if (!context) return;
    const frames = Math.min(960, Math.max(1, Math.round(FADE_IN_SECONDS * (this.ticket?.sampleRate ?? 48e3))));
    for (let channel = 0; channel < (this.ticket?.channels ?? 1); channel += 1) {
      const data = buffer.getChannelData(channel);
      const count = Math.min(frames, data.length);
      for (let index = 0; index < count; index += 1) {
        data[index] *= index / count;
      }
    }
    void startAt;
  }
  coverage() {
    if (this.firstFrameAt === 0 || !this.ticket) return null;
    const expected = (Date.now() - this.firstFrameAt) / this.ticket.frameMs;
    if (expected <= 0) return null;
    return Math.min(1, this.status.frames / expected);
  }
  fail(detail) {
    this.status = { ...this.status, state: "error", detail };
    this.release();
    this.emitStatus(true);
  }
};

// web/src/weapp/discovery.ts
var DISCOVER_PORT = 12001;
var DISCOVER_REQUEST = "PALMPAD_DISCOVER/1";
var DISCOVER_PREFIX = "PALMPAD/1 ";
async function discover(wx, timeoutMs = 2500) {
  if (!wx.createUDPSocket) return [];
  let udp;
  try {
    udp = wx.createUDPSocket();
  } catch {
    return [];
  }
  const found = /* @__PURE__ */ new Map();
  udp.onMessage((result) => {
    const text = decode2(result.message);
    if (!text.startsWith(DISCOVER_PREFIX)) return;
    const reply = parseReply(text.slice(DISCOVER_PREFIX.length));
    if (!reply) return;
    const host = normalizeHost(result.remoteInfo.address);
    if (!host) return;
    const port = validPort2(reply.port) ?? DEFAULT_PORT;
    const pk = typeof reply.pk === "string" ? reply.pk : "";
    const fp = typeof reply.fp === "string" ? reply.fp : "";
    const key = pk || fp || `${host}:${port}`;
    found.set(key, {
      pk,
      fp,
      name: typeof reply.name === "string" && reply.name ? reply.name : "PalmPad",
      address: { host, port },
      source: "beacon",
      local: true
    });
  });
  udp.onError(() => {
  });
  try {
    udp.bind();
    udp.send({
      address: "255.255.255.255",
      port: DISCOVER_PORT,
      message: DISCOVER_REQUEST,
      setBroadcast: true
    });
    setTimeout(() => {
      try {
        udp.send({
          address: "255.255.255.255",
          port: DISCOVER_PORT,
          message: DISCOVER_REQUEST,
          setBroadcast: true
        });
      } catch {
      }
    }, 700);
    await delay(timeoutMs);
  } catch {
  } finally {
    try {
      udp.close();
    } catch {
    }
  }
  return [...found.values()];
}
async function probeHealth(wx, host, port) {
  if (!wx.request) return null;
  const url = `http://${formatAddress(host, port)}/health`;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    const timer = setTimeout(() => finish(null), 3e3);
    try {
      wx.request?.({
        url,
        method: "GET",
        timeout: 3e3,
        success: (result) => {
          clearTimeout(timer);
          const body = result.data;
          if (!body || body.service !== "palmpad" || body.protocol !== 4) {
            finish(null);
            return;
          }
          const pk = typeof body.pk === "string" ? body.pk : "";
          const fp = typeof body.fp === "string" ? body.fp : "";
          const name = typeof body.name === "string" ? body.name : "PalmPad";
          const actualPort = validPort2(Number(body.port)) ?? port;
          finish({
            pk,
            fp,
            name,
            address: { host, port: actualPort },
            source: "probe",
            local: true
          });
        },
        fail: () => {
          clearTimeout(timer);
          finish(null);
        }
      });
    } catch {
      clearTimeout(timer);
      finish(null);
    }
  });
}
function parseReply(text) {
  try {
    const value = JSON.parse(text);
    if (!value || typeof value !== "object") return null;
    if (value.service !== "palmpad") return null;
    if (value.protocol !== 4) return null;
    return value;
  } catch {
    return null;
  }
}
function decode2(message) {
  if (typeof message === "string") return message;
  try {
    return new TextDecoder().decode(new Uint8Array(message));
  } catch {
    return "";
  }
}
function normalizeHost(host) {
  const value = host.trim();
  if (value.startsWith("::ffff:")) return value.slice("::ffff:".length);
  return value;
}
function validPort2(port) {
  return typeof port === "number" && Number.isInteger(port) && port > 0 && port <= 65535 ? port : null;
}
function delay(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// web/src/weapp/file.ts
function wxFileSource(wx, file) {
  const fs = wx.getFileSystemManager?.();
  return {
    name: file.name,
    size: file.size,
    type: file.type,
    read(offset, length) {
      return new Promise((resolve, reject) => {
        if (!fs) {
          reject(new Error("当前微信版本不支持读取文件"));
          return;
        }
        try {
          fs.readFile({
            filePath: file.path,
            position: offset,
            length,
            success: (result) => {
              if (typeof result.data === "string") {
                resolve(new TextEncoder().encode(result.data));
              } else {
                resolve(new Uint8Array(result.data));
              }
            },
            fail: (error) => {
              reject(error instanceof Error ? error : new Error("读取文件失败"));
            }
          });
        } catch (cause) {
          reject(cause instanceof Error ? cause : new Error("读取文件失败"));
        }
      });
    }
  };
}

// web/src/weapp/pairing.ts
function parsePairing(raw) {
  const text = raw.trim();
  if (!text) return null;
  if (/^palmpad:\/\//i.test(text)) return parseUri(text);
  if (/^https?:\/\//i.test(text)) return parseUrl(text);
  const { host, port } = splitHostPort(text);
  return host ? { host, port } : null;
}
function parseUri(text) {
  const rest = text.slice("palmpad://".length);
  const queryAt = rest.indexOf("?");
  const path = (queryAt >= 0 ? rest.slice(0, queryAt) : rest).replace(/\/+$/, "");
  if (path !== "pair") return null;
  const params = parseQuery(queryAt >= 0 ? rest.slice(queryAt + 1) : "");
  const host = params.host ?? "";
  const port = validPort3(Number(params.port ?? DEFAULT_PORT));
  if (!host || port === null) return null;
  const pk = validKey(params.pk);
  return {
    host,
    port,
    token: params.token || void 0,
    pk,
    fp: params.fp ? params.fp.toUpperCase() : void 0,
    name: params.name || void 0
  };
}
function parseUrl(text) {
  const match = /^https?:\/\/([^/?#]+)([^#]*)?(?:#(.*))?$/i.exec(text);
  if (!match) return null;
  const { host, port } = splitHostPort(match[1]);
  if (!host) return null;
  const query = match[2]?.startsWith("?") ? match[2].slice(1) : "";
  const params = parseQuery(query);
  const fragment = parseQuery(match[3] ?? "");
  const pk = validKey(params.pk ?? fragment.pk);
  return {
    host,
    port,
    token: params.token || fragment.token || void 0,
    pk,
    fp: (params.fp ?? fragment.fp)?.toUpperCase(),
    name: params.name || fragment.name || void 0
  };
}
function parseQuery(text) {
  const out = {};
  for (const part of text.split("&")) {
    if (!part) continue;
    const equals = part.indexOf("=");
    const key = decode3(equals >= 0 ? part.slice(0, equals) : part);
    if (!key) continue;
    out[key] = decode3(equals >= 0 ? part.slice(equals + 1) : "");
  }
  return out;
}
function decode3(value) {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}
function validPort3(port) {
  return Number.isInteger(port) && port > 0 && port <= 65535 ? port : null;
}
function validKey(value) {
  if (!value) return void 0;
  try {
    return fromBase64Url(value).length === 32 ? value : void 0;
  } catch {
    return void 0;
  }
}

// web/src/weapp/session.ts
var MINI_CAPABILITIES = ["text", "pointer", "apps", "files", "audio_pcm_v1"];
var PREF_KEY = "palmpad.weapp.prefs";
var RECONNECT_BASE_MS = 500;
var RECONNECT_MAX_MS = 1e4;
var HIDE_CLOSE_MS = 5e3;
var LONG_PRESS_MS2 = 550;
var MiniSession = class {
  constructor(wx) {
    __publicField(this, "wx");
    __publicField(this, "storage");
    __publicField(this, "state");
    __publicField(this, "servers");
    __publicField(this, "prefs");
    __publicField(this, "client", null);
    __publicField(this, "server", null);
    __publicField(this, "phase", "idle");
    __publicField(this, "sas", null);
    __publicField(this, "error", null);
    __publicField(this, "warning", null);
    __publicField(this, "toast", null);
    __publicField(this, "leaseBlocked", false);
    __publicField(this, "toastTimer", null);
    __publicField(this, "discovered", []);
    __publicField(this, "localAddress", null);
    __publicField(this, "apps", []);
    __publicField(this, "history", []);
    __publicField(this, "autoSend", true);
    __publicField(this, "hud", DEFAULT_HUD);
    __publicField(this, "pointerConfig", DEFAULT_POINTER);
    __publicField(this, "inputBackend", "");
    __publicField(this, "inputDetail", null);
    __publicField(this, "audioBackend", "");
    __publicField(this, "latencyMs", null);
    __publicField(this, "pointerEvents", 0);
    __publicField(this, "keyEvents", 0);
    __publicField(this, "commits", 0);
    __publicField(this, "speed", 0);
    __publicField(this, "tracker", new TouchpadTracker());
    __publicField(this, "motion", new PointerMotion(DEFAULT_POINTER));
    __publicField(this, "longPressTimer", null);
    __publicField(this, "lastMoveAt", 0);
    __publicField(this, "lastX", 0);
    __publicField(this, "lastY", 0);
    __publicField(this, "pressedKeys", /* @__PURE__ */ new Map());
    __publicField(this, "pressedButtons", /* @__PURE__ */ new Set());
    __publicField(this, "dragLocked", false);
    __publicField(this, "audioOn", false);
    __publicField(this, "audioInterrupted", false);
    __publicField(this, "audioStarting", false);
    __publicField(this, "audioStatus", {
      state: "off",
      detail: null,
      frames: 0,
      bytes: 0,
      underruns: 0,
      coverage: null
    });
    __publicField(this, "audio");
    __publicField(this, "file", null);
    __publicField(this, "fileUploadId", null);
    __publicField(this, "reconnectTimer", null);
    __publicField(this, "reconnectAttempt", 0);
    __publicField(this, "hideTimer", null);
    __publicField(this, "deliberateClose", false);
    __publicField(this, "superseded", false);
    __publicField(this, "suspended", false);
    __publicField(this, "listeners", /* @__PURE__ */ new Set());
    __publicField(this, "lastEmitAt", 0);
    this.wx = wx;
    this.storage = storage(wx);
    this.state = loadState(this.storage);
    this.servers = loadServers(this.storage);
    this.prefs = this.loadPrefs();
    this.audio = new MiniAudio(wx, (status) => {
      this.audioStatus = status;
      if (status.state === "error") {
        this.audioOn = false;
        if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
        if (status.detail) this.showToast(`音频：${status.detail}`);
      }
      this.emit();
    });
    this.audio.setVolume(this.prefs.volume);
  }
  async init() {
    this.localAddress = await localIp(this.wx);
    this.emit();
  }
  snapshot() {
    const telemetry = this.telemetry();
    return {
      phase: this.phase,
      sas: this.sas,
      error: this.error,
      warning: this.warning,
      toast: this.toast,
      leaseBlocked: this.leaseBlocked,
      server: this.server,
      servers: this.servers,
      discovered: this.devices(),
      apps: this.apps,
      history: this.history,
      autoSend: this.autoSend,
      hud: this.hud,
      hudFields: formatFields(telemetry),
      telemetry,
      audio: {
        available: audioAvailable(this.wx),
        on: this.audioOn,
        volume: this.prefs.volume,
        ...this.audioStatus
      },
      file: this.file,
      prefs: this.prefs,
      deviceName: deviceName(this.wx),
      sdkVersion: sdkVersion(this.wx),
      localIp: this.localAddress,
      capabilities: {
        webAudio: audioAvailable(this.wx),
        udp: typeof this.wx.createUDPSocket === "function",
        textEncoder: typeof TextEncoder !== "undefined",
        bigint: typeof BigInt === "function"
      }
    };
  }
  subscribe(listener) {
    this.listeners.add(listener);
    listener(this.snapshot());
    return () => this.listeners.delete(listener);
  }
  /** Discover PCs, merge with saved ones, and auto-connect a single paired PC. */
  async startDiscovery() {
    if (this.phase === "connecting" || this.phase === "pairing" || this.phase === "connected") {
      return;
    }
    this.phase = "discovering";
    this.error = null;
    this.emit();
    const found = await discover(this.wx);
    if (this.phase !== "discovering") return;
    this.discovered = found;
    this.phase = "idle";
    this.emit();
    const target = pickAutoTarget(this.candidates());
    if (target && target.paired) void this.connectCandidate(target);
  }
  /** Pair with a QR/manual payload. */
  async pair(info) {
    this.audio.prime();
    await this.connectTo({
      host: info.host,
      port: info.port,
      token: info.token,
      pk: info.pk,
      fp: info.fp,
      name: info.name
    });
  }
  async pairText(raw) {
    const info = parsePairing(raw);
    if (!info) {
      this.error = "无法识别二维码内容";
      this.emit();
      return false;
    }
    await this.pair(info);
    return true;
  }
  async connectDevice(device) {
    this.audio.prime();
    const saved = this.servers.find(
      (item) => item.pk === device.key || item.fp === device.fp
    );
    if (saved) {
      await this.connectTo({
        host: device.host,
        port: device.port,
        deviceId: saved.deviceId,
        serverPublicKey: fromBase64Url(saved.pk),
        name: saved.name || device.name
      });
      return;
    }
    await this.connectTo({
      host: device.host,
      port: device.port,
      name: device.name,
      pk: device.pk || void 0,
      fp: device.fp
    });
  }
  async connectCandidate(candidate) {
    this.audio.prime();
    const address = candidate.addresses[0];
    if (!address) return;
    const saved = this.servers.find(
      (item) => candidate.pk && item.pk === candidate.pk || !candidate.pk && item.fp === candidate.fp
    );
    if (saved) {
      await this.connectTo({
        host: address.host,
        port: address.port,
        deviceId: saved.deviceId,
        serverPublicKey: fromBase64Url(saved.pk),
        name: candidate.name || saved.name
      });
      return;
    }
    await this.connectTo({
      host: address.host,
      port: address.port,
      name: candidate.name,
      pk: candidate.pk || void 0,
      fp: candidate.fp
    });
  }
  disconnect() {
    this.deliberateClose = true;
    this.clearReconnect();
    this.releaseInputs();
    this.audio.stop();
    this.audioOn = false;
    this.audioInterrupted = false;
    try {
      this.client?.close();
    } catch {
    }
    this.client = null;
    this.phase = "idle";
    this.sas = null;
    this.emit();
  }
  forgetServer(pk) {
    this.servers = removeServer(pk, this.storage);
    if (this.server?.pk === pk) this.disconnect();
    this.emit();
  }
  onAppShow() {
    this.suspended = false;
    if (this.hideTimer) {
      clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }
    if (this.phase === "connected") {
      if (this.client?.ensureAlive(45e3)) return;
      if (this.audioOn) void this.startAudio();
      return;
    }
    if (this.phase === "closed" && this.server) this.reconnectNow();
  }
  onAppHide() {
    this.suspended = true;
    this.releaseInputs();
    this.audio.stop();
    if (this.hideTimer) clearTimeout(this.hideTimer);
    this.hideTimer = setTimeout(() => {
      this.hideTimer = null;
      if (this.suspended) {
        try {
          this.client?.close();
        } catch {
        }
      }
    }, HIDE_CLOSE_MS);
  }
  onNetworkChange(connected) {
    if (!connected) {
      this.warning = "网络已断开，等待恢复";
      this.emit();
      return;
    }
    this.warning = null;
    if (this.phase === "closed" && this.server) this.reconnectNow();
    this.emit();
  }
  setAutoSend(value) {
    this.autoSend = value;
    this.emit();
  }
  setHaptics(value) {
    this.prefs = { ...this.prefs, haptics: value };
    this.savePrefs();
    this.emit();
  }
  setTheme(value) {
    this.prefs = { ...this.prefs, theme: value };
    this.savePrefs();
    this.emit();
  }
  setHistoryFont(value) {
    this.prefs = { ...this.prefs, historyFont: value };
    this.savePrefs();
    this.emit();
  }
  setScrollRail(value) {
    this.prefs = { ...this.prefs, scrollRail: value };
    this.savePrefs();
    this.emit();
  }
  setVolume(value) {
    const volume = Math.min(1, Math.max(0, value));
    this.prefs = { ...this.prefs, volume };
    this.audio.setVolume(volume);
    this.savePrefs();
    this.emit();
  }
  keepScreenOn(on) {
    try {
      this.wx.setKeepScreenOn?.({ keepScreenOn: on });
    } catch {
    }
  }
  // ---------- touchpad ----------
  padDown(id, x, y, now = Date.now()) {
    if (this.phase !== "connected") return;
    this.tracker.down(id, x, y, now);
    this.motion.reset();
    this.speed = 0;
    this.lastMoveAt = now;
    this.lastX = x;
    this.lastY = y;
    this.clearLongPress();
    this.longPressTimer = setTimeout(() => {
      this.longPressTimer = null;
      this.handlePadEvents(this.tracker.longPress(Date.now()));
    }, LONG_PRESS_MS2);
  }
  padMove(id, x, y, now = Date.now()) {
    if (this.phase !== "connected") return;
    const dt = Math.max(1, now - this.lastMoveAt);
    const distance = Math.hypot(x - this.lastX, y - this.lastY);
    const instant = distance / dt;
    this.speed = this.speed * 0.55 + instant * 0.45;
    this.lastMoveAt = now;
    this.lastX = x;
    this.lastY = y;
    if (distance > 8) this.clearLongPress();
    this.handlePadEvents(this.tracker.move(id, x, y), this.speed);
  }
  padUp(id, now = Date.now()) {
    this.clearLongPress();
    this.handlePadEvents(this.tracker.up(id, now), this.speed);
    if (this.tracker.pointerCount === 0) this.speed = 0;
  }
  padCancel() {
    this.clearLongPress();
    this.handlePadEvents(this.tracker.cancel());
    this.speed = 0;
  }
  // ---------- keyboard ----------
  key(key, mods = {}, action = "press") {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    client.key(key, mods, action);
    if (action === "down") this.pressedKeys.set(key, mods);
    else if (action === "up") this.pressedKeys.delete(key);
    this.keyEvents += 1;
  }
  // ---------- text / apps / history ----------
  async sendText(text, autoSend = this.autoSend) {
    const client = this.client;
    if (!client || this.phase !== "connected") return null;
    const body = text.trim();
    if (!body) return null;
    try {
      const result = await client.commit(randomId2(), body, autoSend);
      if (result.status !== "failed") {
        this.commits += 1;
        client.requestHistory(80);
      }
      return result;
    } catch (cause) {
      this.error = cause instanceof Error ? cause.message : String(cause);
      this.emit();
      return null;
    }
  }
  requestHistory() {
    this.client?.requestHistory(80);
  }
  activateApp(id) {
    this.client?.activateApp(id);
  }
  takeControl() {
    this.leaseBlocked = false;
    this.warning = null;
    this.client?.takeControl();
    this.emit();
  }
  releaseControl() {
    this.client?.releaseControl();
  }
  /** User-initiated reconnect from the error sheet. */
  retry() {
    if (this.phase !== "closed" && this.phase !== "idle") return;
    void this.reconnectNow();
  }
  /** One-handed edge rail: positive dy scrolls up, like two-finger scroll. */
  scrollBy(dy) {
    if (!this.client || this.phase !== "connected" || dy === 0) return;
    this.client.scroll(dy, 0);
    this.pointerEvents += 1;
  }
  /** Drag latch: holds the left button until toggled off. */
  setDragLock(locked) {
    if (!this.client || this.phase !== "connected") return;
    if (this.dragLocked === locked) return;
    this.dragLocked = locked;
    this.client.mouseButton("left", locked);
    if (locked) this.pressedButtons.add("left");
    else this.pressedButtons.delete("left");
    this.vibrate(locked ? "medium" : "light");
    this.pointerEvents += 1;
  }
  dragLockState() {
    return this.dragLocked;
  }
  // ---------- files ----------
  async chooseFile() {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    if (!this.wx.chooseMessageFile) {
      this.showToast("当前微信版本不支持选择文件");
      return;
    }
    const file = await new Promise((resolve) => {
      this.wx.chooseMessageFile?.({
        count: 1,
        type: "file",
        success: (result) => resolve(result.tempFiles[0] ?? null),
        fail: () => resolve(null)
      });
    });
    if (!file) return;
    this.file = {
      name: file.name,
      size: file.size,
      sent: 0,
      state: "uploading",
      detail: null
    };
    const uploadId = randomId2();
    this.fileUploadId = uploadId;
    this.emit();
    try {
      const result = await client.uploadSource(wxFileSource(this.wx, file), {
        id: uploadId,
        chunkSize: 64 * 1024,
        onProgress: (sent, total) => {
          if (!this.file) return;
          this.file = { ...this.file, sent, size: total };
          this.emitThrottled();
        }
      });
      this.file = {
        ...this.file ?? {
          name: file.name,
          size: file.size,
          sent: 0,
          state: "uploading",
          detail: null
        },
        state: result.status === "done" ? "done" : "failed",
        sent: result.status === "done" ? file.size : this.file?.sent ?? 0,
        detail: result.detail
      };
      this.showToast(result.status === "done" ? "文件已发送到电脑" : result.detail ?? "文件发送失败");
    } catch (cause) {
      if (this.file && this.file.state === "cancelled") {
        this.emit();
        return;
      }
      this.file = {
        name: file.name,
        size: file.size,
        sent: this.file?.sent ?? 0,
        state: "failed",
        detail: cause instanceof Error ? cause.message : String(cause)
      };
      this.showToast(this.file.detail ?? "文件发送失败");
    } finally {
      this.fileUploadId = null;
      this.emit();
    }
  }
  cancelUpload() {
    if (this.fileUploadId) this.client?.cancelFile(this.fileUploadId);
    if (this.file) this.file = { ...this.file, state: "cancelled", detail: "已取消" };
    this.emit();
  }
  clearFile() {
    this.file = null;
    this.emit();
  }
  // ---------- audio ----------
  async toggleAudio() {
    if (this.phase !== "connected" || !this.client) return;
    if (this.audioOn) {
      this.audioOn = false;
      this.audio.stop();
      if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
      this.emit();
      return;
    }
    if (!audioAvailable(this.wx)) {
      this.audioStatus = { ...this.audioStatus, state: "error", detail: "当前微信版本不支持实时音频" };
      this.emit();
      return;
    }
    this.audioOn = true;
    this.audioInterrupted = false;
    this.audio.prime();
    if (this.server) saveAudioIntent(this.server.pk, true, this.storage);
    this.emit();
    await this.startAudio();
  }
  /**
   * Phone call / alarm: stop playback but keep the audio intent. The WebAudio
   * clock freezes while suspended, so resuming the old queue would replay
   * seconds late; `resumeAudio` fetches a fresh ticket instead.
   */
  suspendAudio() {
    this.audioInterrupted = true;
    this.audio.stop();
  }
  /** Interruption ended: resume playback or re-request the ticket. */
  resumeAudio() {
    this.audioInterrupted = false;
    if (this.audioOn && this.phase === "connected") void this.startAudio();
    else void this.audio.resume();
  }
  async startAudio() {
    const client = this.client;
    if (!client || this.phase !== "connected" || !this.audioOn || this.audioInterrupted) return;
    if (this.audioStarting) return;
    this.audioStarting = true;
    try {
      const ticket = await client.requestAudio(48e3, PCM_CODEC);
      if (this.client !== client || !this.audioOn || this.audioInterrupted || this.phase !== "connected") return;
      await this.audio.start(client, this.controlUrl(), ticket);
    } catch (cause) {
      const detail = cause instanceof Error ? cause.message : String(cause);
      this.audioOn = false;
      this.audioStatus = { ...this.audioStatus, state: "error", detail };
      if (this.server) saveAudioIntent(this.server.pk, false, this.storage);
      this.showToast(`音频：${detail}`);
      this.emit();
    } finally {
      this.audioStarting = false;
    }
  }
  // ---------- internals ----------
  async connectTo(target) {
    if (this.phase === "connecting" || this.phase === "pairing") return;
    this.clearReconnect();
    this.deliberateClose = false;
    this.superseded = false;
    this.phase = "connecting";
    this.sas = null;
    this.error = null;
    this.warning = null;
    this.leaseBlocked = false;
    this.emit();
    const client = new PalmpadClient();
    this.client = client;
    const handlers = {
      onSas: (sas) => {
        if (this.client !== client) return;
        this.sas = sas;
        this.phase = "pairing";
        this.emit();
      },
      onState: (state) => {
        if (this.client !== client) return;
        if (state === "connecting") this.phase = "connecting";
        else if (state === "pairing") this.phase = "pairing";
        else if (state === "connected") {
          this.phase = "connected";
          this.reconnectAttempt = 0;
          this.leaseBlocked = false;
        } else if (state === "closed") {
          this.phase = "closed";
          this.audio.stop();
          if (!this.deliberateClose && !this.superseded && !this.suspended) {
            this.error = this.error ?? "连接已断开";
            this.scheduleReconnect();
          }
        }
        this.emit();
      },
      onConfig: (key, value) => {
        if (this.client !== client) return;
        if (key === "auto_send" && typeof value === "boolean") this.autoSend = value;
        else if (key === "hud") this.hud = sanitizeHud(value);
        else if (key === "input" && value && typeof value === "object") {
          const record = value;
          this.inputBackend = String(record.backend ?? "");
          this.inputDetail = typeof record.detail === "string" && record.detail ? record.detail : null;
        } else if (key === "audio" && typeof value === "string") {
          this.audioBackend = value;
        } else if (key === "pointer") {
          this.pointerConfig = sanitizePointer(value);
          this.motion.setConfig(this.pointerConfig);
        }
        this.emitThrottled();
      },
      onApps: (apps) => {
        if (this.client !== client) return;
        this.apps = apps;
        this.emit();
      },
      onHistory: (entries) => {
        if (this.client !== client) return;
        this.history = entries;
        this.emit();
      },
      onAppResult: (result) => {
        if (this.client !== client) return;
        this.showToast(result.status === "launched" ? "已切换到电脑应用" : `启动失败：${result.status}`);
      },
      onError: (message) => {
        if (this.client !== client) return;
        this.error = message;
        this.emit();
      },
      onWarning: (message) => {
        if (this.client !== client) return;
        this.warning = message;
        this.emit();
      },
      onSuperseded: (message) => {
        if (this.client !== client) return;
        this.superseded = true;
        this.error = message || "此电脑已被另一台设备接管";
        this.emit();
      },
      onLease: (message) => {
        if (this.client !== client) return;
        this.leaseBlocked = true;
        this.warning = message || "另一台设备正在控制电脑";
        this.emit();
      },
      onLatency: (milliseconds) => {
        if (this.client !== client) return;
        this.latencyMs = milliseconds;
        this.emitThrottled();
      }
    };
    try {
      const info = await withTimeout(
        client.connect({
          url: this.controlUrlFor(target.host, target.port),
          token: target.token,
          deviceName: deviceName(this.wx),
          identity: this.state.identity,
          deviceId: target.deviceId,
          serverPublicKey: target.serverPublicKey,
          socketFactory: socketFactory(this.wx),
          role: "phone",
          capabilities: MINI_CAPABILITIES,
          handlers
        }),
        target.deviceId ? 5e3 : 0,
        () => client.close()
      );
      if (this.client !== client) {
        client.close();
        return;
      }
      const actualPk = toBase64Url(info.serverPublicKey);
      if (target.pk && target.pk !== actualPk) {
        client.close();
        throw new Error("电脑公钥与二维码不一致，已中止连接");
      }
      if (target.fp && target.fp !== shortFingerprint(info.serverPublicKey)) {
        client.close();
        throw new Error("电脑指纹与二维码不一致，已中止连接");
      }
      const server = {
        pk: actualPk,
        fp: shortFingerprint(info.serverPublicKey),
        name: target.name || this.discoveredName(actualPk) || "PalmPad",
        host: target.host,
        port: target.port,
        deviceId: info.deviceId,
        lastOk: Date.now()
      };
      this.server = server;
      this.servers = upsertServer(server, this.storage);
      this.state.deviceId = info.deviceId;
      this.state.serverPublicKey = info.serverPublicKey;
      save(this.state, this.storage);
      this.phase = "connected";
      this.reconnectAttempt = 0;
      this.audioOn = loadAudioIntent(server.pk, this.storage);
      this.emit();
      if (this.audioOn) void this.startAudio();
    } catch (cause) {
      if (this.client === client) {
        this.client = null;
        this.phase = "closed";
        this.error = cause instanceof Error ? cause.message : String(cause);
        this.sas = null;
        this.emit();
        if (target.deviceId) this.scheduleReconnect();
      }
      try {
        client.close();
      } catch {
      }
    }
  }
  controlUrl() {
    return this.server ? this.controlUrlFor(this.server.host, this.server.port) : "";
  }
  controlUrlFor(host, port) {
    return `ws://${formatAddress(host, port)}/ws/control`;
  }
  candidates() {
    const found = [...this.discovered];
    for (const server of this.servers) {
      if (found.some((item) => item.pk === server.pk)) continue;
      found.push({
        pk: server.pk,
        fp: server.fp,
        name: server.name,
        address: { host: server.host, port: server.port },
        source: "history",
        local: false
      });
    }
    return rankTargets(found, this.servers, this.localAddress ?? void 0);
  }
  devices() {
    return this.candidates().map((candidate) => {
      const address = candidate.addresses[0];
      if (!address) return null;
      const saved = this.servers.find(
        (item) => candidate.pk && item.pk === candidate.pk || !candidate.pk && item.fp === candidate.fp
      );
      return {
        key: candidate.pk || candidate.fp,
        pk: candidate.pk,
        name: candidate.name,
        fp: candidate.fp,
        host: address.host,
        port: address.port,
        paired: candidate.paired,
        reachable: candidate.reachable,
        deviceId: saved?.deviceId ?? null,
        lastOk: candidate.lastOk
      };
    }).filter((device) => device !== null);
  }
  discoveredName(pk) {
    return this.discovered.find((item) => item.pk === pk)?.name;
  }
  handlePadEvents(events, speed = this.speed) {
    const client = this.client;
    if (!client || this.phase !== "connected") return;
    for (const event of events) {
      if (this.dragLocked && (event.kind === "click" || event.kind === "button")) continue;
      switch (event.kind) {
        case "move": {
          const step = this.motion.step(event.dx, event.dy, speed);
          if (step.dx !== 0 || step.dy !== 0) {
            client.move(step.dx, step.dy);
            this.pointerEvents += 1;
          }
          break;
        }
        case "scroll":
          if (event.dx !== 0 || event.dy !== 0) {
            client.scroll(event.dy, event.dx);
            this.pointerEvents += 1;
          }
          break;
        case "zoom":
          client.zoom(event.delta);
          this.pointerEvents += 1;
          break;
        case "click":
          client.click(event.button);
          this.pointerEvents += 1;
          this.vibrate(event.button === "left" ? "light" : "medium");
          break;
        case "button":
          client.mouseButton(event.button, event.down);
          if (event.down) this.pressedButtons.add(event.button);
          else this.pressedButtons.delete(event.button);
          if (event.down) this.vibrate("light");
          break;
        case "swipe":
          this.handleSwipe(event.fingers, event.direction);
          break;
      }
    }
  }
  handleSwipe(fingers, direction) {
    if (!this.pointerConfig.gestures) return;
    this.vibrate("medium");
    if (fingers === 3) {
      this.key("tab", { alt: true, shift: direction === "right" });
    } else if (direction === "left") {
      this.key("left", { alt: true });
    } else if (direction === "right") {
      this.key("right", { alt: true });
    }
  }
  releaseInputs() {
    const client = this.client;
    if (!client) return;
    this.dragLocked = false;
    for (const button of this.pressedButtons) client.mouseButton(button, false);
    this.pressedButtons.clear();
    for (const [key, mods] of this.pressedKeys) client.key(key, mods, "up");
    this.pressedKeys.clear();
    this.handlePadEvents(this.tracker.cancel());
  }
  clearLongPress() {
    if (this.longPressTimer) {
      clearTimeout(this.longPressTimer);
      this.longPressTimer = null;
    }
  }
  vibrate(type) {
    if (!this.prefs.haptics) return;
    try {
      this.wx.vibrateShort?.({ type });
    } catch {
    }
  }
  scheduleReconnect() {
    if (this.reconnectTimer || this.superseded || this.suspended || !this.server) return;
    const delay2 = Math.min(RECONNECT_BASE_MS * 2 ** this.reconnectAttempt, RECONNECT_MAX_MS) + Math.floor(Math.random() * 250);
    this.reconnectAttempt += 1;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.reconnectNow();
    }, delay2);
  }
  async reconnectNow() {
    if (this.phase === "connected" || this.phase === "connecting" || this.phase === "pairing") {
      return;
    }
    const server = this.server;
    if (!server) return;
    await this.connectTo({
      host: server.host,
      port: server.port,
      deviceId: server.deviceId,
      serverPublicKey: fromBase64Url(server.pk),
      name: server.name
    });
  }
  clearReconnect() {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }
  showToast(message) {
    this.toast = message;
    if (this.toastTimer) clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => {
      this.toast = null;
      this.emit();
    }, 2e3);
    this.emit();
  }
  telemetry() {
    return {
      connected: this.phase === "connected",
      latencyMs: this.latencyMs,
      audioFrames: this.audioStatus.frames,
      audioBytes: this.audioStatus.bytes,
      audioUnderruns: this.audioStatus.underruns,
      audioCoverage: this.audioStatus.coverage,
      autoSend: this.autoSend,
      inputBackend: this.inputBackend,
      inputDetail: this.inputDetail,
      audioBackend: this.audioBackend,
      pointerEvents: this.pointerEvents,
      keyEvents: this.keyEvents,
      commits: this.commits,
      pointerSpeed: this.speed,
      host: this.server ? formatAddress(this.server.host, this.server.port) : "",
      paired: Boolean(this.server)
    };
  }
  emit() {
    this.lastEmitAt = Date.now();
    const snapshot = this.snapshot();
    for (const listener of this.listeners) listener(snapshot);
  }
  emitThrottled() {
    const now = Date.now();
    if (now - this.lastEmitAt < 200) return;
    this.emit();
  }
  loadPrefs() {
    try {
      const raw = this.storage.getItem(PREF_KEY);
      if (!raw) {
        return {
          haptics: true,
          volume: 0.8,
          theme: "auto",
          scrollRail: true,
          historyFont: "m"
        };
      }
      const value = JSON.parse(raw);
      return {
        haptics: typeof value.haptics === "boolean" ? value.haptics : true,
        volume: typeof value.volume === "number" && Number.isFinite(value.volume) ? Math.min(1, Math.max(0, value.volume)) : 0.8,
        theme: value.theme === "dark" || value.theme === "light" || value.theme === "auto" ? value.theme : "auto",
        scrollRail: typeof value.scrollRail === "boolean" ? value.scrollRail : true,
        historyFont: value.historyFont === "s" || value.historyFont === "l" || value.historyFont === "m" ? value.historyFont : "m"
      };
    } catch {
      return { haptics: true, volume: 0.8, theme: "auto", scrollRail: true, historyFont: "m" };
    }
  }
  savePrefs() {
    try {
      this.storage.setItem(PREF_KEY, JSON.stringify(this.prefs));
    } catch {
    }
  }
};
function withTimeout(promise, ms, onTimeout) {
  if (ms <= 0) return promise;
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      onTimeout?.();
      reject(new Error(`连接超时（${ms}ms）`));
    }, ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error) => {
        clearTimeout(timer);
        reject(error);
      }
    );
  });
}
function randomId2() {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

// web/src/lib/keyboard.ts
var MOD_KEYS = [
  { key: "ctrl", label: "Ctrl" },
  { key: "alt", label: "Alt" },
  { key: "shift", label: "Shift" }
];
var EDGE_KEYS = ["esc", "tab", "space"];
var ACTION_KEYS = [
  "backspace",
  "enter",
  "left",
  "up",
  "down",
  "right"
];
var PROTOCOL_KEYS = /* @__PURE__ */ new Set([
  ..."abcdefghijklmnopqrstuvwxyz",
  ..."0123456789",
  "enter",
  "esc",
  "tab",
  "space",
  "backspace",
  "delete",
  "up",
  "down",
  "left",
  "right",
  "home",
  "end",
  "pageup",
  "pagedown",
  "insert",
  "f1",
  "f2",
  "f3",
  "f4",
  "f5",
  "f6",
  "f7",
  "f8",
  "f9",
  "f10",
  "f11",
  "f12"
]);
var LABELS = {
  backspace: "⌫",
  enter: "Enter",
  esc: "Esc",
  tab: "Tab",
  space: "空格",
  left: "←",
  up: "↑",
  down: "↓",
  right: "→",
  insert: "Ins",
  home: "Home",
  pageup: "PgUp",
  delete: "Del",
  end: "End",
  pagedown: "PgDn"
};
var SHIFTED_DIGITS = {
  "1": "!",
  "2": "@",
  "3": "#",
  "4": "$",
  "5": "%",
  "6": "^",
  "7": "&",
  "8": "*",
  "9": "(",
  "0": ")"
};
var COMBOS = [
  { key: "c", ctrl: true, modLabel: "Ctrl", keyLabel: "C" },
  { key: "v", ctrl: true, modLabel: "Ctrl", keyLabel: "V" },
  { key: "x", ctrl: true, modLabel: "Ctrl", keyLabel: "X" },
  { key: "z", ctrl: true, modLabel: "Ctrl", keyLabel: "Z" },
  { key: "a", ctrl: true, modLabel: "Ctrl", keyLabel: "A" }
];
function keyLabel(key, shifted = false) {
  if (shifted) {
    if (SHIFTED_DIGITS[key]) return SHIFTED_DIGITS[key];
    if (/^[a-z]$/.test(key)) return key.toUpperCase();
  }
  return LABELS[key] ?? key;
}
function isModifier(key) {
  return key === "ctrl" || key === "alt" || key === "shift";
}
