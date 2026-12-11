/**
 * Directional lane cipher, matching `palmpad-crypto::LaneCipher`:
 * `seq (8, BE) || nonce (24) || ciphertext+tag`, XChaCha20-Poly1305 with the
 * sequence number as AAD. Keys are HKDF-SHA256 over the Noise transcript.
 */

import { xchacha20poly1305 } from "@noble/ciphers/chacha";
import { hkdf } from "@noble/hashes/hkdf";
import { sha256 } from "@noble/hashes/sha256";
import { randomBytes } from "@noble/hashes/utils";

import { concat, utf8 } from "./bytes";

export type Direction = "i2r" | "r2i";

const SEQ_LEN = 8;
const NONCE_LEN = 24;

export class LaneCipher {
  private readonly key: Uint8Array;
  private txSeq = 0n;
  private rxSeq = 0n;

  constructor(handshakeHash: Uint8Array, label: string, direction: Direction) {
    this.key = hkdf(
      sha256,
      handshakeHash,
      utf8("palmpad-noise-v1"),
      utf8(`${label}/${direction}`),
      32,
    );
  }

  static forPeer(
    handshakeHash: Uint8Array,
    label: string,
    outgoing: Direction,
  ): { tx: LaneCipher; rx: LaneCipher } {
    const incoming: Direction = outgoing === "i2r" ? "r2i" : "i2r";
    return {
      tx: new LaneCipher(handshakeHash, label, outgoing),
      rx: new LaneCipher(handshakeHash, label, incoming),
    };
  }

  seal(plaintext: Uint8Array): Uint8Array {
    const seq = seqBytes(this.txSeq);
    const nonce = randomBytes(NONCE_LEN);
    const ciphertext = xchacha20poly1305(this.key, nonce, seq).encrypt(
      plaintext,
    );
    this.txSeq += 1n;
    return concat(seq, nonce, ciphertext);
  }

  open(frame: Uint8Array): Uint8Array {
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
      ciphertext,
    );
    this.rxSeq += 1n;
    return plaintext;
  }
}

function seqBytes(seq: bigint): Uint8Array {
  const out = new Uint8Array(SEQ_LEN);
  const view = new DataView(out.buffer);
  view.setBigUint64(0, seq, false);
  return out;
}

function readSeq(bytes: Uint8Array): bigint {
  const view = new DataView(bytes.buffer, bytes.byteOffset, SEQ_LEN);
  return view.getBigUint64(0, false);
}