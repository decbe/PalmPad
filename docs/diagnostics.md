# Diagnostics and log export

When something is wrong, the first question is always "what is this install,
what did it load, and what did it actually do?". `palmpad diagnose`
answers that in one command and produces output that is safe to paste into a
bug report.

```bash
# Human-readable summary
palmpad diagnose

# Machine-readable, for tooling
palmpad diagnose --json

# Both: print, and write a bundle to a file
palmpad diagnose --export ~/palmpad-report.json

# Look at a different install, and more history
palmpad diagnose --data-dir /srv/palmpad --audit-tail 100
```

| Option | Meaning |
|---|---|
| `--json` | print the report as JSON instead of text |
| `--export FILE` | also write the report to `FILE` (JSON); the parent directory is created |
| `--audit-tail N` | how many recent audit events to include (default 20, capped at 500) |
| `--data-dir DIR` | inspect `DIR` instead of this app's data dir |

The command never starts the server, never writes to the data directory, and
never creates `devices.db` when no phone has paired — a diagnosis must not
change what it measures.

## What the report contains

| Section | Fields |
|---|---|
| app | name, version, protocol version, whether the Opus/PipeWire audio lane was compiled in |
| platform | OS, architecture, family |
| data dir | path, present or missing |
| files | `settings.json`, `dictionary.json`, `commands.json`, `devices.db`, `audit.jsonl` — path, existence, byte size |
| config | dictionary rule count, command count |
| settings | insert mode, send mode, record cap, the three phone booleans, quick-action count, `extra` keys this build kept but does not interpret, and whether the file parsed |
| audit | path, size, total line count, the last N events (redacted), count of unparsable lines |
| devices | id, name, scopes, revoked flag, created/last-seen, **key prefix only** |
| environment | every `PALMPAD_*` variable in effect, with secret-looking ones blanked |
| warnings | what looks wrong: missing audit log, unparsable config, wrong JSON shape |

## Why it is safe to share

`audit.jsonl` deliberately records *what happened*, not *what was said*: a
`text_commit` entry carries `{"chars": 3}`, not the three characters. The
diagnostic report still redacts defensively, because a hand-written or
future entry could carry content:

- Any audit detail key containing `text`, `content`, `clipboard`, `payload`,
  `keys`, `secret`, `token` or `password` is replaced with `"[redacted]"`.
  Matching is case-insensitive substring, so `clipboard_text` is covered by
  both `clipboard` and `text`.
- Redaction recurses into arrays, so `{"files": [{"path": …, "content": …}]}`
  loses only the content.
- A device's public key appears as its first four bytes (`abababab…`), enough
  to tell two printers apart, not enough to be a key.
- `PALMPAD_*` variables whose names contain `TOKEN`, `SECRET`, `KEY` or
  `PASSWORD` show `[redacted]`.

The CLI end-to-end tests assert this positively: a fixture audit line carrying
`"text": "秘密内容"` must produce a report that contains `[redacted]` and does
**not** contain `秘密内容`.

## Reading the audit tail

Each line is one JSON object, oldest last:

```json
{"ts":1765324801,"event":"text_commit","device_id":"…","device_name":"Pixel","detail":{"chars":4}}
```

`ts` is Unix seconds; `diagnose` renders it as `YYYY-MM-DD HH:MM:SS UTC` using
a small days-from-civil conversion (no date dependency). Events are names like
`pair`, `text_commit`, `command_run`, `file_offer`, `preview_start`,
`audio_start`, `asr_start`, `asr_stop`, `asr_result`, `asr_error`,
`asr_cancel`, `device_revoked`, `permission`.

For very large logs (over 8 MiB) only the last 256 KiB is read, so the total
line count is reported as the file size instead of an exact count. The tail is
still correct; only the "how many lines in total" number degrades.

## Warnings instead of failures

Every degradation is reported, never fatal:

| Situation | Report |
|---|---|
| data dir missing | warning; all file entries show `missing` |
| no `audit.jsonl` | warning: "start the server once to create it" |
| no `devices.db` | warning: "no phone has paired yet"; the file is not created |
| `dictionary.json` is `{"rules": []}` | warning: "not a JSON array; the server ignores it" |
| `commands.json` is not JSON | warning: "not valid JSON; the server ignores it" |
| `settings.json` is `["nope"]` | warning: "falls back to defaults", `settings.valid = false` |
| unreadable `devices.db` | warning with the SQLite error; other sections still filled |

That shape matters: a wrong-shaped rule file is exactly the situation a user
reports as "my dictionary does nothing", and the server silently ignores such
a file. `diagnose` is the only place that says so out loud.

## Examples

Text mode:

```
palmpad 0.1.0 — protocol 1
platform   linux x86_64 (unix); opus audio: not built
data dir   /home/me/.local/share/palmpad (present)
files
  settings   /home/me/.local/share/palmpad/settings.json   312 B
  dictionary /home/me/.local/share/palmpad/dictionary.json 1.2 KiB
  …
config     12 dictionary, 4 commands, 2 panels (9 buttons)
settings   insert=direct send=manual max_records=20 quick_actions=4 quick_bar
audit      /home/me/.local/share/palmpad/audit.jsonl (87 lines, last 2)
  2025-12-10 09:14:02 UTC pair             Pixel
  2025-12-10 09:14:03 UTC text_commit      Pixel {"chars":3}
devices    1
  Pixel                id=3f2a… key=abababab… scopes=text,pointer,…,apps last_seen=2025-12-10 09:14:03 UTC
environment
  PALMPAD_AUDIO=synthetic
```

JSON mode is the same data, and `--export` writes exactly those bytes.

## Tests

- `crates/palmpad-server/src/diagnostics.rs` (9 unit tests): full summary of a
  fixture, tail bounded and capped even when the caller asks for 10,000, missing
  audit log as a warning, wrong-shaped rule files reported, recursive
  redaction, rendered sections, JSON export parseable, timestamp conversion
  against known dates, byte-size units.
- `crates/palmpad-cli/tests/diagnose_cli.rs` (7 end-to-end tests against the
  real binary): text output summary and redaction, `--json` shape,
  `--export` creating its parent directory, `--audit-tail` honoured, paired
  devices listed with only a key prefix, an empty directory left empty, and
  `--help` / bad options behaving explicitly.

The registry is opened read-only (`SqliteDeviceStore::open_read_only`), so a
report on a fresh install leaves no `devices.db` behind; the CLI test asserts
the directory is still empty afterwards.
