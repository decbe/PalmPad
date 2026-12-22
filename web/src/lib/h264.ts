/**
 * Minimal H.264 Annex-B helpers for the WebSocket video fallback.
 *
 * No new dependency: the browser's decoder takes either an `avcC` description
 * (WebCodecs) or an fMP4 init segment (MSE). Both are built from the SPS/PPS
 * carried with every IDR produced by the host encoder.
 */

export interface AnnexBPayload {
  width: number;
  height: number;
  nalus: Uint8Array[];
}

/** Split an Annex-B access unit on 3- or 4-byte start codes. */
export function splitAnnexB(data: Uint8Array): Uint8Array[] {
  const units: Uint8Array[] = [];
  let start = -1;
  for (let i = 0; i + 2 < data.length; i++) {
    const isThree = data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1;
    const isFour =
      data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 0 && i + 3 < data.length && data[i + 3] === 1;
    if (!isThree && !isFour) continue;
    if (start >= 0 && i > start) units.push(data.subarray(start, i));
    start = i + (isFour ? 4 : 3);
    i = start - 1;
  }
  if (start >= 0 && start < data.length) units.push(data.subarray(start));
  return units;
}

export function naluType(nalu: Uint8Array): number {
  return nalu.length > 0 ? nalu[0] & 0x1f : 0;
}

/** Convert Annex-B NAL units to AVCC (4-byte length prefixes). */
export function toAvcc(nalus: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const nalu of nalus) total += 4 + nalu.length;
  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  let offset = 0;
  for (const nalu of nalus) {
    view.setUint32(offset, nalu.length, false);
    offset += 4;
    out.set(nalu, offset);
    offset += nalu.length;
  }
  return out;
}

/** `avcC` decoder description built from SPS/PPS NAL units (without start code). */
export function avcCDecoderDescription(sps: Uint8Array, pps: Uint8Array): Uint8Array {
  const out = new Uint8Array(6 + 2 + sps.length + 1 + 2 + pps.length);
  let offset = 0;
  out[offset++] = 1; // configurationVersion
  out[offset++] = sps[1] ?? 0x42; // AVCProfileIndication
  out[offset++] = sps[2] ?? 0xc0; // profile_compatibility
  out[offset++] = sps[3] ?? 0x1f; // AVCLevelIndication
  out[offset++] = 0xff; // 6 reserved bits (all 1) + lengthSizeMinusOne = 3
  out[offset++] = 0xe1; // 3 bits reserved + numOfSequenceParameterSets = 1
  out[offset++] = (sps.length >> 8) & 0xff;
  out[offset++] = sps.length & 0xff;
  out.set(sps, offset);
  offset += sps.length;
  out[offset++] = 1; // numOfPictureParameterSets
  out[offset++] = (pps.length >> 8) & 0xff;
  out[offset++] = pps.length & 0xff;
  out.set(pps, offset);
  return out;
}

/** Parse `avc1.xxxxxx` from an SPS NAL (profile/compat/level bytes). */
export function avc1CodecFromSps(sps: Uint8Array): string {
  const p = sps[1] ?? 0x42;
  const c = sps[2] ?? 0xc0;
  const l = sps[3] ?? 0x1f;
  return `avc1.${p.toString(16).padStart(2, "0")}${c.toString(16).padStart(2, "0")}${l
    .toString(16)
    .padStart(2, "0")}`;
}

export function extractParameterSets(nalus: Uint8Array[]): {
  sps?: Uint8Array;
  pps?: Uint8Array;
} {
  let sps: Uint8Array | undefined;
  let pps: Uint8Array | undefined;
  for (const nalu of nalus) {
    if (naluType(nalu) === 7 && nalu.length >= 4) sps = nalu;
    if (naluType(nalu) === 8 && nalu.length >= 2) pps = nalu;
  }
  return { sps, pps };
}

