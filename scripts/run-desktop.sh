#!/usr/bin/env bash
# Start the desktop console from a development checkout without root.
#
# This is the terminal path for "the terminal has no permission to wake the
# desktop program": it prints what is actually installed/running, points the
# binary at this checkout's PWA build, and avoids running the GUI as root (a
# root-owned ~/.local/share/palmpad is a common cause of a silent failure).
#
# Usage: scripts/run-desktop.sh [-- ARGS...]
#   ARGS are passed to palmpad-desktop (e.g. --minimized).
# Environment:
#   PALMPAD_DESKTOP_BIN  explicit binary to run
#   PALMPAD_WEB_DIR      explicit PWA directory (web/dist)

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
data_dir="${XDG_DATA_HOME:-$HOME/.local/share}/palmpad"

printf 'PalmPad development launcher\n'
printf '  checkout        : %s\n' "$root"

# Diagnostics first: these explain the three most common "it does nothing"
# cases — a second launch redirected to a hidden instance, an installed command
# with a different name, and a data directory owned by root.
if command -v palmpad-desktop >/dev/null 2>&1; then
  printf '  installed binary: %s\n' "$(command -v palmpad-desktop)"
else
  printf '  installed binary: not on PATH (package name: palm-pad, command: palmpad-desktop)\n'
fi
if pgrep -a palmpad-desktop >/dev/null 2>&1; then
  printf '  running process :\n'
  pgrep -a palmpad-desktop | sed 's/^/    /'
  printf '    note: a second launch is redirected to this instance (single-instance socket).\n'
else
  printf '  running process : none\n'
fi
printf '  display         : DISPLAY=%s WAYLAND_DISPLAY=%s\n' \
  "${DISPLAY:-<unset>}" "${WAYLAND_DISPLAY:-<unset>}"
printf '  backend         : %s\n' "${PALMPAD_BACKEND:-auto}"
printf '  data directory  : %s (%s)\n' "$data_dir" "$(stat -c '%U:%G' "$data_dir" 2>/dev/null || printf 'not created yet')"

if [ -d "$data_dir" ] && [ "$(stat -c '%u' "$data_dir")" -eq 0 ]; then
  printf '\nThe data directory is owned by root; the launcher would not be able to write settings.\n' >&2
  printf 'Fix it once with:\n  sudo chown -R %s:%s %s\n' "$(id -un)" "$(id -gn)" "$data_dir" >&2
  exit 1
fi

# The release binary embeds no PWA; it serves the built web/dist from this
# checkout. Build it once if it is missing.
web="${PALMPAD_WEB_DIR:-$root/web/dist}"
if [ ! -f "$web/index.html" ]; then
  printf '\nNo PWA build at %s.\n' "$web" >&2
  printf 'Build it first:\n  cd %s/web && npm install && npm run build\n' "$root" >&2
  exit 1
fi
export PALMPAD_WEB_DIR="$web"
printf '  PWA             : %s\n' "$web"

bin="${PALMPAD_DESKTOP_BIN:-}"
if [ -z "$bin" ]; then
  if [ -x "$root/target/release/palmpad-desktop" ]; then
    bin="$root/target/release/palmpad-desktop"
  elif [ -x "$root/target/debug/palmpad-desktop" ]; then
    bin="$root/target/debug/palmpad-desktop"
  fi
fi

printf '\n'
if [ -n "$bin" ]; then
  printf 'Starting %s\n' "$bin"
  exec "$bin" "$@"
fi

printf 'No compiled binary yet; starting with cargo run (debug build)…\n'
exec cargo run -p palmpad-desktop -- "$@"
