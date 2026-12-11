#!/usr/bin/env bash
# Regenerate every PalmPad icon from brand/palmpad.svg.
#
# Desktop keeps the five files Tauri's bundler references; the mobile shell
# gets the full Android/iOS/Windows Store set, and the PWA gets favicons.
# Run from anywhere: the script resolves the workspace root itself.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source_svg="$root/brand/palmpad.svg"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

[ -f "$source_svg" ] || { echo "missing $source_svg" >&2; exit 1; }
command -v npx >/dev/null || { echo "npx is required" >&2; exit 1; }
command -v magick >/dev/null || { echo "ImageMagick (magick) is required" >&2; exit 1; }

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
  npx tauri icon "$source_svg" --output "$tmp/desktop"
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
  "$mobile_cli" icon "$source_svg"
)
mkdir -p "$root/apps/mobile"
(
  cd "$cli_dir"
  npx tauri icon "$source_svg" --output "$tmp/master" --png 1024
)
cp "$tmp/master/1024x1024.png" "$root/apps/mobile/app-icon.png"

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

# Android adaptive icons sit on a dark tile rather than the default white.
for bg in \
  "$root/apps/mobile/src-tauri/icons/android/values/ic_launcher_background.xml" \
  "$root/apps/mobile/src-tauri/gen/android/app/src/main/res/values/ic_launcher_background.xml"; do
  [ -f "$bg" ] && perl -pi -e 's{#FFFFFF}{#0B1220}g' "$bg"
done

# Web: SVG favicon plus the two raster sizes browsers ask for.
mkdir -p "$root/web/public"
cp "$source_svg" "$root/web/public/favicon.svg"
cp "$tmp/desktop/32x32.png" "$root/web/public/favicon-32.png"
magick "$tmp/desktop/128x128@2x.png" -resize 180x180 "$root/web/public/apple-touch-icon.png"

echo "icons written:"
echo "  desktop  $root/apps/desktop/src-tauri/icons"
echo "  mobile   $root/apps/mobile/src-tauri/icons"
echo "  web      $root/web/public"
