#Requires -Version 7
# Keep the Windows process handle alive through exit. Polling a live process
# can miss both short launches and allocations made just before shutdown.
# https://learn.microsoft.com/windows/win32/api/psapi/nf-psapi-getprocessmemoryinfo
if ($IsWindows -and !('McaSelector.Benchmark' -as [type])) {
    Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
namespace McaSelector {
    public static class Benchmark {
        [StructLayout(LayoutKind.Sequential)]
        private struct Counters {
            public uint Size, Faults;
            public UIntPtr PeakWorkingSetSize, WorkingSetSize;
            public UIntPtr PeakPagedPool, PagedPool, PeakNonPagedPool, NonPagedPool;
            public UIntPtr PagefileUsage, PeakPagefileUsage;
        }
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool K32GetProcessMemoryInfo(
            SafeProcessHandle process, out Counters counters, uint size);

        // https://learn.microsoft.com/windows/win32/api/winnt/ns-winnt-io_counters
        [StructLayout(LayoutKind.Sequential)]
        public struct IoCounters {
            public ulong ReadOperationCount, WriteOperationCount, OtherOperationCount;
            public ulong ReadTransferCount, WriteTransferCount, OtherTransferCount;
        }
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetProcessIoCounters(
            SafeProcessHandle process, out IoCounters counters);

        public static IoCounters ReadCounters(SafeProcessHandle process) {
            if (!GetProcessIoCounters(process, out IoCounters counters))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return counters;
        }

        public static long PeakBytes(SafeProcessHandle process) {
            if (!K32GetProcessMemoryInfo(process, out Counters memory, (uint)Marshal.SizeOf<Counters>()))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return (long)memory.PeakWorkingSetSize;
        }
    }
}
"@
}

function Wait-SelectorBenchmark {
    param(
        [Parameter(Mandatory)][Diagnostics.Process]$Process,
        [Diagnostics.Stopwatch]$Timer,
        [ValidateRange(1,86400)][int]$TimeoutSeconds = 300
    )
    if ($IsWindows) {
        $handle = $Process.SafeHandle
        if (!$Process.WaitForExit(1000 * $TimeoutSeconds)) {
            $Process.Kill()
            $Process.WaitForExit()
            throw "Benchmark timed out after $TimeoutSeconds seconds"
        }
        if ($Timer) { $Timer.Stop() }
        $peak = [McaSelector.Benchmark]::PeakBytes($handle)
    } else {
        # Retain sampled working sets on other platforms.
        $timeout = [Diagnostics.Stopwatch]::StartNew()
        $peak = 0L
        while (!$Process.WaitForExit(2)) {
            if ($timeout.Elapsed.TotalSeconds -gt $TimeoutSeconds) {
                $Process.Kill()
                $Process.WaitForExit()
                throw "Benchmark timed out after $TimeoutSeconds seconds"
            }
            $Process.Refresh()
            try { $peak = [Math]::Max($peak, $Process.PeakWorkingSet64) }
            catch [InvalidOperationException] { if (!$Process.HasExited) { throw } }
        }
        if ($Timer) { $Timer.Stop() }
    }
    if ($peak -le 0) { throw 'Could not measure the peak working set' }
    return $peak
}
