<#
.SYNOPSIS
  Builds Marathon's portable Windows zip (docs/PACKAGING.md, "Windows").

.DESCRIPTION
  Builds marathon-desktop in release mode and puts it, libmpv-2.dll, the
  example server config, and a README into dist\Marathon-<version>-x86_64-windows.zip.
  Needs MARATHON_MPV_DIR set (run scripts\windows\fetch-mpv.ps1 first), which
  also supplies libmpv-2.dll.

.PARAMETER Version
  The version in the file name. Default: 0.1.<commit count>, as the other
  release files are named.
#>
[CmdletBinding()]
param(
    [string]$Version
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $repo

if (-not $env:MARATHON_MPV_DIR) { throw 'MARATHON_MPV_DIR is not set; run scripts\windows\fetch-mpv.ps1 first.' }
$dll = Join-Path $env:MARATHON_MPV_DIR 'libmpv-2.dll'
if (-not (Test-Path $dll)) { throw "$dll not found" }

if (-not $Version) {
    $count = (git rev-list --count HEAD).Trim()
    $Version = "0.1.$count"
}

cargo build --release --locked -p marathon-desktop
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$name = "Marathon-$Version-x86_64-windows"
$dist = Join-Path $repo 'dist'
$stage = Join-Path $dist $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null

Copy-Item (Join-Path $repo 'target\release\marathon-desktop.exe') $stage
Copy-Item $dll $stage
Copy-Item (Join-Path $repo 'README.md') $stage
Copy-Item (Join-Path $PSScriptRoot 'README-Windows.txt') $stage
Copy-Item -Recurse (Join-Path $repo 'config') (Join-Path $stage 'config')

$zip = Join-Path $dist "$name.zip"
if (Test-Path $zip) { Remove-Item $zip }
Compress-Archive -Path $stage -DestinationPath $zip

# The zip must hold what a user needs to start the player.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$entries = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    $names = $entries.Entries | ForEach-Object { $_.FullName -replace '\\', '/' }
} finally {
    $entries.Dispose()
}
foreach ($required in 'marathon-desktop.exe', 'libmpv-2.dll', 'README-Windows.txt') {
    if (-not ($names -contains "$name/$required")) { throw "$zip is missing $required" }
}

Remove-Item -Recurse -Force $stage
Write-Host "Built $zip"
