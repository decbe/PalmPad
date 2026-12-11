#!/usr/bin/env bash
# Grant the desktop user write access to /dev/uinput.
#
# PalmPad uses uinput to inject keyboard/mouse events into native Wayland
# windows. Without it the Linux backend falls back to XTEST, which only reaches
# X11 and XWayland clients — text, clicks and keys then appear to do nothing in
# GNOME/KDE Wayland apps.
#
# The deb package already installs the rule and runs the equivalent setup from
# its postinst; this script is only needed when running from source or the
# AppImage.
#
# Run once:  sudo bash scripts/setup-uinput.sh
# Then restart PalmPad and check that the desktop shell's settings card says
# "输入注入：linux-uinput".
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [ "$(id -u)" -ne 0 ]; then
  echo "run this with sudo: sudo bash scripts/setup-uinput.sh" >&2
  exit 1
fi

target="${SUDO_USER:-}"
if [ -z "$target" ] || [ "$target" = "root" ]; then
  echo "run this with sudo from your normal desktop account, not as root directly" >&2
  exit 1
fi

rule=/etc/udev/rules.d/99-palmpad-uinput.rules
install -Dm644 "$root/apps/desktop/src-tauri/linux/99-palmpad-uinput.rules" "$rule"

modprobe uinput 2>/dev/null || true
udevadm control --reload-rules
udevadm trigger --subsystem-match=misc --sysname-match=uinput

# uaccess needs an ID_SEAT that this kernel/udev may not provide for the misc
# device, so grant the current boot an explicit ACL and make the group
# membership persistent for future boots.
if command -v setfacl >/dev/null 2>&1; then
  setfacl -m "u:${target}:rw" /dev/uinput || true
else
  echo "warning: setfacl is missing; install the 'acl' package for immediate access" >&2
fi
usermod -aG input "$target" || true

echo "installed $rule"
ls -l /dev/uinput
echo
echo "ACL (should contain user:${target}:rw-):"
getfacl /dev/uinput 2>/dev/null || true
echo
if sudo -u "$target" test -w /dev/uinput 2>/dev/null; then
  echo "OK: ${target} can write /dev/uinput now"
else
  echo "WARNING: ${target} still cannot write /dev/uinput; log out and back in (input group) and rerun this check" >&2
fi
echo
echo "Restart PalmPad, then confirm the settings card shows 输入注入：linux-uinput"
