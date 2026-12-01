param(
    [switch]$Ci,
    [string]$Target,
    [switch]$ChildHost,
    [string]$ExpectedRevision
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$blockedHostExitCode = 77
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
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool IsProcessInJob(
            IntPtr process, IntPtr job, [MarshalAs(UnmanagedType.Bool)] out bool assigned);
        [DllImport("kernel32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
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
if ($ChildHost -and $revision -ne $ExpectedRevision) {
    throw "Acceptance child checked out $revision instead of $ExpectedRevision."
}
if (!$Ci) {
    $changes = & git status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'The acceptance worktree must be clean.' }
}
Write-Host "Tested revision: $revision"
if ($Ci -and $env:LOOMTERM_CI_PR_HEAD) { Write-Host "PR head: $env:LOOMTERM_CI_PR_HEAD" }
$architecture = [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture
$hostLabel = if ($ChildHost) { 'Acceptance child' } else { 'Acceptance entry' }
$flags = [Loomterm.DaemonJobProbe]::Flags()
if ($null -ne $flags) {
    $job = 'Job flags 0x{0:X8}' -f $flags
    Write-Host "$hostLabel PID=$PID ($architecture): $job (immediate Job)."
    if ($ChildHost) { exit $blockedHostExitCode }

    if ($flags -band 0x1000) {
        # Use normal child creation so Windows applies Silent Breakaway and all ancestor limits.
        $executable = if ($PSVersionTable.PSEdition -eq 'Desktop') { 'powershell.exe' } else { 'pwsh.exe' }
        $hostArgs = @('-NoProfile', '-NonInteractive', '-File', $PSCommandPath, '-ChildHost', '-ExpectedRevision', $revision)
        if ($Target) { $hostArgs += @('-Target', $Target) }
        if ($Ci) { $hostArgs += '-Ci' }
        & (Join-Path $PSHOME $executable) @hostArgs
        $childExit = $LASTEXITCODE
        if ($childExit -eq 0) { return }
        if ($childExit -ne $blockedHostExitCode) {
            throw "The acceptance child failed with exit code $childExit."
        }
        $reason = 'The normally launched child is still in a Windows Job.'
    } elseif ($flags -band 0x800) {
        $reason = 'The immediate Job permits explicit breakaway only. This acceptance entry uses normal child creation.'
    } else {
        $reason = 'The immediate Job permits neither form of breakaway.'
    }
    $message = "BLOCKED_ENV: $reason"
    if (!$Ci) { throw $message }
    Write-Host $message
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "$message Entry: $job." }
    return
}
Write-Host "$hostLabel PID=$PID ($architecture): outside every Windows Job."

$compiler = & rustc --version --verbose
if ($LASTEXITCODE -ne 0) { throw 'Cannot identify rustc.' }
$rustHost = ($compiler | Select-String '^host: (.+)$').Matches[0].Groups[1].Value
if (!$Target) { $Target = $rustHost }
if (($compiler -notcontains 'release: 1.95.0') -or
    ($Target -notin 'x86_64-pc-windows-msvc','aarch64-pc-windows-msvc') -or $Target -ne $rustHost) {
    throw "Acceptance requires native Rust 1.95.0 MSVC. Compiler host: $rustHost. Requested target: $Target."
}
Write-Host "Rust target: $Target"

$targetArgs = @()
if ($Target) { $targetArgs = @('--target', $Target) }
function Invoke-DaemonTest([string]$Suite, [string]$Test, [switch]$Ignored, [switch]$Release) {
    $profile = @()
    if ($Release) { $profile = @('--release') }
    $filter = @('--exact', $Test)
    if ($Ignored) { $filter += '--ignored' }
    $passed = $false
    & cargo test --color never --locked -p loomterm-daemon @targetArgs @profile --test $Suite -- --test-threads=1 --nocapture @filter |
        ForEach-Object {
            Write-Host $_
            if ($_ -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;') { $passed = $true }
        }
    $testExit = $LASTEXITCODE
    if ($testExit -ne 0) { throw "Daemon acceptance failed in ${Suite}::${Test} with exit code $testExit." }
    if (!$passed) { throw "Expected one passing test in ${Suite}::${Test}." }
}

Invoke-DaemonTest -Suite lifecycle -Test independent_daemon_owns_real_shells_and_can_restart -Ignored
Invoke-DaemonTest -Suite windows_job -Test restartable_daemon_survives_a_killed_launcher_job_when_breakaway_is_permitted -Ignored
if (!$Ci) {
    Invoke-DaemonTest -Suite windows_job -Test restrictive_job_refuses_start_and_leaves_no_daemon_endpoint
    Invoke-DaemonTest -Suite lifecycle -Test measure::windows_release_daemon_resources -Ignored -Release
}

Write-Host "PASS: independent Windows Daemon acceptance for $revision ($Target)."
if ($Ci -and $env:GITHUB_STEP_SUMMARY) {
    Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "Independent Windows Daemon acceptance passed for $revision ($Target)."
}
