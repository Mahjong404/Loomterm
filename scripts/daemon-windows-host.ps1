param(
    [switch]$Ci,
    [string]$Target
)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$revision = & git rev-parse --verify HEAD
if ($LASTEXITCODE -ne 0) { throw 'Cannot identify the candidate commit.' }
if (!$Ci) {
    $changes = & git status --porcelain --untracked-files=normal
    if ($LASTEXITCODE -ne 0 -or $changes) { throw 'The acceptance worktree must be clean.' }
}
Write-Host "Tested revision: $revision"
if ($Ci -and $env:LOOMTERM_CI_PR_HEAD) { Write-Host "PR head: $env:LOOMTERM_CI_PR_HEAD" }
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
    $blocked = $null
    $build = & cargo test --no-run --message-format=json-render-diagnostics --locked -p loomterm-daemon @targetArgs @profile --test $Suite
    if ($LASTEXITCODE -ne 0) { throw "Failed to build $Suite." }
    $artifacts = @($build | ForEach-Object { ConvertFrom-Json $_ } | Where-Object {
        $_.reason -eq 'compiler-artifact' -and $_.target.name -eq $Suite -and $_.profile.test -and $_.executable
    })
    if ($artifacts.Count -ne 1) { throw "Expected one runnable artifact for $Suite." }
    $testExe = $artifacts[0].executable
    & $testExe --test-threads=1 --nocapture @filter |
        ForEach-Object {
            Write-Host $_
            if ($_ -match 'LOOMTERM_HOST_RESULT=(BLOCKED_ENV: .+)$') { $blocked = $Matches[1] }
            if ($_ -match '^test result: ok\. 1 passed; 0 failed; 0 ignored;') { $passed = $true }
        }
    $testExit = $LASTEXITCODE
    if ($testExit -ne 0) { throw "Daemon acceptance failed in ${Suite}::${Test} with exit code $testExit." }
    if (!$passed) { throw "Expected one passing test in ${Suite}::${Test}." }
    if ($blocked) { return $blocked }
}

$blocked = Invoke-DaemonTest -Suite lifecycle -Test production_start_capability -Ignored
if ($blocked) {
    if (!$Ci) { throw $blocked }
    Write-Host $blocked
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value $blocked }
    return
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
