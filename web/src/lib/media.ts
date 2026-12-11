/** Media-lane frames, matching `palmpad_protocol::MediaFrame`. */

export const KIND_AUDIO_OPUS = 0x10;
export const MEDIA_HEADER_LEN = 15;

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

/** Media WebSocket URL next to `/ws/control`. */
export function mediaUrl(controlUrl: string): string {
  return controlUrl.replace(/\/ws\/control$/, "/ws/media");
}