function ftyp(): Uint8Array {
  return box("ftyp", concat([
    new Uint8Array([0x69, 0x73, 0x6f, 0x6d]), // major brand: isom
    new Uint8Array([0, 0, 2, 0]), // minor version
    new Uint8Array([0x69, 0x73, 0x6f, 0x6d, 0x69, 0x73, 0x6f, 0x32, 0x61, 0x76, 0x63, 0x31, 0x6d, 0x70, 0x34, 0x31]),
  ]));
}

function box(type: string, payload: Uint8Array): Uint8Array {
  const out = new Uint8Array(8 + payload.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, 8 + payload.length, false);
  for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
  out.set(payload, 8);
  return out;
}

function fullBox(type: string, version: number, flags: number, payload: Uint8Array): Uint8Array {
  const head = new Uint8Array(4);
  const view = new DataView(head.buffer);
  view.setUint8(0, version);
  view.setUint16(1, flags >> 8, false);
  view.setUint8(3, flags & 0xff);
  return box(type, concat([head, payload]));
}

function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function u32(value: number): Uint8Array {
  const out = new Uint8Array(4);
  new DataView(out.buffer).setUint32(0, value >>> 0, false);
  return out;
}

function u16(value: number): Uint8Array {
  const out = new Uint8Array(2);
  new DataView(out.buffer).setUint16(0, value & 0xffff, false);
  return out;
}

function u64(value: number): Uint8Array {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigUint64(0, BigInt(Math.max(0, Math.round(value))), false);
  return out;
}

/** ISO-BMFF 3x3 transformation matrix: 9 packed u32 = 36 bytes. */
const UNITY_MATRIX = (() => {
  const out = new Uint8Array(36);
  const view = new DataView(out.buffer);
  view.setUint32(0, 0x00010000, false);
  view.setUint32(4, 0, false);
  view.setUint32(8, 0, false);
  view.setUint32(12, 0, false);
  view.setUint32(16, 0x00010000, false);
  view.setUint32(20, 0, false);
  view.setUint32(24, 0, false);
  view.setUint32(28, 0, false);
  view.setUint32(32, 0x40000000, false);
  return out;
})();

const TIMESCALE = 90_000;

/**
 * Minimal ISO-BMFF fMP4 init segment for an H.264 track. The returned bytes
 * contain ftyp + moov (with mvex/trex so the following media segments are
 * fragmented) and no sample tables. `avcC` is the decoder description from
 * `avcCDecoderDescription`.
 */
