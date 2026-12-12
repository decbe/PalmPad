#!/usr/bin/env bash
# Check the desktop installers produced by `npm run bundle` in apps/desktop.
#
# Verifies that the deb is a real Debian package with the expected payload and
# metadata, and that the AppImage is an executable ELF image. Prints SHA-256
# digests so two builds can be compared.
#
# Usage: scripts/verify-bundle.sh [bundle-dir]
#   bundle-dir defaults to apps/desktop/src-tauri/target/release/bundle

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
bundle="${1:-$root/apps/desktop/src-tauri/target/release/bundle}"

fail() {
  printf 'FAIL %s\n' "$*" >&2
  exit 1
}

ok() {
  printf 'ok   %s\n' "$*"
}

[ -d "$bundle" ] || fail "no bundle directory at $bundle (run: cd apps/desktop && npm run bundle)"

deb="$(find "$bundle/deb" -maxdepth 1 -name '*.deb' -type f 2>/dev/null | head -1)"
appimage="$(find "$bundle/appimage" -maxdepth 1 -name '*.AppImage' -type f 2>/dev/null | head -1)"

# --- deb -------------------------------------------------------------------
[ -n "$deb" ] || fail "no .deb under $bundle/deb"
ok "deb found: ${deb#"$root"/} ($(du -h "$deb" | cut -f1))"

command -v dpkg-deb >/dev/null || fail "dpkg-deb is needed to inspect the deb"
fields="$(dpkg-deb -f "$deb")"
printf '%s\n' "$fields" | grep -q '^Package: palm-pad$' ||
  fail "unexpected Package field: $(printf '%s\n' "$fields" | grep '^Package:')"
ok "package name is palm-pad"
printf '%s\n' "$fields" | grep -q '^Version: 0\.1\.0$' || fail "unexpected version"
ok "version is 0.1.0"
printf '%s\n' "$fields" | grep -q '^Architecture: amd64$' || fail "unexpected architecture"
ok "architecture is amd64"

deps="$(printf '%s\n' "$fields" | sed -n 's/^Depends: //p')"
printf '%s\n' "$deps" | grep -q 'libgtk-3-0' || fail "the deb does not depend on libgtk-3-0"
printf '%s\n' "$deps" | grep -q 'libwebkit2gtk-4\.1-0' ||
  fail "the deb does not depend on webkit2gtk-4.1-0"
printf '%s\n' "$deps" | grep -q 'libayatana-appindicator3-1' ||
  fail "the deb does not depend on libayatana-appindicator3-1 (tray icon)"
dups="$(printf '%s' "$deps" | tr ',' '\n' | sed 's/^ *//; s/ *$//' | sort | uniq -d)"
[ -z "$dups" ] || fail "duplicate dependencies: $dups"
ok "depends on GTK3 + WebKitGTK 4.1 + AppIndicator without duplicates"

contents="$(dpkg-deb -c "$deb")"
printf '%s\n' "$contents" | grep -q 'usr/bin/palmpad-desktop$' ||
  fail "the deb does not install usr/bin/palmpad-desktop"
ok "installs usr/bin/palmpad-desktop"
printf '%s\n' "$contents" | grep -q 'usr/share/applications/.*\.desktop$' ||
  fail "the deb has no desktop entry"
ok "installs a desktop entry"
printf '%s\n' "$contents" | grep -q 'usr/share/icons/.*/apps/.*\.png$' ||
  fail "the deb has no application icon"
ok "installs an application icon"
# The shell serves the PWA to phones; without the web resource a packaged app
# would start but show nothing to the browser.
printf '%s\n' "$contents" | grep -q 'web/index\.html$' ||
  fail "the deb is missing the bundled PWA (resources/web/index.html)"
ok "bundles the PWA at resources/web/index.html"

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
# `apt install` must be the only step: the package ships the uinput rule and a
# postinst that reloads udev and grants the active desktop user access.
rule="$tmp/etc/udev/rules.d/99-palmpad-uinput.rules"
[ -f "$rule" ] || fail "the deb does not install the uinput udev rule"
grep -q 'TAG+="uaccess"' "$rule" || fail "the uinput rule does not grant uaccess"
[ -x "$control/postinst" ] || fail "the deb has no executable postinst"
grep -q 'udevadm control --reload-rules' "$control/postinst" ||
  fail "postinst does not reload udev"
grep -q 'usermod -aG input' "$control/postinst" ||
  fail "postinst does not add the desktop user to the input group"
ok "installs the uinput rule and configures it from postinst"
# The PWA served to phones must be the current full-screen build, not a stale
# copy from before the touchpad-first layout.
for marker in pad.touched apps-panel history-strip composer-card composer-circle hud-vars PALMPAD_TEXT_MODE; do
  grep -Rq -- "$marker" "$tmp/usr/lib/PalmPad/web/assets" ||
    fail "the bundled PWA lacks the current UI marker: $marker"
done
ok "unpacked PWA has the full-screen touchpad, app panel, history strip, composer and HUD"
grep -q '^Exec=palmpad-desktop' "$tmp/usr/share/applications/PalmPad.desktop" ||
  fail "the desktop entry does not exec palmpad-desktop"
ok "desktop entry execs palmpad-desktop"

