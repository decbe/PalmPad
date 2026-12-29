# Packaging the desktop shell

The pure-Rust GPUI shell in `crates/palmpad-desktop` is packaged for all three
desktop platforms:

- **Linux**: Debian package and AppImage (`scripts/build-bundle.sh`).
- **Windows**: portable x64 zip (`scripts/build-windows-bundle.ps1` on Windows,
  or `scripts/build-windows-bundle.sh` cross-compiled from Linux).
- **macOS**: `.app` bundle, DMG and zip (`scripts/build-macos-bundle.sh` on
  macOS).

Every package contains the single shell binary (which owns the in-process
PalmPad server and the native console window) and the built PWA (`web/dist`)
that the server serves to phones, plus the platform launcher/icon/metadata.

The GitHub Actions workflow [`.github/workflows/package.yml`](../.github/workflows/package.yml)
builds all of them remotely. Pushes to `develop`/`main` and `v*` tags, plus
manual `workflow_dispatch` runs, upload one artifact per platform
(`PalmPad-linux-x86_64`, `PalmPad-windows-x64`, `PalmPad-macos-<arch>`). A `v*`
tag also publishes those files on a GitHub Release. The workflow is not
code-signed or notarized: the macOS app is ad-hoc signed, and Windows uses the
portable zip.

