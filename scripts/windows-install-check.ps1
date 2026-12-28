param(
    [Parameter(Mandatory)][string]$Root,
    [string]$ProcessIdForTest
)

$ErrorActionPreference = 'Stop'
$probeRoot = [IO.Path]::GetFullPath($Root)
while (!(Test-Path -LiteralPath $probeRoot -PathType Container)) {
    $parent = Split-Path -Parent $probeRoot
    if (!$parent -or $parent -eq $probeRoot) { exit 10 }
    $probeRoot = $parent
}
try {
    $probe = Join-Path $probeRoot ('.loom-write-' + [guid]::NewGuid().ToString('N'))
    $stream = [System.IO.File]::Open($probe,[System.IO.FileMode]::CreateNew,[System.IO.FileAccess]::Write,[System.IO.FileShare]::None)
    $stream.Dispose()
    Remove-Item -LiteralPath $probe -Force
} catch [System.UnauthorizedAccessException] { exit 10 }
  catch [System.IO.IOException] { exit 10 }

$programs = @('loomterm-desktop.exe','loomterm-service.exe','loomterm-handoff.exe','loomterm-updater.exe','OpenConsole.exe','loomterm.exe','ltm.exe')
$targets = @($Root)
if (Test-Path -LiteralPath (Join-Path $Root 'bin')) { $targets += (Join-Path $Root 'bin') }
try {
    if (!$ProcessIdForTest) {
        $live = Get-Process -ErrorAction Stop
        foreach ($process in $live) {
            $image = $process.ProcessName + '.exe'
            if ($image -notin $programs) { continue }
            try { $imagePath = $process.Path } catch { continue }
            if (!$imagePath) { continue }
            foreach ($directory in $targets) {
                if ($imagePath -ieq (Join-Path $directory $image)) { exit 13 }
            }
        }
    }
    foreach ($directory in $targets) {
        foreach ($name in $programs + @('conpty.dll','OpenConsoleProxy.dll')) {
            $path = Join-Path $directory $name
            if (!(Test-Path -LiteralPath $path -PathType Leaf)) { continue }
            $info = Get-Item -LiteralPath $path -Force
            if ($info.Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 11 }
            try {
                $handle = [System.IO.File]::Open($path,[System.IO.FileMode]::Open,[System.IO.FileAccess]::ReadWrite,[System.IO.FileShare]::None)
                $handle.Dispose()
            } catch [System.UnauthorizedAccessException] { exit 11 }
              catch [System.IO.IOException] {
                $exception = $_.Exception
                if ($exception -is [System.IO.IOException] -and $exception.HResult -band 0xFFFF -in @(32,33)) { exit 12 }
                if ($exception.HResult -band 0xFFFF -eq 5) { exit 11 }
                exit 12
            }
        }
    }
    if ($ProcessIdForTest) {
        $process = Get-Process -Id ([int]$ProcessIdForTest) -ErrorAction Stop
        if ($process) {
            try { $imagePath = $process.Path } catch { $imagePath = $null }
            $image = $process.ProcessName + '.exe'
            $expected = @($targets | ForEach-Object { Join-Path $_ $image })
            if ($expected | Where-Object { $_ -ieq $imagePath }) { exit 13 }
        }
    }
} catch { exit 11 }
if (!(Test-Path -LiteralPath (Join-Path $Root 'loom-install.json') -PathType Leaf)) {
    foreach ($legacy in @('loomterm.exe','loomterm-daemon.exe','loomterm-legacy-handoff.exe')) {
        if (Test-Path -LiteralPath (Join-Path $Root $legacy) -PathType Leaf) { exit 14 }
    }
}
exit 0
