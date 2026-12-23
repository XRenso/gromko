# Собирает Gromko и заменяет работающую программу. Микрофон прерывается на пару секунд.
# -BuildOnly: только собрать, работающую программу не трогать.
param([switch]$BuildOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$dir = Join-Path $root 'target\release'
$exe = Join-Path $dir 'gromko.exe'
$old = Join-Path $dir 'gromko-old.exe'
# Так программа называлась раньше: останавливаем и убираем, чтобы не спорили за микрофон.
$renamed = Join-Path $dir 'mic-fx.exe'
$env:Path = "$HOME\.cargo\bin;$env:Path"

function Get-Running {
    Get-Process gromko, gromko-old, mic-fx -ErrorAction SilentlyContinue | Where-Object { $_.Path -in $exe, $old, $renamed }
}

# Запущенный файл перезаписать нельзя, но можно переименовать. Если занято и запасное имя
# (прошлый раз был -BuildOnly), то работает старая копия, а gromko.exe свободен.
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
    Write-Host 'Сборка не удалась, прежняя версия на месте.'
    exit 1
}
if ($BuildOnly) { Write-Host 'Собрано. Новая версия заработает после перезапуска Gromko.'; exit 0 }

Get-Running | Stop-Process -Force
Start-Sleep 1
Remove-Item $old, $renamed -ErrorAction SilentlyContinue
Start-Process $exe '--start'
Write-Host 'Новая версия запущена.'
