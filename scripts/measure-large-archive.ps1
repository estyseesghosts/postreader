# Measure the headless archive path on a synthetic, realistically large MBOX.
#
#   powershell -ExecutionPolicy Bypass -File scripts\measure-large-archive.ps1
#
# The benchmark writes its archive and cache into a fresh temporary directory,
# removes both when it finishes, and never touches a user mailbox or cache.
# Peak working set is sampled from outside the process so the benchmark itself
# needs no unsafe Win32 call. An optional job-object limit caps the process's
# committed memory, which lets a large host approximate a smaller machine.

[CmdletBinding()]
param(
    [ValidateRange(1000, 1000000)]
    [int]$Messages = 100000,

    # Cap the benchmark process's committed memory. 0 leaves it unlimited.
    [ValidateRange(0, 1048576)]
    [int]$MemoryLimitMiB = 0,

    # Optional file that receives the same lines plus the peak value.
    [string]$OutputPath = ''
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# JOBOBJECT_EXTENDED_LIMIT_INFORMATION with a process-memory limit. The
# benchmark needs no Win32 call of its own; this is test tooling, not product
# code, and it stays outside the Rust workspace.
$JobSource = @'
using System;
using System.Runtime.InteropServices;

public static class JobMemory
{
    [StructLayout(LayoutKind.Sequential)]
    public struct BasicLimit
    {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize;
        public UIntPtr MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct IoCounters
    {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct ExtendedLimit
    {
        public BasicLimit Basic;
        public IoCounters Io;
        public UIntPtr ProcessMemoryLimit;
        public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed;
        public UIntPtr PeakJobMemoryUsed;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateJobObject(IntPtr security, string name);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetInformationJobObject(
        IntPtr job, int infoClass, IntPtr info, uint length);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool CloseHandle(IntPtr handle);

    public static IntPtr Apply(IntPtr process, long limitBytes, out int error)
    {
        error = 0;
        IntPtr job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero)
        {
            error = Marshal.GetLastWin32Error();
            return IntPtr.Zero;
        }
        var info = new ExtendedLimit();
        info.Basic.LimitFlags = 0x100; // JOB_OBJECT_LIMIT_PROCESS_MEMORY
        info.ProcessMemoryLimit = (UIntPtr)(ulong)limitBytes;
        IntPtr buffer = Marshal.AllocHGlobal(Marshal.SizeOf(info));
        try
        {
            Marshal.StructureToPtr(info, buffer, false);
            uint size = (uint)Marshal.SizeOf(info);
            if (!SetInformationJobObject(job, 9, buffer, size))
            {
                error = Marshal.GetLastWin32Error();
                CloseHandle(job);
                return IntPtr.Zero;
            }
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
        if (!AssignProcessToJobObject(job, process))
        {
            error = Marshal.GetLastWin32Error();
            CloseHandle(job);
            return IntPtr.Zero;
        }
        return job;
    }
}
'@
Add-Type -TypeDefinition $JobSource

$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root
$TempDir = Join-Path $env:TEMP ('mbox-bench-' + [guid]::NewGuid().ToString('N'))
$Job = [IntPtr]::Zero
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
    if ($MemoryLimitMiB -gt 0) {
        $ErrorCode = 0
        $Job = [JobMemory]::Apply(
            $Process.Handle,
            ([int64]$MemoryLimitMiB * 1MB),
            [ref]$ErrorCode)
        if ($Job -eq [IntPtr]::Zero) {
            throw "could not apply a memory limit (Win32 error $ErrorCode)"
        }
    }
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
    if ($MemoryLimitMiB -gt 0) {
        Write-Output ('memory_limit_mib={0}' -f $MemoryLimitMiB)
    }

    if ($Process.ExitCode -ne 0) {
        $StdErrTask.Result | Write-Output
        throw "the benchmark failed (exit $($Process.ExitCode))"
    }
    if ($OutputPath -ne '') {
        $Report = @($Lines) + @($PeakLine)
        if ($MemoryLimitMiB -gt 0) {
            $Report += ('memory_limit_mib={0}' -f $MemoryLimitMiB)
        }
        Set-Content -LiteralPath $OutputPath -Value $Report -Encoding UTF8
    }
}
finally {
    Pop-Location
    if ($Job -ne [IntPtr]::Zero) {
        [void][JobMemory]::CloseHandle($Job)
    }
    if (Test-Path -LiteralPath $TempDir) {
        Remove-Item -LiteralPath $TempDir -Recurse -Force
    }
}
