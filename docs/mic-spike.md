# Phone microphone spike: reverse WebRTC audio + PipeWire virtual source

Status: **validated spike, followed by the MVP implementation** (branch
`decbe/palmpad-mic-spike`; server receive/Opus decode/virtual-mic feed, `mic`
scope, desktop/CLI wiring, PWA top-bar toggle, and `m8_mic` tests). Date:
2026-12-18. The sections below describe the original spike evidence and rules.
Host: Debian 13, PipeWire 1.4.2, WirePlumber + `pipewire-pulse` running, no
`pactl`/`pavucontrol`. `pw-loopback`, `pw-cat`, `pw-record`, `ffmpeg`,
`arecord` are installed.

The spike checks two risks for receiving the phone microphone on the PC:

1. Can the existing `str0m` 0.26 host accept a browser offer that includes a
   `sendonly` audio m-line (and combine it with the existing `recvonly`
   video/audio lines), receive Opus packets via `Event::MediaData`, and decode
   them?
2. Can PCM from the phone be exposed as a normal microphone source through a
   temporary PipeWire `Audio/Source`, visible to PulseAudio clients, and
   cleaned up reliably?

Both are **GO** for the tested paths. Details, evidence, and the minimal
change list follow.

---

## 1. Reverse WebRTC receive in `palmpad-webrtc`

### What changed in the spike

Only `crates/palmpad-webrtc` (plus a dev-dependency for real Opus packets) was
touched:

- `OfferSummary` now splits the audio directions:
  - `has_audio` / `audio_mid`: browser offered `recvonly` audio → host sends
    PC system audio (unchanged).
  - `has_mic` / `mic_mid`: browser offered `sendonly` audio → host receives
    phone microphone.
- `RtcHost` keeps an optional `mic: Option<Track>` and exposes `has_mic()`.
- `HostOutput::MediaData { mid, pt, data }` is returned from
  `handle_event(Event::MediaData)` when `mid` is the negotiated mic m-line.
- `validate_offer`: accepts at most one `audio sendonly` m-line in addition to
  one `audio recvonly` and one `video recvonly`; duplicates are rejected per
  direction.
- `validate_answer`: allows `recvonly` in addition to `sendonly`/`inactive`
  (still rejects `sendrecv` and non-audio/video m-lines).
- `Cargo.toml` gains `palmpad-media = { path = "../palmpad-media", features =
  ["audio"] }` as a dev-dependency so the test uses the real
  `OpusEncoder`/`OpusDecoder` instead of pre-generated packets.

No server, web, or desktop code was changed (see boundaries below).

### Negotiation behavior observed with str0m 0.26

- The old `validate_offer` rejected the phone microphone offer with
  `UnsupportedMedia("audio must be recvonly (got SendOnly)")`, and would also
  reject a combined offer because it forbade a second audio m-line
  (`duplicate audio m-line`). The old `validate_answer` rejected the generated
  `recvonly` answer (`answer media must be sendonly/inactive (got RecvOnly)`).
- str0m itself handles a `sendonly` audio offer correctly: host `Media`
  direction becomes `RecvOnly` and the answer SDP line is `a=recvonly`.
- A single offer containing three m-lines:

  | m-line | offer (phone) | answer (host) | purpose |
  | --- | --- | --- | --- |
  | video | `recvonly` | `sendonly` | PC screen → phone |
  | audio | `recvonly` | `sendonly` | PC system audio → phone |
  | audio | `sendonly` | `recvonly` | phone mic → PC |

  negotiates successfully on one transport (BUNDLE), and the phone can apply
  the answer with `SdpApi::accept_answer`.
- The second audio m-line does not need a separate socket, codec config, or
  special IDs; direction alone distinguishes the two audio tracks.

### Test evidence

`crates/palmpad-webrtc/src/lib.rs` adds:

- `accepts_three_m_lines_video_audio_and_mic`: checks `inspect_offer` and
  `accept_offer` summarize video/audio/mic mids, answer directions are
  `sendonly`/`sendonly`/`recvonly`, and the offerer accepts the answer.
- `receives_phone_microphone_opus_and_decodes_tone`: two str0m endpoints on
  `127.0.0.1`; phone offers `audio sendonly`, encodes **25 × 20 ms** frames of
  a 48 kHz mono 440 Hz sine (amplitude 12000) with `palmpad_media::OpusEncoder`,
  writes them via `offerer.writer(mic_mid)` once ICE is connected. Host drives
  `handle_datagram` / `handle_timeout` / `poll_output`; it receives the packets
  as `HostOutput::MediaData`, checks every `mid`/`pt` and non-empty payload,
  decodes with `palmpad_media::OpusDecoder`, verifies PCM is not silent, RMS is
  in `3000..15000`, and 440 Hz dominates 1000 Hz by >5× (Goertzel). In the
  passing run the pump finished in ~0.55 s with all 25 packets (the loop exits
  as soon as all 25 arrive).
