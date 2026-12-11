# Desktop shell (Tauri v2)

Status: **builds and runs on this Linux host** (GTK3 + WebKitGTK 4.1 are
installed). The shell owns the Rust server in-process: it serves the PWA to
phones, shows the pairing QR, asks the local user to approve pairing codes, and
edits device scopes.

## Features

- Starts the server on `0.0.0.0:${PALMPAD_PORT:-12000}` (same pairing, control,
  clipboard and file pipeline as `palmpad`).
- Pairing card: fresh one-time token, QR (SVG), browser URL, "open in browser".
  The token is optional for a native app that only knows the address; the SAS
  approval below still gates the device.
- Pairing approval: an incoming phone triggers a modal with the 6-digit SAS;
  approve/deny happens locally, with a 120 s timeout.
- Device management page: every paired device with online/offline and
  "controlling" badges, a name/ID filter, a summary bar (paired / online /
  lease owner), scope checkboxes (`text`, `pointer`, `files`, `clipboard_read`,
  `clipboard_write`, `preview`, `audio`, `asr`, `commands`) that save
  immediately, and a revoke confirmation dialog. Revocation drops the live
  session on its next frame. Backed by the same `device_summary` shape the
  loopback `/devices` API returns, so both surfaces stay in sync.
- Settings: text insertion mode (clipboard paste / simulated typing / direct
  diff, switched live), the phone's default send mode, HUD mode and opacity,
  the desktop input HUD (show/hide, drag-to-position, reset), and touchpad
  sensitivity / acceleration / inertia / gesture toggle. Every change is
  sanitized, persisted to `settings.json`, applied to the running server and
  pushed to connected phones without a reconnect.
- Closing the main window exits the process. The input HUD stays mapped for
  its whole life, so Tauri's "last window closed" rule would never fire; the
  close handler calls `exit(0)` explicitly.
- Focus guard: text is pasted into whatever window has keyboard focus. If a
  commit arrives while the PalmPad window (or its HUD) owns the focus, the
  sink returns a failure with "先在电脑上点一下要输入的位置" instead of
  silently reporting success; the phone keeps the draft for a retry.
- Audit log card: path, segment count and total size with the rotation policy;
  "导出到数据目录" writes every segment (oldest first) to
  `<data>/audit-export.jsonl`, "立即轮转" moves the live log to
  `audit.1.jsonl`. The same operations exist as `palmpad audit
  status|export|rotate` and loopback `GET /audit`, `GET /audit/export`,
  `POST /audit/rotate`.
- Input HUD: a transparent, always-on-top, click-through window mirrors the
  phone's draft text. It is mapped once after its page loads and kept
  mapped (no `show()` on preview/commit), because GNOME/Wayland gives a
  newly mapped toplevel keyboard focus and would otherwise swallow the
  commit's Ctrl+V. The settings card can hide it or put it into a move mode:
  click-through is temporarily disabled so the card can be dragged, the new
  position is saved to `settings.json` (`input_hud.position`, physical
  pixels) and click-through is restored on "完成调整". A stored position that
  no longer lands on a connected monitor falls back to bottom-centre.
- Loads `<data>/dictionary.json`, `commands.json` and `panels.json` (the phone
  renders the panels as buttons and runs them by id).
- Serves `web/dist` to the phone when `PALMPAD_WEB_DIR` or `web/dist` exists.

Verified on this host: the debug build starts, creates the window, serves
`/health` on 127.0.0.1:12120, and a phone paired through the window UI (token
from the QR card, SAS approved in the modal); `GET /devices` and `audit.jsonl`
show the device. WebKitGTK renders through a GPU/DMABUF surface, so an X11
`GetImage` screenshot of the window comes out blank even though the UI is live.

## Build / run

```bash
cd web && npm run build && cd ..
cd apps/desktop/src-tauri
cargo build                 # debug binary
PALMPAD_WEB_DIR=../../../web/dist cargo run
```

Environment: `PALMPAD_PORT`, `PALMPAD_DATA_DIR`, `PALMPAD_DOWNLOAD_DIR`,
`PALMPAD_WEB_DIR`, `PALMPAD_PREVIEW`, `PALMPAD_AUDIO` (on by default;
`off` or `synthetic` override), `PALMPAD_CLIPBOARD`,
`PALMPAD_CLIPBOARD_WATCH`.

## Installers (Linux)

```bash
cd apps/desktop
npm ci                 # pinned @tauri-apps/cli 2.13.0
npm run bundle         # builds web/dist, then deb + AppImage
npm run verify         # scripts/verify-bundle.sh
```

| Artifact | Path |
|---|---|
| deb | `apps/desktop/src-tauri/target/release/bundle/deb/PalmPad_0.1.0_amd64.deb` |
| AppImage | `apps/desktop/src-tauri/target/release/bundle/appimage/PalmPad_0.1.0_amd64.AppImage` |

Both packages ship the built PWA under `usr/lib/PalmPad/web`, and `web_dir()`
finds it through `app.path().resource_dir()` so phones get the page from an
installed copy too. `scripts/verify-bundle.sh` checks the deb metadata and
payload, the ELF binaries, the AppImage runtime and its extracted payload, and
prints SHA-256 digests. Details and prerequisites: `docs/packaging.md`.

## Not yet done

- System tray: Tauri's tray needs `libayatana-appindicator3-dev`, which is not
  installed here; the window covers the MVP surface. Install it and add the
  `tray-icon` feature for autostart/HUD.
- Code signing, the updater, and Windows/macOS installers (the bundler config
  only lists Linux targets).
- The webview still loads the local settings UI only; the phone PWA is served
  over HTTP as before.
