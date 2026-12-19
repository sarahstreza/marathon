<#
.SYNOPSIS
  Downloads libmpv for Windows and makes the import library Marathon links.

.DESCRIPTION
  Fetches a pinned build of libmpv (shinchiro's mpv-winbuild; one
  self-contained DLL), checks its SHA-256, extracts it to target\mpv, and
  makes mpv.lib from the DLL's exports with the MSVC tools (the package only
  ships a MinGW import library). Needs Visual Studio's C++ build tools and
  7-Zip (or a `tar` that reads .7z).

  Afterwards:
    $env:MARATHON_MPV_DIR = "<repo>\target\mpv"
    cargo build
  and keep libmpv-2.dll next to the executable (this script also copies it
  to target\debug and target\release if they exist, and to the directory
  given with -CopyDllTo).

  Nothing downloaded is committed (target\ is ignored).
#>
[CmdletBinding()]
param(
    [string]$Destination = (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'target\mpv'),
    [string[]]$CopyDllTo = @()
)

$ErrorActionPreference = 'Stop'

# To update: pick a release of https://github.com/shinchiro/mpv-winbuild-cmake
# and use the mpv-dev-x86_64 asset's URL and SHA-256 (GitHub shows it).
$Archive = 'mpv-dev-x86_64-20261210-git-afd386480c.7z'
$Url = "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/20261210/$Archive"
$Sha256 = '9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5'

New-Item -ItemType Directory -Force -Path $Destination | Out-Null
$Destination = (Resolve-Path $Destination).Path
$ArchivePath = Join-Path $Destination $Archive

if (-not (Test-Path $ArchivePath)) {
    Write-Host "Downloading $Url"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $Url -OutFile $ArchivePath
}
$actual = (Get-FileHash -Algorithm SHA256 $ArchivePath).Hash.ToLowerInvariant()
if ($actual -ne $Sha256) {
    Remove-Item $ArchivePath
    throw "SHA-256 of $Archive is $actual, expected $Sha256; deleted it."
}

$dll = Join-Path $Destination 'libmpv-2.dll'
if (-not (Test-Path $dll)) {
    $sevenZip = Get-Command 7z, 7za -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $sevenZip) {
        $default = Join-Path $env:ProgramFiles '7-Zip\7z.exe'
        if (Test-Path $default) { $sevenZip = Get-Item $default }
    }
    if ($sevenZip) {
        & $sevenZip.Source x -y "-o$Destination" $ArchivePath | Out-Null
    } else {
        # Windows' own tar (libarchive) reads .7z.
        tar -xf $ArchivePath -C $Destination
    }
    if ($LASTEXITCODE -ne 0) { throw "Cannot extract $ArchivePath" }
}
if (-not (Test-Path $dll)) { throw "libmpv-2.dll is not in $Destination after extracting" }

# The MSVC linker needs an import library; make one from the DLL's exports.
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) { throw 'Visual Studio (C++ build tools) is not installed: no vswhere.exe' }
function Find-MsvcTool($name) {
    $found = & $vswhere -latest -products * -find "VC\Tools\MSVC\**\bin\Hostx64\x64\$name" | Select-Object -First 1
    if (-not $found) { throw "$name not found: install Visual Studio's 'Desktop development with C++' workload" }
    return $found
}
$dumpbin = Find-MsvcTool 'dumpbin.exe'
$lib = Find-MsvcTool 'lib.exe'

$exports = & $dumpbin /nologo /exports $dll |
    ForEach-Object { if ($_ -match '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]{8}\s+(\S+)') { $Matches[1] } }
if (-not ($exports -contains 'mpv_create')) { throw 'libmpv-2.dll does not export mpv_create' }
$def = Join-Path $Destination 'mpv.def'
@('LIBRARY libmpv-2.dll', 'EXPORTS') + $exports | Set-Content -Encoding ascii $def
& $lib /nologo /machine:x64 "/def:$def" "/out:$(Join-Path $Destination 'mpv.lib')"
if ($LASTEXITCODE -ne 0) { throw 'lib.exe failed' }

$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$targets = @($CopyDllTo) + @('debug', 'release') | ForEach-Object {
    if ([IO.Path]::IsPathRooted($_)) { $_ } else { Join-Path $repo "target\$_" }
}
foreach ($dir in $targets) {
    if (Test-Path $dir) { Copy-Item -Force $dll $dir }
}

Write-Host "libmpv is in $Destination. Build with:"
Write-Host "  `$env:MARATHON_MPV_DIR = '$Destination'"
if ($env:GITHUB_ENV) {
    "MARATHON_MPV_DIR=$Destination" | Add-Content -Path $env:GITHUB_ENV
    $Destination | Add-Content -Path $env:GITHUB_PATH
}
