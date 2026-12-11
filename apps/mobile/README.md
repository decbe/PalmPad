# Mobile shell (Tauri v2, Android/iOS)

Status: **Android debug and signed release APKs build and run in the emulator**
on this Linux host (user-local JDK 17 + Android SDK 35 + NDK r26b). The UI is the
shared Svelte PWA; the Rust host currently only boots Tauri (transport stays in
the WebView). iOS is not available here (requires macOS + Xcode).

Verified on an Android 15 `google_apis` x86_64 emulator:

- Signed release (`release/PalmPad-0.1.0-arm64.apk`, 6.1 MB, minSdk 24): the
  same tree built for `x86_64` installs, launches, pairs against `palmpad`
  over `ws://` and shows `已连接` (audit `pair` from `PalmPad · Android`).
- App installs, launches, and shows the manual host/token form (the page is
  loaded from `tauri.localhost`, so it cannot use `location.host`).
- XX pairing against the real `palmpad`, with the 6-digit SAS approved on
  the PC, then `TextCommit` reaching the PC (`[commit] PWA · Linux x86_64 hello`).
- After reinstall, the stored device identity reconnects with Noise `IK`
  without a token.
- The rebuilt UI (7 tabs) works in the WebView: `预览` streams synthetic JPEG
  frames at 2 fps (frame counter and size advance), `面板` renders the PC's
  `panel_list` and a tap runs the macro (`已执行`, audit `macro_run`), `文件`
  lists and downloads from the PC share folder (`已下载 示例.txt`, audit
  `file_fetch_done`), and `音频` shows the expected "no Opus encoder" message
  for a default build.
- The device announces itself as `PalmPad · Android` rather than
  `PWA · Linux x86_64`.
- The `识别` tab streams the microphone: the first tap shows the Android
  microphone prompt, and after granting it the phone uploaded 812 Opus frames
  (`识别中 · 已上传 440 帧`); the PC logged `asr_stream` and
  `asr_stop {frames: 812}`. The emulator's virtual microphone is silent, so no
  utterance was detected.
- `env(safe-area-inset-top)` pads the header below the status bar.

Screenshots: `docs/assets/android-emulator-connected.png` and
`docs/assets/android-emulator-inserted.png`.

## Target

- Rust host owns WebSocket/Noise/three lanes/Opus/cpal/clipboard/Keystore and
  LAN discovery (mDNS + beacon + deep scan).
- Svelte UI talks to the host over Tauri IPC; it never opens the PC page and
  never depends on browser secure-context rules.
- Android: foreground service (`microphone` type), `RECORD_AUDIO`, `INTERNET`,
  local network permissions; signed APK first.
- iOS: audio session for background playback, microphone/local network usage
  descriptions, encryption export compliance; TestFlight/Ad Hoc first.

## Build

Environment (also exported by `~/.bashrc` under `PALMPAD_TOOLCHAIN`):

```bash
export JAVA_HOME="$HOME/.local/opt/jdk17"
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export NDK_HOME="$ANDROID_HOME/ndk/26.1.10909125"
export PATH="$HOME/.cargo/bin:$JAVA_HOME/bin:$ANDROID_HOME/platform-tools:$PATH"

cd web && npm run build          # the shell packages web/dist
cd ../apps/mobile
npm install
npx tauri android init --ci      # once; generated project lives in src-tauri/gen/android
npx tauri android build --debug --apk --target x86_64   # emulator
npx tauri android build --debug --apk --target aarch64  # phone (debug)
npx tauri android build --apk --aab --target aarch64    # signed release (phone)
```

Release signing reads `signing/palmpad-release.jks` through
`src-tauri/gen/android/keystore.properties`; both are git-ignored. **Back up the
keystore and its password**: an update signed with a different key will not
install over the current app. Without `keystore.properties` the release build
falls back to an unsigned APK. The size profile for the thin Tauri shell is in
`src-tauri/Cargo.toml` (`opt-level = "z"`, LTO, stripped symbols), which keeps
the arm64 APK at ~6 MB.

