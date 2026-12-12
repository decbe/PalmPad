/**
 * Bundle the shared TypeScript core for the WeChat mini program.
 *
 * The DevTools project has no npm dependencies; this script runs on the Linux
 * host and writes a plain CommonJS file into the shared folder.
 */

import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { mkdirSync, readFileSync, statSync } from "node:fs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = dirname(here);
const require = createRequire(join(repo, "web", "package.json"));
const esbuild = require("esbuild");

const outfile = join(repo, "apps", "weapp", "miniprogram", "lib", "palmpad.js");
mkdirSync(dirname(outfile), { recursive: true });

/**
 * WeChat DevTools transpiles `a ** b` to `Math.pow(a, b)`, which throws for
 * BigInt operands. @noble/curves only uses BigInt exponentiation to derive
 * two X25519 range constants at module load, so replace those expressions
 * with their exact values. The `check-weapp-bundle` script rejects a
 * regression here.
 */
function bigintPowPatch() {
  const replacements = [
    [/BigInt\(8\) \* _2n \*\* BigInt\(251\) - _1n/g, 'BigInt("0x3fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")'],
    [/BigInt\(4\) \* _2n \*\* BigInt\(445\) - _1n/g, 'BigInt("0x7fffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff")'],
    [/_2n \*\* BigInt\(254\)/g, 'BigInt("0x4000000000000000000000000000000000000000000000000000000000000000")'],
    [/_2n \*\* BigInt\(447\)/g, 'BigInt("0x8000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000")'],
  ];
  return {
    name: "wechat-bigint-pow",
    setup(build) {
      build.onLoad({ filter: /[\\/]@noble[\\/]curves[\\/].*montgomery\.js$/ }, (args) => {
        let source = readFileSync(args.path, "utf8");
        for (const [pattern, value] of replacements) {
          source = source.replace(pattern, value);
        }
        if (/\*\*\s*BigInt|_n\s*\*\*/.test(source)) {
          throw new Error(
            `unpatched BigInt exponentiation in ${args.path}; update the wechat-bigint-pow plugin`,
          );
        }
        return { contents: source, loader: "js", resolveDir: dirname(args.path) };
      });
    },
  };
}

await esbuild.build({
  entryPoints: [join(repo, "web", "src", "weapp", "index.ts")],
  outfile,
  bundle: true,
  format: "cjs",
  platform: "neutral",
  // Keep module-path comments stable regardless of the caller's cwd.
  absWorkingDir: repo,
  mainFields: ["main", "module"],
  plugins: [bigintPowPatch()],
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