- `rejects_invalid_directions_and_duplicates`: duplicate `audio recvonly`,
  duplicate `audio sendonly`, `video sendonly`, `audio sendrecv`, and an audio
  m-line without payload types are rejected.
- `validate_answer_rejects_sendrecv_and_application`: answer validation still
  rejects `sendrecv` and an injected `m=application` line.

Run result:

```text
$ cargo test -p palmpad-webrtc
running 11 tests
... all ok
test result: ok. 11 passed; 0 failed; 0 ignored
```

### Suggested validation rule table

| Input | Rule |
| --- | --- |
| Empty / oversized SDP | Reject (`EmptyOffer`, `OfferTooLarge`, `InvalidSdp`) |
| m-line type | Only `video` and `audio`; `application`/SCTP rejected |
| Disabled m-line (port=0) | Skipped (does not count as media) |
| Video direction | Only `RecvOnly`; `SendOnly`/`SendRecv`/`Inactive` rejected |
| Audio direction | `RecvOnly` (host sends system audio) or `SendOnly` (host receives mic); `SendRecv`/`Inactive` rejected |
| Duplicate video `recvonly` | Rejected |
| Duplicate audio `recvonly` | Rejected |
| Duplicate audio `sendonly` (mic) | Rejected |
| Active m-line with no payload types | Rejected (`InvalidSdp`) |
| Offer with no active video/audio/mic | Rejected |
| Answer m-lines | Only video/audio; direction `SendOnly`/`RecvOnly`/`Inactive`; `SendRecv` and `application` rejected; empty answer rejected |

Note: `validate_answer` is direction-generic because it only sees the answer
SDP. The three-m-line test checks the per-mid mapping (`sendonly`, `sendonly`,
`recvonly`). For production, an optional extra check in `accept_offer` can
assert the answer direction against the `OfferSummary` mapping.

### Minimal change list for the real feature

Implemented in this spike:

1. `OfferSummary`: add `has_mic: bool`, `mic_mid: Option<Mid>` (keep
   `has_audio`/`audio_mid` meaning host-send audio).
2. `RtcHost`: add `mic: Option<Track>`, select it in `accept_offer`, add
   `has_mic()`.
3. `HostOutput::MediaData { mid, pt, data }` and `handle_event` mapping for
   `Event::MediaData` (filter to the mic mid).
4. `validate_offer` / `validate_answer` rule updates above.
5. Tests + `palmpad-media` audio dev-dependency.

Still required for the full feature (deliberately **not** done in the spike):

- `crates/palmpad-server/src/rtc.rs`:
  - `handle_offer`: treat `summary.has_mic` as active media, gate it behind a
    new `mic` scope (and audit), and ensure the mic path does not require the
    PC audio capture backend.
  - `pump`: handle `HostOutput::MediaData`. **Compilation note:** because
    `HostOutput` gained a variant, the current exhaustive match at
    `crates/palmpad-server/src/rtc.rs:791` fails with `E0004` until a
    `HostOutput::MediaData { .. } => {}` arm (or real handling) is added.
    This file was left untouched per the spike boundary.
  - Decode received Opus packets (`palmpad_media::OpusDecoder`) and write PCM
    into a PipeWire virtual mic sink; metrics/stop handling.
- `palmpad-media`: a concrete Linux `AudioSink` (the trait already exists in
  `crates/palmpad-media/src/lib.rs`). The spike scripts show the command-based
  path; it should use `pw-loopback` + `pw-cat` with a bounded, non-blocking
  writer thread (see PipeWire notes below).
- `web/src/lib/rtcSession.ts`: add an audio transceiver with
  `direction: "sendonly"` and feed it from `getUserMedia`/`MediaStreamTrack`
  (with mute/unmute and proper stop), plus UI/scope plumbing.
- Control protocol / scopes: add the `mic` scope name and permission checks.

### `select_track` and str0m notes

- `select_track` still uses `rtc.writer(mid)` and was **not** changed. In
  str0m 0.26 `Rtc::writer(mid)` checks only session state and media existence,
  not direction; it returned `Some` for the `recvonly` mic m-line, and
  `Writer::payload_params()` returned the negotiated Opus PT because it filters
  configured params by `media.remote_pts()`. The test asserts the host's
  selected PT equals the phone's Opus PT.
- Caveat: `Rtc::writer` docs say it returns `None` when the direction is not
  sending (and `Writer::write` is the send path). Relying on it for receive
  works today but is undocumented. Recommended hardening for the real feature:
  select the receive PT from `rtc.media(mid)?.remote_pts()` +
  `rtc.codec_config().params()` (a small, ~10-line refactor).
