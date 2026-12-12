/**
 * Sanity-check the generated mini-program bundle before opening DevTools.
 */

import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { readFileSync, statSync } from "node:fs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = dirname(here);
const file = join(repo, "apps", "weapp", "miniprogram", "lib", "palmpad.js");

const size = statSync(file).size;
if (size > 2 * 1024 * 1024) {
  throw new Error(`bundle is ${(size / 1024 / 1024).toFixed(2)} MiB, over the 2 MiB main package`);
}

const source = readFileSync(file, "utf8");
for (const forbidden of ['require("node:', "require('node:", "Buffer.from(", "process.env."]) {
  if (source.includes(forbidden)) {
    throw new Error(`bundle contains a Node-only reference: ${forbidden}`);
  }
}

// DevTools transpiles `**` to Math.pow, which throws for BigInt operands.
// build-weapp.mjs replaces @noble/curves' X25519 range constants; catch any
// new BigInt exponentiation before it reaches a phone.
if (/\*\*\s*(?:BigInt\(|_[0-9]+n\b)/.test(source)) {
  throw new Error("bundle contains BigInt exponentiation (DevTools rewrites `**` to Math.pow)");
}

const require = createRequire(join(repo, "web", "package.json"));
const bundle = require(file);
for (const name of ["MiniSession", "parsePairing", "discover", "TouchpadTracker", "PCM_CODEC"]) {
  if (!(name in bundle)) throw new Error(`bundle is missing export ${name}`);
}

console.log(`weapp bundle OK: ${(size / 1024).toFixed(1)} KiB, exports ${Object.keys(bundle).length} symbols`);
