/**
 * Generate the mini-program icon PNGs from the PWA's inline SVG paths.
 *
 * WeChat's `<image>` cannot recolor inline SVG the way the PWA's
 * `stroke="currentColor"` does, and SVG support is inconsistent on devices.
 * This script rasterizes each icon at 96x96 in the exact PWA palette variants
 * (light/dark × ink/ink-2/muted/accent/white) and writes PNGs under
 * apps/weapp/miniprogram/assets/icons.
 *
 * Run on the Linux host: node scripts/build-weapp-icons.mjs
 */

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = dirname(here);
const outDir = join(repo, "apps", "weapp", "miniprogram", "assets", "icons");
const consoleIcon = join(repo, "apps", "weapp", "assets", "app-icon.png");

const PALETTE = {
  ink: { light: "#1d1d1f", dark: "#f5f5f7" },
  ink2: { light: "#48484a", dark: "#c7c7cc" },
  muted: { light: "#6e6e73", dark: "#8e8e93" },
  accent: { light: "#c2410c", dark: "#ffb340" },
  white: { light: "#ffffff", dark: "#ffffff" },
};

/** PWA inline SVG geometry. `variants` lists the colors each icon uses. */
const ICONS = {
  "chevron-down": {
    width: 2.2,
    variants: ["muted"],
    body: '<path d="m6 9 6 6 6-6"/>',
  },
  "chevron-right": {
    width: 2,
    variants: ["muted"],
    body: '<path d="m9 18 6-6-6-6"/>',
  },
  "chevron-left": {
    width: 2,
    variants: ["ink2"],
    body: '<path d="m15 18-6-6 6-6"/>',
  },
  "volume-on": {
    width: 1.8,
    variants: ["ink2", "accent"],
    body:
      '<path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z"/>' +
      '<path d="M15.2 9.2a4 4 0 0 1 0 5.6M18 6.6a7.6 7.6 0 0 1 0 10.8"/>',
  },
  "volume-off": {
    width: 1.8,
    variants: ["ink2", "accent"],
    body:
      '<path d="M11 5.5 6.8 9H4a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h2.8L11 18.5a.7.7 0 0 0 1.1-.55v-11.9A.7.7 0 0 0 11 5.5Z"/>' +
      '<path d="m16 9.5 5 5M21 9.5l-5 5"/>',
  },
  apps: {
    width: 1.8,
    variants: ["ink2"],
    body:
      '<rect x="4" y="4" width="5.4" height="5.4" rx="1.6"/>' +
      '<rect x="14.6" y="4" width="5.4" height="5.4" rx="1.6"/>' +
      '<rect x="4" y="14.6" width="5.4" height="5.4" rx="1.6"/>' +
      '<rect x="14.6" y="14.6" width="5.4" height="5.4" rx="1.6"/>',
  },
  computer: {
    width: 1.8,
    variants: ["ink2"],
    body:
      '<rect x="3" y="4" width="18" height="12" rx="2"/>' +
      '<path d="M8 20h8M12 16v4"/>',
  },
  shield: {
    width: 1.8,
    variants: ["ink2"],
    body:
      '<path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z"/>' +
      '<path d="m9 12 2 2 4-4"/>',
  },
  hand: {
    width: 1.8,
    variants: ["ink2", "white"],
    body:
      '<path d="M18 11V6a2 2 0 0 0-4 0v5"/>' +
      '<path d="M14 10V4a2 2 0 0 0-4 0v7"/>' +
      '<path d="M10 10.5V6a2 2 0 0 0-4 0v8"/>' +
      '<path d="M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.86-5.99-2.34l-3.6-3.6a2 2 0 0 1 2.83-2.82L7 15"/>',
  },
  backspace: {
    width: 1.8,
    variants: ["ink2", "ink"],
    body:
      '<path d="M20 6H9.8a2 2 0 0 0-1.5.7l-3.6 4.6a1 1 0 0 0 0 1.4l3.6 4.6a2 2 0 0 0 1.5.7H20a1.5 1.5 0 0 0 1.5-1.5v-9A1.5 1.5 0 0 0 20 6Z"/>' +
      '<path d="m12.6 9.8 4.4 4.4M17 9.8l-4.4 4.4"/>',
  },
  enter: {
    width: 1.8,
    variants: ["ink2"],
    body: '<path d="M20 5v7.5a3 3 0 0 1-3 3H5"/><path d="m9 11.5-4 4 4 4"/>',
  },
  x: {
    width: 2,
    variants: ["muted", "ink2"],
    body: '<path d="M18 6 6 18M6 6l12 12"/>',
  },
  plus: {
    width: 1.9,
    variants: ["ink2", "accent"],
    body: '<path d="M12 5v14M5 12h14"/>',
  },
  send: {
    width: 2.2,
    variants: ["white"],
    body: '<path d="M12 19V5M5.5 11.5 12 5l6.5 6.5"/>',
  },
  keyboard: {
    width: 1.8,
    variants: ["ink2", "accent"],
    body:
      '<rect x="2.5" y="6" width="19" height="12" rx="2.6"/>' +
      '<path d="M6 10h.01M10 10h.01M14 10h.01M18 10h.01M6 13.5h.01M10 13.5h.01M14 13.5h.01M18 13.5h.01M8 16.4h8"/>',
  },
  mic: {
    width: 1.8,
    variants: ["ink2", "accent"],
    body:
      '<rect x="9" y="3" width="6" height="11" rx="3"/>' +
      '<path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>',
  },
  clock: {
    width: 1.8,
    variants: ["ink2"],
    body:
      '<path d="M3 12a9 9 0 1 0 3-6.7"/><path d="M3 4v5h5"/>' +
      '<path d="M12 8v4.5l3 1.8"/>',
  },
  field: {
    width: 1.8,
    variants: ["ink2"],
    body:
      '<rect x="3" y="5" width="18" height="14" rx="2"/>' +
      '<path d="M7 9h10M7 13h6"/>',
  },
  bolt: {
    width: 1.8,
    variants: ["ink2", "accent"],
    body: '<path d="M13 2 4 14h6l-1 8 9-12h-6l1-8Z"/>',
  },
  refresh: {
    width: 2,
    variants: ["ink2"],
    body: '<path d="M21 12a9 9 0 1 1-3.2-6.9"/><path d="M21 3v6h-6"/>',
  },
};

