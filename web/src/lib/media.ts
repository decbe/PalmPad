/** Media-lane frames, matching `palmpad_protocol::MediaFrame`. */

export const KIND_AUDIO_OPUS = 0x10;
export const KIND_VIDEO_H264 = 0x11;
export const KIND_MIC_PCM16 = 0x12;
/** `flags` bit 0 marks an H.264 IDR access unit. */
export const FLAG_VIDEO_KEYFRAME = 0x01;
export const MEDIA_HEADER_LEN = 15;
export const VIDEO_HEADER_LEN = 8;
export const MIC_PCM_FRAME_SAMPLES = 960;
export const MIC_PCM_FRAME_BYTES = MIC_PCM_FRAME_SAMPLES * 2;
export const MIC_PCM_MAX_BYTES = 4096;

export interface MediaFrame {
  kind: number;
  stream: number;
  seq: number;
  ptsMs: number;
  flags: number;
  payload: Uint8Array;
}

/**
 * Build a media frame (tests and future uplinks); the layout must stay
 * byte-identical to `palmpad_protocol::MediaFrame::encode`.
 */
export function encodeMediaFrame(
  kind: number,
  stream: number,
  seq: number,
  ptsMs: number,
  flags: number,
  payload: Uint8Array,
): Uint8Array {
  const frame = new Uint8Array(MEDIA_HEADER_LEN + payload.length);
  frame[0] = kind;
  frame[1] = stream;
  const view = new DataView(frame.buffer);
  view.setUint32(2, seq, false);
  view.setBigUint64(6, BigInt(Math.max(0, Math.round(ptsMs))), false);
  frame[14] = flags;
  frame.set(payload, MEDIA_HEADER_LEN);
  return frame;
}

export function decodeMediaFrame(frame: Uint8Array): MediaFrame {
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
    payload: frame.subarray(MEDIA_HEADER_LEN),
  };
}

/** Build a video payload: `width: u32 BE || height: u32 BE || Annex-B`. */
export function encodeVideoPayload(
  width: number,
  height: number,
  annexB: Uint8Array,
): Uint8Array {
  const payload = new Uint8Array(VIDEO_HEADER_LEN + annexB.length);
  const view = new DataView(payload.buffer);
  view.setUint32(0, width, false);
  view.setUint32(4, height, false);
  payload.set(annexB, VIDEO_HEADER_LEN);
  return payload;
}

export function decodeVideoPayload(
  frame: MediaFrame,
): { width: number; height: number; annexB: Uint8Array } {
  if (frame.kind !== KIND_VIDEO_H264) {
    throw new Error(`not a video frame: kind ${frame.kind}`);
  }
  if (frame.payload.length < VIDEO_HEADER_LEN) {
    throw new Error(`video payload too short: ${frame.payload.length}`);
  }
  const view = new DataView(
    frame.payload.buffer,
    frame.payload.byteOffset,
    frame.payload.byteLength,
  );
  return {
    width: view.getUint32(0, false),
    height: view.getUint32(4, false),
    annexB: frame.payload.subarray(VIDEO_HEADER_LEN),
  };
}

export function isVideoKeyframe(frame: MediaFrame): boolean {
  return frame.kind === KIND_VIDEO_H264 && (frame.flags & FLAG_VIDEO_KEYFRAME) !== 0;
}

export function micPayloadValid(payload: Uint8Array): boolean {
  return (
    payload.length > 0 &&
    payload.length <= MIC_PCM_MAX_BYTES &&
    payload.length % 2 === 0
  );
}

/** Media WebSocket URL next to `/ws/control`. */
export function mediaUrl(controlUrl: string): string {
  const url = new URL(controlUrl);
  url.pathname = url.pathname.replace(/\/ws\/control$/, "/ws/media");
  url.search = "";
  url.hash = "";
  return url.toString();
}
