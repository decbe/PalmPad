#!/usr/bin/env bash
# Spike: verify a temporary PipeWire virtual microphone driven by raw PCM.
#
# Creates a mono `Audio/Source` through `pw-loopback` (never touching the
# default sink/source), feeds it 48 kHz mono 440 Hz PCM with `pw-cat`, and
# checks that PulseAudio clients (`ffmpeg -sources pulse`, `ffmpeg -f pulse`)
# and native PipeWire (`pw-record`) see and capture the tone. Also exercises
# create/verify/cleanup twice to prove the lifecycle leaves no stale nodes or
# processes behind.
#
# Usage: scripts/spike-virtual-mic.sh
#
# Notes from the spike:
# * `pw-cat --raw` and `pw-record --raw` talk raw PCM over stdin/stdout in
#   this PipeWire version (a file operand is ignored), so the script uses `-`
#   and shell redirection.
# * Names are fixed (`palmpad_spike_mic` / `palmpad_spike_mic_in`) and match
#   the documented spike pattern; cleanup kills the exact processes it started.

set -euo pipefail

SRC="${PALMPAD_SPIKE_SRC:-palmpad_spike_mic}"
FEED="${PALMPAD_SPIKE_FEED:-palmpad_spike_mic_in}"
RATE=48000
RECORD_SECS=1.2

for tool in pw-loopback pw-cat pw-record pw-dump ffmpeg python3; do
  command -v "$tool" >/dev/null || {
    printf 'FAIL missing required tool: %s\n' "$tool" >&2
    exit 1
  }
done

work="$(mktemp -d "${TMPDIR:-/tmp}/palmpad-spike-vmic.XXXXXX")"
lb_pid=""
feed_pid=""
rec_pid=""

