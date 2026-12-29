# Build the Windows installer payload for the pure-Rust GPUI desktop shell
# (`crates/palmpad-desktop`) on a Windows host with the MSVC toolchain.
#
# Usage: scripts/build-windows-bundle.ps1 [-SkipWeb]
#
# Output:
#   target/windows/PalmPad_<version>_win64.zip
#
# Zip layout (self-contained, no installer needed):
#   PalmPad/palmpad.exe         the GPUI desktop shell + in-process server
#   PalmPad/web/                the PWA served to the phone
#   PalmPad/PalmPad.cmd         launcher that points PALMPAD_WEB_DIR at web/
#   PalmPad/*.dll               VC++ runtime DLLs when present on the build host
#
# The cross-compile variant for Linux hosts is scripts/build-windows-bundle.sh.

param(
    [switch]$SkipWeb
)

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$target = if ($env:CARGO_TARGET_DIR) {
    if ([System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) {
        $env:CARGO_TARGET_DIR
    } else {
        Join-Path $root $env:CARGO_TARGET_DIR
    }
} else {
    Join-Path $root 'target'
}

function Say([string]$Message) {
    Write-Host "==> $Message"
}

function Fail([string]$Message) {
    Write-Error "FAIL $Message"
    exit 1
}

$cargoToml = Join-Path $root 'crates\palmpad-desktop\Cargo.toml'
$versionMatch = Select-String -Path $cargoToml -Pattern '^version = "([^"]+)"' | Select-Object -First 1
if (-not $versionMatch) {
    Fail 'cannot read palmpad-desktop version'
}
$version = $versionMatch.Matches[0].Groups[1].Value
Say "version $version (windows x64)"

# --- web PWA ---------------------------------------------------------------
$web = Join-Path $root 'web'
if (-not $SkipWeb) {
    Say 'building web PWA'
    Push-Location $web
    try {
        if (-not (Test-Path (Join-Path $web 'node_modules'))) {
            npm ci
            if ($LASTEXITCODE -ne 0) { Fail 'npm ci failed' }
        }
        npm run build
        if ($LASTEXITCODE -ne 0) { Fail 'npm run build failed' }
    } finally {
        Pop-Location
    }
}
if (-not (Test-Path (Join-Path $web 'dist\index.html'))) {
    Fail 'web\dist\index.html is missing (run without -SkipWeb)'
}

# --- release binary --------------------------------------------------------
Say "building release binary (palmpad-desktop $version)"
Push-Location $root
try {
    cargo build --release -p palmpad-desktop
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build failed' }
} finally {
    Pop-Location
}
$exe = Join-Path $target 'release\palmpad-desktop.exe'
if (-not (Test-Path $exe)) {
    Fail "release binary not found: $exe"
}

# --- assemble payload ------------------------------------------------------
$outDir = Join-Path $target 'windows'
$stage = Join-Path $outDir 'PalmPad'
Say 'assembling payload'
if (Test-Path $stage) {
    Remove-Item -Recurse -Force $stage
}
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item $exe (Join-Path $stage 'palmpad.exe')
Copy-Item -Recurse (Join-Path $web 'dist') (Join-Path $stage 'web')

# VC++ runtime DLLs are not part of a clean Windows install; ship them next to
# the exe so the portable zip runs without the VC++ redistributable.
foreach ($dll in @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll', 'concrt140.dll')) {
    $src = Join-Path $env:SystemRoot "System32\$dll"
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $stage $dll)
    }
}

$launcher = @'
@echo off
set "PALMPAD_WEB_DIR=%~dp0web"
start "" "%~dp0palmpad.exe"
'@
$launcher = $launcher -replace "`r?`n", "`r`n"
Set-Content -Path (Join-Path $stage 'PalmPad.cmd') -Value $launcher -Encoding Ascii -NoNewline

# Optional UAC launcher for controlling elevated apps (for example streaming
# tools that install with requireAdministrator).
$adminLauncher = @'
@echo off
start "" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath '%~dp0palmpad.exe' -WorkingDirectory '%~dp0' -Verb RunAs"
'@
$adminLauncher = $adminLauncher -replace "`r?`n", "`r`n"
Set-Content -Path (Join-Path $stage 'PalmPad-Admin.cmd') -Value $adminLauncher -Encoding Ascii -NoNewline

# Optional: bundle Valve's Steam Streaming audio driver (ECL-2.0) for the
# phone → PC virtual microphone, enabled by PALMPAD_BUNDLE_STEAM_AUDIO=1.
if ($env:PALMPAD_BUNDLE_STEAM_AUDIO -eq '1') {
    $steamSrc = Join-Path $PSScriptRoot 'steam-audio'
    $micInf = Join-Path $steamSrc 'x64\SteamStreamingMicrophone.inf'
    if (-not (Test-Path $micInf)) {
        Fail "PALMPAD_BUNDLE_STEAM_AUDIO=1 but $micInf is missing"
    }
    $steamStage = Join-Path $stage 'steam-audio'
    Copy-Item -LiteralPath $steamSrc -Destination $steamStage -Recurse -Force
    $steamLauncher = @'
@echo off
start "" powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath 'powershell.exe' -ArgumentList '-NoProfile -ExecutionPolicy Bypass -File ''%~dp0steam-audio\install.ps1''' -WorkingDirectory '%~dp0' -Verb RunAs"
'@
    $steamLauncher = $steamLauncher -replace "`r?`n", "`r`n"
    Set-Content -Path (Join-Path $stage 'Install-Steam-Microphone.cmd') -Value $steamLauncher -Encoding Ascii -NoNewline
    Say 'bundled Steam Streaming Microphone driver'
}

# --- zip -------------------------------------------------------------------
$zip = Join-Path $outDir "PalmPad_${version}_win64.zip"
Say "packing $zip"
if (Test-Path $zip) {
    Remove-Item -Force $zip
}
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stage,
    $zip,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $true
)

# --- verify ----------------------------------------------------------------
$archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
try {
    $names = @($archive.Entries | ForEach-Object { $_.FullName -replace '\\', '/' })
    foreach ($need in @('PalmPad/palmpad.exe', 'PalmPad/PalmPad.cmd', 'PalmPad/web/index.html')) {
        if ($names -notcontains $need) {
            Fail "zip is missing $need"
        }
    }
    if (-not ($names | Where-Object { $_ -like 'PalmPad/web/assets/*' })) {
        Fail 'zip is missing the built PWA assets'
    }
} finally {
    $archive.Dispose()
}

Say 'done:'
Get-Item $zip | Format-List FullName, Length
$hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower()
Write-Host "SHA256 $hash  $(Split-Path -Leaf $zip)"
