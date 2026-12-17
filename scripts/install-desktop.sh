#!/usr/bin/env bash
# Install the locally built PalmPad .deb without the `_apt` sandbox warning.
#
# `sudo apt install ./target/debian/palm-pad_*.deb` copies the package path as
# given. When that path lives under a home directory or a git worktree, the
# `_apt` sandbox user cannot traverse it and apt fails with:
#   pkgAcquire::Run (13: 权限不够)
# This script first copies the .deb into a world-readable /tmp directory, so
# apt's sandboxed downloader can read it no matter where the build lives.
#
# Usage: scripts/install-desktop.sh [DEB] [--run]
#   DEB    optional explicit package path; defaults to the newest
#          target/debian/palm-pad_*.deb
#   --run  start `palmpad-desktop` as the current user after installing
#
# Never run this script with sudo; it calls sudo for the install step only.

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
run_after=false
deb_arg=""

for arg in "$@"; do
  case "$arg" in
    --run) run_after=true ;;
    -h|--help)
      sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    -*)
      printf 'unknown option: %s\n' "$arg" >&2
      exit 2
      ;;
    *) deb_arg="$arg" ;;
  esac
done

if [ "$(id -u)" -eq 0 ]; then
  printf 'Run this script as your desktop user, not with sudo; it elevates only apt.\n' >&2
  exit 2
fi

if ! command -v apt >/dev/null 2>&1; then
  printf 'apt is required (Debian/Ubuntu). Use the AppImage for other distributions.\n' >&2
  exit 2
fi

find_deb() {
  if [ -n "$deb_arg" ]; then
    printf '%s\n' "$deb_arg"
    return
  fi
  local found
  found="$(find "$root/target/debian" -maxdepth 1 -type f -name 'palm-pad_*.deb' 2>/dev/null | sort | tail -1)"
  if [ -z "$found" ]; then
    # A bundle might have been built into a sibling target directory.
    found="$(find "$root" -maxdepth 3 -type f -path '*/debian/palm-pad_*.deb' 2>/dev/null | sort | tail -1)"
  fi
  printf '%s\n' "$found"
}

deb="$(find_deb)"
if [ -z "$deb" ] || [ ! -f "$deb" ]; then
  printf 'No .deb found. Build one first:\n  scripts/build-bundle.sh deb\n' >&2
  exit 1
fi

printf 'PalmPad installer\n'
printf '  package : %s\n' "$deb"
printf '  package : palm-pad   command : palmpad-desktop   display : PalmPad\n'

tmp="$(mktemp -d /tmp/palmpad-install.XXXXXX)"
cleanup() { rm -rf "$tmp"; }
trap cleanup EXIT INT TERM

# 0755/0644 so the unprivileged `_apt` user can read the file and its parent.
chmod 0755 "$tmp"
cp -- "$deb" "$tmp/palm-pad.deb"
chmod 0644 "$tmp/palm-pad.deb"

printf '\nInstalling with apt (sudo may ask for 密码)…\n'
sudo apt install -y "$tmp/palm-pad.deb"

printf '\nInstalled. Start it with `palmpad-desktop`, or pick "PalmPad" in the app menu.\n'

if [ "$run_after" = true ]; then
  printf 'Starting PalmPad in the background…\n'
  setsid palmpad-desktop >/dev/null 2>&1 < /dev/null &
  sleep 1
  if pgrep -a palmpad-desktop >/dev/null 2>&1; then
    printf 'PalmPad is running (logs: ~/.local/share/palmpad/logs/palmpad.log).\n'
  else
    printf 'PalmPad did not stay running; start it in a terminal to see the error:\n  palmpad-desktop\n' >&2
  fi
fi
