/**
 * Deterministic check against the official Noise test vectors
 * (cacophony project, `Noise_XX_25519_ChaChaPoly_BLAKE2s`).
 *
 * The initiator is fed the reference second message and must recover the
 * responder static key. This isolates handshake primitives from the server's
 * random ephemerals.
 */

import { expect, it } from "vitest";
import { x25519 } from "@noble/curves/ed25519";

import { fromHex, hex, utf8 } from "../src/lib/bytes";
import { NoiseInitiator, type KeyPair } from "../src/lib/noise";

const VECTOR = {
  prologue: "4a6f686e2047616c74",
  initStatic: "e61ef9919cde45dd5f82166404bd08e38bceb5dfdfded0a34c8df7ed542214d1",
  initEphemeral: "893e28b9dc6ca8d611ab664754b8ceb7bac5117349a4439a6b0569da977c464a",
  respStatic: "4a3acbfdb163dec651dfa3194dece676d437029c62a408b4c5ea9114246e4893",
  msg1: "ca35def5ae56cec33dc2036731ab14896bc4c75dbb07a61f879f8e3afa4c79444c756477696720766f6e204d69736573",
  msg2:
    "95ebc60d2b1fa672c1f46a8aa265ef51bfe38e7ccb39ec5be34069f1448088437c365eb362a1c991b0557fe8a7fb187d99346765d93ec63db6c1b01504ebeec55a2298d2dbff80eff034d20595153f63a196a6cead1e11b2bb13e336fa13616dd3e8b0a070c882ed3f1a78c7c06c93",
  msg3:
    "46c3307de83b014258717d97781c1f50936d8b7d50c0722a1739654d10392d415b670c114f79b9a4f80541570f77ce88802efa4220cff733e7b5668ba38059ec904b4b8eef9448085faf51",
  msg1Payload: "4c756477696720766f6e204d69736573",
  msg3Payload: "462e20412e20486179656b",
  handshakeHash:
    "6c4c56cf71612f72d05ceb96c0155e6f4ea54a26b504c93de632a2db4a49d200",
};

function keyPair(secretHex: string): KeyPair {
  const secretKey = fromHex(secretHex);
  return { secretKey, publicKey: x25519.getPublicKey(secretKey) };
}

it("recovers the responder static key from the reference XX message", () => {
  const initiator = new NoiseInitiator("xx", keyPair(VECTOR.initStatic), undefined, {
    prologue: fromHex(VECTOR.prologue),
    ephemeral: keyPair(VECTOR.initEphemeral),
  });

  const first = initiator.xxFirst(fromHex(VECTOR.msg1Payload));
  expect(hex(first)).toBe(VECTOR.msg1);

  initiator.xxSecond(fromHex(VECTOR.msg2));
  expect(hex(initiator.remoteStaticKey!)).toBe(
    hex(x25519.getPublicKey(fromHex(VECTOR.respStatic))),
  );

  const third = initiator.xxThird(fromHex(VECTOR.msg3Payload));
  expect(hex(third)).toBe(VECTOR.msg3);
  expect(hex(initiator.handshakeHash())).toBe(VECTOR.handshakeHash);
  expect(utf8("sanity").length).toBe(6);
});