The Linux section below covers the Debian/AppImage payload and its detailed
verification; the [Windows and macOS](#windows-and-macos-packages) section
covers the native bundles.

There is no GTK or WebKitGTK dependency on Linux: the console is drawn by GPUI
(wgpu) and the phone page is served over HTTP by the in-process server. The
only system libraries are the X11/Wayland/xkbcommon stack, fontconfig/freetype,
libopus (audio encode) and PipeWire (screen capture and system audio).

## Linux prerequisites

On a Debian/Ubuntu host:

```bash
# Rust toolchain + Node 20+
cargo --version && node --version && npm --version

# Build libraries for the `video` feature (ScreenCast + PipeWire) and audio
sudo apt install pkg-config libpipewire-0.3-dev

# Runtime libraries for GPUI's X11/Wayland backends, audio and video
sudo apt install libxkbcommon-x11-0 libxkbcommon0 libwayland-client0 libxcb1 \
  libfontconfig1 libfreetype6 libopus0 libpipewire-0.3-0 \
  xdg-desktop-portal xdg-desktop-portal-gnome pipewire wireplumber

# Packaging tools
cargo install cargo-deb --locked
sudo apt install dpkg fakeroot                  # inspect / build the deb
sudo apt install curl                           # to fetch appimagetool on demand

# GNOME only: show tray icons (installed as a Recommends)
sudo apt install gnome-shell-extension-appindicator
```

### Linking `libxkbcommon-x11`

GPUI's X11 backend links `libxkbcommon-x11`. Some distributions ship only the
runtime `libxkbcommon-x11.so.0` without the unversioned `.so` development
symlink. Either install the `-dev` package or create a user-local symlink:

```bash
mkdir -p ~/.local/lib-dev
ln -sf /usr/lib/x86_64-linux-gnu/libxkbcommon-x11.so.0 \
  ~/.local/lib-dev/libxkbcommon-x11.so
```

`scripts/build-bundle.sh` detects `~/.local/lib-dev/libxkbcommon-x11.so` and
passes `-L ~/.local/lib-dev` in `RUSTFLAGS` automatically.

The AppImage build downloads `appimagetool` (plus its bundled `mksquashfs`) into
`target/tools/` on first use; that step needs network access. The deb-only
build does not need the download.

### Screen video (WebRTC) runtime notes

- The `palmpad-desktop` build enables `palmpad-server`'s `audio` and `video`
  features. Video capture needs `xdg-desktop-portal` with a ScreenCast backend
  (GNOME's `xdg-desktop-portal-gnome` on Wayland) and `pipewire`; enabling
  Screen Sharing from the console **or opening the screen viewer on the phone**
  opens the system portal picker so the PC user can approve a monitor. A
  restore token is stored at `<data dir>/screen_cast_restore_token`
  (normally `$XDG_DATA_HOME/palmpad/screen_cast_restore_token`).
- Video is encoded in-process with OpenH264 (compiled from source by Cargo; no
  system OpenH264 development package is needed). Audio capture still invokes
  the session's `pw-record` (PipeWire) or `parec` (PulseAudio) command.
- WebRTC media uses an ephemeral UDP port bound to the concrete host IPv4
  address that serves the phone; the firewall must allow inbound UDP from the
  LAN (the TCP port alone is not enough). `PALMPAD_RTC_BIND` can override the
  bind address when the advertised host is not the right interface.
- `PALMPAD_VIDEO=off` disables the video backend (video buttons hidden on the
  phone); `PALMPAD_VIDEO=synthetic` encodes moving colour bars with the same
  OpenH264 configuration for demos and CI without a portal prompt.
- On a headless or unsupported host the Screen Sharing card reports "本机不可用"
  and audio still works over WebRTC (or falls back to `/ws/media`). If the
  browser has no WebRTC or the RTC negotiation/ICE fails, video and the phone
  microphone also fall back to the same `/ws/media` lane; the phone detects this
  from the host's `ws_media` capability.

### macOS / Windows host media notes

- **macOS**: video capture uses ScreenCaptureKit (macOS 12.3+) and VideoToolbox
  H.264; system audio uses a separate ScreenCaptureKit audio stream (macOS
  13+). Both require the user to grant **Screen Recording** in System Settings →
  Privacy & Security. `scripts/build-macos-bundle.sh` copies
  `crates/palmpad-desktop/macos/Info.plist` into the app bundle; it includes
  `NSScreenCaptureUsageDescription`, `NSLocalNetworkUsageDescription` and
  `NSBonjourServices`. Running the unpackaged binary from Terminal inherits
  Terminal's Screen Recording grant.
  `build.rs` compiles `media/native/macos_capture.m` with `cc` and links the
  ScreenCaptureKit/VideoToolbox/CoreMedia/CoreVideo/CoreGraphics/CoreAudio
  frameworks; OpenH264 remains the software fallback.
- **Windows**: screen video uses DXGI Desktop Duplication (GDI BitBlt fallback)
  and Media Foundation H.264 (hardware MFT preferred, OpenH264 fallback); system
  audio uses WASAPI loopback on the default render endpoint. It needs an
  interactive desktop session (not session 0 / a service). The native zip ships
  the VC++ runtime DLLs next to `palmpad.exe` so it runs without installing the
  redistributable. `PALMPAD_VIDEO_DISPLAY` selects a monitor index or
  `\\.\DISPLAYn`; `PALMPAD_VIDEO` / `PALMPAD_AUDIO` keep their
  `off|synthetic` overrides.
- Both platforms can be probed without a phone using
  `cargo run -p palmpad-media --features video,audio --example capture_probe`
  (prints backend status, a few audio frames' peak level, and writes captured
  Annex-B H.264 to `palmpad_capture_probe.h264`).

## Linux build

One reproducible command builds the PWA first, then both installers:

```bash
scripts/build-bundle.sh            # all: PWA + release binary + deb + AppImage
scripts/build-bundle.sh deb        # deb only (skips AppImage/appimagetool)
scripts/build-bundle.sh appimage   # AppImage only
scripts/build-bundle.sh --skip-web # reuse an existing web/dist
```

Outputs (paths relative to the repo root):

| Artifact | Path | Typical size |
|---|---|---|
| Debian package | `target/debian/palm-pad_0.1.0-1_amd64.deb` | 15 MB |
| AppImage | `target/appimage/PalmPad_0.1.0_amd64.AppImage` | 23 MB |

The deb is described by `[package.metadata.deb]` in
`crates/palmpad-desktop/Cargo.toml` and built by `cargo deb --no-build`.
The AppImage is assembled in `target/appimage/PalmPad.AppDir` (binary, PWA,
desktop entry, icons, `AppRun`) and packed by `appimagetool` with
`APPIMAGE_EXTRACT_AND_RUN=1` so it works without FUSE.

Both payloads contain the same files:

- `usr/bin/palmpad-desktop`
- `usr/lib/PalmPad/web/` (the built PWA from `web/dist`)
- `usr/share/applications/PalmPad.desktop` and hicolor icons

The deb additionally ships:

- `usr/lib/udev/rules.d/99-palmpad-uinput.rules` (registered as a conffile)
- `debian/postinst` and `debian/postrm` maintainer scripts, which reload udev,
  load `uinput` and add the active desktop user to the `input` group.

`usr/lib/PalmPad/web` is resolved by the binary relative to its executable path
(`<exe-dir>/../lib/PalmPad/web`), so it works both for
`/usr/bin/palmpad-desktop` (deb) and for `AppDir/usr/bin/palmpad-desktop`
(AppImage). The lookup order is `PALMPAD_WEB_DIR`, the installed resource
directory, then a dev checkout's `web/dist` (three unit tests cover it).

## Verify the artifacts

`scripts/verify-bundle.sh` checks the two installers without installing them:

```bash
scripts/verify-bundle.sh
# or point it at a custom bundle directory:
scripts/verify-bundle.sh path/to/target
```

It asserts:

- the deb exists, and its `Package`/`Version`/`Architecture` fields are
  `palm-pad` / `0.1.0` (or `0.1.0-<rev>`) / `amd64`;
- the deb depends on the X11/Wayland/xkbcommon runtime
  (`libxkbcommon-x11-0`, `libxkbcommon0`, `libwayland-client0`, `libxcb1`,
  `libfontconfig1`, `libfreetype6`, `libopus0`) and has **no** GTK, WebKitGTK,
  AppIndicator or libsoup dependency, with no duplicate dependency entries;
- the deb installs `usr/bin/palmpad-desktop`, a `.desktop` entry (with
  `Exec=palmpad-desktop` and `Icon=palmpad-desktop`), icons, the udev rule and
  the PWA at `usr/lib/PalmPad/web/index.html`;
- the unpacked payload binary is an executable 64-bit PIE ELF; `readelf -d`
  shows it links `libxkbcommon-x11.so.0` and no GTK/WebKit/tray libraries;
- the unpacked PWA assets carry the current UI markers (`apps-panel`,
  `history-strip`, `composer-card`, `composer-circle`, `hud-vars`,
  `PALMPAD_TEXT_MODE`);
- the deb installs the uinput rule at
  `usr/lib/udev/rules.d/99-palmpad-uinput.rules` with `TAG+="uaccess"`, ships
  an executable `postinst` that reloads udev and adds the desktop user to the
  `input` group, and an executable `postrm`;
- the AppImage is an executable ELF, its runtime answers
  `--appimage-version`, and its extracted payload contains `AppRun`, the
  binary, the PWA with the same markers, and a desktop entry that execs
  `palmpad-desktop` — also without GTK/WebKit dependencies;
- it prints SHA-256 digests for both files.

A run on this host:

```
ok   deb found: target/debian/palm-pad_0.1.0-1_amd64.deb (15M)
ok   package name is palm-pad
ok   version is 0.1.0
ok   architecture is amd64
ok   depends on the X11/Wayland/xkbcommon runtime without GTK, WebKitGTK or AppIndicator
ok   installs usr/bin/palmpad-desktop
ok   installs a desktop entry
ok   installs application icons
ok   installs the uinput udev rule
ok   bundles the PWA at usr/lib/PalmPad/web/index.html
ok   payload binary is an ELF executable (57155936 bytes)
ok   unpacked PWA is present
ok   unpacked PWA has the full-screen touchpad, app panel, history strip, composer and HUD
ok   desktop entry execs palmpad-desktop and names its icon
ok   binary links the native GPUI stack without GTK, WebKitGTK or AppIndicator
ok   installs the uinput rule and configures it from postinst
ok   AppImage found: target/appimage/PalmPad_0.1.0_amd64.AppImage (23M)
ok   AppImage is an executable ELF
ok   AppImage runtime reports a version (...)
ok   AppImage payload has an AppRun launcher
ok   AppImage payload contains palmpad-desktop
ok   AppImage payload contains the bundled PWA
ok   AppImage PWA has the full-screen touchpad, app panel, history strip, composer and HUD
ok   AppImage binary links the native GPUI stack without GTK, WebKitGTK or AppIndicator
ok   AppImage desktop entry execs palmpad-desktop

SHA-256
8d06119f86fd3be2b142c94bb9916e7d59131147521146345abf10c073e0a662  palm-pad_0.1.0-1_amd64.deb
a7c9a5d8e25c53c10ab6ac4088c2a5072169dca4a454a4505ae4bbc488a085fe  PalmPad_0.1.0_amd64.AppImage

all bundle checks passed
```

Digests change on every rebuild (the packages embed timestamps); compare two
builds of the same commit only as a smoke test, not as a reproducibility claim.

## Install and run

```bash
# Debian/Ubuntu: install from the terminal without the `_apt` sandbox warning
scripts/install-desktop.sh                 # copies the .deb to /tmp, then apt installs it
scripts/install-desktop.sh --run           # …and starts PalmPad afterwards
palmpad-desktop                            # or launch "PalmPad" from the menu

# AppImage, no root
chmod +x target/appimage/PalmPad_0.1.0_amd64.AppImage
./target/appimage/PalmPad_0.1.0_amd64.AppImage
```

Three names are easy to mix up:

| Name | What it is |
|---|---|
| `palm-pad` | Debian package name (`dpkg -l palm-pad`) |
| `palmpad-desktop` | executable / command / desktop-entry `Exec=` |
| `PalmPad` | display name in the application menu and window title |

### Why `sudo apt install ./target/…deb` can fail with `_apt`

`apt` downloads local `./file.deb` paths through its unprivileged `_apt`
sandbox user. A package under `/home/<user>/…` or inside a git worktree is not
readable by `_apt`, so apt aborts with:

```
pkgAcquire::Run (13: 权限不够)
```

`scripts/install-desktop.sh` fixes this by copying the `.deb` into a
`mktemp -d /tmp/palmpad-install.XXXXXX` directory with mode 0755 and the file
with 0644, then installing that copy. If you prefer a manual one-off:

```bash
tmp="$(mktemp -d /tmp/palmpad-install.XXXXXX)"
cp target/debian/palm-pad_*.deb "$tmp/"
chmod 0644 "$tmp"/*.deb
sudo apt install "$tmp"/palm-pad_*.deb
rm -rf "$tmp"
```

`sudo dpkg -i <path>` bypasses the sandbox user, and
`sudo apt -o APT::Sandbox::User=root install ./…deb` also avoids the warning;
both are acceptable alternatives, but keep the file world-readable.

### Start from a development checkout

`scripts/run-desktop.sh` starts the GUI without root and prints the state that
usually explains a failed terminal launch:

```bash
scripts/run-desktop.sh                 # target/release/debug binary, then cargo run
scripts/run-desktop.sh --minimized     # forwarded to palmpad-desktop
```

It checks `web/dist` (and sets `PALMPAD_WEB_DIR`), shows whether a
`palmpad-desktop` process is already running (a second launch is redirected to
the first through the single-instance socket), prints `DISPLAY` /
`WAYLAND_DISPLAY` / the data-directory owner, and refuses to start when
`~/.local/share/palmpad` belongs to root. Build the PWA first if needed:

```bash
cd web && npm install && npm run build
```

`apt install` is the only step needed for input injection: the deb ships the
udev rule and its `postinst` reloads udev, loads `uinput` and grants the active
desktop user access. The AppImage cannot install system files, so AppImage
users still need to run `sudo bash scripts/setup-uinput.sh` once.

Closing the window hides it to the background on X11 (the server and input HUD
keep running); clicking the PalmPad app icon again wakes the hidden window
through the single-instance socket. When a StatusNotifier host is available the
tray menu also restores the window, toggles the desktop input HUD, restarts the
app, or quits. A manual restart launches the replacement in its own systemd
user scope (when available), waits for its startup acknowledgement, and leaves
the old process only after the replacement is running; the console's top bar
exposes the same action.
Without a tray host (GNOME without the AppIndicator extension), the app icon
is still enough to reopen the console. The deb only *recommends*
`gnome-shell-extension-appindicator`; enable it once with
`gnome-extensions enable <uuid>` (Debian's package uses
`ubuntu-appindicators@ubuntu.com`, upstream uses
`appindicatorsupport@rgcjonas.gmail.com`; `gnome-extensions list --system`
prints the right one). A shell restart or re-login is needed if the extension
was installed after the session started. AppImage users must install the
extension themselves. `PALMPAD_TRAY=off` disables the tray and restores
close-to-exit; bare Wayland (where toplevels cannot be hidden) also exits on
close.

The desktop input HUD stays visible but stays out of the way. With no phone
preview it is a compact 180×52 pill (about 6% opacity) at the bottom-centre
anchor; hovering expands it to the full 760×170 translucent card (about 10%
idle opacity before the collapse timer) and reveals the drag handle and lock
control, and the opacity rises to about 97% while hovered or dragged. Opacity
transitions are animated with a critically damped spring (roughly 250 ms) so
entering/leaving hover, previews and collapsing fade smoothly instead of
flashing. After the pointer/focus leaves an empty HUD it waits about 5 seconds,
then collapses back to the compact pill and lowers its opacity; fresh preview
text expands it again immediately and holds it semi-transparent (about 88%)
until the preview clears or auto-hides. Drag directly on the desktop to reposition it, then click
`锁定`/`解锁` to prevent or allow further moves (the lock and position are saved
in settings.json; the stored origin is the expanded card's top-left and the
compact pill keeps the same bottom-centre anchor). The XShape input region
covers only the visible card/pill, so clicks on the transparent margins still
pass through. Close requests targeting the HUD are ignored; if the window is
force-destroyed the shell detects the missing X window and recreates it with
the saved position, lock state, collapsed state and preview text. EWMH
`_NET_WM_STATE_ABOVE` and `SKIP_TASKBAR` are re-asserted after mapping, layout
changes and periodically so the HUD stays on top without taking focus.

The shell selects its backend from `PALMPAD_BACKEND` (`x11`, `wayland`,
`auto`); `auto` picks X11 when `DISPLAY` is set (so it works under
XWayland), otherwise Wayland. The pure-Rust X11 window surgery (card-sized
input region, always-on-top HUD, multi-monitor position restore, pointer hover
polling) is active on the X11 backend; on Wayland the HUD window still renders
and can be dragged, but keep-above and pointer hover are degraded and reported
in the settings page.

The shell binds `0.0.0.0:12000` by default (`PALMPAD_PORT` overrides it; if
occupied it tries 12001–12099 before a temporary port) and prints/serves the
pairing QR. Data (device registry, identity key, audit log, settings) lives
under `$XDG_DATA_HOME/palmpad`; downloads default to `~/Downloads/PalmPad`.

Uninstalling the deb (`sudo apt remove palm-pad`) does not delete that data
directory.

## Legacy Tauri shell

`apps/desktop` (Tauri v2 + GTK3 + WebKitGTK) is kept only as the old shell
until the GPUI shell passes full field acceptance with a real phone. Its
`npm run bundle` / `npm run verify` pipeline is deprecated; use
`scripts/build-bundle.sh` and `scripts/verify-bundle.sh` from the repo root.

## Windows and macOS packages

### Windows

Build on a Windows host with Rust (MSVC toolchain), Node 20+, and the Windows
SDK (`fxc.exe` compiles GPUI's D3D11 shaders):

```powershell
scripts\build-windows-bundle.ps1
# or reuse an existing web/dist:
scripts\build-windows-bundle.ps1 -SkipWeb
```

Output: `target/windows/PalmPad_<version>_win64.zip`, laid out as:

- `PalmPad/palmpad.exe` — the GPUI shell + in-process server
- `PalmPad/web/` — the built PWA
- `PalmPad/PalmPad.cmd` — launcher that points `PALMPAD_WEB_DIR` at `web/`
- `PalmPad/PalmPad-Admin.cmd` — optional UAC launcher for controlling elevated
  apps (Windows UIPI blocks input injection from a normal process into an
  administrator window)
- `PalmPad/*.dll` — VC++ runtime DLLs copied from the build host when present

The release executable uses the Windows GUI subsystem, so launching it does not
open a persistent console window; logs still go to `%LOCALAPPDATA%\PalmPad\logs`.
Closing the console window hides it to the notification-area tray icon instead
of exiting (the server and input HUD keep running). The tray menu restores the
window, toggles the desktop input HUD, toggles screen sharing, reclaims control,
rotates the pairing code, restarts, or exits PalmPad. The zip is self-contained
and needs no installer or UAC elevation unless the target app itself runs
elevated. The script checks that the zip contains the
exe, launcher, PWA index and built assets, and prints its SHA-256.

The Linux cross-compile variant remains available for release automation on
Linux:

```bash
scripts/build-windows-bundle.sh [--skip-web]
```

#### Phone microphone (Windows virtual audio device)

Windows uses Valve's WHQL-signed **Steam Streaming Microphone** render/capture
pair as a virtual microphone: PalmPad writes the phone's 48 kHz mono s16le
PCM into the render endpoint (upmixed to stereo 48 kHz IEEE float) and audio
apps capture it from `Microphone (Steam Streaming Microphone)`. Select
`Microphone (Steam Streaming Microphone)` as the input in calls, games,
streaming or recording software and `Speakers (Steam Streaming Microphone)` as
the app's output when following the MicYou-style loopback setup.

The `scripts/steam-audio/` directory vendors the x64 driver (`*.inf`, `*.sys`,
`*.cat`), `install.ps1`, `configure.ps1`, and `LICENSE-SteamAudio.txt`
(Valve's Eclipse Public License 2.0; the driver binaries are Microsoft
WHQL-signed). The GitHub Actions Windows job sets `PALMPAD_BUNDLE_STEAM_AUDIO=1` by default,
so release zips include `PalmPad/steam-audio/` and
`PalmPad/Install-Steam-Microphone.cmd`. Local builds opt in the same way:

```powershell
$env:PALMPAD_BUNDLE_STEAM_AUDIO = '1'
scripts\build-windows-bundle.ps1
```

The same environment variable works with `scripts/build-windows-bundle.sh`.
Running `Install-Steam-Microphone.cmd` (UAC elevated) installs both driver
INF files with `pnputil /add-driver ... /install` (exit code 3010, reboot
required, is accepted) and configures both endpoints for **2 channels,
48 kHz, 32-bit PCM**, capture master volume **0 dB**, and exclusive mode
**disabled** for both render and capture. PalmPad's `SteamVirtualMic` backend
also applies this configuration idempotently on startup where the OS permits
it; if write access is denied it logs the condition and continues, so running
the elevated installer is recommended. This 2017 kernel driver has not been
relicensed for separate redistribution by Valve beyond ECL-2.0 and should be
treated as an optional, explicit install rather than a silent system driver
installation; on modern Windows with memory integrity enabled, verify the
driver loads before relying on it.

It requires `rustup target add x86_64-pc-windows-gnu`, mingw-w64 + llvm-windres,
a `GPUI_SHADERS_DIR` directory with the `.cso` shaders from a Windows build,
and an Opus static library at `OPUS_LIB_DIR`. The GitHub Actions workflow uses
the native Windows script instead.

### macOS

Build on macOS (Apple Silicon or Intel; the binary matches the host
architecture) with Xcode Command Line Tools, Rust, Node 20+, and Opus:

```bash
brew install opus
scripts/build-macos-bundle.sh
# or reuse an existing web/dist:
scripts/build-macos-bundle.sh --skip-web
```

Outputs under `target/macos/`:

| Artifact | Path |
|---|---|
| App bundle | `target/macos/PalmPad.app` |
| Disk image | `target/macos/PalmPad_<version>_<arch>.dmg` |
| Zipped app | `target/macos/PalmPad_<version>_<arch>.zip` |

The bundle keeps the binary in `Contents/MacOS/palmpad-desktop`, the PWA in
`Contents/Resources/web`, the icon in `Contents/Resources/AppIcon.icns`, and
`crates/palmpad-desktop/macos/Info.plist` (including
`NSScreenCaptureUsageDescription`, `NSLocalNetworkUsageDescription` and
`NSBonjourServices`) in `Contents/Info.plist`. The build script updates the
version keys, verifies the plist and payload, ad-hoc signs the bundle, checks
the signature, and verifies the DMG. The app is not notarized; on first launch
use right-click → Open (or System Settings → Privacy & Security → Open Anyway).

## Remote builds (GitHub Actions)

`.github/workflows/package.yml` runs on pushes to `develop`/`main`, on `v*`
tags, and on manual `workflow_dispatch`:

| Job | Runner | Artifact |
|---|---|---|
| Linux | `ubuntu-latest` | `PalmPad-linux-x86_64` (`.deb`, `.AppImage`, checksums) |
| Windows | `windows-latest` | `PalmPad-windows-x64` (`PalmPad_*_win64.zip`, checksum) |
| macOS | `macos-latest` | `PalmPad-macos-ARM64` (`.dmg`, `.zip`, checksum) |

Each platform job builds the PWA and the release binary itself. Pushing a `v*`
tag also publishes all artifacts on the GitHub Release for that tag.

## Other platforms

The GPUI shell uses GPUI's cross-platform windowing API. Platform input
backends stay in `palmpad-input`; Windows and macOS bundles are built by the
scripts and workflow above. The HUD's X11 window surgery and the ksni tray
remain Linux-specific and degrade gracefully elsewhere.

## Not done

- Desktop code signing/notarization certificates (macOS is ad-hoc signed only;
  Windows is a portable zip rather than a signed MSI/NSIS installer).
- An updater (needs a signed update feed and keys).
- iOS distribution: no build here (needs macOS + Xcode).
- Play Store publishing: a signed Android release now exists at
  `apps/mobile/release/PalmPad-0.1.0-arm64.apk` / `.aab` (arm64, minSdk 24,
  APK Signature Scheme v2, local keystore under `apps/mobile/signing/`,
  git-ignored) and was verified in the emulator; store listing and upload are
  still manual. The keystore must be backed up or future updates cannot install
  over this package.
