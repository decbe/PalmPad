/**
 * Noise handshake (initiator side) for
 * `Noise_XX_25519_ChaChaPoly_BLAKE2s` and `Noise_IK_25519_ChaChaPoly_BLAKE2s`.
 *
 * Mirrors `palmpad-crypto::Handshake`; the cross-language test performs a real
 * handshake against the Rust server so the two implementations cannot drift
 * silently.
 */

import { x25519 } from "@noble/curves/ed25519";
import { blake2s } from "@noble/hashes/blake2";
import { hmac } from "@noble/hashes/hmac";
import { randomBytes } from "@noble/hashes/utils";
import { chacha20poly1305 } from "@noble/ciphers/chacha";

import { concat, isZero, utf8 } from "./bytes";

const PROTOCOL_XX = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PROTOCOL_IK = "Noise_IK_25519_ChaChaPoly_BLAKE2s";
const HASHLEN = 32;
const DHLEN = 32;
const TAGLEN = 16;

export type KeyPair = { secretKey: Uint8Array; publicKey: Uint8Array };

export function generateKeyPair(): KeyPair {
  const secretKey = randomBytes(32);
  return { secretKey, publicKey: x25519.getPublicKey(secretKey) };
}

function hash(...parts: Uint8Array[]): Uint8Array {
  return blake2s(concat(...parts), { dkLen: HASHLEN });
}

/** Noise HKDF; returns `[cipherKey, newChainingKey]`. */
function hkdf(
  chainingKey: Uint8Array,
  inputKey: Uint8Array,
): [Uint8Array, Uint8Array] {
  const tempKey = hmac(blake2s, chainingKey, inputKey);
  const first = hmac(blake2s, tempKey, new Uint8Array([1]));
  const second = hmac(blake2s, tempKey, concat(first, new Uint8Array([2])));
  return [second, first];
}

function nonceFor(counter: number): Uint8Array {
  const nonce = new Uint8Array(12);
  const view = new DataView(nonce.buffer);
  view.setUint32(4, counter >>> 0, true);
  view.setUint32(8, Math.floor(counter / 0x1_0000_0000), true);
  return nonce;
}

export class NoiseInitiator {
  private readonly pattern: "xx" | "ik";
  private readonly local: KeyPair;
  private readonly remoteStatic?: Uint8Array;
  private readonly prologue: Uint8Array;
  private fixedEphemeral?: KeyPair;

  private ephemeral?: KeyPair;
  private remoteEphemeral?: Uint8Array;
  private rs?: Uint8Array;

  private h: Uint8Array;
  private ck: Uint8Array;
  private k: Uint8Array | null = null;
  private n = 0;
  private done = false;

  constructor(
    pattern: "xx" | "ik",
    local: KeyPair,
    remoteStatic?: Uint8Array,
    options: { prologue?: Uint8Array; ephemeral?: KeyPair } = {},
  ) {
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
    if (pattern === "ik") this.mixHash(remoteStatic!); // pre-message: <- s
  }

  get finished(): boolean {
    return this.done;
  }

  get remoteStaticKey(): Uint8Array | undefined {
    return this.rs;
  }

  /** Test-only view of the transcript state. */
  debugState() {
    return { h: this.h.slice(), ck: this.ck.slice(), k: this.k?.slice(), n: this.n };
  }

  /** XX message 1: `-> e` plus an optional cleartext payload. */
  xxFirst(payload: Uint8Array = new Uint8Array(0)): Uint8Array {
    this.expect("xx");
    this.ephemeral = this.fixedEphemeral ?? generateKeyPair();
    this.mixHash(this.ephemeral.publicKey);
    const head = this.ephemeral.publicKey.slice();
    return concat(head, this.encryptWithHash(payload));
  }

  /** XX message 2: `<- e, ee, s, es` (plus an optional encrypted payload). */
  xxSecond(message: Uint8Array): void {
    this.expect("xx");
    if (message.length < DHLEN + DHLEN + TAGLEN) {
      throw new Error("XX message 2 is too short");
    }
    this.remoteEphemeral = message.subarray(0, DHLEN);
    this.mixHash(this.remoteEphemeral);
    this.mixKey(this.dh(this.ephemeral!.secretKey, this.remoteEphemeral));
    this.rs = this.decryptAndHash(
      message.subarray(DHLEN, DHLEN + DHLEN + TAGLEN),
    );
    // es = initiator ephemeral × responder static, not the `se` key.
    this.mixKey(this.dh(this.ephemeral!.secretKey, this.rs));
    this.decryptWithHash(message.subarray(DHLEN + DHLEN + TAGLEN));
  }

