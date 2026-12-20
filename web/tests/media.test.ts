import { describe, expect, it } from "vitest";
import {
  decodeMediaFrame,
  decodeVideoPayload,
  encodeMediaFrame,
  encodeVideoPayload,
  isVideoKeyframe,
  KIND_AUDIO_OPUS,
  KIND_MIC_PCM16,
  KIND_VIDEO_H264,
  MEDIA_HEADER_LEN,
  micPayloadValid,
  MIC_PCM_FRAME_BYTES,
  MIC_PCM_MAX_BYTES,
  VIDEO_HEADER_LEN,
} from "../src/lib/media";
import {
  avc1CodecFromSps,
  avcCDecoderDescription,
  extractParameterSets,
  fmp4InitSegment,
  fmp4MediaSegment,
  naluType,
  splitAnnexB,
  toAvcc,
} from "../src/lib/h264";
import { shouldFallbackFromRtc } from "../src/lib/mediaFallback";

describe("media frame wire format", () => {
  it("round-trips a video frame byte-for-byte with the Rust layout", () => {
    const annexB = new Uint8Array([0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x28, 0, 0, 1, 0x65, 0x88]);
    const payload = encodeVideoPayload(1920, 1080, annexB);
    const frame = encodeMediaFrame(KIND_VIDEO_H264, 1, 9, 1234, 0x01, payload);
    const decoded = decodeMediaFrame(frame);
    expect(decoded.kind).toBe(KIND_VIDEO_H264);
    expect(decoded.stream).toBe(1);
    expect(decoded.seq).toBe(9);
    expect(decoded.ptsMs).toBe(1234);
    expect(decoded.flags).toBe(0x01);
    expect(isVideoKeyframe(decoded)).toBe(true);
    const view = decodeVideoPayload(decoded);
    expect(view.width).toBe(1920);
    expect(view.height).toBe(1080);
    expect(Array.from(view.annexB)).toEqual(Array.from(annexB));
    expect(frame.length).toBe(MEDIA_HEADER_LEN + VIDEO_HEADER_LEN + annexB.length);
    // Header bytes: kind, stream, seq BE, pts BE, flags.
    expect(Array.from(frame.subarray(0, 6))).toEqual([0x11, 1, 0, 0, 0, 9]);
  });

  it("encodes a non-keyframe with empty flags and rejects malformed payloads", () => {
    const frame = decodeMediaFrame(
      encodeMediaFrame(KIND_VIDEO_H264, 1, 10, 0, 0, encodeVideoPayload(4, 2, new Uint8Array())),
    );
    expect(isVideoKeyframe(frame)).toBe(false);
    expect(() => decodeVideoPayload(decodeMediaFrame(encodeMediaFrame(KIND_AUDIO_OPUS, 0, 0, 0, 0, new Uint8Array(8))))).toThrow(/not a video/);
    expect(() => decodeMediaFrame(new Uint8Array(MEDIA_HEADER_LEN - 1))).toThrow(/too short/);
  });

  it("validates mic payloads with the same bounds as Rust", () => {
    expect(micPayloadValid(new Uint8Array(MIC_PCM_FRAME_BYTES))).toBe(true);
    expect(micPayloadValid(new Uint8Array(2))).toBe(true);
    expect(micPayloadValid(new Uint8Array(0))).toBe(false);
    expect(micPayloadValid(new Uint8Array(3))).toBe(false);
    expect(micPayloadValid(new Uint8Array(MIC_PCM_MAX_BYTES + 1))).toBe(false);
    const mic = decodeMediaFrame(encodeMediaFrame(KIND_MIC_PCM16, 1, 5, 77, 0, new Uint8Array([1, 0xfe])));
    expect(mic.kind).toBe(KIND_MIC_PCM16);
    expect(mic.seq).toBe(5);
    expect(Array.from(mic.payload)).toEqual([1, 0xfe]);
  });
});