cleanup() {
  for pid in "$rec_pid" "$feed_pid" "$lb_pid"; do
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
      wait "$pid" 2>/dev/null || true
    fi
  done
  rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

fail() {
  printf 'FAIL %s\n' "$*" >&2
  exit 1
}

ok() {
  printf 'ok   %s\n' "$*"
}

pulse_sources() {
  ffmpeg -hide_banner -sources pulse 2>&1
}

spike_nodes_present() {
  pw-dump 2>/dev/null | grep -q "\"node.name\": \"$1\""
}

node_state() {
  local name="$1"
  if command -v jq >/dev/null 2>&1; then
    pw-dump 2>/dev/null | jq -r --arg n "$name" '
      .[] | select(.type == "PipeWire:Interface:Node")
      | select(.info.props["node.name"] == $n)
      | .info.state' | head -1
  fi
}

wait_source_listed() {
  local attempt
  for attempt in $(seq 1 50); do
    if pulse_sources | grep -q "[[:space:]]$SRC[[:space:]]"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

wait_nodes_gone() {
  local attempt
  for attempt in $(seq 1 40); do
    if ! spike_nodes_present "$SRC" && ! spike_nodes_present "$FEED"; then
      return 0
    fi
    sleep 0.1
  done
  return 1
}

wait_source_state() {
  local want="$1" state attempt
  for attempt in $(seq 1 20); do
    state="$(node_state "$SRC")"
    if [ -z "$state" ] || [ "$state" = "$want" ]; then
      return 0
    fi
    sleep 0.05
  done
  return 0
}

# Default source must stay untouched across create/cleanup.
default_before="$(pulse_sources | grep '^\*' || true)"
[ -n "$default_before" ] || fail "could not determine the default Pulse source"

# 2 s of 48 kHz mono 16-bit sine (ffmpeg's sine default amplitude is 4095).
ffmpeg -hide_banner -loglevel error -f lavfi \
  -i "sine=frequency=440:sample_rate=$RATE:duration=2" \
  -f s16le -ac 1 -ar "$RATE" "$work/sine.raw"
expected_rms="$(python3 - "$work/sine.raw" <<'PY'
import math, struct, sys
raw = open(sys.argv[1], 'rb').read()
samples = struct.unpack('<%dh' % (len(raw) // 2), raw)
print(f"{math.sqrt(sum(s * s for s in samples) / len(samples)):.2f}")
PY
)"
ok "generated 2 s 440 Hz sine (expected RMS $expected_rms)"

analyze_audio() {
  local label="$1" path="$2"
  python3 - "$label" "$path" "$expected_rms" "$RATE" <<'PY'
import math, struct, sys
label, path, expected_rms, rate = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
raw = open(path, 'rb').read()
if len(raw) < 2:
    print(f"FAIL {label}: empty recording", file=sys.stderr)
    sys.exit(1)
samples = struct.unpack('<%dh' % (len(raw) // 2), raw)
n = len(samples)
duration = n / rate
rms = math.sqrt(sum(s * s for s in samples) / n)
peak = max(abs(s) for s in samples)

def goertzel(freq):
    k = round(freq * n / rate)
    w = 2.0 * math.pi * k / n
    coeff = 2.0 * math.cos(w)
    s1 = s2 = 0.0
    for s in samples:
        s0 = s + coeff * s1 - s2
        s2, s1 = s1, s0
    return math.sqrt(max(0.0, s1 * s1 + s2 * s2 - coeff * s1 * s2))

# Coarse then fine peak search around the expected 440 Hz tone.
coarse = max((goertzel(f), f) for f in range(380, 501, 5))
best = max((goertzel(f), f) for f in range(coarse[1] - 5, coarse[1] + 6))
tone, off_tone = goertzel(440.0), goertzel(1000.0)
print(f"     {label}: samples={n} dur={duration:.3f}s rms={rms:.1f} peak={peak} "
      f"freq~{best[1]}Hz (440/1000={tone:.0f}/{off_tone:.0f})")

if not (0.6 <= duration <= 2.5):
    sys.exit(f"FAIL {label}: unexpected duration {duration:.3f}s")
if not (expected_rms * 0.5 <= rms <= expected_rms * 1.5):
    sys.exit(f"FAIL {label}: RMS {rms:.1f} differs from expected {expected_rms:.1f}")
if peak < 2000:
    sys.exit(f"FAIL {label}: peak {peak} too low")
if abs(best[1] - 440) > 5:
    sys.exit(f"FAIL {label}: dominant frequency {best[1]} Hz is not ~440 Hz")
if tone <= off_tone * 5:
    sys.exit(f"FAIL {label}: 440 Hz energy not dominant ({tone:.0f} vs {off_tone:.0f})")
PY
}

run_cycle() {
  local cycle="$1"
  printf '\n--- cycle %s: start virtual source ---\n' "$cycle"
  pw-loopback --name "$SRC" --channels 1 --channel-map '[ MONO ]' \
    --capture-props="node.name=$FEED node.description=\"PalmPad Spike Feed\" node.autoconnect=false audio.position=[MONO]" \
    --playback-props="media.class=Audio/Source node.name=$SRC node.description=\"PalmPad Spike Mic\" audio.position=[MONO]" \
    >"$work/loopback.log" 2>&1 &
  lb_pid=$!

  wait_source_listed || {
    cat "$work/loopback.log" >&2 || true
    fail "cycle $cycle: virtual source $SRC not listed by Pulse"
  }
  ok "cycle $cycle: pulse source listed: $(pulse_sources | grep "$SRC" | head -1 | sed 's/^[[:space:]]*//')"

  # Idle source: exists for any application, suspended until a client connects.
  wait_source_state suspended
  local idle_state
  idle_state="$(node_state "$SRC")"
  [ -z "$idle_state" ] || [ "$idle_state" != running ] ||
    fail "cycle $cycle: idle source unexpectedly running"
  printf '     idle node state: %s\n' "${idle_state:-unknown}"

  # --- native PipeWire capture (pw-record) ---
  pw-cat --playback --raw --format s16 --rate "$RATE" --channels 1 \
    --target "$FEED" - <"$work/sine.raw" >"$work/feed.log" 2>&1 &
  feed_pid=$!
  sleep 0.3
  pw-record --raw --format s16 --rate "$RATE" --channels 1 \
    --target "$SRC" - >"$work/rec_pw.raw" 2>"$work/rec_pw.log" &
  rec_pid=$!
  sleep "$RECORD_SECS"
  local active_state
  active_state="$(node_state "$SRC")"
  [ -z "$active_state" ] || [ "$active_state" = running ] ||
    fail "cycle $cycle: source should be running while recording (got $active_state)"
  kill "$rec_pid" 2>/dev/null || true
  wait "$rec_pid" 2>/dev/null || true
  rec_pid=""
  kill "$feed_pid" 2>/dev/null || true
  wait "$feed_pid" 2>/dev/null || true
  feed_pid=""
  analyze_audio "pw-record" "$work/rec_pw.raw"
  ok "cycle $cycle: pw-record captured the fed tone (active state: ${active_state:-unknown})"

  # --- PulseAudio client capture (ffmpeg -f pulse) ---
  pw-cat --playback --raw --format s16 --rate "$RATE" --channels 1 \
    --target "$FEED" - <"$work/sine.raw" >"$work/feed.log" 2>&1 &
  feed_pid=$!
  sleep 0.3
  timeout --kill-after=1 4 ffmpeg -hide_banner -loglevel error \
    -f pulse -i "$SRC" -t "$RECORD_SECS" -f s16le -ac 1 -ar "$RATE" \
    "$work/rec_ffmpeg.raw" -y >"$work/ffmpeg.log" 2>&1 ||
    fail "cycle $cycle: ffmpeg pulse capture failed: $(cat "$work/ffmpeg.log")"
  kill "$feed_pid" 2>/dev/null || true
  wait "$feed_pid" 2>/dev/null || true
  feed_pid=""
  analyze_audio "ffmpeg-pulse" "$work/rec_ffmpeg.raw"
  ok "cycle $cycle: ffmpeg -f pulse captured the fed tone"

  printf '%s\n' "--- cycle $cycle: cleanup ---"
  kill "$lb_pid" 2>/dev/null || true
  wait "$lb_pid" 2>/dev/null || true
  lb_pid=""
  wait_nodes_gone || fail "cycle $cycle: stale spike nodes remained after cleanup"
  if pulse_sources | grep -q "[[:space:]]$SRC[[:space:]]"; then
    fail "cycle $cycle: source still listed by Pulse after cleanup"
  fi
  if pgrep -f "pw-loopback --name $SRC" >/dev/null 2>&1; then
    fail "cycle $cycle: stale pw-loopback process after cleanup"
  fi
  ok "cycle $cycle: nodes, Pulse source, and processes cleaned up"
}

run_cycle 1
run_cycle 2

default_after="$(pulse_sources | grep '^\*' || true)"
[ "$default_before" = "$default_after" ] ||
  fail "default Pulse source changed: '$default_before' -> '$default_after'"
ok "default Pulse source unchanged: $(printf '%s' "$default_after" | sed 's/^[[:space:]]*//')"
printf '\nPASS virtual microphone spike (2 cycles)\n'