- `Event::MediaData.data` is the depacketized Opus payload (no RTP header),
  suitable for `OpusDecoder::decode`. `MediaData` also carries `seq_range`,
  `contiguous`, `time`, and `network_time`; `HostOutput::MediaData` currently
  drops those. If the server needs jitter/loss stats or PLC, add
  `contiguous`/`time` (or `seq_range`) to the variant.
- Audio reordering timeout defaults to 1 s (`reordering_timeout_audio =
  Some(1s)` in str0m config). Contiguous loopback packets were emitted
  immediately, but missing packets can delay delivery until a timeout, so the
  server pump must keep honoring `HostOutput::Timeout`/`handle_timeout`.
- No str0m limitation blocked the reverse path. No extra connection/candidate
  work was needed; all three m-lines share the ICE-lite host transport.

---

## 2. PipeWire virtual microphone spike

### Working commands

```bash
# 1. Temporary mono source + feed node (never selects a default device)
pw-loopback --name palmpad_spike_mic --channels 1 --channel-map '[ MONO ]' \
  --capture-props='node.name=palmpad_spike_mic_in node.description="PalmPad Spike Feed" node.autoconnect=false audio.position=[MONO]' \
  --playback-props='media.class=Audio/Source node.name=palmpad_spike_mic node.description="PalmPad Spike Mic" audio.position=[MONO]'

# 2. Feed 48 kHz mono s16 PCM into the loopback feed node.
#    IMPORTANT: raw mode in this PipeWire version reads stdin / writes stdout;
#    a filename operand is ignored. Always use `-` + redirection.
pw-cat --playback --raw --format s16 --rate 48000 --channels 1 \
  --target palmpad_spike_mic_in - < tone.raw

# 3. Any PipeWire/Pulse client can now record from palmpad_spike_mic
pw-record --raw --format s16 --rate 48000 --channels 1 --target palmpad_spike_mic - > rec.raw
ffmpeg -hide_banner -sources pulse
ffmpeg -hide_banner -loglevel error -f pulse -i palmpad_spike_mic -t 1.2 \
  -f s16le -ac 1 -ar 48000 rec.raw -y
```

### Gotcha found during the spike

In PipeWire 1.4.2, `pw-cat --playback --raw ... <file>` and
`pw-record --raw ... <file>` silently ignore the filename for the raw data:
`pw-cat` reads stdin (EOF with a file operand → silence) and `pw-record` writes
the raw stream to stdout (the verbose log still shows `media.filename = ...`).
Using `-` with shell redirection fixes it. `pw-record ... -` is already the
pattern used by `palmpad-media`'s Linux `CommandSource`; the Rust feed writer
must likewise pipe PCM into `pw-cat`'s stdin (or use the PipeWire API), not
pass a temp file path.

### Reproducible verification script

`scripts/spike-virtual-mic.sh` creates the temporary source, feeds a 2 s
440 Hz sine, captures with both `pw-record` and `ffmpeg -f pulse`, checks
duration/RMS/peak/frequency, verifies cleanup and default-device stability, and
runs the whole create/verify/cleanup cycle twice.

```text
$ scripts/spike-virtual-mic.sh
ok   generated 2 s 440 Hz sine (expected RMS 2895.67)

--- cycle 1: start virtual source ---
ok   cycle 1: pulse source listed: palmpad_spike_mic [PalmPad Spike Mic] (none)
     idle node state: suspended
     pw-record: samples=57344 dur=1.195s rms=2843.4 peak=4095 freq~440Hz (440/1000=93531220/60075)
ok   cycle 1: pw-record captured the fed tone (active state: running)
     ffmpeg-pulse: samples=60246 dur=1.255s rms=2896.0 peak=4095 freq~440Hz (440/1000=110597112/29756)
ok   cycle 1: ffmpeg -f pulse captured the fed tone
ok   cycle 1: nodes, Pulse source, and processes cleaned up

--- cycle 2 (same checks, all ok) ---
ok   default Pulse source unchanged: * alsa_output.pci-0000_00_1f.3.iec958-stereo.monitor [Monitor of 内置音频 数字立体声 (IEC958)] (none)

PASS virtual microphone spike (2 cycles)
```

Exact measured capture results from the script:

| Capture path | Duration | RMS (expected 2895.67) | Peak | Dominant freq |
| --- | --- | --- | --- | --- |
| `pw-record` (native PipeWire) | 1.195 s (1.2 s requested) | 2843.4 | 4095 | ~440 Hz |
| `ffmpeg -f pulse` (PulseAudio client) | 1.255 s (1.2 s requested) | 2896.0 | 4095 | ~440 Hz |

