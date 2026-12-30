#!/usr/bin/env bash
# Regenerate every PalmPad icon from brand/icon-512.png (transparent round
# master; iOS tiles are filled with --ios-color, Android adaptive icons sit
# on the dark tile in values/ic_launcher_background.xml).
#
# Desktop keeps the five files Tauri's bundler references; the mobile shell
# gets the full Android/iOS/Windows Store set, and the PWA gets favicons.
# The GPUI console embeds assets/brand-mark-192.png directly (see
# ui/components.rs brand_mark) — rerun the python step below after regenerating.
# Run from anywhere: the script resolves the workspace root itself.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source_png="$root/brand/icon-512.png"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

[ -f "$source_png" ] || { echo "missing $source_png" >&2; exit 1; }
command -v npx >/dev/null || { echo "npx is required" >&2; exit 1; }
command -v magick >/dev/null || { echo "ImageMagick (magick) is required" >&2; exit 1; }
command -v python3 >/dev/null || { echo "python3 is required" >&2; exit 1; }

# The Tauri CLI is installed in the desktop app.
cli_dir="$root/apps/desktop"
[ -x "$cli_dir/node_modules/.bin/tauri" ] || {
  echo "run 'npm install' in $cli_dir first" >&2
  exit 1
}

# Desktop: generate the full set in a temp dir and keep only the five files
# tauri.conf.json references, so no unrelated platform folders land there.
(
  cd "$cli_dir"
  npx tauri icon "$source_png" --ios-color "#0F1629" --output "$tmp/desktop"
)
mkdir -p "$root/apps/desktop/src-tauri/icons"
for icon in 32x32.png 128x128.png 128x128@2x.png icon.icns icon.ico; do
  cp "$tmp/desktop/$icon" "$root/apps/desktop/src-tauri/icons/$icon"
done

# Mobile: full platform set. Run from the mobile app so Tauri writes Android
# launcher icons into gen/android/app/src/main/res and the rest next to its
# tauri.conf.json.
mobile_cli="$root/apps/mobile/node_modules/.bin/tauri"
[ -x "$mobile_cli" ] || mobile_cli="$cli_dir/node_modules/.bin/tauri"
(
  cd "$root/apps/mobile"
  "$mobile_cli" icon "$source_png" --ios-color "#0F1629"
)
cp "$source_png" "$root/apps/mobile/app-icon.png"

# Tauri writes Android launcher icons straight into the generated Gradle
# project, so mirror them back into the icon source set to keep both in sync.
gen_res="$root/apps/mobile/src-tauri/gen/android/app/src/main/res"
if [ -d "$gen_res" ]; then
  for dir in "$gen_res"/mipmap-*; do
    [ -d "$dir" ] || continue
    rm -rf "$root/apps/mobile/src-tauri/icons/android/$(basename "$dir")"
    cp -r "$dir" "$root/apps/mobile/src-tauri/icons/android/"
  done
  mkdir -p "$root/apps/mobile/src-tauri/icons/android/values"
  cp "$gen_res/values/ic_launcher_background.xml" \
    "$root/apps/mobile/src-tauri/icons/android/values/ic_launcher_background.xml"
fi

# Android adaptive icons sit on the dark tile rather than the default white.
for bg in \
  "$root/apps/mobile/src-tauri/icons/android/values/ic_launcher_background.xml" \
  "$root/apps/mobile/src-tauri/gen/android/app/src/main/res/values/ic_launcher_background.xml"; do
  [ -f "$bg" ] && perl -pi -e 's{#FFFFFF}{#0F1629}g' "$bg"
done

# Web: favicon.svg (compressed quantized embed), the raster sizes browsers
# ask for, and the PWA setup-page mark.
mkdir -p "$root/web/public"
python3 - "$source_png" "$root/web/public" <<'PYEOF'
import base64, os, sys
from PIL import Image

source, out_dir = sys.argv[1], sys.argv[2]
src = Image.open(source).convert("RGBA")
src.resize((32, 32), Image.LANCZOS).save(f"{out_dir}/favicon-32.png", optimize=True)
src.resize((192, 192), Image.LANCZOS).save(f"{out_dir}/brand-mark.png", optimize=True)
bg = Image.new("RGBA", (512, 512), (15, 22, 41, 255))
bg.alpha_composite(src.resize((512, 512), Image.LANCZOS))
bg.convert("RGB").resize((180, 180), Image.LANCZOS).save(f"{out_dir}/apple-touch-icon.png", optimize=True)
q = src.resize((256, 256), Image.LANCZOS).quantize(
    colors=256, method=Image.FASTOCTREE, dither=Image.FLOYDSTEINBERG
)
q.save("/tmp/favicon-256-q.png", optimize=True)
data = base64.b64encode(open("/tmp/favicon-256-q.png", "rb").read()).decode()
svg = (
    '<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" '
    'viewBox="0 0 256 256" role="img" aria-label="PalmPad">\n'
    f'  <image width="256" height="256" href="data:image/png;base64,{data}"/>\n'
    '</svg>\n'
)
open(f"{out_dir}/favicon.svg", "w").write(svg)
os.remove("/tmp/favicon-256-q.png")
PYEOF

# GPUI console: embedded mark next to components.rs.
magick "$source_png" -resize 192x192 "$root/crates/palmpad-desktop/assets/brand-mark-192.png"

echo "icons written:"
echo "  desktop  $root/apps/desktop/src-tauri/icons"
echo "  mobile   $root/apps/mobile/src-tauri/icons"
echo "  web      $root/web/public"
echo "  gpui     $root/crates/palmpad-desktop/assets/brand-mark-192.png"
