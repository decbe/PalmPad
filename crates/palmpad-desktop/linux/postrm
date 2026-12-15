#!/bin/sh
# Reload udev after the packaged uinput rule is removed.
set -eu

if command -v udevadm >/dev/null 2>&1; then
  udevadm control --reload-rules || true
  udevadm trigger --subsystem-match=misc --sysname-match=uinput || true
fi

exit 0
