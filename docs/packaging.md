# Packaging the desktop shell (Linux)

The Tauri v2 shell in `apps/desktop` is packaged into a Debian package and an
AppImage. Both contain the shell binary, the desktop entry and icons, and the
built PWA (`web/dist`) that the embedded server serves to phones.

Windows (MSI/NSIS) and macOS (DMG/app) bundles are configured by the same Tauri
bundler but need to be built on those systems; see [Other platforms](#other-platforms).

## Prerequisites

On a Debian/Ubuntu host:

```bash
# Rust toolchain + Node 20+
cargo --version && node --version && npm --version

# Tauri v2 Linux dependencies (GTK3 + WebKitGTK 4.1)
sudo apt install libgtk-3-dev libwebkit2gtk-4.1-dev

# AppIndicator: the tray runtime, plus the -dev package the Tauri bundler needs
# to detect the library and add the deb dependency
sudo apt install libayatana-appindicator3-1 libayatana-appindicator3-dev
# GNOME only: show tray icons (installed with the deb as a Recommends)
sudo apt install gnome-shell-extension-appindicator

# to inspect the deb in the verification step
sudo apt install dpkg
```

`linuxdeploy` and `linuxdeploy-plugin-appimage` are downloaded by the Tauri
bundler into `apps/desktop/src-tauri/target/release/bundle/appimage/tools/` on
the first AppImage build, so that step needs network access. The deb-only build
does not.

## Build

One reproducible command builds the PWA first, then both installers:

```bash
cd apps/desktop
npm ci            # installs the pinned @tauri-apps/cli (2.13.0)
npm run bundle    # = npm run web && tauri build
```

Outputs (paths relative to the repo root):

| Artifact | Path | Typical size |
|---|---|---|
| Debian package | `apps/desktop/src-tauri/target/release/bundle/deb/PalmPad_0.1.0_amd64.deb` | 6.5 MB |
| AppImage | `apps/desktop/src-tauri/target/release/bundle/appimage/PalmPad_0.1.0_amd64.AppImage` | 96 MB |

Deb-only or AppImage-only builds are available as `npm run bundle:deb` and
`npm run bundle:appimage`. The `bundle` target list also lives in
`apps/desktop/src-tauri/tauri.conf.json` (`bundle.targets`).

The AppImage is much larger than the deb because linuxdeploy copies the GTK and
WebKitGTK libraries into the image so it can run on hosts that lack them.

## Verify the artifacts

`scripts/verify-bundle.sh` checks the two installers without installing them:

```bash
scripts/verify-bundle.sh
# or, from apps/desktop:
npm run verify
```

It asserts:

- the deb exists, and its `Package`/`Version`/`Architecture` fields are
  `palm-pad` / `0.1.0` / `amd64`;
- the deb installs `usr/bin/palmpad-desktop`, a `.desktop` entry, an icon, and
  the PWA at `usr/lib/PalmPad/web/index.html`;
- the deb also installs `/etc/udev/rules.d/99-palmpad-uinput.rules` and ships an
  executable `postinst` that reloads udev, loads `uinput` and adds the active
  desktop user to the `input` group;
- the unpacked payload binary is an executable ELF and the desktop entry runs
  `palmpad-desktop`;
- the binary in the deb dumps its embedded window UI (`--dump-assets`) and that
  UI is the device management page with its audit controls, not a stale or
  empty shell: `/index.html` must contain `device-filter`, `confirm-yes`,
  `设备管理` and `export-audit`, `/main.js` must contain `list_devices`,
  `set_scopes`, `revoke_device`, `export_audit` and `rotate_audit`, and
  `/style.css` must contain `devices-card` and `chip-online`;
- the AppImage is an executable ELF, its runtime answers
  `--appimage-version`, and its extracted payload contains the binary, the PWA
  and an `AppRun`;
- the AppImage's own copy of the binary passes the same `--dump-assets` device
  page checks (linuxdeploy relinks it, so it is not byte-identical to the deb's
  and has to be inspected separately);
- it prints SHA-256 digests for both files.

Why `--dump-assets` instead of grepping the binary: the window UI is compiled in
by `tauri::generate_context!` and brotli-compressed, so a text search over the
ELF finds nothing even when the page is embedded. The shell also has a unit test
that reads the same assets through `tauri::Assets` and asserts the device page
and audit-control markers, so `cargo test` catches an empty or stale
`apps/desktop/ui` too.

The resource path matters: Tauri's `resource_dir()` for an installed deb is
`/usr/lib/PalmPad`, and `apps/desktop/src-tauri/src/lib.rs::web_dir` looks for
`web/index.html` there before falling back to a dev checkout. That is why the
deb assertion is on `usr/lib/PalmPad/web/index.html` and not just any
`web/` path. The same lookup has three unit tests (explicit override, installed
resource dir, empty resource dir):

```bash
cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml
```

The script also greps the unpacked PWA assets in both payloads for the folder
navigation and input markers (`上一级`, `share-crumbs`, `摇杆`, `屏幕键盘`,
`stick-knob`, `input_warning`), so a stale `web/dist` fails the bundle check
instead of shipping without subdirectory downloads, the joystick or the
on-screen keyboard. The window UI check also asserts the `.modal[hidden]` rule
that keeps dialogs from covering the page and the `input-warning` row that
reports the active injection backend.

A run on this host:

```
ok   deb found: apps/desktop/src-tauri/target/release/bundle/deb/PalmPad_0.1.0_amd64.deb (6.8M)
ok   package name is palm-pad
...
ok   unpacked PWA is present
ok   installs the uinput rule and configures it from postinst
ok   unpacked PWA has the single-screen UI, touchpad, app row and HUD
ok   embedded window UI has the device page and audit controls
...
ok   AppImage payload contains the bundled PWA
ok   AppImage PWA has the single-screen UI, touchpad, app row and HUD
ok   AppImage payload has an AppRun launcher
ok   AppImage carries the device page and audit controls in its embedded UI

SHA-256
c90048225c39e238944974309144bf55bf7956f9f71e96551826265b6b7b0ca6  PalmPad_0.1.0_amd64.deb
d7cc6df2941a560da58a9bfa0d8d4b8890e48965940b1a1f8090cccd63ef8925  PalmPad_0.1.0_amd64.AppImage

all bundle checks passed
```

Digests change on every rebuild (the packages embed timestamps); compare two
builds of the same commit only as a smoke test, not as a reproducibility claim.

## Install and run

```bash
# Debian/Ubuntu
sudo apt install ./PalmPad_0.1.0_amd64.deb
palmpad-desktop          # or launch "PalmPad" from the menu

# AppImage, no root
chmod +x PalmPad_0.1.0_amd64.AppImage
./PalmPad_0.1.0_amd64.AppImage
```

`apt install` is the only step needed for input injection: the deb ships the
udev rule and its `postinst` reloads udev, loads `uinput` and grants the active
desktop user access. The AppImage cannot install system files, so AppImage
users still need to run `sudo bash scripts/setup-uinput.sh` once.

Closing or minimising the window hides it to the system tray; the server keeps
running and the tray menu restores the window or quits. The deb depends on
`libayatana-appindicator3-1` (the binary loads it at runtime) and recommends
`gnome-shell-extension-appindicator`, because GNOME does not draw AppIndicator
icons without that extension; enable it once with `gnome-extensions enable
<uuid>` (Debian's package uses `ubuntu-appindicators@ubuntu.com`, upstream uses
`appindicatorsupport@rgcjonas.gmail.com`; `gnome-extensions list --system`
prints the right one). A shell restart or re-login is needed if the extension
was installed after the session started. AppImage users must install both
packages themselves. `PALMPAD_TRAY=off` disables the tray and restores
close-to-exit.

The shell binds `0.0.0.0:12000` by default (`PALMPAD_PORT` overrides it) and
prints/serves the pairing QR. Data (device registry, identity key, audit log,
settings) lives under `$XDG_DATA_HOME/palmpad`; downloads default to
`~/Downloads/PalmPad`.

Uninstalling the deb (`sudo apt remove palm-pad`) does not delete that data
directory.

## Other platforms

`tauri.conf.json` lists only `deb` and `appimage`, so a build on Windows or
macOS would need that list extended (`msi`/`nsis`, `dmg`/`app`) and, for
signing, the relevant certificates. Nothing in the Rust code is Linux-specific;
the platform input backends are selected in `palmpad-input`.

## Not done

- Desktop code signing and notarization (no certificates).
- The Tauri updater (needs a signed update feed and keys).
- iOS distribution: no build here (needs macOS + Xcode).
- Play Store publishing: a signed Android release now exists at
  `apps/mobile/release/PalmPad-0.1.0-arm64.apk` / `.aab` (arm64, minSdk 24,
  APK Signature Scheme v2, local keystore under `apps/mobile/signing/`,
  git-ignored) and was verified in the emulator; store listing and upload are
  still manual. The keystore must be backed up or future updates cannot install
  over this package.