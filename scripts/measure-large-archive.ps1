# Measure the headless archive path on a synthetic, realistically large MBOX.
#
#   powershell -ExecutionPolicy Bypass -File scripts\measure-large-archive.ps1
#
# The benchmark writes its archive and cache into a fresh temporary directory,
# removes both when it finishes, and never touches a user mailbox or cache.
# Peak working set is sampled from outside the process so the benchmark itself
# needs no unsafe Win32 call.

[CmdletBinding()]
param(
    [ValidateRange(1000, 1000000)]
    [int]$Messages = 100000,

    # Optional file that receives the same lines plus the peak value.
    [string]$OutputPath = ''
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
$TempDir = Join-Path $env:TEMP ('mbox-bench-' + [guid]::NewGuid().ToString('N'))
try {
    New-Item -ItemType Directory -Force $TempDir | Out-Null

    & cargo build --release -p mbox-archive --example large_bench
    if ($LASTEXITCODE -ne 0) {
        throw "the benchmark example did not build (exit $LASTEXITCODE)"
    }

    $Bench = Join-Path $Root 'target\release\examples\large_bench.exe'
    if (-not (Test-Path -LiteralPath $Bench)) {
        throw "missing $Bench after a successful build"
    }

    $StartInfo = New-Object System.Diagnostics.ProcessStartInfo
    $StartInfo.FileName = $Bench
    $StartInfo.Arguments = '--messages {0} --dir "{1}"' -f $Messages, $TempDir
    $StartInfo.UseShellExecute = $false
    $StartInfo.CreateNoWindow = $true
    $StartInfo.RedirectStandardOutput = $true
    $StartInfo.RedirectStandardError = $true

    $Process = New-Object System.Diagnostics.Process
    $Process.StartInfo = $StartInfo
    [void]$Process.Start()
    $StdOutTask = $Process.StandardOutput.ReadToEndAsync()
    $StdErrTask = $Process.StandardError.ReadToEndAsync()

    $PeakBytes = 0
    while (-not $Process.HasExited) {
        $Process.Refresh()
        if ($Process.PeakWorkingSet64 -gt $PeakBytes) {
            $PeakBytes = $Process.PeakWorkingSet64
        }
        Start-Sleep -Milliseconds 50
    }
    $Process.WaitForExit()

    $Lines = @(($StdOutTask.Result -split "`r?`n") | Where-Object { $_ -ne '' })
    $Lines | Write-Output
    $PeakLine = 'peak_working_set_mib={0:N1}' -f ($PeakBytes / 1MB)
    Write-Output $PeakLine

    if ($Process.ExitCode -ne 0) {
        $StdErrTask.Result | Write-Output
        throw "the benchmark failed (exit $($Process.ExitCode))"
    }
    if ($OutputPath -ne '') {
        $Report = @($Lines) + @($PeakLine)
        Set-Content -LiteralPath $OutputPath -Value $Report -Encoding UTF8
    }
}
finally {
    Pop-Location
    if (Test-Path -LiteralPath $TempDir) {
        Remove-Item -LiteralPath $TempDir -Recurse -Force
    }
}
