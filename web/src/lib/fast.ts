/** 10-byte fast pointer frame, matching `palmpad-protocol::FastPointer`. */

export const KIND_FAST_POINTER = 0x01;
export const FAST_POINTER_LEN = 10;

function clamp16(value: number): number {
  const rounded = Math.round(value);
  return Math.max(-32768, Math.min(32767, rounded));
}

export function encodePointer(
  seq: number,
  dx: number,
  dy: number,
  buttons = 0,
  mods = 0,
): Uint8Array {
  const out = new Uint8Array(FAST_POINTER_LEN);
  const view = new DataView(out.buffer);
  out[0] = KIND_FAST_POINTER;
  view.setUint32(1, seq >>> 0, false);
  view.setInt16(5, clamp16(dx), false);
  view.setInt16(7, clamp16(dy), false);
  out[9] = (buttons & 0x07) | ((mods & 0x0f) << 3);
  return out;
}