`ffmpeg -hide_banner -sources pulse` lists `palmpad_spike_mic [PalmPad Spike
Mic] (none)`, while the default marked source stays
`alsa_output.pci-0000_00_1f.3.iec958-stereo.monitor`.

### Lifecycle observations

On this host (PipeWire 1.4.2 + WirePlumber + `pipewire-pulse`):

- Creating the loopback makes the PipeWire node visible in ~13 ms and the
  Pulse source visible to `ffmpeg -sources pulse` in ~54 ms (measured by
  polling from process start).
- With no client using the source, the `Audio/Source` node state is
  `suspended` (not running; no continuous CPU work), yet it remains listed for
  applications.
- Connecting a recorder (`pw-record`) moves it to `running`; without a feed it
  records silence (zeros), and with `pw-cat` feeding the tone it records the
  tone at the expected RMS/frequency.
- Stopping the feed/recorder and killing `pw-loopback` removes both nodes and
  the Pulse source; measured node removal was ~289 ms after kill. Two full
  create/verify/cleanup cycles left no stale nodes, processes, or temp files.
- No changes were made to default sink/source, `~/.config/palmpad`, or
  `~/.local/share/palmpad`; the already-running `palmpad-desktop` process and
  its capture stream were left alone. The script used only the
  `palmpad_spike_*` node names.

### Persistent source vs. on-demand start/stop

| Aspect | Persistent loopback (while PalmPad runs) | On-demand (start on mic session, stop after) |
| --- | --- | --- |
| Visibility | Always listed as a microphone; some apps may keep it selected by default | Only listed while the call/mic share is active |
| Startup | ~No delay when the phone stream starts | ~50 ms to be listed by Pulse, plus WirePlumber link setup before first audio; apps that opened their device list earlier may not see it |
| Idle cost | Node suspended when unused (no active streaming CPU) | No node at all when idle |
| Failure cleanup | Must kill `pw-loopback`/`pw-cat` reliably (deadline, process group, parent-death signal); otherwise a stale virtual mic persists | Same, plus cleanup when the RTC session ends or crashes |

Recommendation for the real feature: manage the loopback + feed as child
processes (or PipeWire objects) owned by the server/RTC session; stop the feed
when the phone stream ends; kill the loopback when the desktop app exits or the
mic session ends (consider `PR_SET_PDEATHSIG` / process group if spawning
`pw-loopback` directly). If choosing persistent, document the extra microphone
in the UI; on-demand avoids surprising device lists but must handle apps that
cache device lists. Also use a bounded, non-blocking stdin writer thread for
`pw-cat` so backpressure from a suspended source cannot stall the RTC pump.

---

## Verification commands run

```text
cargo test -p palmpad-webrtc           # 11 passed; 0 failed
cargo test -p palmpad-media --features audio  # 17 passed; 1 ignored (live sink ignored test)
cargo clippy -p palmpad-webrtc --all-targets -- -D warnings  # clean
cargo fmt --all --check                # clean
scripts/spike-virtual-mic.sh           # PASS (2 cycles)
cargo check -p palmpad-server          # expected E0004 (missing HostOutput::MediaData arm; server not modified per boundary)
```

## Not verified / remaining risks

- Real browser ↔ host WebRTC interop was not tested; both endpoints were str0m
  instances on loopback. Browser SDP (`a=sendonly` + `getUserMedia`) and
  codec/SSRC/RED details should be checked in the next step. The host enables
  only plain Opus (no RED), so it should not negotiate RED, but this was not
  observed with a browser.
- Packet loss, DTX, reordering, jitter, and Opus PLC on the receive path were
  not tested. `HostOutput::MediaData` currently drops sequence/timestamp/
  `contiguous` metadata.
- Concurrent sessions / multiple mic streams, session restart, and failure
  cleanup (desktop crash while `pw-loopback` is running) were not tested.
- Audio echo/feedback behavior: the virtual source is an input source; PC
  "system audio" capture uses the sink monitor, not this source, so no loop is
  expected, but this was not tested with the running desktop app. Acoustic
  echo cancellation is out of scope (browser/phone side handles it).
- PipeWire API differences across versions/distros (especially `pw-cat --raw`
  stdin behavior and session-manager policy) may vary; the script targets this
  host's PipeWire 1.4.2. Systems without `pipewire-pulse` will not expose the
  source through PulseAudio clients (`ffmpeg -f pulse`) even though native
  PipeWire clients still see it.
- `palmpad-server` does not compile until the exhaustive `HostOutput` match
  gets a `MediaData` arm (see above); this is expected from the spike boundary
  and intentionally left as the first integration step.
