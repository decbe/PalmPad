#!/usr/bin/env bash
# Check the Linux installers produced by `scripts/build-bundle.sh`.
#
# Verifies that the deb is a real Debian package with the expected payload and
# metadata (pure-Rust GPUI shell: no GTK/WebKitGTK dependencies), and that the
# AppImage is an executable ELF image carrying the same payload. Prints SHA-256
# digests so two builds can be compared.
#
# Usage: scripts/verify-bundle.sh [bundle-dir]
#   bundle-dir defaults to target/ (the deb lives under target/debian and the
#   AppImage under target/appimage)

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bundle="${1:-$root/target}"

fail() {
  printf 'FAIL %s\n' "$*" >&2
  exit 1
}

ok() {
  printf 'ok   %s\n' "$*"
}

find_artifact() {
  local pattern="$1"
  local dir
  for dir in "$bundle/debian" "$bundle/appimage" "$bundle"; do
    if [ -d "$dir" ]; then
      local found
      found="$(find "$dir" -maxdepth 1 -name "$pattern" -type f 2>/dev/null | sort | tail -1)"
      if [ -n "$found" ]; then
        printf '%s\n' "$found"
        return 0
      fi
    fi
  done
  return 0
}

deb="$(find_artifact 'palm-pad_*.deb')"
appimage="$(find_artifact 'PalmPad_*.AppImage')"

# --- deb -------------------------------------------------------------------
[ -n "$deb" ] || fail "no .deb under $bundle (run: scripts/build-bundle.sh)"
ok "deb found: ${deb#"$root"/} ($(du -h "$deb" | cut -f1))"

command -v dpkg-deb >/dev/null || fail "dpkg-deb is needed to inspect the deb"
fields="$(dpkg-deb -f "$deb")"
printf '%s\n' "$fields" | grep -q '^Package: palm-pad$' ||
  fail "unexpected Package field: $(printf '%s\n' "$fields" | grep '^Package:')"
ok "package name is palm-pad"
printf '%s\n' "$fields" | grep -Eq '^Version: 0\.1\.0(-[0-9]+)?$' ||
  fail "unexpected version: $(printf '%s\n' "$fields" | grep '^Version:')"
ok "version is 0.1.0"
printf '%s\n' "$fields" | grep -q '^Architecture: amd64$' || fail "unexpected architecture"
ok "architecture is amd64"

deps="$(printf '%s\n' "$fields" | sed -n 's/^Depends: //p')"
for need in libxkbcommon-x11-0 libxkbcommon0 libwayland-client0 libxcb1 libfontconfig1 libfreetype6 libopus0; do
  printf '%s\n' "$deps" | grep -Eq "(^|, *| )${need}( |,|$| \()" ||
    fail "the deb does not depend on $need"
done
if printf '%s\n' "$deps" | grep -Eqi 'libgtk|libwebkit|appindicator|libayatana|libsoup|libpango'; then
  fail "the deb still depends on GTK/WebKit/tray libraries: $deps"
fi
dep_names="$(printf '%s' "$deps" | tr ',' '\n' | sed 's/(.*//; s/^ *//; s/ *$//' | grep -v '^$')"
dups="$(printf '%s\n' "$dep_names" | sort | uniq -d)"
[ -z "$dups" ] || fail "duplicate dependencies: $dups"
ok "depends on the X11/Wayland/xkbcommon runtime without GTK, WebKitGTK or AppIndicator"

contents="$(dpkg-deb -c "$deb")"
printf '%s\n' "$contents" | grep -q 'usr/bin/palmpad-desktop$' ||
  fail "the deb does not install usr/bin/palmpad-desktop"
ok "installs usr/bin/palmpad-desktop"
printf '%s\n' "$contents" | grep -q 'usr/share/applications/PalmPad\.desktop$' ||
  fail "the deb has no desktop entry"
ok "installs a desktop entry"
printf '%s\n' "$contents" | grep -q 'usr/share/icons/hicolor/.*/apps/palmpad-desktop\.png$' ||
  fail "the deb has no application icon"
