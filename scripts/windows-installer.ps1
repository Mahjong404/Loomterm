# Build the per-user NSIS installer from the exact staged package.
param([ValidateSet('x86_64-pc-windows-msvc','aarch64-pc-windows-msvc')][string]$Target)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath (Join-Path $PSScriptRoot '..')
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw "windows-installer: invalid version $version" }
$triple = if ($Target) { $Target } else { (rustc -vV | Where-Object { $_ -like 'host: *' }) -replace '^host: ' }
if ($triple -notmatch '^(x86_64|aarch64)-pc-windows-') { throw "windows-installer: unsupported Rust target ($triple)" }
$arch = $Matches[1]
$targetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if ($Target) { $targetRoot = Join-Path $targetRoot $Target }
$out = (Resolve-Path -LiteralPath (Join-Path $targetRoot 'release')).Path
$stage = Join-Path $out "loomterm-v$version-package"
foreach ($file in @('loomterm-desktop.exe','loomterm-service.exe','loomterm-handoff.exe','loomterm-updater.exe','conpty.dll','OpenConsole.exe','OpenConsoleProxy.dll','loom-install.json','loom-install.sha256','loom-install.sig','loom-release.pub','LICENSE','LICENSE-conpty','THIRD-PARTY-LICENSES.txt','bin/loomterm.exe')) {
    if (!(Test-Path -LiteralPath (Join-Path $stage $file) -PathType Leaf)) { throw "windows-installer: $stage lacks $file; run scripts/windows-zip.ps1 first" }
}
$makensis = if ($env:MAKENSIS) { $env:MAKENSIS } else { Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe' }
if (!(Test-Path -LiteralPath $makensis)) { throw "windows-installer: no makensis at $makensis; install NSIS or set MAKENSIS" }
$setup = Join-Path $out "Loomterm-$version-windows-$arch-setup.exe"
$icon = (Resolve-Path -LiteralPath 'assets/icons/loomterm.ico').Path
$scripts = (Resolve-Path -LiteralPath 'scripts').Path
& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$setup" "/DICON=$icon" "/DSCRIPTS=$scripts" 'packaging\windows\installer.nsi'
if ($LASTEXITCODE -ne 0) { throw 'windows-installer: makensis failed' }
Write-Output "windows-installer: $setup"
