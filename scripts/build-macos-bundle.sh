#!/usr/bin/env bash
# Build the macOS installer payload for the pure-Rust GPUI desktop shell
# (`crates/palmpad-desktop`). Must run on macOS (Apple Silicon or Intel); the
# binary is built for the host architecture.
#
# Usage: scripts/build-macos-bundle.sh [--skip-web]
#
# Outputs:
#   target/macos/PalmPad.app
#   target/macos/PalmPad_<version>_<arch>.dmg
#   target/macos/PalmPad_<version>_<arch>.zip
#
# The .app bundle contains the release binary, the built PWA under
# Contents/Resources/web, the icon and the full Info.plist (including the
# Screen Recording and local-network usage descriptions). The bundle is
# ad-hoc signed so it launches on Apple Silicon; it is not notarized.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
case "$target" in
  /*) ;;
  *) target="$root/$target" ;;
esac
skip_web=0

for arg in "$@"; do
  case "$arg" in
    --skip-web) skip_web=1 ;;
    -h|--help)
      sed -n '2,17p' "$0"
      exit 0
      ;;
    *)
      printf 'unknown argument: %s\n' "$arg" >&2
      exit 2
      ;;
  esac
done

say() { printf '==> %s\n' "$*"; }
fail() {
  printf 'FAIL %s\n' "$*" >&2
  exit 1
}

[ "$(uname -s)" = "Darwin" ] || fail "macOS bundles must be built on macOS"
arch="$(uname -m)"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/crates/palmpad-desktop/Cargo.toml" | head -1)"
[ -n "$version" ] || fail "cannot read palmpad-desktop version"
say "version $version ($arch)"

# --- web PWA ---------------------------------------------------------------
if [ "$skip_web" = 0 ]; then
  say "building web PWA"
  [ -d "$root/web/node_modules" ] || (cd "$root/web" && npm ci)
  (cd "$root/web" && npm run build)
fi
[ -f "$root/web/dist/index.html" ] ||
  fail "web/dist/index.html is missing (run without --skip-web)"

# --- release binary --------------------------------------------------------
say "building release binary (palmpad-desktop $version)"
(cd "$root" && cargo build --release -p palmpad-desktop)
binary="$target/release/palmpad-desktop"
[ -x "$binary" ] || fail "release binary not found: $binary"

# --- app bundle ------------------------------------------------------------
out_dir="$target/macos"
app="$out_dir/PalmPad.app"
say "assembling $app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/palmpad-desktop"
chmod 755 "$app/Contents/MacOS/palmpad-desktop"
cp -R "$root/web/dist" "$app/Contents/Resources/web"
cp "$root/crates/palmpad-desktop/assets/icons/icon.icns" \
  "$app/Contents/Resources/AppIcon.icns"
cp "$root/crates/palmpad-desktop/macos/Info.plist" "$app/Contents/Info.plist"

plist="$app/Contents/Info.plist"
plist_buddy="/usr/libexec/PlistBuddy"
[ -x "$plist_buddy" ] || fail "PlistBuddy not found"
"$plist_buddy" -c "Set :CFBundleShortVersionString $version" "$plist" >/dev/null
"$plist_buddy" -c "Set :CFBundleVersion $version" "$plist" >/dev/null
plutil -lint "$plist" >/dev/null || fail "Info.plist is not valid"
[ "$("$plist_buddy" -c "Print :CFBundleExecutable" "$plist")" = "palmpad-desktop" ] ||
  fail "Info.plist CFBundleExecutable mismatch"
[ -n "$("$plist_buddy" -c "Print :NSScreenCaptureUsageDescription" "$plist")" ] ||
  fail "Info.plist is missing NSScreenCaptureUsageDescription"
[ -f "$app/Contents/Resources/web/index.html" ] ||
  fail "the app bundle is missing Resources/web/index.html"
printf 'APPL????' > "$app/Contents/PkgInfo"

# --- ad-hoc signature ------------------------------------------------------
# Apple Silicon refuses unsigned code; ad-hoc signing also lets Gatekeeper
# report an unidentified developer instead of a damaged bundle.
say "signing app bundle (ad-hoc)"
codesign --force --sign - "$app/Contents/MacOS/palmpad-desktop"
codesign --force --sign - "$app"
codesign --verify --deep --strict --verbose=2 "$app" 2>&1 | sed 's/^/    /'

# --- zip -------------------------------------------------------------------
zip="$out_dir/PalmPad_${version}_${arch}.zip"
say "packing $zip"
rm -f "$zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"

# --- dmg -------------------------------------------------------------------
dmg_stage="$out_dir/dmg"
rm -rf "$dmg_stage"
mkdir -p "$dmg_stage"
cp -R "$app" "$dmg_stage/PalmPad.app"
ln -s /Applications "$dmg_stage/Applications"
dmg="$out_dir/PalmPad_${version}_${arch}.dmg"
say "packing $dmg"
rm -f "$dmg"
hdiutil create -volname "PalmPad" -srcfolder "$dmg_stage" -ov -format UDZO \
  "$dmg" >/dev/null
rm -rf "$dmg_stage"
hdiutil verify "$dmg" >/dev/null || fail "DMG verification failed"

# --- summary ---------------------------------------------------------------
say "done:"
ls -la "$dmg" "$zip"
shasum -a 256 "$dmg" "$zip"
