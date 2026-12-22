#!/bin/sh
# Configure /dev/uinput automatically when the deb is installed.
#
# PalmPad injects keyboard and pointer events through uinput so it works in
# native Wayland apps. The udev rule ships in the package; this postinst reloads
# udev, loads the module, and grants the active desktop user access for the
# current boot (the input group membership covers later boots).
set -eu

say() { echo "PalmPad: $*" >&2; }

# The user who ran `sudo apt install`; when the package is installed from a
# GUI or a root shell, fall back to the first active non-root session.
target_user="${SUDO_USER:-}"
if [ -z "$target_user" ] || [ "$target_user" = "root" ]; then
  target_user=""
  if command -v loginctl >/dev/null 2>&1; then
    target_user="$(loginctl list-sessions --no-legend 2>/dev/null \
      | awk '$3 != "" && $3 != "root" { print $3; exit }')" || true
  fi
fi

modprobe uinput 2>/dev/null || true
if command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload-rules || true
  udevadm trigger --subsystem-match=misc --sysname-match=uinput || true
  udevadm settle || true
fi

if [ -n "$target_user" ] && id "$target_user" >/dev/null 2>&1; then
  if ! id -nG "$target_user" 2>/dev/null | grep -qw input; then
    usermod -aG input "$target_user" || true
  fi
  if command -v setfacl >/dev/null 2>&1 && [ -e /dev/uinput ]; then
    setfacl -m "u:${target_user}:rw" /dev/uinput || true
  fi
  say "uinput access granted to $target_user (log out and back in if it still fails)"
else
  say "no active desktop user found; /dev/uinput access will apply at next login"
fi

exit 0