  /** XX message 3: `-> s, se` (plus an optional encrypted payload). */
  xxThird(payload: Uint8Array = new Uint8Array(0)): Uint8Array {
    this.expect("xx");
    const head = this.encryptAndHash(this.local.publicKey);
    this.mixKey(this.dh(this.local.secretKey, this.remoteEphemeral!));
    this.done = true;
    return concat(head, this.encryptWithHash(payload));
  }

  /** IK message 1: `-> e, es, s, ss`. */
  ikFirst(): Uint8Array {
    this.expect("ik");
    this.ephemeral = this.fixedEphemeral ?? generateKeyPair();
    this.mixHash(this.ephemeral.publicKey);
    this.mixKey(this.dh(this.ephemeral.secretKey, this.remoteStatic!));
    const payload = this.encryptAndHash(this.local.publicKey);
    this.mixKey(this.dh(this.local.secretKey, this.remoteStatic!));
    return concat(this.ephemeral.publicKey, payload, this.encryptWithHash(new Uint8Array(0)));
  }

  /** IK message 2: `<- e, ee, se`. */
  ikSecond(message: Uint8Array): void {
    this.expect("ik");
    if (message.length < DHLEN) {
      throw new Error("IK message 2 is too short");
    }
    this.remoteEphemeral = message.subarray(0, DHLEN);
    this.mixHash(this.remoteEphemeral);
    this.mixKey(this.dh(this.ephemeral!.secretKey, this.remoteEphemeral));
    // se = initiator static × responder ephemeral (the `<- e, ee, se` tail).
    this.mixKey(this.dh(this.local.secretKey, this.remoteEphemeral));
    this.done = true;
    this.decryptWithHash(message.subarray(DHLEN));
  }

  handshakeHash(): Uint8Array {
    if (!this.done) throw new Error("handshake is not finished");
    return this.h.slice();
  }

  /** Six digits derived from the transcript, identical to the Rust `sas()`. */
  sas(): string {
    const transcript = this.handshakeHash();
    const value =
      ((transcript[0] << 24) |
        (transcript[1] << 16) |
        (transcript[2] << 8) |
        transcript[3]) >>>
      0;
    return String(value % 1_000_000).padStart(6, "0");
  }

  private expect(pattern: "xx" | "ik"): void {
    if (this.pattern !== pattern) {
      throw new Error(`expected ${this.pattern} handshake, got ${pattern}`);
    }
  }

  private mixHash(data: Uint8Array): void {
    this.h = hash(this.h, data);
  }

  private mixKey(inputKey: Uint8Array): void {
    const [key, chainingKey] = hkdf(this.ck, inputKey);
    this.ck = chainingKey;
    this.k = key;
    this.n = 0;
  }

  private encryptAndHash(plaintext: Uint8Array): Uint8Array {
    if (!this.k) throw new Error("cipher key is not set");
    const ciphertext = chacha20poly1305(this.k, nonceFor(this.n), this.h).encrypt(
      plaintext,
    );
    this.n += 1;
    this.mixHash(ciphertext);
    return ciphertext;
  }

  /** EncryptAndHash, also used for cleartext payloads before a key exists. */
  private encryptWithHash(plaintext: Uint8Array): Uint8Array {
    if (!this.k) {
      this.mixHash(plaintext);
      return plaintext.slice();
    }
    return this.encryptAndHash(plaintext);
  }

  private decryptWithHash(ciphertext: Uint8Array): Uint8Array {
    if (!this.k) {
      this.mixHash(ciphertext);
      return ciphertext.slice();
    }
    return this.decryptAndHash(ciphertext);
  }

  private decryptAndHash(ciphertext: Uint8Array): Uint8Array {
    if (!this.k) throw new Error("cipher key is not set");
    const plaintext = chacha20poly1305(this.k, nonceFor(this.n), this.h).decrypt(
      ciphertext,
    );
    this.n += 1;
    this.mixHash(ciphertext);
    return plaintext;
  }

  private dh(secretKey: Uint8Array, publicKey: Uint8Array): Uint8Array {
    const shared = x25519.getSharedSecret(secretKey, publicKey);
    if (isZero(shared)) throw new Error("x25519 shared secret is all zero");
    return shared;
  }
}

function pad(name: Uint8Array): Uint8Array {
  const out = new Uint8Array(HASHLEN);
  out.set(name);
  return out;
}