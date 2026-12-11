import { expect, it } from "vitest";
import { OpusDecoder } from "opus-decoder";

/**
 * Safari has no WebCodecs `AudioDecoder`, so `audio.ts` falls back to this
 * libopus WASM build. Decode a canonical 20 ms silence packet to prove the
 * package loads and produces the frame size the media lane sends.
 */
it("the WASM fallback decodes a 20 ms Opus packet", async () => {
  const decoder = new OpusDecoder({ sampleRate: 48_000, channels: 1 });
  await decoder.ready;
  const decoded = decoder.decodeFrame(new Uint8Array([0xf8, 0xff, 0xfe]));
  expect(decoded.sampleRate).toBe(48_000);
  expect(decoded.samplesDecoded).toBe(960);
  expect(decoded.channelData).toHaveLength(1);
  expect(decoded.channelData[0]).toHaveLength(960);
  decoder.free();
});
