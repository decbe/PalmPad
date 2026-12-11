# Migrating from the Python app

The Rust app reads the same `dictionary.json` and `commands.json` shapes the
Python app used, and a new `settings.json`. Importing is one command; nothing in
the old app's data directory is modified.

```bash
# See what would happen first (writes nothing)
palmpad migrate --dry-run

# Import into this app's data dir
palmpad migrate

# Import into an explicit directory and keep a JSON report
palmpad migrate --from ~/.local/share/PhoneMic/config \
                    --to ~/.local/share/palmpad \
                    --report /tmp/palmpad-import.json

# Overwrite files that already exist
palmpad migrate --replace
```

`--from` defaults to the Python app's location:

| OS | Path |
|---|---|
| Windows | `%LOCALAPPDATA%\PhoneMic\config` |
| Linux/macOS | `$XDG_DATA_HOME/PhoneMic/config` (or `~/.local/share/PhoneMic/config`) |

`--to` defaults to this app's data dir (`$PALMPAD_DATA_DIR`, else
`$XDG_DATA_HOME/palmpad`, else `~/.local/share/palmpad`).

Without `--replace`, an existing `dictionary.json`, `commands.json` or
`settings.json` makes the command fail before writing anything, so running it
twice cannot destroy hand-edited rules.

## What converts

### `dictionary.json` → `dictionary.json`

Shape-compatible. The importer validates and normalises:

| Situation | Result |
|---|---|
| `id` missing | assigned from the pattern (`ni` + counter for collisions) |
| duplicate `id` | reassigned; the note names the old and new id |
| `replacement` missing | empty, which deletes the match |
| `enabled` missing | `true` |
| unknown `matchType` | rejected (only `literal`, `whole`, `regex`) |
| empty `pattern` | rejected — it would rewrite every phrase |
| invalid `regex` pattern | rejected at import instead of at runtime |

### `commands.json` → `commands.json`

Same normalisation, plus:

| Situation | Result |
|---|---|
| empty `actionParams` | rejected — the command would match and do nothing |
| unknown `actionType` | rejected (only `key`, `exec`) |
| `exec` containing `|`, `>`, `&` | kept, but noted: the new runner has no shell, so those characters are plain arguments |

If a legacy command relied on shell pipelines, rewrite it as a script and point
`actionParams` at the script.

### `settings.json` → `settings.json`

| Legacy key | New key | Notes |
|---|---|---|
| `text_input_mode` | `insert_mode` | `paste` / `type` / `direct`; unknown values fall back to `paste` |
| `mobile_send_mode` | `send_mode` | `""` (unset) and `auto` → `auto`; `manual` → `manual` |
| `mobile_max_records` | `max_records` | clamped to 5–50 |
| `mobile_show_clear_btn` | `show_clear_button` | |
| `mobile_show_quick_bar` | `show_quick_bar` | |
| `mobile_resend_confirm` | `resend_confirm` | |
| `mobile_quick_actions` | `quick_actions` | `{keys, label?}`; invalid buttons and anything past six are dropped |

Everything else is **dropped with a reason**, never silently:

| Legacy key | Why |
|---|---|
| `hud_timeout_sec`, `hud_font_size`, `hud_escape_enabled` | the HUD is not built in the Rust app yet |
| `close_action` | tray/close behaviour belongs to the desktop shell |
| `network_selection_mode`, `last_network_mac` | network selection is automatic; the QR carries the address |
| `auto_start_silent` | belongs to the installer |
| `auth_method` | the protocol always uses Noise plus a 6-digit code and a one-time token |
| `language` | the UI follows the system language |
| `e2ee_algorithm` | encryption is fixed to Noise + XChaCha20-Poly1305 |
| anything unknown | reported as unknown to this build |

A `quick_actions` entry without a `label` keeps the built-in translated name, so
switching the UI language still renames default buttons. A label the user chose
survives verbatim.

## How the server uses the imported settings

- `insert_mode` selects the text backend at startup (`paste` / `type` / `direct`).
  `PALMPAD_TEXT_MODE` still overrides it for one-off runs and tests.
- `send_mode` becomes the `auto_send` value sent to every phone at session start,
  so an imported `manual` preference means the phone leaves text in the composer.
- `quick_actions`, `show_quick_bar`, `show_clear_button`, `resend_confirm` and
  `max_records` are loaded, validated and kept for the phone settings UI; the
  current PWA still has its own local toggles for those.

Startup prints what was loaded:

```
rules:    12 dictionary, 4 commands (from ~/.local/share/palmpad)
settings: insert=direct, send=manual, quick=4 (from ~/.local/share/palmpad/settings.json)
```

## Report format

`--report FILE` writes JSON:

```json
{
  "dictionary": 2,
  "commands": 2,
  "settings": { "insert_mode": "direct", "send_mode": "manual", "max_records": 50, "...": "..." },
  "notes": [
    { "kind": "dictionary", "name": "重复", "fate": "rewritten",
      "detail": "duplicate id 'd1' replaced with '打开'" },
    { "kind": "settings", "name": "hud_timeout_sec", "fate": "dropped",
      "detail": "the HUD is not built in the Rust app yet" }
  ]
}
```

`fate` is one of `imported`, `rewritten`, `dropped`, `rejected`. A rejected item
is one the new app refuses to run; a dropped one is a setting with no
counterpart. Both are listed, so nothing disappears quietly.

## Tests

- `palmpad-server` unit tests (15): per-field conversion, id repair, invalid
  rules, dropped-key reasons, clamping, and a round trip through
  `commands::load_from_dir`.
- `crates/palmpad-cli/tests/migrate_cli.rs` (3): drives the real binary —
  dry run writes nothing, a real import produces files the server loads, a
  second run without `--replace` fails, and a missing legacy directory reports
  `--from`.
- `crates/palmpad-server/tests/m4_migrate.rs` (4): the server reads and clamps
  the imported settings; a live session receives `auto_send=false` from an
  imported `manual` preference; the default is `auto`; and the whole path
  (legacy files → `read_legacy` → `write_imported` → server → phone) works.