function iconSvg(body, color, strokeWidth) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 24 24" fill="none" stroke="${color}" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
}

rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });
const temp = mkdtempSync(join(tmpdir(), "palmpad-icons-"));
const rasterizer = join(here, "svg2png.py");

/** librsvg renders the PWA geometry exactly into a transparent PNG. */
function rasterize(svgPath, pngPath, size) {
  execFileSync("python3", [rasterizer, svgPath, pngPath, String(size), String(size)]);
  const bounds = execFileSync("convert", [pngPath, "-trim", "-format", "%wx%h", "info:"], {
    encoding: "utf8",
  });
  const [width, height] = bounds.split("x").map(Number);
  if (!(width >= 10 && height >= 10)) {
    throw new Error(`${pngPath}: empty or clipped raster (${bounds})`);
  }
}

let count = 0;
for (const [name, icon] of Object.entries(ICONS)) {
  for (const palette of icon.variants) {
    const colors = PALETTE[palette];
    const themes = palette === "white" ? ["light"] : ["light", "dark"];
    for (const theme of themes) {
      const svg = iconSvg(icon.body, colors[theme], icon.width);
      const svgPath = join(temp, `${name}.svg`);
      writeFileSync(svgPath, svg);
      const suffix = palette === "white" ? "white" : `${palette}-${theme}`;
      rasterize(svgPath, join(outDir, `${name}-${suffix}.png`), 96);
      count += 1;
    }
  }
}

// The brand mark is not redrawn: copy the official PNG launcher icon already
// used by the web PWA and the iOS shell (identical 1024px design).
copyFileSync(
  join(repo, "web", "public", "apple-touch-icon.png"),
  join(outDir, "brand-logo.png"),
);
// The 1024px iOS/Android launcher PNG is what the WeChat console wants for
// the mini-program icon; keep it out of the 2 MiB package.
mkdirSync(dirname(consoleIcon), { recursive: true });
copyFileSync(join(repo, "apps", "mobile", "app-icon.png"), consoleIcon);
count += 2;

rmSync(temp, { recursive: true, force: true });
console.log(`weapp icons: ${count} PNGs → ${outDir}`);
