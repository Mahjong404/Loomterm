param(
    [switch]$Ci,
    [string]$Target
)

$ErrorActionPreference = 'Stop'
if (-not ('Loomterm.DaemonJobProbe' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace Loomterm {
    public static class DaemonJobProbe {
        [StructLayout(LayoutKind.Sequential)]
        private struct BasicLimits {
            public long ProcessTime;
            public long JobTime;
            public uint Flags;
            public UIntPtr MinWorkingSet;
            public UIntPtr MaxWorkingSet;
            public uint ProcessLimit;
            public UIntPtr Affinity;
            public uint PriorityClass;
            public uint SchedulingClass;
        }

        [DllImport("kernel32.dll")]
        private static extern IntPtr GetCurrentProcess();
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool assigned);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool QueryInformationJobObject(
            IntPtr job, int informationClass, out BasicLimits limits, uint size, IntPtr returned);

        public static uint? Flags() {
            bool assigned;
            if (!IsProcessInJob(GetCurrentProcess(), IntPtr.Zero, out assigned))
                throw new Win32Exception();
            if (!assigned)
                return null;
            BasicLimits limits;
            const int JobObjectBasicLimitInformation = 2;
            if (!QueryInformationJobObject(IntPtr.Zero, JobObjectBasicLimitInformation,
                    out limits, (uint)Marshal.SizeOf(typeof(BasicLimits)), IntPtr.Zero))
                throw new Win32Exception();
            return limits.Flags;
        }
    }
}
'@
}

$revision = & git rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0) { throw 'Cannot identify the candidate commit.' }
if (!$Ci) {
    $changes = & git status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'The acceptance worktree must be clean.' }
}
Write-Host "Tested revision: $revision"
if ($Ci -and $env:LOOMTERM_CI_PR_HEAD) { Write-Host "PR head: $env:LOOMTERM_CI_PR_HEAD" }
$architecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture
Write-Host "Windows process architecture: $architecture"
$flags = [Loomterm.DaemonJobProbe]::Flags()
if ($null -ne $flags) {
    $mode = if ($flags -band 0x1000) { 'silent breakaway' } elseif ($flags -band 0x800) { 'explicit breakaway' } else { 'no breakaway' }
    # BREAKAWAY_OK is 0x800, SILENT_BREAKAWAY_OK is 0x1000.
    $message = 'BLOCKED_ENV: current Windows Job flags 0x{0:X8} ({1}). The acceptance suite starts outside a Job so that it can control the full Job hierarchy.' -f $flags, $mode
    Write-Host $message
    if (!$Ci) { throw $message }
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $message }
    return
}
Write-Host 'Windows host is outside a Job.'

$targetArgs = @()
if ($Target) { $targetArgs = @('--target', $Target) }
function Invoke-DaemonTest([string]$Suite, [string[]]$Filter, [switch]$Release) {
    $profile = @()
    if ($Release) { $profile = @('--release') }
    & cargo test --locked -p loomterm-daemon @targetArgs @profile --test $Suite -- --test-threads=1 --nocapture @Filter
    if ($LASTEXITCODE -ne 0) { throw "Daemon acceptance failed in $Suite with exit code $LASTEXITCODE." }
}

Invoke-DaemonTest -Suite lifecycle -Filter @('--ignored','--exact','independent_daemon_owns_real_shells_and_can_restart')
Invoke-DaemonTest -Suite windows_job -Filter @('--ignored','--exact','restartable_daemon_survives_a_killed_launcher_job_when_breakaway_is_permitted')
if (!$Ci) {
    Invoke-DaemonTest -Suite windows_job -Filter @('--exact','restrictive_job_refuses_start_and_leaves_no_daemon_endpoint')
    Invoke-DaemonTest -Suite lifecycle -Filter @('--ignored','--exact','measure::windows_release_daemon_resources') -Release
}

Write-Host "PASS: independent Windows Daemon acceptance for $revision ($architecture)."
if ($Ci -and $env:GITHUB_STEP_SUMMARY) {
    Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "Independent Windows Daemon acceptance passed for $revision ($architecture)."
}