describe("H.264 Annex-B helpers", () => {
  const sps = new Uint8Array([0x67, 0x42, 0xe0, 0x1f, 0x8a]);
  const pps = new Uint8Array([0x68, 0xce, 0x3c, 0x80]);
  const idr = new Uint8Array([0x65, 0x88, 0x84]);

  it("splits 3- and 4-byte start codes and converts to AVCC", () => {
    const annexB = new Uint8Array([
      0, 0, 0, 1, ...sps,
      0, 0, 1, ...pps,
      0, 0, 0, 1, ...idr,
    ]);
    const nalus = splitAnnexB(annexB);
    expect(nalus.map((nalu) => Array.from(nalu))).toEqual([Array.from(sps), Array.from(pps), Array.from(idr)]);
    expect(naluType(nalus[0])).toBe(7);
    expect(naluType(nalus[2])).toBe(5);
    const avcc = toAvcc(nalus);
    expect(Array.from(avcc.subarray(0, 4))).toEqual([0, 0, 0, sps.length]);
    expect(Array.from(avcc.subarray(4, 4 + sps.length))).toEqual(Array.from(sps));
    const ppsOffset = 4 + sps.length;
    expect(Array.from(avcc.subarray(ppsOffset, ppsOffset + 4))).toEqual([0, 0, 0, pps.length]);
  });

  it("builds a decoder description and avc1 codec string", () => {
    const { sps: foundSps, pps: foundPps } = extractParameterSets([sps, pps, idr]);
    expect(Array.from(foundSps!)).toEqual(Array.from(sps));
    expect(Array.from(foundPps!)).toEqual(Array.from(pps));
    const description = avcCDecoderDescription(foundSps!, foundPps!);
    expect(description.length).toBe(6 + 2 + sps.length + 1 + 2 + pps.length);
    expect(description[0]).toBe(1);
    // avcC: profile/compat/level from SPS, 0xfc (reserved+lengthSize=4), 0xe1
    expect(description[4] & 0x03).toBe(3);
    expect(description[5] & 0x1f).toBe(1);
    expect(avc1CodecFromSps(foundSps!)).toBe("avc1.42e01f");
  });

  it("builds fMP4 init and media segments with valid box sizes", () => {
    const description = avcCDecoderDescription(sps, pps);
    const init = fmp4InitSegment(description, 1920, 1080);
    const media = fmp4MediaSegment(toAvcc([idr]), 90000, 3000);
    for (const bytes of [init, media]) {
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      let offset = 0;
      while (offset + 8 <= bytes.length) {
        const size = view.getUint32(offset, false);
        expect(size).toBeGreaterThanOrEqual(8);
        expect(offset + size).toBeLessThanOrEqual(bytes.length);
        offset += size;
      }
      expect(offset).toBe(bytes.length);
    }
  });

  it("tolerates malformed Annex-B without throwing", () => {
    expect(splitAnnexB(new Uint8Array())).toEqual([]);
    expect(splitAnnexB(new Uint8Array([0, 0, 2, 1, 2]))).toEqual([]);
    expect(naluType(new Uint8Array())).toBe(0);
  });
});

describe("shouldFallbackFromRtc", () => {
  it("falls back on transport and negotiation failures", () => {
    for (const code of ["unsupported", "timeout", "ice_failed", "bad_offer", "rtc_unavailable"]) {
      expect(shouldFallbackFromRtc(code)).toBe(true);
    }
    expect(shouldFallbackFromRtc("", "RTC connection failed")).toBe(true);
    expect(shouldFallbackFromRtc("error", "Failed to negotiate WebRTC session")).toBe(true);
    expect(shouldFallbackFromRtc()).toBe(true); // opaque local constructor failure
  });

  it("keeps business errors on the existing path", () => {
    const codes = [
      "permission", "capture_denied", "audio_unavailable", "mic_unavailable",
      "mic_insecure", "mic_unsupported", "revoked", "sharing_stopped",
      "superseded", "control_closed", "replaced", "mic_failed", "not_ready",
    ];
    for (const code of codes) {
      expect(shouldFallbackFromRtc(code, "rtc failed")).toBe(false);
    }
    expect(shouldFallbackFromRtc("error", "麦克风权限被拒绝")).toBe(false);
    expect(shouldFallbackFromRtc("", "屏幕共享已停止")).toBe(false);
    expect(shouldFallbackFromRtc("", "https required for microphone")).toBe(false);
  });
});
