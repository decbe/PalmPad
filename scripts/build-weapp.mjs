/**
 * Bundle the shared TypeScript core for the WeChat mini program.
 *
 * The DevTools project has no npm dependencies; this script runs on the Linux
 * host and writes a plain CommonJS file into the shared folder.
 */

import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { mkdirSync, statSync } from "node:fs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = dirname(here);
const require = createRequire(join(repo, "web", "package.json"));
const esbuild = require("esbuild");

const outfile = join(repo, "apps", "weapp", "miniprogram", "lib", "palmpad.js");
mkdirSync(dirname(outfile), { recursive: true });

await esbuild.build({
  entryPoints: [join(repo, "web", "src", "weapp", "index.ts")],
  outfile,
  bundle: true,
  format: "cjs",
  platform: "neutral",
  // Keep module-path comments stable regardless of the caller's cwd.
  absWorkingDir: repo,
  mainFields: ["main", "module"],
  target: "es2020",
  sourcemap: false,
  minify: false,
  legalComments: "none",
  charset: "utf8",
  define: {
    "process.env.NODE_ENV": '"production"',
  },
  logLevel: "info",
});

const size = statSync(outfile).size;
console.log(`weapp bundle: ${(size / 1024).toFixed(1)} KiB → ${outfile}`);
if (size > 2 * 1024 * 1024) {
  console.error("weapp bundle exceeds the 2 MiB main-package budget");
  process.exit(1);
}
