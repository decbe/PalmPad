#!/usr/bin/env bash
# Build the Windows zip installer payload for the pure-Rust GPUI desktop shell
# (`crates/palmpad-desktop`), cross-compiled from Linux with mingw.
#
# Usage: scripts/build-windows-bundle.sh [--skip-web]
#
# Output:
#   target/windows/PalmPad_<version>_win64.zip
#
# Zip layout (self-contained, no installer needed):
#   PalmPad/palmpad.exe         the GPUI desktop shell + in-process server
#   PalmPad/web/                the PWA served to the phone
#   PalmPad/*.dll               mingw runtime DLLs the exe needs
#
# Prerequisites (one-time):
#   rustup target add x86_64-pc-windows-gnu
#   x86_64-w64-mingw32-gcc + llvm-windres (apt install gcc-mingw-w64 llvm)
#   GPUI shaders: GPUI_SHADERS_DIR pointing at a directory with the .cso files
#     from gpui_renderer_d3d11's OUT_DIR (built once on Windows; a copy lives
#     in /tmp/gpui-shaders on this host)
#   Opus static lib: OPUS_STATIC=1 OPUS_LIB_DIR=/tmp/opus-win/lib
#
# NSIS: an installer exe can be layered later; the zip is the canonical
# payload and runs green (no UAC) from any directory.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"
mode_out="$target/windows"
skip_web=0

for arg in "$@"; do
  case "$arg" in
    --skip-web) skip_web=1 ;;
    -h|--help) sed -n '2,28p' "$0"; exit 0 ;;
    *) printf 'unknown argument: %s\n' "$arg" >&2; exit 2 ;;
  esac
done

say() { printf '==> %s\n' "$*"; }

version="$("$root/target/debug/palmpad-desktop" --version 2>/dev/null | awk '{print $2}' || true)"
[ -n "$version" ] || version="$(grep -m1 '^version' "$root/crates/palmpad-desktop/Cargo.toml" | sed 's/.*"\(.*\)"/\1/')"
say "version $version"

# --- web PWA ---------------------------------------------------------------
if [ "$skip_web" = 0 ]; then
  say "building web PWA"
  [ -d "$root/web/node_modules" ] || (cd "$root/web" && npm ci)
  (cd "$root/web" && npm run build)
fi

# --- cross-compiled exe ----------------------------------------------------
say "building windows exe (x86_64-pc-windows-gnu)"
export GPUI_SHADERS_DIR="${GPUI_SHADERS_DIR:-/tmp/gpui-shaders}"
export OPUS_STATIC=1
export OPUS_LIB_DIR="${OPUS_LIB_DIR:-/tmp/opus-win/lib}"
cargo build --release --target x86_64-pc-windows-gnu -p palmpad-desktop
exe="$target/x86_64-pc-windows-gnu/release/palmpad-desktop.exe"
[ -f "$exe" ] || { echo "FAIL exe missing: $exe" >&2; exit 1; }

# --- assemble payload ------------------------------------------------------
stage="$mode_out/PalmPad"
rm -rf "$stage"
mkdir -p "$stage"
say "assembling payload"
cp "$exe" "$stage/palmpad.exe"

# web assets: resolve_web_dir probes <exe>/../lib/PalmPad/web then relative
# "web/dist" paths from the CWD — neither exists in a portable Windows layout.
# The launcher sets PALMPAD_WEB_DIR=%~dp0web so the copy below is found.
cp -r "$root/web/dist" "$stage/web"

# mingw runtime DLLs next to the exe. Resolve each through the toolchain so
# they are found regardless of the distro's gcc lib layout; libstdc++ (linked
# by openh264's C++ sources) itself depends on libwinpthread-1.dll.
for dll in libstdc++-6.dll libgcc_s_seh-1.dll libwinpthread-1.dll; do
  src="$(x86_64-w64-mingw32-gcc -print-file-name="$dll" 2>/dev/null || true)"
  if [ -n "$src" ] && [ -f "$src" ]; then cp "$src" "$stage/"; else
    echo "FAIL mingw runtime DLL not found: $dll" >&2; exit 1
  fi
done

# launcher: sets PALMPAD_WEB_DIR next to the exe so the bundled PWA is served
cat > "$stage/PalmPad.cmd" <<'LAUNCH'
@echo off
set "PALMPAD_WEB_DIR=%~dp0web"
start "" "%~dp0palmpad.exe"
LAUNCH
# Optional UAC launcher for controlling elevated apps (e.g. streaming tools).
cat > "$stage/PalmPad-Admin.cmd" <<'LAUNCH'
@echo off
start "" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath '%~dp0palmpad.exe' -WorkingDirectory '%~dp0' -Verb RunAs"
LAUNCH

# Optional: bundle Valve's Steam Streaming audio driver (ECL-2.0) for the
# phone → PC virtual microphone. Set PALMPAD_BUNDLE_STEAM_AUDIO=1 and place
# the driver package under scripts/steam-audio/ (see docs/packaging.md).
if [ "${PALMPAD_BUNDLE_STEAM_AUDIO:-0}" = 1 ]; then
  steam_src="$root/scripts/steam-audio"
  if [ -f "$steam_src/x64/SteamStreamingMicrophone.inf" ] && \
     [ -f "$steam_src/x64/SteamStreamingMicrophone.sys" ] && \
     [ -f "$steam_src/x64/steamstreamingmicrophone.cat" ]; then
    mkdir -p "$stage/steam-audio"
    cp -r "$steam_src/." "$stage/steam-audio/"
    cat > "$stage/Install-Steam-Microphone.cmd" <<'LAUNCH'
@echo off
start "" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File ''%~dp0steam-audio\install.ps1''' -WorkingDirectory '%~dp0' -Verb RunAs"
LAUNCH
    say "bundled Steam Streaming Microphone driver"
  else
    echo "FAIL PALMPAD_BUNDLE_STEAM_AUDIO=1 but scripts/steam-audio/x64 is incomplete" >&2
    exit 1
  fi
fi

zip="$mode_out/PalmPad_${version}_win64.zip"
say "packing $zip"
rm -f "$zip"
if command -v zip >/dev/null 2>&1; then
  (cd "$mode_out" && zip -qr "$(basename "$zip")" PalmPad)
else
  python3 - "$mode_out" "$(basename "$zip")" <<'PYEOF'
import os, sys, zipfile
base, name = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(os.path.join(base, name), "w", zipfile.ZIP_DEFLATED) as z:
    for dirpath, _, files in os.walk(os.path.join(base, "PalmPad")):
        for f in files:
            full = os.path.join(dirpath, f)
            z.write(full, os.path.relpath(full, base))
PYEOF
fi

say "done:"
ls -la "$zip"
sha256sum "$zip"
