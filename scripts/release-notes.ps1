# Makes the text of a release: the section of this version from CHANGELOG.md and the common footer.
param([Parameter(Mandatory)][string]$Version, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$log = Get-Content "$root/CHANGELOG.md" -Raw
$found = [regex]::Match($log, "(?ms)^## $([regex]::Escape($Version))\r?\n(.+?)(?=^## |\z)")
if (-not $found.Success) { throw "CHANGELOG.md has no section $Version" }
$footer = Get-Content "$root/.github/release-footer.md" -Raw
"## What is new`n`n" + $found.Groups[1].Value.Trim() + "`n" + $footer | Set-Content $Out -Encoding utf8