ok "installs application icons"
printf '%s\n' "$contents" | grep -q 'usr/lib/udev/rules\.d/99-palmpad-uinput\.rules$' ||
  fail "the deb does not install the uinput udev rule"
ok "installs the uinput udev rule"
printf '%s\n' "$contents" | grep -q 'usr/lib/PalmPad/web/index\.html$' ||
  fail "the deb is missing the bundled PWA (usr/lib/PalmPad/web/index.html)"
ok "bundles the PWA at usr/lib/PalmPad/web/index.html"
printf '%s\n' "$contents" | grep -q 'usr/lib/PalmPad/scripts/asr-helper\.mjs$' ||
  fail "the deb is missing the local ASR helper (usr/lib/PalmPad/scripts/asr-helper.mjs)"
ok "bundles the local ASR helper script"

# Unpack the payload to check the binary is really an ELF and sized sensibly.
tmp="$(mktemp -d)"
control="$(mktemp -d)"
trap 'rm -rf "$tmp" "$control"' EXIT
dpkg-deb -x "$deb" "$tmp"
dpkg-deb -e "$deb" "$control"
bin="$tmp/usr/bin/palmpad-desktop"
[ -x "$bin" ] || fail "usr/bin/palmpad-desktop is not executable"
file "$bin" | grep -q 'ELF 64-bit LSB pie executable' ||
  fail "usr/bin/palmpad-desktop is not an ELF executable: $(file "$bin")"
ok "payload binary is an ELF executable ($(stat -c %s "$bin") bytes)"
[ -f "$tmp/usr/lib/PalmPad/web/index.html" ] ||
  fail "the unpacked payload has no usr/lib/PalmPad/web/index.html"
ok "unpacked PWA is present"
[ -n "$(find "$tmp/usr/lib/PalmPad/web/assets" -type f 2>/dev/null | head -1)" ] ||
  fail "the bundled PWA has no built assets"
for marker in apps-panel history-strip composer-card composer-circle hud-vars PALMPAD_TEXT_MODE; do
  grep -Rq -- "$marker" "$tmp/usr/lib/PalmPad/web/assets" ||
    fail "the bundled PWA lacks the current UI marker: $marker"
done
ok "unpacked PWA has the full-screen touchpad, app panel, history strip, composer and HUD"
grep -q '^Exec=palmpad-desktop' "$tmp/usr/share/applications/PalmPad.desktop" ||
  fail "the desktop entry does not exec palmpad-desktop"
grep -q '^Icon=palmpad-desktop' "$tmp/usr/share/applications/PalmPad.desktop" ||
  fail "the desktop entry does not reference the icon"
ok "desktop entry execs palmpad-desktop and names its icon"

# The whole point of the rewrite: the binary links the X11/xkbcommon stack and
# nothing from GTK/WebKitGTK/AppIndicator.
command -v readelf >/dev/null || fail "readelf is needed to inspect the binary"
needed="$(readelf -d "$bin" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
printf '%s\n' "$needed" | grep -q 'libxkbcommon-x11\.so\.0' ||
  fail "the binary does not link libxkbcommon-x11.so.0"
if printf '%s\n' "$needed" | grep -Eqi 'libgtk|libwebkit|libsoup|appindicator|libayatana'; then
  fail "the binary links GTK/WebKit/tray libraries: $needed"
fi
ok "binary links the native GPUI stack without GTK, WebKitGTK or AppIndicator"

# `apt install` must be the only step: the package ships the uinput rule and a
# postinst that reloads udev and grants the active desktop user access.
rule="$tmp/usr/lib/udev/rules.d/99-palmpad-uinput.rules"
[ -f "$rule" ] || fail "the deb does not unpack the uinput udev rule"
grep -q 'TAG+="uaccess"' "$rule" || fail "the uinput rule does not grant uaccess"
[ -x "$control/postinst" ] || fail "the deb has no executable postinst"
grep -q 'udevadm control --reload-rules' "$control/postinst" ||
  fail "postinst does not reload udev"
