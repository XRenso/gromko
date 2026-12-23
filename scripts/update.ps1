# Builds Gromko and replaces the running program. The microphone stops for a few seconds.
# -BuildOnly: only build, leave the running program alone.
param([switch]$BuildOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$dir = Join-Path $root 'target\release'
$exe = Join-Path $dir 'gromko.exe'
$old = Join-Path $dir 'gromko-old.exe'
# The old name of the program: stop and remove it, so that they do not fight for the microphone.
$renamed = Join-Path $dir 'mic-fx.exe'
$env:Path = "$HOME\.cargo\bin;$env:Path"

function Get-Running {
    Get-Process gromko, gromko-old, mic-fx -ErrorAction SilentlyContinue | Where-Object { $_.Path -in $exe, $old, $renamed }
}

# A running file cannot be overwritten, but it can be renamed. If the spare name is taken too
# (the last run was -BuildOnly), then the old copy is running and gromko.exe is free.
if (Test-Path $exe) {
    try { Remove-Item $old -ErrorAction Stop } catch { }
    if (-not (Test-Path $old)) { Move-Item $exe $old }
}
Push-Location $root
cargo build --release
$built = $LASTEXITCODE -eq 0 -and (Test-Path $exe)
Pop-Location

if (-not $built) {
    if (-not (Test-Path $exe) -and (Test-Path $old)) { Move-Item $old $exe }
    Write-Host 'The build failed, the previous version is still there.'
    exit 1
}
if ($BuildOnly) { Write-Host 'Built. The new version will work after Gromko restarts.'; exit 0 }

Get-Running | Stop-Process -Force
Start-Sleep 1
Remove-Item $old, $renamed -ErrorAction SilentlyContinue
Start-Process $exe '--start'
Write-Host 'The new version is running.'
