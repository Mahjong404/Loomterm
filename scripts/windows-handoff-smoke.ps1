[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [string]$BuildDirectory,
    [switch]$DisposableWindowsSession
)

$ErrorActionPreference = 'Stop'
if (-not $DisposableWindowsSession -or -not [Environment]::UserInteractive) {
    throw 'Run this smoke only in a disposable, interactive Windows user session.'
}
if (Test-Path Env:LOOMTERM_ROOT) {
    throw 'The Windows default-terminal path requires the normal data root in the disposable session.'
}

$build = (Resolve-Path -LiteralPath $BuildDirectory).Path
$daemon = Join-Path $build 'loomterm-daemon.exe'
$handoff = Join-Path $build 'loomterm-legacy-handoff.exe'
if (-not (Test-Path -LiteralPath $handoff -PathType Leaf) -and
    -not (Test-Path -LiteralPath (Join-Path $build '.fingerprint') -PathType Container) -and
    -not (Test-Path -LiteralPath (Join-Path $build 'loomterm-service.exe') -PathType Leaf)) {
    $handoff = Join-Path $build 'loomterm-handoff.exe'
}
$gui = Join-Path $build 'loomterm.exe'
foreach ($program in $daemon, $handoff, $gui) {
    if (-not (Test-Path -LiteralPath $program -PathType Leaf)) { throw "Missing $program" }
}

function Invoke-Daemon {
    param([Parameter(ValueFromRemainingArguments)] [string[]]$Arguments)
    $answer = & $daemon @Arguments
    if ($LASTEXITCODE -ne 0) { throw "Loomterm Daemon failed: $($Arguments[0]) ($LASTEXITCODE)" }
    if ($answer) { $answer | ConvertFrom-Json }
}

function Read-DefaultTerminal {
    $key = 'HKCU:\Console\%%Startup'
    $value = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
    @($value.DelegationConsole, $value.DelegationTerminal) -join '|'
}

function Wait-ForCheck {
    param([string]$Description, [scriptblock]$Probe)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ($timer.Elapsed.TotalSeconds -lt 15) {
        $result = & $Probe
        if ($result) { return $result }
        Start-Sleep -Milliseconds 100
    }
    throw "Timed out: $Description"
}

function Find-Gui {
    Get-Process -Name 'loomterm' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -ieq $gui -and $_.MainWindowHandle -ne 0 } |
        Select-Object -First 1
}

function Find-Terminal([string]$Marker) {
    try {
        $list = Invoke-Daemon list
        foreach ($entry in $list.terminals) {
            $details = Invoke-Daemon inspect $entry.terminal
            if ($details.status.screen -like "*$Marker*") { return $details }
        }
    } catch [System.Management.Automation.RemoteException] {
        # No endpoint yet while the SCM is starting the COM server.
    } catch {
        if ($_.Exception.Message -notlike 'Loomterm Daemon failed: *') { throw }
    }
}

if (Find-Gui) { throw 'Close the earlier Loomterm instance in the disposable session first.' }
$existingDaemon = try { Invoke-Daemon status } catch { $null }
if ($existingDaemon) { throw 'Stop the earlier Loomterm Daemon in the disposable session first.' }

$before = Read-DefaultTerminal
$children = [Collections.Generic.List[Diagnostics.Process]]::new()
$window = $null
$registrationAttempted = $false
try {
    $registrationAttempted = $true
    Invoke-Daemon make-default-terminal
    if ((Read-DefaultTerminal) -eq $before) { throw 'Default-terminal selection did not change.' }

    $coldMarker = "loomterm-cold-$([guid]::NewGuid().ToString('N'))"
    $children.Add((Start-Process -FilePath $env:ComSpec -ArgumentList '/D', '/Q', '/K', "echo $coldMarker" -PassThru))
    $cold = Wait-ForCheck 'cold SCM activation and console marker' { Find-Terminal $coldMarker }
    $process = Get-Process -Id $cold.instance.pid
    if ($process.Path -ine $handoff) { throw "SCM did not start the registered Loomterm Handoff executable." }
    $window = Wait-ForCheck 'a Loomterm Workspace window opens for cold Handoff' { Find-Gui }

    $warmMarker = "loomterm-warm-$([guid]::NewGuid().ToString('N'))"
    $children.Add((Start-Process -FilePath $env:ComSpec -ArgumentList '/D', '/Q', '/K', "echo $warmMarker" -PassThru))
    $warm = Wait-ForCheck 'warm Handoff console marker' { Find-Terminal $warmMarker }
    if ($cold.instance.id -ne $warm.instance.id -or $cold.status.terminal -eq $warm.status.terminal) {
        throw 'Warm Handoff did not create an independent Terminal in the same Daemon.'
    }
    if ((Find-Gui).Id -ne $window.Id) { throw 'Warm Handoff changed the active Workspace process.' }

    Invoke-Daemon close $cold.status.terminal | Out-Null
    Invoke-Daemon close $warm.status.terminal | Out-Null
    Wait-ForCheck 'both handed-off consoles exit' {
        ($children | Where-Object { -not $_.HasExited }).Count -eq 0
    } | Out-Null

    if (-not $window.CloseMainWindow() -or -not $window.WaitForExit(5000)) {
        throw 'Cold Handoff GUI did not close before the normal Daemon test.'
    }
    Invoke-Daemon stop | Out-Null
    if (-not $process.WaitForExit(5000)) { throw 'The SCM-started Daemon did not exit.' }

    $normal = Invoke-Daemon start
    $normalProcess = Get-Process -Id $normal.instance.pid
    if ($normalProcess.Path -ine $daemon -or $normal.instance.id -eq $cold.instance.id) {
        throw 'The normal Daemon did not start from the expected executable.'
    }
    $normalMarker = "loomterm-normal-$([guid]::NewGuid().ToString('N'))"
    $children.Add((Start-Process -FilePath $env:ComSpec -ArgumentList '/D', '/Q', '/K', "echo $normalMarker" -PassThru))
    $started = Wait-ForCheck 'system Handoff to a prestarted normal Daemon' { Find-Terminal $normalMarker }
    if ($started.instance.id -ne $normal.instance.id) { throw 'Handoff replaced the normal Daemon.' }
    $window = Wait-ForCheck 'a Loomterm Workspace window opens from the normal Daemon' { Find-Gui }
    Invoke-Daemon close $started.status.terminal | Out-Null
    Wait-ForCheck 'the handed-off console exits in the normal Daemon' {
        ($children | Where-Object { -not $_.HasExited }).Count -eq 0
    } | Out-Null
    Write-Output "Windows system Handoff passed for cold SCM activation, warm activation, and a prestarted normal Daemon."
} finally {
    try {
        if ($registrationAttempted) {
            Invoke-Daemon restore-default-terminal
            if ((Read-DefaultTerminal) -ne $before) { throw 'Default-terminal restoration differs from the initial selection.' }
        }
    } finally {
        $window = Find-Gui
        if ($window -and -not $window.HasExited -and $window.CloseMainWindow()) {
            $null = $window.WaitForExit(5000)
        }
        try { Invoke-Daemon stop | Out-Null } catch { Write-Warning $_ }
        foreach ($child in $children) {
            try {
                if (-not $child.HasExited) {
                    $child.Kill()
                    $null = $child.WaitForExit(5000)
                }
            } finally {
                $child.Dispose()
            }
        }
    }
}