grep -q 'usermod -aG input' "$control/postinst" ||
  fail "postinst does not add the desktop user to the input group"
[ -x "$control/postrm" ] || fail "the deb has no executable postrm"
grep -q '/usr/lib/udev/rules.d/99-palmpad-uinput.rules' "$control/conffiles" ||
  fail "the uinput rule is not registered as a conffile"
ok "installs the uinput rule and configures it from postinst"

# --- AppImage --------------------------------------------------------------
if [ -z "$appimage" ]; then
  printf 'warn no .AppImage under %s/appimage (deb-only build?)\n' "$bundle" >&2
else
  ok "AppImage found: ${appimage#"$root"/} ($(du -h "$appimage" | cut -f1))"
  [ -x "$appimage" ] || fail "the AppImage is not executable"
  file "$appimage" | grep -q 'ELF 64-bit LSB.*executable' ||
    fail "the AppImage is not an ELF executable: $(file "$appimage")"
  ok "AppImage is an executable ELF"
  version="$("$appimage" --appimage-version 2>&1 || true)"
  printf '%s\n' "$version" | grep -q 'AppImage runtime version' ||
    fail "the AppImage runtime did not report a version (got: ${version:-nothing})"
  ok "AppImage runtime reports a version (${version#AppImage runtime version: })"

  extract="$(mktemp -d)"
  trap 'rm -rf "$tmp" "$control" "$extract"' EXIT
  if ! ( cd "$extract" && "$appimage" --appimage-extract >/dev/null 2>&1 ); then
    fail "the AppImage payload could not be extracted"
  fi
  appdir="$extract/squashfs-root"
  [ -x "$appdir/AppRun" ] || fail "the AppImage payload has no AppRun"
  grep -q 'usr/bin/palmpad-desktop' "$appdir/AppRun" ||
    fail "AppRun does not launch palmpad-desktop"
  ok "AppImage payload has an AppRun launcher"
  abin="$appdir/usr/bin/palmpad-desktop"
  [ -x "$abin" ] || fail "the AppImage payload has no executable usr/bin/palmpad-desktop"
  ok "AppImage payload contains palmpad-desktop"
  [ -f "$appdir/usr/lib/PalmPad/web/index.html" ] ||
    fail "the AppImage payload has no bundled PWA at usr/lib/PalmPad/web/index.html"
  ok "AppImage payload contains the bundled PWA"
  [ -f "$appdir/usr/lib/PalmPad/scripts/asr-helper.mjs" ] ||
    fail "the AppImage payload has no local ASR helper script"
  ok "AppImage payload contains the local ASR helper script"
  for marker in apps-panel history-strip composer-card composer-circle hud-vars PALMPAD_TEXT_MODE; do
    grep -Rq -- "$marker" "$appdir/usr/lib/PalmPad/web/assets" ||
      fail "the AppImage PWA lacks the current UI marker: $marker"
  done
  ok "AppImage PWA has the full-screen touchpad, app panel, history strip, composer and HUD"
  aneeded="$(readelf -d "$abin" 2>/dev/null | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p')"
  if printf '%s\n' "$aneeded" | grep -Eqi 'libgtk|libwebkit|libsoup|appindicator|libayatana'; then
    fail "the AppImage binary links GTK/WebKit/tray libraries: $aneeded"
  fi
  ok "AppImage binary links the native GPUI stack without GTK, WebKitGTK or AppIndicator"
  grep -q '^Exec=palmpad-desktop' "$appdir/PalmPad.desktop" 2>/dev/null ||
    fail "the AppImage root desktop entry does not exec palmpad-desktop"
  ok "AppImage desktop entry execs palmpad-desktop"
fi

# --- digests ---------------------------------------------------------------
printf '\nSHA-256\n'
( cd "$(dirname "$deb")" && sha256sum "$(basename "$deb")" )
if [ -n "$appimage" ]; then
  ( cd "$(dirname "$appimage")" && sha256sum "$(basename "$appimage")" )
fi
printf '\nall bundle checks passed\n'
