# Package the Windows x64 portable build.
#
#   powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
#
# The script builds the release binary, checks that its PE subsystem is the
# Windows GUI (no console window), stages the executable with notices, and
# writes dist\mbox-desktop-<version>-windows-x64.zip.

param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $SkipBuild) {
    cargo build --release -p mbox-desktop
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
}

$executable = Join-Path $root "target\release\mbox-desktop.exe"
if (-not (Test-Path $executable)) {
    throw "missing $executable; run without -SkipBuild first"
}

# PE optional-header Subsystem at e_lfanew + 24 + 0x44. 2 is IMAGE_SUBSYSTEM_WINDOWS_GUI.
$bytes = [System.IO.File]::ReadAllBytes($executable)
$lfanew = [BitConverter]::ToInt32($bytes, 0x3C)
$subsystem = [BitConverter]::ToUInt16($bytes, $lfanew + 24 + 0x44)
if ($subsystem -ne 2) {
    throw "the release executable is not a GUI subsystem binary (subsystem $subsystem); a console would open"
}

$versionLine = Select-String -Path (Join-Path $root "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1
if ($null -eq $versionLine) {
    throw "could not read the workspace version from Cargo.toml"
}
$version = $versionLine.Matches[0].Groups[1].Value
$name = "mbox-desktop-$version-windows-x64"
$stage = Join-Path $root "dist\$name"
$zip = Join-Path $root "dist\$name.zip"

if (Test-Path $stage) {
    Remove-Item -Recurse -Force $stage
}
if (Test-Path $zip) {
    Remove-Item -Force $zip
}
New-Item -ItemType Directory -Force $stage | Out-Null

Copy-Item $executable (Join-Path $stage "mbox-desktop.exe")
Copy-Item (Join-Path $root "packaging\README-WINDOWS.txt") $stage
Copy-Item (Join-Path $root "packaging\NOTICES.txt") $stage
Copy-Item -Recurse (Join-Path $root "packaging\licenses") (Join-Path $stage "licenses")

Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal

$size = (Get-Item $zip).Length
Write-Host "packaged $zip ($([math]::Round($size / 1MB, 1)) MiB)"
Write-Host "subsystem: Windows GUI (no console window)"
