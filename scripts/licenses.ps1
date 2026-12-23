# Collects library licences into one file. The release ships it next to the program.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'
$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -AsHashtable
$packages = $meta.packages | Where-Object { $_.source } | Sort-Object { $_.name }, { $_.version }
$text = foreach ($p in $packages) {
    '=' * 80
    "$($p.name) $($p.version) | $($p.license) | $($p.repository)"
    ''
    Get-ChildItem (Split-Path $p.manifest_path) -File |
        Where-Object Name -Match '^(licen[cs]e|copying|notice|unlicense)' |
        ForEach-Object { Get-Content $_ -Raw }
}
$text | Set-Content $Out -Encoding utf8
Write-Host "$($packages.Count) libraries"