# The window UI is compiled into the binary by `tauri::generate_context!` and
# brotli-compressed there, so grepping the ELF for its strings finds nothing
# even when the page is embedded. Ask the binary to dump what it embedded and
# assert the device management page is really inside the installer.
ui_dump="$tmp/ui-dump"
( cd "$tmp" && "$bin" --dump-assets "$ui_dump" >/dev/null ) ||
  fail "the payload binary could not dump its embedded window UI"
[ -s "$ui_dump/index.html" ] || fail "no embedded /index.html in the payload binary"
for marker in device-filter confirm-yes 设备管理 export-audit 应用快捷方式; do
  grep -q -- "$marker" "$ui_dump/index.html" ||
    fail "embedded index.html lacks the device/audit marker: $marker"
done
for marker in list_devices set_scopes revoke_device export_audit rotate_audit ui_settings list_apps set_app_shortcuts; do
  grep -q -- "$marker" "$ui_dump/main.js" ||
    fail "embedded main.js lacks the device/audit marker: $marker"
done
for marker in devices-card chip-online ".modal[hidden]" ".apps" ".app-pick"; do
  grep -qF -- "$marker" "$ui_dump/style.css" ||
    fail "embedded style.css lacks the device page marker: $marker"
done
ok "embedded window UI has the device page and audit controls"

# --- AppImage --------------------------------------------------------------
if [ -z "$appimage" ]; then
  printf 'warn no .AppImage under %s/appimage (deb-only build?)\n' "$bundle" >&2
else
  ok "AppImage found: ${appimage#"$root"/} ($(du -h "$appimage" | cut -f1))"
  [ -x "$appimage" ] || fail "the AppImage is not executable"
  file "$appimage" | grep -q 'ELF 64-bit LSB.*executable' ||
    fail "the AppImage is not an ELF executable: $(file "$appimage")"
  ok "AppImage is an executable ELF"
  # The AppImage runtime answers this without mounting the squashfs payload.
  # It writes the version to stderr, so both streams are captured.
  version="$("$appimage" --appimage-version 2>&1 || true)"
  printf '%s\n' "$version" | grep -q 'AppImage runtime version' ||
    fail "the AppImage runtime did not report a version (got: ${version:-nothing})"
  ok "AppImage runtime reports a version (${version#AppImage runtime version: })"
  # The squashfs payload must carry the app and the bundled PWA. `unsquashfs`
  # is not always installed, but the image can always unpack itself.
  extract="$(mktemp -d)"
  trap 'rm -rf "$tmp" "$extract"' EXIT
  if ! ( cd "$extract" && "$appimage" --appimage-extract >/dev/null 2>&1 ); then
    fail "the AppImage payload could not be extracted"
  fi
  appdir="$extract/squashfs-root"
  [ -x "$appdir/usr/bin/palmpad-desktop" ] ||
    fail "the AppImage payload has no executable usr/bin/palmpad-desktop"
  ok "AppImage payload contains palmpad-desktop"
  [ -f "$appdir/usr/lib/PalmPad/web/index.html" ] ||
    fail "the AppImage payload has no bundled PWA at usr/lib/PalmPad/web/index.html"
  ok "AppImage payload contains the bundled PWA"
  for marker in pad.touched apps-panel history-strip composer-card composer-circle hud-vars PALMPAD_TEXT_MODE; do
    grep -Rq -- "$marker" "$appdir/usr/lib/PalmPad/web/assets" ||
      fail "the AppImage PWA lacks the current UI marker: $marker"
  done
  ok "AppImage PWA has the full-screen touchpad, app panel, history strip, composer and HUD"
  [ -x "$appdir/AppRun" ] || fail "the AppImage payload has no AppRun"
  ok "AppImage payload has an AppRun launcher"
  # The AppImage is repackaged by linuxdeploy, so its copy of the binary is not
  # byte-identical to the deb's (relink/build-id/timestamps). Ask *this* copy to
  # dump its embedded window UI, so the device page is proven for the AppImage
  # too rather than inferred from the deb.
  app_ui_dump="$extract/ui-dump"
  ( cd "$extract" && "$appdir/usr/bin/palmpad-desktop" --dump-assets "$app_ui_dump" >/dev/null ) ||
    fail "the AppImage binary could not dump its embedded window UI"
  for marker in device-filter confirm-yes 设备管理 export-audit 应用快捷方式; do
    grep -q -- "$marker" "$app_ui_dump/index.html" ||
      fail "the AppImage's embedded index.html lacks: $marker"
  done
  for marker in list_devices set_scopes revoke_device export_audit rotate_audit ui_settings list_apps set_app_shortcuts; do
    grep -q -- "$marker" "$app_ui_dump/main.js" ||
      fail "the AppImage's embedded main.js lacks: $marker"
  done
  for marker in devices-card chip-online ".modal[hidden]" ".apps" ".app-pick"; do
    grep -qF -- "$marker" "$app_ui_dump/style.css" ||
      fail "the AppImage's embedded style.css lacks: $marker"
  done
  ok "AppImage carries the device page and audit controls in its embedded UI"
fi

# --- digests ---------------------------------------------------------------
printf '\nSHA-256\n'
( cd "$(dirname "$deb")" && sha256sum "$(basename "$deb")" )
if [ -n "$appimage" ]; then
  ( cd "$(dirname "$appimage")" && sha256sum "$(basename "$appimage")" )
fi
printf '\nall bundle checks passed\n'