Both debug and release manifests allow cleartext traffic
(`usesCleartextTraffic=true`), so the WebView can reach `ws://<PC-LAN-IP>:12000`;
Noise encrypts the payloads. The page is loaded from `tauri.localhost`, so the
UI shows a manual "电脑地址" form; the pairing token is optional. On this host
`10.0.2.2:12000` did not reach the server; using the host's LAN address (e.g.
`192.168.110.25:12100`) worked from the emulator. First pairing without a token
still goes through Noise `XX` and the 6-digit SAS, which the user approves on
the PC. A token taken from the QR is single-use and valid for 120 seconds, so
enter it promptly after starting the server.

### Layout on old Android WebViews

The Redmi Note 8 Pro (Android 10) runs two different engines: MIUI Browser
17.1.6 is Chromium 100 and the system WebView is 83. Neither knows `dvh`, so
`app.css` keeps a `height: 100%` fallback before `height: 100dvh`; without it
the app collapses to its content height and leaves the bottom half empty.
Neither reports display-cutout/system-bar insets through
`env(safe-area-inset-*)` (the probe returns `0px` with `viewport-fit=cover`),
so `MainActivity` stays edge-to-edge and pads `android.R.id.content` with the
`systemBars | displayCutout` insets. Probe results on that phone: viewport
`824x321` in landscape (`dpr=2.75`, `screen 851x393`), `100dvh` unsupported,
flex `gap`/`inset`/`clamp` supported.

## Emulator

```bash
$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager create avd \
  -n palmpad -k "system-images;android-35;google_apis;x86_64" --device pixel_6
$ANDROID_HOME/emulator/emulator -avd palmpad -no-snapshot -no-audio \
  -gpu swiftshader_indirect &
adb wait-for-device
adb install -r src-tauri/gen/android/app/build/outputs/apk/x86_64/debug/app-x86_64-debug.apk
adb shell am start -n dev.palmpad.mobile/.MainActivity
```

## LAN discovery (implemented)

The Rust host owns discovery; the WebView only ranks and connects.

- Commands: `discovery_start`, `discovery_stop`, `discovery_snapshot`,
  `discovery_scan(mode, ports)` and `discovery_probe(host, port)`. Snapshots
  are pushed on `palmpad:discovery` (throttled to 150 ms), and discovery is
  pre-warmed in `setup` so the first list is usually ready before the WebView
  mounts.
- Transports: mDNS (`_palmpad._tcp.local.`), the UDP beacon on 12001 and an
  on-demand /24 `/health` deep scan. Every result carries `local` (the address
  is on one of this phone's subnets) for ranking.
- Permissions: `ACCESS_NETWORK_STATE`, `ACCESS_WIFI_STATE`,
  `CHANGE_WIFI_MULTICAST_STATE` and `ACCESS_LOCAL_NETWORK` (targetSdk 37).
  `MainActivity` holds a `WifiManager.MulticastLock` in `onResume` and releases
  it in `onPause`; without it many Wi-Fi drivers drop multicast frames.
- `gen/android` is generated. `npx tauri android init` overwrites
  `AndroidManifest.xml` and `MainActivity.kt`; re-apply the permissions and the
  multicast lock if you regenerate the project.
- Emulator NAT does not forward LAN multicast/broadcast reliably. Verify
  discovery on a real device on the same Wi-Fi; the emulator can still exercise
  the deep scan against the host's LAN address.

## Still to do

1. Move transport/Noise into the Rust host and expose it over Tauri commands
   (WebView keeps the UI only).
2. QR scanning / deep link so the phone can fill host + token without typing
   (optional: a first pairing works from the address alone).
3. Android foreground service for microphone; move capture from the WebView
   into the Rust host with cpal + Opus (cross-compile).
4. iOS project (`tauri ios init`) on macOS, audio session, TestFlight.
5. Verify cpal capture, background survival, and permission prompts on a real
   device; record results in `docs/platform-matrix.md`.

## Fallback

If Tauri v2 mobile cannot deliver background capture reliably, fall back to a
thin native shell (Kotlin/Swift) exposing the Rust core via UniFFI, with the
same Svelte UI in a WebView. The protocol and host crates do not change.