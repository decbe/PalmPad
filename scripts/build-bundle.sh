#!/usr/bin/env bash
# Build the Linux installers for the pure-Rust GPUI desktop shell
# (`crates/palmpad-desktop`): a Debian package and an AppImage.
#
# Usage: scripts/build-bundle.sh [all|deb|appimage] [--skip-web]
#
# Outputs:
#   target/debian/palm-pad_<version>-<revision>_<deb-arch>.deb
#   target/appimage/PalmPad_<version>_<deb-arch>.AppImage
#
# The deb is built from the `[package.metadata.deb]` manifest in
# crates/palmpad-desktop/Cargo.toml via cargo-deb. The AppImage is assembled
# from the same payload in an AppDir and packaged with appimagetool (downloaded
# on demand into target/tools/).

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
mode="all"
skip_web=0

for arg in "$@"; do
  case "$arg" in
    all|deb|appimage) mode="$arg" ;;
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

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/crates/palmpad-desktop/Cargo.toml" | head -1)"
[ -n "$version" ] || fail "cannot read palmpad-desktop version"
deb_arch="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
appimage_arch="x86_64"
case "$deb_arch" in
  amd64) appimage_arch="x86_64" ;;
  arm64) appimage_arch="aarch64" ;;
esac

# --- web PWA ---------------------------------------------------------------
if [ "$skip_web" = 0 ]; then
  say "building web PWA"
  [ -d "$root/web/node_modules" ] || (cd "$root/web" && npm ci)
  (cd "$root/web" && npm run build)
fi
[ -f "$root/web/dist/index.html" ] ||
  fail "web/dist/index.html is missing (run without --skip-web)"

# --- release binary --------------------------------------------------------
# GPUI's X11 backend links libxkbcommon-x11. Debian ships the runtime .so.0
# without the dev symlink; a user-local lib-dev directory with the symlink is
# enough for linking without sudo.
libdev="$HOME/.local/lib-dev"
if [ -e "$libdev/libxkbcommon-x11.so" ] && [[ " ${RUSTFLAGS:-} " != *" -L $libdev "* ]]; then
  export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-L $libdev"
fi
say "building release binary (palmpad-desktop $version)"
cd "$root"
cargo build --release -p palmpad-desktop
[ -x "$target/release/palmpad-desktop" ] || fail "release binary not found"
cd "$root"

# --- deb -------------------------------------------------------------------
if [ "$mode" = all ] || [ "$mode" = deb ]; then
  command -v cargo-deb >/dev/null ||
    fail "cargo-deb is not installed (cargo install cargo-deb --locked)"
  say "packaging .deb with cargo-deb"
  cargo deb --no-build -p palmpad-desktop
  deb="$(find "$target/debian" -maxdepth 1 -name "palm-pad_${version}*.deb" -type f | sort | tail -1)"
  [ -n "$deb" ] || fail "cargo-deb produced no .deb under $target/debian"
  say "deb: ${deb#"$root"/}"
fi

# --- AppImage --------------------------------------------------------------
if [ "$mode" = all ] || [ "$mode" = appimage ]; then
  say "assembling AppDir"
  out_dir="$target/appimage"
  appdir="$out_dir/PalmPad.AppDir"
  rm -rf "$appdir"
  mkdir -p \
    "$appdir/usr/bin" \
    "$appdir/usr/lib/PalmPad" \
    "$appdir/usr/share/applications" \
    "$appdir/usr/share/icons/hicolor/32x32/apps" \
    "$appdir/usr/share/icons/hicolor/128x128/apps" \
    "$appdir/usr/share/icons/hicolor/256x256/apps"
  cp "$target/release/palmpad-desktop" "$appdir/usr/bin/palmpad-desktop"
  chmod 755 "$appdir/usr/bin/palmpad-desktop"
  cp -r "$root/web/dist" "$appdir/usr/lib/PalmPad/web"
  mkdir -p "$appdir/usr/lib/PalmPad/scripts"
  cp "$root/scripts/asr-helper.mjs" "$appdir/usr/lib/PalmPad/scripts/asr-helper.mjs"
  chmod 644 "$appdir/usr/lib/PalmPad/scripts/asr-helper.mjs"
  cp "$root/crates/palmpad-desktop/linux/PalmPad.desktop" "$appdir/usr/share/applications/PalmPad.desktop"
  cp "$root/crates/palmpad-desktop/linux/PalmPad.desktop" "$appdir/PalmPad.desktop"
  cp "$root/crates/palmpad-desktop/assets/icons/32x32.png" \
    "$appdir/usr/share/icons/hicolor/32x32/apps/palmpad-desktop.png"
  cp "$root/crates/palmpad-desktop/assets/icons/128x128.png" \
    "$appdir/usr/share/icons/hicolor/128x128/apps/palmpad-desktop.png"
  cp "$root/crates/palmpad-desktop/assets/icons/128x128@2x.png" \
    "$appdir/usr/share/icons/hicolor/256x256/apps/palmpad-desktop.png"
  cp "$root/crates/palmpad-desktop/assets/icons/128x128@2x.png" \
    "$appdir/palmpad-desktop.png"

  cat > "$appdir/AppRun" <<'APPIMAGE_APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
if [ -z "${PALMPAD_WEB_DIR:-}" ] && [ -d "$HERE/usr/lib/PalmPad/web" ]; then
  export PALMPAD_WEB_DIR="$HERE/usr/lib/PalmPad/web"
fi
exec "$HERE/usr/bin/palmpad-desktop" "$@"
APPIMAGE_APPRUN
  chmod 755 "$appdir/AppRun"

  tool_dir="$target/tools"
  tool="$tool_dir/appimagetool-$appimage_arch.AppImage"
  if [ ! -x "$tool" ]; then
    command -v curl >/dev/null || fail "curl is needed to download appimagetool"
    say "downloading appimagetool"
    mkdir -p "$tool_dir"
    curl -fsSL -o "$tool" \
      "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${appimage_arch}.AppImage"
    chmod 755 "$tool"
  fi
  image="$out_dir/PalmPad_${version}_${deb_arch}.AppImage"
  say "packaging AppImage"
  # FUSE is often unavailable in containers/CI; extraction mode needs no mount.
  APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$appimage_arch" VERSION="$version" \
    "$tool" "$appdir" "$image"
  chmod 755 "$image"
  say "AppImage: ${image#"$root"/}"
fi

say "done"
