# Install Valve's Steam Streaming audio driver (ECL-2.0) and configure the
# Steam Streaming Microphone render/capture pair for phone microphone routing.
# Run elevated (the launcher requests UAC). Idempotent.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$dir = Join-Path $root 'x64'

$inf = Join-Path $dir 'SteamStreamingMicrophone.inf'
$speakers = Join-Path $dir 'SteamStreamingSpeakers.inf'
if (-not (Test-Path $inf)) { throw "missing $inf" }

# pnputil verifies the WHQL catalog; Windows may require a reboot to finish
# root-enumerated device installation (exit code 3010).
foreach ($candidate in @($inf, $speakers)) {
  if (-not (Test-Path $candidate)) { continue }
  $output = & pnputil /add-driver $candidate /install 2>&1
  $code = $LASTEXITCODE
  Write-Output ($output -join "`n")
  if ($code -ne 0 -and $code -ne 3010) {
    throw "pnputil failed for $candidate (exit $code)"
  }
}

# Wait for the audio endpoints to appear, then configure both sides.
$deadline = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $deadline) {
  $result = & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'configure.ps1') 2>&1
  if ($LASTEXITCODE -eq 0) {
    Write-Output ($result -join "`n")
    Write-Output 'Steam Streaming Microphone is ready.'
    exit 0
  }
  Start-Sleep -Seconds 2
}
Write-Output ($result -join "`n")
throw 'Steam Streaming Microphone endpoints did not become ready; a reboot may be required.'
