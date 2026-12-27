$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$scripts = @('windows-zip.ps1','windows-installer.ps1','windows-install-check.ps1','windows-user-path.ps1') | ForEach-Object { Join-Path $PSScriptRoot $_ }
$scripts += Join-Path $root 'packaging/windows/installer.nsi'
$errors = @()
foreach ($script in $scripts[0..3]) {
    $tokens = $null
    $parseErrors = $null
    [void][Management.Automation.Language.Parser]::ParseFile($script,[ref]$tokens,[ref]$parseErrors)
    if ($parseErrors.Count) { throw "PowerShell syntax error in ${script}: $($parseErrors -join '; ')" }
}

$run = if ($env:LOOMTERM_TEST_RUN) { (Resolve-Path -LiteralPath $env:LOOMTERM_TEST_RUN).Path } else { Join-Path $root 'target/runs/windows-package-test' }
if (!$run.StartsWith((Join-Path $root 'target/runs'),[StringComparison]::OrdinalIgnoreCase)) { throw 'Test fixture must be under target/runs' }
New-Item -ItemType Directory -Path $run -Force | Out-Null
$fixture = Join-Path $run ('fixture-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path (Join-Path $fixture 'bin') -Force | Out-Null
try {
    foreach ($name in @('loomterm-desktop.exe','loomterm-service.exe','loomterm-handoff.exe','loomterm-updater.exe','OpenConsole.exe','OpenConsoleProxy.dll','conpty.dll','bin/loomterm.exe')) {
        $path = Join-Path $fixture $name
        [IO.File]::WriteAllText($path,'isolated package fixture')
    }
    foreach ($name in @('LICENSE','LICENSE-conpty','THIRD-PARTY-LICENSES.txt')) { [IO.File]::WriteAllText((Join-Path $fixture $name),'fixture notice') }
    $manifestFiles = @{}
    foreach ($name in @('loomterm-desktop.exe','loomterm-service.exe','loomterm-handoff.exe','loomterm-updater.exe','OpenConsole.exe','OpenConsoleProxy.dll','conpty.dll','bin/loomterm.exe')) {
        $manifestFiles[$name] = (Get-FileHash -LiteralPath (Join-Path $fixture $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $manifest = [ordered]@{ version='0.1.0'; files=$manifestFiles }
    [IO.File]::WriteAllText((Join-Path $fixture 'loom-install.json'),($manifest | ConvertTo-Json -Depth 4),[Text.UTF8Encoding]::new($false))
    $actual = Get-Content -LiteralPath (Join-Path $fixture 'loom-install.json') -Raw | ConvertFrom-Json
    $names = @($actual.files.PSObject.Properties | ForEach-Object Name)
    if ($actual.version -ne '0.1.0' -or $names.Count -ne 8 -or $names -contains 'bin/ltm.exe') { throw 'manifest inventory is not the fixed 8-file update set' }
    $shell = (Get-Process -Id $PID).Path
    $checkScript = Join-Path $PSScriptRoot 'windows-install-check.ps1'
    $result = Start-Process -FilePath $shell -ArgumentList "-NoProfile -NonInteractive -File `"$checkScript`" -Root `"$fixture`"" -PassThru -Wait -WindowStyle Hidden
    if ($result.ExitCode -ne 0) { throw "package preflight rejected an empty isolated fixture: $($result.ExitCode)" }

    $legacyFixture = Join-Path $fixture 'legacy-install'
    New-Item -ItemType Directory -Path $legacyFixture | Out-Null
    $legacyClient = Join-Path $legacyFixture 'loomterm.exe'
    $legacyDaemon = Join-Path $legacyFixture 'loomterm-daemon.exe'
    [IO.File]::WriteAllText($legacyClient,'preserve legacy client')
    [IO.File]::WriteAllText($legacyDaemon,'preserve legacy daemon')
    $result = Start-Process -FilePath $shell -ArgumentList "-NoProfile -NonInteractive -File `"$checkScript`" -Root `"$legacyFixture`"" -PassThru -Wait -WindowStyle Hidden
    if ($result.ExitCode -ne 14) { throw "legacy root layout was not classified as a conflict: $($result.ExitCode)" }
    if ([IO.File]::ReadAllText($legacyClient) -ne 'preserve legacy client' -or [IO.File]::ReadAllText($legacyDaemon) -ne 'preserve legacy daemon') {
        throw 'legacy conflict check changed pre-existing files'
    }

    $held = Join-Path $fixture 'loomterm-service.exe'
    $stream = [IO.File]::Open($held,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
    try {
        $result = Start-Process -FilePath $shell -ArgumentList "-NoProfile -NonInteractive -File `"$checkScript`" -Root `"$fixture`"" -PassThru -Wait -WindowStyle Hidden
        if ($result.ExitCode -ne 12) { throw "sharing violation was not classified separately: $($result.ExitCode)" }
    } finally { $stream.Dispose() }

    $original = '%SystemRoot%\System32;C:\Existing Tools;'
    $stateFile = Join-Path $fixture 'path-state.json'
    [IO.File]::WriteAllText($stateFile,(@{path=$original;kind='ExpandString'} | ConvertTo-Json),[Text.UTF8Encoding]::new($false))
    $pathScript = Join-Path $PSScriptRoot 'windows-user-path.ps1'
    $pathArgs = "-NoProfile -NonInteractive -File `"$pathScript`" -InstallRoot `"$(Join-Path $fixture 'bin')`" -TestStateFile `"$stateFile`" -SkipBroadcast"
    $result = Start-Process -FilePath $shell -ArgumentList "$pathArgs -Action Add" -PassThru -Wait -WindowStyle Hidden
    if ($result.ExitCode -ne 0) { throw 'isolated PATH add failed' }
    $result = Start-Process -FilePath $shell -ArgumentList "$pathArgs -Action Add" -PassThru -Wait -WindowStyle Hidden
    if ($result.ExitCode -ne 1) { throw 'isolated PATH add did not recognize existing value' }
    $state = Get-Content $stateFile -Raw | ConvertFrom-Json
    if ($state.kind -ne 'ExpandString' -or $state.path.Split(';').Count -ne 4) { throw "unrelated PATH entries were not preserved: $($state.path)" }
    $result = Start-Process -FilePath $shell -ArgumentList "$pathArgs -Action Remove" -PassThru -Wait -WindowStyle Hidden
    if ($result.ExitCode -ne 0) { throw 'isolated PATH remove failed' }
    $state = Get-Content $stateFile -Raw | ConvertFrom-Json
    if ($state.path -ne $original) { throw "PATH cleanup did not preserve unrelated text: $($state.path)" }
    Write-Output 'R6 Windows package fixture, sharing classification and isolated PATH tests passed.'
} finally {
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}