export function fmp4InitSegment(avcC: Uint8Array, width: number, height: number): Uint8Array {
  const mvhd = fullBox("mvhd", 0, 0, concat([
    u32(0), u32(0), u32(1000), u32(0), // creation, modification, timescale, duration
    u32(0x00010000), u16(0x0100), u16(0), // rate, volume, reserved
    new Uint8Array(8), UNITY_MATRIX, new Uint8Array(24), u32(2),
  ]));

  // VisualSampleEntry: 78 bytes of fields followed by the avcC box.
  const sampleEntry = concat([
    new Uint8Array(6), u16(1), // reserved + data_reference_index
    u16(0), u16(0), new Uint8Array(12), // pre_defined, reserved, pre_defined[3]
    u16(width), u16(height),
    u32(0x00480000), u32(0x00480000), // 72 dpi
    u32(0), u16(1), // reserved, frame_count
    new Uint8Array(32), // compressorname
    u16(0x0018), u16(0xffff), // depth, pre_defined (-1)
    box("avcC", avcC),
  ]);
  const stsd = fullBox("stsd", 0, 0, concat([
    u32(1),
    (() => {
      const out = new Uint8Array(8 + sampleEntry.length);
      const view = new DataView(out.buffer);
      view.setUint32(0, 8 + sampleEntry.length, false);
      out.set([0x61, 0x76, 0x63, 0x31], 4); // avc1
      out.set(sampleEntry, 8);
      return out;
    })(),
  ]));
  const stbl = box("stbl", concat([
    stsd,
    fullBox("stts", 0, 0, u32(0)),
    fullBox("stsc", 0, 0, u32(0)),
    fullBox("stsz", 0, 0, concat([u32(0), u32(0)])),
    fullBox("stco", 0, 0, u32(0)),
  ]));
  const dref = fullBox("dref", 0, 0, concat([
    u32(1),
    fullBox("url ", 0, 1, new Uint8Array(0)), // self-contained
  ]));
  const minf = box("minf", concat([
    fullBox("vmhd", 0, 1, concat([u16(0), u16(0), u16(0), u16(0)])),
    box("dinf", dref),
    stbl,
  ]));
  const mdhd = fullBox("mdhd", 0, 0, concat([
    u32(0), u32(0), u32(TIMESCALE), u32(0), u16(0x55c4), u16(0),
  ]));
  const hdlr = fullBox("hdlr", 0, 0, concat([
    u32(0), new Uint8Array([0x76, 0x69, 0x64, 0x65]), new Uint8Array(12),
    new TextEncoder().encode("VideoHandler\0"),
  ]));
  const mdia = box("mdia", concat([mdhd, hdlr, minf]));
  const tkhd = fullBox("tkhd", 0, 3, concat([
    u32(0), u32(0), u32(1), u32(0), u32(0), new Uint8Array(8),
    u16(0), u16(0), u16(0), u16(0), UNITY_MATRIX,
    u32((width & 0xffff) << 16), u32((height & 0xffff) << 16),
  ]));
  const trex = fullBox("trex", 0, 0, concat([
    u32(1), u32(1), u32(0), u32(0), u32(0),
  ]));
  const moov = box("moov", concat([mvhd, box("trak", concat([tkhd, mdia])), box("mvex", trex)]));
  return concat([ftyp(), moov]);
}

/** A media segment carrying one AVCC access unit as a single sample. */
export function fmp4MediaSegment(
  avcc: Uint8Array,
  dts: number,
  duration: number,
  sequence = 1,
  keyframe = true,
): Uint8Array {
  const mfhd = fullBox("mfhd", 0, 0, u32(sequence));
  const tfhd = fullBox("tfhd", 0, 0x020000, u32(1)); // default-base-is-moof
  const tfdt = fullBox("tfdt", 1, 0, u64(dts)); // version 1: 64-bit baseMediaDecodeTime
  // trun flags: data-offset-present (0x1) | sample-duration-present (0x100)
  // | sample-size-present (0x200) | sample-flags-present (0x400). data_offset
  // is relative to the moof start; it points at the mdat payload, i.e.
  // moof.size + 8 (the mdat box header). Sample flags mirror the H.264 frame
  // type: an IDR is a sync sample, a P slice depends on earlier frames and is
  // non-sync (MSE demuxers use this to decide whether a new range can start).
  // Build a placeholder trun first, then patch data_offset once the real moof
  // length is known so a layout change cannot make the value drift.
  const sampleFlags = keyframe ? 0x02000000 : 0x01010000;
  const trun = fullBox("trun", 0, 0x000701, concat([
    u32(1), u32(0), u32(Math.max(1, duration)), u32(avcc.length), u32(sampleFlags),
  ]));
  // trun payload layout: sampleCount(4) + dataOffset(4) + duration(4) +
  // size(4) + sampleFlags(4). dataOffset is the second u32 inside the payload.
  const trafPayload = concat([tfhd, tfdt, trun]);
  const traf = box("traf", trafPayload);
  const moof = box("moof", concat([mfhd, traf]));
  const dataOffset = moof.length + 8;
  const trunStart = 8 + mfhd.length + 8 + tfhd.length + tfdt.length;
  new DataView(moof.buffer, moof.byteOffset).setUint32(
    trunStart + 8 + 4 + 4, // trun box header + full-box header + sampleCount
    dataOffset,
    false,
  );
  return concat([moof, box("mdat", avcc)]);
}
