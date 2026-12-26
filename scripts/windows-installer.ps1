# windows-installer.ps1: the zip's files as an NSIS installer for one user. Run windows-zip.ps1 first.
param([ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$version = ((cargo pkgid --locked -p loomterm) -split '[#@]')[-1]
if ($LASTEXITCODE -ne 0) { throw "windows-installer: cargo pkgid failed" }
if ($version -notmatch '^[0-9]') { throw "windows-installer: cargo pkgid names no version" }
$triple = if ($Target) { $Target } else { (rustc -vV | Where-Object { $_ -like 'host: *' }) -replace '^host: ' }
if ($triple -notmatch '^(x86_64|aarch64)-pc-windows-') {
    throw "windows-installer: unsupported Rust target ($triple)"
}
$arch = $Matches[1]
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if ($Target) { $target = Join-Path $target $Target }
$out = (Resolve-Path -LiteralPath (Join-Path $target 'release')).Path
$stage = Join-Path $out 'legacy-package'
foreach ($file in 'loomterm.exe', 'loomterm-daemon.exe', 'loomterm-handoff.exe', 'conpty.dll', 'OpenConsole.exe', 'OpenConsoleProxy.dll', 'LICENSE', 'LICENSE-conpty', 'THIRD-PARTY-LICENSES.txt') {
    if (-not (Test-Path -LiteralPath (Join-Path $stage $file) -PathType Leaf)) { throw "windows-installer: $stage lacks $file; run scripts/windows-zip.ps1 first" }
}
$makensis = if ($env:MAKENSIS) { $env:MAKENSIS } else { Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe' }
if (-not (Test-Path $makensis)) { throw "windows-installer: no makensis at $makensis; install NSIS or set MAKENSIS" }
$setup = Join-Path $out "Loomterm-$version-windows-$arch-setup.exe"
$icon = (Resolve-Path -LiteralPath 'assets/icons/loomterm.ico').Path
& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$setup" "/DICON=$icon" 'packaging\windows\installer.nsi'
if ($LASTEXITCODE -ne 0) { throw "windows-installer: makensis failed" }
Write-Output "windows-installer: $setup"
